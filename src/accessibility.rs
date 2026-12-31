//! Translated semantics for client-side decorations.
use crate::i18n::tr;
use eframe::egui::{Pos2, Ui};

pub fn window_controls(ui: &mut Ui, center: Pos2) {
    vetrune_ui::window::controls_with_colors(
        ui,
        center,
        [
            tr("Close window"),
            tr("Minimize"),
            tr("Maximize"),
            tr("Restore"),
        ],
        crate::theme::window_buttons(),
    );
}

use eframe::egui::{Frame, ScrollArea};

#[cfg(target_os = "linux")]
const START: &str = "orca-autostart";

#[cfg(target_os = "linux")]
fn saved() -> bool {
    std::fs::read_to_string(crate::preferences::path(START)).is_ok_and(|v| v.trim() == "1")
}

#[cfg(target_os = "linux")]
pub fn autostart() {
    if saved() {
        std::thread::spawn(|| {
            if let Err(e) = request(Action::Launch) {
                eprintln!("Vetrune Accessibility: {e}");
            }
        });
    }
}

#[cfg(target_os = "linux")]
#[derive(Clone, Copy)]
enum Action {
    Status,
    Enable,
    Launch,
}

#[cfg(target_os = "linux")]
fn request(action: Action) -> Result<&'static str, Box<dyn std::error::Error>> {
    use zbus::blocking::{Connection, Proxy};
    let session = Connection::session()?;
    let status = Proxy::new(&session, "org.a11y.Bus", "/org/a11y/bus", "org.a11y.Status")?;
    let enabled = status.get_property::<bool>("IsEnabled")?;
    if matches!(action, Action::Status) {
        return Ok(if enabled { "a11y.on" } else { "a11y.off" });
    }
    if !enabled {
        status.set_property("IsEnabled", true)?;
    }
    if matches!(action, Action::Launch) {
        let mut child = std::process::Command::new("orca").spawn()?;
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        return Ok("a11y.started");
    }
    Ok("a11y.on")
}

#[derive(Default)]
pub struct ReaderPanel {
    #[cfg(target_os = "linux")]
    pending: Option<std::sync::mpsc::Receiver<Result<&'static str, String>>>,
    #[cfg(target_os = "linux")]
    status: Option<Result<&'static str, String>>,
}

impl ReaderPanel {
    #[cfg(target_os = "linux")]
    fn send(&mut self, ui: &Ui, action: Action) {
        let (tx, rx) = std::sync::mpsc::channel();
        self.pending = Some(rx);
        let ctx = ui.ctx().clone();
        std::thread::spawn(move || {
            let _ = tx.send(request(action).map_err(|e| e.to_string()));
            ctx.request_repaint();
        });
    }

    pub fn show(&mut self, ui: &mut Ui, frame: Frame) {
        ScrollArea::vertical().show(ui, |ui| {
            frame.show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.strong("AccessKit");
                ui.label(tr("a11y.description"));
                #[cfg(target_os = "linux")]
                {
                    if self.pending.is_none() && self.status.is_none() {
                        self.send(ui, Action::Status);
                    }
                    if let Some(rx) = &self.pending
                        && let Ok(res) = rx.try_recv()
                    {
                        self.status = Some(res);
                        self.pending = None;
                    }
                    if self.pending.is_some() {
                        ui.spinner();
                    } else if let Some(result) = &self.status {
                        match result {
                            Ok(msg) => {
                                ui.label(tr(msg));
                            }
                            Err(e) => {
                                ui.colored_label(crate::theme::rgb(0xae2619), e);
                            }
                        }
                    }
                    ui.add_enabled_ui(self.pending.is_none(), |ui| {
                        ui.horizontal_wrapped(|ui| {
                            if ui.add(vetrune_ui::action(tr("a11y.check"))).clicked() {
                                self.send(ui, Action::Status);
                            }
                            if ui.add(vetrune_ui::action(tr("a11y.enable"))).clicked() {
                                self.send(ui, Action::Enable);
                            }
                        })
                    });
                }
            });
            ui.add_space(12.);
            frame.show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.strong(tr("a11y.reader"));
                #[cfg(target_os = "linux")]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let installed = std::env::var_os("PATH").is_some_and(|path| {
                        std::env::split_paths(&path).any(|dir| {
                            dir.join("orca")
                                .metadata()
                                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
                        })
                    });
                    if !installed {
                        ui.label(tr("a11y.missing"));
                    }
                    if ui
                        .add_enabled(
                            installed && self.pending.is_none(),
                            crate::theme::palette().primary_action(tr("a11y.launch")),
                        )
                        .clicked()
                    {
                        self.send(ui, Action::Launch);
                    }
                    let mut start = saved();
                    ui.add_enabled_ui(installed || start, |ui| {
                        if crate::theme::palette()
                            .toggle(ui, 1., tr("a11y.start"), &mut start)
                            .changed()
                            && let Err(e) =
                                crate::preferences::write(START, if start { b"1" } else { b"0" })
                        {
                            self.status = Some(Err(e.to_string()));
                        }
                    });
                    ui.small(tr("a11y.keyboard"));
                }
                #[cfg(not(target_os = "linux"))]
                ui.label(tr("a11y.native"));
            });
        });
    }
}
