//! Subscribe before taking a snapshot. UDisks emits multiple messages for
//! each device, so collect a short burst before asking for the new state.
use super::{Volume, backend};
use crate::i18n::tr;
use async_channel::{Receiver, Sender};
use eframe::egui::Context;
use futures_lite::{StreamExt, future};
use std::{path::PathBuf, thread, time::Duration};
use zbus::{Connection, MatchRule, MessageStream, message::Type};

const SERVICE: &str = "org.freedesktop.UDisks2";
const ROOT: &str = "/org/freedesktop/UDisks2";

pub(super) enum Command {
    Refresh,
    Action {
        volume: Volume,
        eject: Option<Vec<Volume>>,
    },
}
type ResultPath = Result<Option<PathBuf>, String>;
pub(super) struct Update {
    pub volumes: Option<Vec<Volume>>,
    pub done: Option<ResultPath>,
}
pub(super) struct Client {
    pub commands: Sender<Command>,
    pub events: Receiver<Update>,
}

impl Client {
    pub fn start(ctx: Context) -> Self {
        let (commands, rx) = async_channel::bounded(8);
        let (tx, events) = async_channel::bounded(8);
        thread::spawn(move || {
            let mut previous = None;
            observe(rx, |command| {
                let done = match command {
                    Some(Command::Action { volume, eject }) => Some(operate(&volume, eject)),
                    _ => None,
                };
                let volumes = backend::list().ok();
                if done.is_some() || previous.as_ref() != Some(&volumes) {
                    previous = Some(volumes.clone());
                    if tx.send_blocking(Update { volumes, done }).is_err() {
                        return false;
                    }
                    ctx.request_repaint();
                }
                true
            });
        });
        Self { commands, events }
    }
}

fn operate(volume: &Volume, eject: Option<Vec<Volume>>) -> ResultPath {
    let removing = eject.is_some();
    let result = match eject {
        Some(partitions) => backend::eject(partitions).map(|()| None),
        None => backend::mount(volume, false).map(Some),
    };
    result.map_err(|error| {
        eprintln!("Vetrune Files: {error}");
        let key = if error == "volume changed" {
            "storage.changed"
        } else if error.to_ascii_lowercase().contains("busy") {
            "storage.busy"
        } else if removing {
            "storage.eject_failed"
        } else {
            "storage.failed"
        };
        tr(key).to_owned()
    })
}

pub fn start_shell() {
    thread::spawn(|| {
        // Keeping a sender alive leaves the command future asleep in the shell.
        let (_keep, rx) = async_channel::bounded(1);
        let mut known: Option<Vec<Volume>> = None;
        observe(rx, |event| {
            if event.is_none() {
                known = None;
            }
            let Ok(volumes) = backend::list() else {
                return true;
            };
            // Login and a shell restart only establish a baseline. Never
            // undo an explicit unmount when MountPoints changes.
            if let Some(old) = &known {
                for disk in &volumes {
                    if !disk.auto
                        || disk.mount.is_some()
                        || old.iter().any(|v| {
                            v.id == disk.id
                                && v.drive == disk.drive
                                && v.detected == disk.detected
                                && v.uuid == disk.uuid
                        })
                        || !crate::settings::Config::load().automount
                        || !crate::windows::session_unlocked()
                    {
                        continue;
                    }
                    let (title, body) = match backend::mount(disk, true) {
                        Ok(_) => (tr("storage.ready"), disk.label.clone()),
                        Err(_) => (
                            tr("storage.failed"),
                            format!("{} · {}", disk.label, tr("storage.retry")),
                        ),
                    };
                    crate::notifications::send("Files", "vetrune-files", title, &body);
                }
            }
            known = Some(volumes);
            true
        });
    });
}

async fn subscribe() -> zbus::Result<(Connection, MessageStream)> {
    let bus = Connection::system().await?;
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender(SERVICE)?
        .path_namespace(ROOT)?
        .build();
    let stream = MessageStream::for_match_rule(rule, &bus, Some(256)).await?;
    Ok((bus, stream))
}

enum Wake {
    Signal,
    Command(Result<Command, async_channel::RecvError>),
    Reconnect,
}

async fn changed(stream: &mut MessageStream) -> Wake {
    while let Some(Ok(msg)) = stream.next().await {
        let header = msg.header();
        let member = header.member().map(|m| m.as_str());
        let path = header.path().map(|p| p.as_str()).unwrap_or("");
        if matches!(member, Some("InterfacesAdded" | "InterfacesRemoved"))
            || (member == Some("PropertiesChanged")
                && (path.contains("/block_devices/") || path.contains("/drives/")))
        {
            return Wake::Signal;
        }
    }
    Wake::Reconnect
}

// A stream and blocking method calls use separate connections. No refresh
// timer runs while the system bus is connected and the desktop is idle.
fn observe(commands: Receiver<Command>, mut update: impl FnMut(Option<Command>) -> bool) {
    loop {
        let mut subscription = async_io::block_on(subscribe()).ok();
        if !update(None) {
            return;
        }
        loop {
            let wake = async_io::block_on(async {
                let signal = async {
                    if let Some((_, stream)) = &mut subscription {
                        changed(stream).await
                    } else {
                        async_io::Timer::after(Duration::from_secs(60)).await;
                        Wake::Reconnect
                    }
                };
                future::or(async { Wake::Command(commands.recv().await) }, signal).await
            });
            let request = match wake {
                Wake::Command(Ok(cmd)) => cmd,
                Wake::Command(Err(_)) => return,
                Wake::Reconnect => break,
                Wake::Signal => {
                    thread::sleep(Duration::from_millis(180));
                    if let Some((_, stream)) = &mut subscription {
                        while let Some(Some(Ok(_))) =
                            async_io::block_on(future::poll_once(stream.next()))
                        {
                        }
                    }
                    Command::Refresh
                }
            };
            if !update(Some(request)) {
                return;
            }
        }
    }
}
