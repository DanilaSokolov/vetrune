//! Keep desktop enrollment separate from changing system-wide login policy.
use crate::i18n::tr;
use eframe::egui::*;
use std::{
    path::Path,
    process::{Command, Stdio},
    sync::mpsc,
};
const HELPER: &str = "/usr/lib/vetrune/fingerprint-login";

#[derive(Clone, Copy)]
enum Target {
    Greetd,
    Polkit,
}

impl Target {
    fn command(self, currently_enabled: bool) -> &'static str {
        match (self, currently_enabled) {
            (Self::Greetd, true) => "disable",
            (Self::Greetd, false) => "enable",
            (Self::Polkit, true) => "polkit-disable",
            (Self::Polkit, false) => "polkit-enable",
        }
    }
}

#[derive(Default)]
pub(super) struct Access {
    job: Option<mpsc::Receiver<Option<&'static str>>>,
    error: Option<&'static str>,
    enabled: Option<bool>,
    external: bool,
    polkit_enabled: Option<bool>,
    polkit_external: bool,
}
impl Access {
    fn refresh(&mut self) {
        let text = std::fs::read_to_string("/etc/pam.d/greetd").unwrap_or_default();
        let managed = text
            .lines()
            .any(|line| line == "# Vetrune fingerprint begin");
        self.external = !managed
            && (text.is_empty() || text.contains("pam_fprintd.so") || !Path::new(HELPER).is_file());
        self.enabled = Some(managed);

        let polkit_text = std::fs::read_to_string("/etc/pam.d/polkit-1").unwrap_or_default();
        let polkit_managed = polkit_text
            .lines()
            .any(|line| line == "# Vetrune fingerprint polkit begin");
        self.polkit_external = !polkit_managed
            && (Path::new("/etc/pam.d/polkit-1").exists() || !Path::new(HELPER).is_file());
        self.polkit_enabled = Some(polkit_managed);
    }

    fn start(&mut self, ui: &Ui, target: Target, currently_enabled: bool) {
        let (send, recv) = mpsc::channel();
        self.job = Some(recv);
        self.error = None;
        let ctx = ui.ctx().clone();
        let command = target.command(currently_enabled);
        std::thread::spawn(move || {
            let result = Command::new("/usr/bin/pkexec")
                .args(["--disable-internal-agent", HELPER, command])
                .stdin(Stdio::null())
                .status();
            let message = match result {
                Ok(s) if s.success() => None,
                Ok(s) if s.code() == Some(1) => Some("fp_unsupported"),
                _ => Some("fp_auth_failed"),
            };
            let _ = send.send(message);
            ctx.request_repaint();
        });
    }
    pub(super) fn show(&mut self, ui: &mut Ui, can_enable: bool) {
        if self.enabled.is_none() || self.polkit_enabled.is_none() {
            self.refresh();
        }
        if let Some(job) = &self.job {
            match job.try_recv() {
                Ok(error) => {
                    self.error = error;
                    self.job = None;
                    self.refresh();
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.job = None;
                    self.error = Some("fp_auth_failed");
                }
                Err(mpsc::TryRecvError::Empty) => {
                    ui.label(tr("fp_auth"));
                    return;
                }
            }
        }
        ui.separator();
        ui.strong(tr("fp_login"));
        if self.external {
            ui.label(tr("fp_external"));
        } else {
            let enabled = self.enabled == Some(true);
            ui.label(tr(if enabled { "fp_on" } else { "fp_off" }));
            ui.label(RichText::new(tr("fp_info")).small());
            if ui
                .add_enabled(
                    enabled || can_enable,
                    crate::theme::palette().primary(tr(if enabled {
                        "fp_disable"
                    } else {
                        "fp_enable"
                    })),
                )
                .clicked()
            {
                self.start(ui, Target::Greetd, enabled);
            }
        }

        ui.add_space(8.0);
        ui.strong(tr("fp_polkit"));
        ui.colored_label(
            Color32::from_rgb(178, 110, 40),
            RichText::new(tr("fp_polkit_warning")).small(),
        );
        if self.polkit_external {
            ui.label(tr("fp_polkit_external"));
        } else {
            let enabled = self.polkit_enabled == Some(true);
            ui.label(tr(if enabled {
                "fp_polkit_on"
            } else {
                "fp_polkit_off"
            }));
            ui.label(RichText::new(tr("fp_polkit_info")).small());
            if ui
                .add_enabled(
                    enabled || can_enable,
                    crate::theme::palette().primary(tr(if enabled {
                        "fp_polkit_disable"
                    } else {
                        "fp_polkit_enable"
                    })),
                )
                .clicked()
            {
                self.start(ui, Target::Polkit, enabled);
            }
        }
        if let Some(error) = self.error {
            ui.colored_label(Color32::from_rgb(178, 58, 40), tr(error));
        }
    }
}

// Run the distribution agent only in a Vetrune session. A desktop with an
// existing polkit agent keeps it, since polkit only accepts one per session.
pub(crate) struct Agent(std::process::Child);
impl Agent {
    pub(crate) fn start() -> Option<Self> {
        if std::env::var_os("VETRUNE_SOCKET").is_none() || std::env::var_os("GREETD_SOCK").is_some()
        {
            return None;
        }
        [
            "/usr/lib/polkit-gnome/polkit-gnome-authentication-agent-1",
            "/usr/lib/policykit-1-gnome/polkit-gnome-authentication-agent-1",
            "/usr/libexec/polkit-gnome-authentication-agent-1",
        ]
        .iter()
        .find(|path| Path::new(path).is_file())
        .and_then(|path| Command::new(path).stdin(Stdio::null()).spawn().ok())
        .map(Self)
    }
}
impl Drop for Agent {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
