//! The shell owns the only write end of a battery session. Settings requests
//! authorization once. Closing Settings does not cancel a running session.
use super::{Supply, adaptive, history, profile, tuning::Kind};
use crate::preferences;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    os::{
        fd::AsRawFd,
        unix::{
            fs::{MetadataExt, OpenOptionsExt},
            net::UnixStream,
        },
    },
    path::PathBuf,
    process::{ChildStdin, Command, Stdio},
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, Ordering},
        mpsc::SyncSender,
    },
    thread,
};

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(super) enum Phase {
    #[default]
    Off,
    Authorizing,
    Waiting,
    Saving,
    Light,
    Blocked,
    Failed,
    Denied,
    Conflict,
    RestoreFailed,
    Stopping,
}

#[derive(Default, Debug, Clone, Copy, Serialize, Deserialize)]
pub(super) struct Status {
    pub phase: Phase,
    pub selected: u8,
    pub changed: usize,
}

pub(super) fn path(request: bool) -> Option<PathBuf> {
    let socket = std::env::var_os("VETRUNE_SOCKET")?;
    let id = fs::metadata(socket).ok()?.ino();
    let ext = if request { "request" } else { "json" };
    Some(history::runtime()?.join(format!("vetrune-battery-{id}.{ext}")))
}

pub(super) fn status() -> Status {
    path(false)
        .and_then(|p| fs::read(p).ok())
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}
fn publish(phase: Phase, selected: u8, changed: usize) {
    if let Some(file) = path(false)
        && let Ok(bytes) = serde_json::to_vec(&Status {
            phase,
            selected,
            changed,
        })
    {
        let _ = preferences::replace_file(&file, &bytes);
    }
}

pub(super) fn request(selected: u8) -> io::Result<()> {
    let path = path(true).ok_or(io::ErrorKind::NotFound)?;
    preferences::replace_file(&path, &[selected])
}

type Wake = Weak<SyncSender<()>>;
struct Session {
    input: Option<ChildStdin>,
    ready: Arc<AtomicBool>,
    cancel: Option<UnixStream>,
    finished: Arc<AtomicBool>,
    last: Option<u8>,
    selected: u8,
    demand: adaptive::Load,
}

impl Session {
    fn start(selected: u8, wake: Wake) -> io::Result<Self> {
        let (cancel, stop) = UnixStream::pair()?;
        let mut child = Command::new("/usr/bin/pkexec")
            .args([
                "--disable-internal-agent",
                "/usr/lib/vetrune/vetrune-power-helper",
                "battery-session",
            ])
            .arg(selected.to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let input = child.stdin.take();
        let output = child.stdout.take().unwrap();
        let ready = Arc::new(AtomicBool::new(false));
        let flag = ready.clone();
        // A Polkit prompt must never block the existing battery sampler.
        let finished = Arc::new(AtomicBool::new(false));
        let done = finished.clone();
        thread::spawn(move || {
            // Only cancel a pending prompt. Once ready, use EOF so the
            // privileged helper can finish rollback before exiting.
            let mut fds = [output.as_raw_fd(), stop.as_raw_fd()].map(|fd| libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            });
            // SAFETY: both descriptors and their poll entries stay live.
            let n = unsafe { libc::poll(fds.as_mut_ptr(), 2, 90_000) };
            if n <= 0 || fds[1].revents != 0 {
                let _ = child.kill();
                let _ = child.wait();
                publish(if n > 0 { Phase::Off } else { Phase::Denied }, 0, 0);
                done.store(true, Ordering::Release);
                if let Some(tx) = wake.upgrade() {
                    let _ = tx.try_send(());
                }
                return;
            }
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                if line == "ready" {
                    flag.store(true, Ordering::Release);
                    if let Some(tx) = wake.upgrade() {
                        let _ = tx.try_send(());
                    }
                    continue;
                }
                let Some((state, count)) = line.split_once(' ') else {
                    continue;
                };
                let phase = match state {
                    "waiting" => Phase::Waiting,
                    "blocked" => Phase::Blocked,
                    "saving" => Phase::Saving,
                    "light" => Phase::Light,
                    _ => continue,
                };
                publish(phase, selected, count.parse().unwrap_or_default());
            }
            let phase = match child.wait().ok().and_then(|exit| exit.code()) {
                Some(0) => Phase::Off,
                Some(126 | 127) => Phase::Denied,
                Some(7) => Phase::Conflict,
                Some(6) => Phase::RestoreFailed,
                _ => Phase::Failed,
            };
            publish(phase, 0, 0);
            done.store(true, Ordering::Release);
            if let Some(tx) = wake.upgrade() {
                let _ = tx.try_send(());
            }
        });
        Ok(Self {
            input,
            ready,
            cancel: Some(cancel),
            finished,
            selected,
            last: None,
            demand: Default::default(),
        })
    }

    fn stop(&mut self) {
        // EOF also covers crashes, sign-out and compositor restarts.
        if self.input.is_some() && !self.finished.load(Ordering::Acquire) {
            publish(Phase::Stopping, self.selected, 0);
        }
        self.input.take();
        self.cancel.take();
    }
}

pub(super) struct Manager {
    session: Option<Session>,
    pending: Option<u8>,
    report: Option<profile::Report>,
    request: Option<PathBuf>,
}
impl Manager {
    pub(super) fn new() -> Self {
        let request = path(true);
        if let Some(p) = &request {
            // Never replay authorization from a previous shell process.
            let _ = fs::remove_file(p);
            publish(Phase::Off, 0, 0);
        }
        Self {
            session: None,
            pending: None,
            report: None,
            request,
        }
    }
    pub(super) fn update(&mut self, supply: &Supply, report: Option<profile::Report>, wake: &Wake) {
        self.report = report.or(self.report);
        let Some(path) = &self.request else { return };
        if self
            .session
            .as_ref()
            .is_some_and(|s| s.finished.load(Ordering::Acquire))
        {
            self.session = None;
        }
        let policy = self.report.and_then(|r| r.battery_policy(supply));
        // Claim a single request atomically. A concurrent stop must survive.
        let claimed = path.with_extension("pending");
        if path.exists() && fs::rename(path, &claimed).is_ok() {
            let mut bytes = [0u8; 2];
            let read = fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(&claimed)
                .and_then(|mut f| f.read(&mut bytes));
            let _ = fs::remove_file(&claimed);
            if matches!(read, Ok(1)) {
                self.pending = Some(bytes[0]);
            }
        }
        if let Some(selected) = self.pending {
            if selected == 0 || policy.is_none() {
                self.pending = None;
                if let Some(session) = &mut self.session {
                    session.stop();
                }
            } else if self.session.is_none() {
                self.pending = None;
                publish(Phase::Authorizing, selected, 0);
                match Session::start(selected, wake.clone()) {
                    Ok(session) => self.session = Some(session),
                    Err(_) => publish(Phase::Failed, 0, 0),
                }
            } else if self.session.as_ref().is_some_and(|s| s.input.is_some()) {
                // Ignore a duplicate click while the first request is open.
                self.pending = None;
            }
        }
        let Some(session) = &mut self.session else {
            return;
        };
        let Some((mut action, adaptive_cpu)) = policy else {
            session.stop();
            return;
        };
        if !session.ready.load(Ordering::Acquire) {
            return;
        }
        let Some(writer) = session.input.as_mut() else {
            return;
        };
        if adaptive_cpu && session.selected & (Kind::Epp.bit() | Kind::Boost.bit()) != 0 {
            if session.demand.battery_busy() {
                action = b'L';
            }
        } else {
            session.demand = Default::default();
        }
        // The existing sampler also serves as a liveness check. A policy
        // update never opens an extra timer in the desktop.
        if session.last != Some(action) || matches!(action, b'B' | b'L') {
            if writer.write_all(&[action]).is_err() {
                session.stop();
            } else {
                session.last = Some(action);
            }
        }
    }
}
