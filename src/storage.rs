//! Removable media. Only the session shell performs automatic mounts.
//! Files observes the same system bus and issues explicit user requests.
use eframe::egui::Context;
use std::path::PathBuf;

#[cfg(target_os = "linux")]
mod backend;
#[cfg(target_os = "linux")]
mod worker;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Volume {
    pub id: String,
    pub drive: String,
    pub detected: u64,
    pub uuid: String,
    pub label: String,
    pub device: String,
    pub filesystem: String,
    pub size: u64,
    pub mount: Option<PathBuf>,
    pub can_power_off: bool,
    pub can_eject: bool,
    pub auto: bool,
}

#[derive(Default)]
pub struct Devices {
    pub volumes: std::rc::Rc<[Volume]>,
    pub available: bool,
    pub busy: bool,
    status: Option<String>,
    removed: bool,
    completed: Option<std::time::Instant>,
    open: Option<PathBuf>,
    #[cfg(target_os = "linux")]
    worker: Option<worker::Client>,
}

impl Devices {
    pub fn new(_ctx: &Context) -> Self {
        Self {
            #[cfg(target_os = "linux")]
            worker: Some(worker::Client::start(_ctx.clone())),
            ..Default::default()
        }
    }

    pub fn poll(&mut self) -> bool {
        #[cfg(target_os = "linux")]
        if let Some(client) = &self.worker {
            let mut changed = false;
            while let Ok(update) = client.events.try_recv() {
                if !self.available && update.volumes.is_some() {
                    self.status = None;
                }
                self.available = update.volumes.is_some();
                // A temporary D-Bus error is not proof that a drive disappeared.
                if let Some(list) = update.volumes {
                    if list.iter().any(|v| !self.volumes.contains(v)) {
                        self.status = None;
                        self.removed = false;
                    }
                    self.volumes = list.into();
                } else {
                    self.removed = false;
                    self.status = Some(crate::i18n::tr("storage.offline").into());
                }
                if let Some(done) = update.done {
                    self.busy = false;
                    self.completed = Some(std::time::Instant::now());
                    self.status = None;
                    match done {
                        Ok(Some(path)) => self.open = Some(path),
                        Ok(None) => {
                            self.removed = true;
                            self.status = Some(crate::i18n::tr("storage.removed").into());
                        }
                        Err(error) => self.status = Some(error),
                    }
                }
                changed = true;
            }
            return changed;
        }
        false
    }

    pub fn take_open(&mut self) -> Option<PathBuf> {
        self.open.take()
    }

    pub fn message(&self, ctx: &Context) -> Option<(&str, eframe::egui::Color32)> {
        use eframe::egui::Color32;
        if self.busy {
            return Some((
                crate::i18n::tr("Storage operation in progress"),
                crate::theme::accent(),
            ));
        }
        let status = self.status.as_deref()?;
        let remaining =
            std::time::Duration::from_secs(10).checked_sub(self.completed?.elapsed())?;
        ctx.request_repaint_after(remaining);
        Some((
            status,
            if self.removed {
                Color32::from_rgb(21, 118, 78)
            } else {
                Color32::DARK_RED
            },
        ))
    }

    pub fn refresh(&self) {
        #[cfg(target_os = "linux")]
        if let Some(client) = &self.worker {
            let _ = client.commands.try_send(worker::Command::Refresh);
        }
    }

    pub fn mount(&mut self, id: &str) {
        self.request(id, false);
    }

    pub fn eject(&mut self, id: &str, expected: &[Volume]) {
        if let Some(current) = self.volumes.iter().find(|v| v.id == id)
            && self
                .volumes
                .iter()
                .filter(|v| v.drive == current.drive)
                .eq(expected)
        {
            self.request(id, true);
        } else {
            self.removed = false;
            self.completed = Some(std::time::Instant::now());
            self.status = Some(crate::i18n::tr("storage.changed").into());
        }
    }

    fn request(&mut self, _id: &str, _eject: bool) {
        #[cfg(target_os = "linux")]
        if !self.busy
            && self.available
            && let Some(client) = &self.worker
            && let Some(volume) = self.volumes.iter().find(|v| v.id == _id)
        {
            let command = worker::Command::Action {
                volume: volume.clone(),
                eject: _eject.then(|| {
                    self.volumes
                        .iter()
                        .filter(|v| v.drive == volume.drive)
                        .cloned()
                        .collect()
                }),
            };
            if client.commands.try_send(command).is_ok() {
                self.busy = true;
                self.removed = false;
                self.status = None;
                self.open = None;
            }
        }
    }
}

#[cfg(target_os = "linux")]
pub fn start_automount() {
    if std::env::var_os("VETRUNE_LOGIN_SESSION").as_deref() == Some(std::ffi::OsStr::new("1"))
        && std::env::var_os("VETRUNE_LIVE_STARTED").is_none()
        && std::env::var_os("VETRUNE_LIVE_INSTALL").is_none_or(|flag| flag != "1")
        && !std::path::Path::new("/run/archiso").exists()
        && crate::windows::wayland()
    {
        worker::start_shell();
    }
}
