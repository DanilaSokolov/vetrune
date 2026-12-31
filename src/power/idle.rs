//! Idle locking and logind power actions.
//!
//! The compositor owns the actual idle timer. This module persists the single
//! timeout and provides the Settings controls for it and for logind suspend or
//! hibernate. D-Bus calls run off the egui thread.

use crate::i18n::tr;
use crate::preferences;
use eframe::egui::*;
use serde::{Deserialize, Serialize};
use std::sync::mpsc::{self, Receiver, TryRecvError};

const KEY: &str = "idle-lock";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    pub enabled: bool,
    pub seconds: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            seconds: 900,
        }
    }
}

impl Settings {
    pub fn load() -> Self {
        std::fs::read(preferences::path(KEY))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }
    pub fn save(self) -> std::io::Result<()> {
        preferences::write(KEY, &serde_json::to_vec(&self)?)
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Capabilities {
    suspend: bool,
    hibernate: bool,
}

enum Request {
    Capabilities,
    Suspend,
    Hibernate,
}
enum Event {
    Capabilities(Capabilities),
    Done(Result<&'static str, String>),
}

#[derive(Default)]
pub struct Panel {
    settings: Settings,
    loaded: bool,
    capabilities: Option<Capabilities>,
    worker: Option<Receiver<Event>>,
    status: Option<String>,
}

impl Panel {
    pub fn show(&mut self, ui: &mut Ui, card: Frame, scale: f32) {
        if std::env::var_os("VETRUNE_DRM_SESSION").is_none() {
            ui.small(tr(
                "Power actions are available only in a native DRM session",
            ));
            return;
        }
        if !self.loaded {
            self.settings = Settings::load();
            self.loaded = true;
            self.start(ui.ctx(), Request::Capabilities);
        }
        self.poll();
        card.show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.strong(tr("power.idle_heading"));
            ui.add_space(6. * scale);
            let mut enabled = self.settings.enabled;
            if crate::theme::palette()
                .toggle(ui, scale, tr("power.idle_lock"), &mut enabled)
                .changed()
            {
                self.settings.enabled = enabled;
                self.persist(ui.ctx());
            }
            ui.horizontal(|ui| {
                ui.label(tr("power.idle_timeout"));
                let mut minutes = (self.settings.seconds / 60).clamp(1, 120) as i32;
                if ui
                    .add(
                        Slider::new(&mut minutes, 1..=120)
                            .suffix(format!(" {}", tr("power.minute"))),
                    )
                    .changed()
                {
                    self.settings.seconds = (minutes as u64) * 60;
                    self.persist(ui.ctx());
                }
            });
            ui.small(tr("power.idle_hint"));
        });
        ui.add_space(8. * scale);
        card.show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.strong(tr("power.system_actions"));
            ui.add_space(6. * scale);
            match self.capabilities {
                Some(cap) => {
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .add_enabled(
                                cap.suspend && self.worker.is_none(),
                                crate::theme::palette().primary_action(tr("power.suspend")),
                            )
                            .clicked()
                        {
                            self.start(ui.ctx(), Request::Suspend);
                        }
                        if ui
                            .add_enabled(
                                cap.hibernate && self.worker.is_none(),
                                crate::theme::palette().primary_action(tr("power.hibernate")),
                            )
                            .clicked()
                        {
                            self.start(ui.ctx(), Request::Hibernate);
                        }
                    });
                    if !cap.suspend && !cap.hibernate {
                        ui.small(tr("power.actions_unavailable"));
                    }
                }
                None => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(tr("power.checking"));
                    });
                }
            }
            if let Some(status) = &self.status {
                ui.small(status);
            }
        });
    }

    fn persist(&mut self, ctx: &Context) {
        self.status = match self.settings.save() {
            Ok(()) => {
                crate::windows::session_command("idle-reload");
                Some(tr("power.saved").into())
            }
            Err(error) => Some(format!("{}: {error}", tr("power.save_error"))),
        };
        ctx.request_repaint();
    }

    fn start(&mut self, ctx: &Context, request: Request) {
        if self.worker.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.worker = Some(rx);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let event = match request {
                Request::Capabilities => Event::Capabilities(capabilities()),
                Request::Suspend => Event::Done(power_action(false)),
                Request::Hibernate => Event::Done(power_action(true)),
            };
            let _ = tx.send(event);
            ctx.request_repaint();
        });
    }

    fn poll(&mut self) {
        let Some(rx) = &self.worker else { return };
        match rx.try_recv() {
            Ok(Event::Capabilities(value)) => {
                self.capabilities = Some(value);
                self.worker = None;
            }
            Ok(Event::Done(result)) => {
                self.status = Some(match result {
                    Ok(message) => tr(message).to_owned(),
                    Err(error) => error,
                });
                self.worker = None;
            }
            Err(TryRecvError::Disconnected) => {
                self.status = Some(tr("power.operation_failed").into());
                self.worker = None;
            }
            Err(TryRecvError::Empty) => {}
        }
    }
}

pub fn suspend() {
    std::thread::spawn(|| {
        if let Err(e) = power_action(false) {
            eprintln!("Vetrune Power: {e}");
        }
    });
}

#[cfg(target_os = "linux")]
fn capabilities() -> Capabilities {
    if std::env::var_os("VETRUNE_DRM_SESSION").is_none() {
        return Capabilities::default();
    }
    let Ok(bus) = zbus::blocking::Connection::system() else {
        return Capabilities::default();
    };
    let Ok(proxy) = zbus::blocking::Proxy::new(
        &bus,
        "org.freedesktop.login1",
        "/org/freedesktop/login1",
        "org.freedesktop.login1.Manager",
    ) else {
        return Capabilities::default();
    };
    let suspend = proxy
        .call::<_, _, String>("CanSuspend", &())
        .is_ok_and(|v| v == "yes");
    let hibernate = proxy
        .call::<_, _, String>("CanHibernate", &())
        .is_ok_and(|v| v == "yes");
    Capabilities { suspend, hibernate }
}

#[cfg(not(target_os = "linux"))]
fn capabilities() -> Capabilities {
    Capabilities::default()
}

#[cfg(target_os = "linux")]
fn power_action(hibernate: bool) -> Result<&'static str, String> {
    if std::env::var_os("VETRUNE_DRM_SESSION").is_none() {
        return Err(tr("Power actions are available only in a native DRM session").into());
    }
    let bus = zbus::blocking::Connection::system().map_err(|e| e.to_string())?;
    let proxy = zbus::blocking::Proxy::new(
        &bus,
        "org.freedesktop.login1",
        "/org/freedesktop/login1",
        "org.freedesktop.login1.Manager",
    )
    .map_err(|e| e.to_string())?;
    let method = if hibernate { "Hibernate" } else { "Suspend" };
    let can = if hibernate {
        "CanHibernate"
    } else {
        "CanSuspend"
    };
    if !proxy
        .call::<_, _, String>(can, &())
        .is_ok_and(|v| v == "yes")
        || !crate::windows::lock_for_sleep()
    {
        return Err(tr("power.actions_unavailable").into());
    }
    proxy
        .call::<_, _, ()>(method, &(true,))
        .map_err(|e| e.to_string())?;
    Ok("power.action_sent")
}

#[cfg(not(target_os = "linux"))]
fn power_action(_: bool) -> Result<&'static str, String> {
    Err("Linux logind is unavailable".into())
}
