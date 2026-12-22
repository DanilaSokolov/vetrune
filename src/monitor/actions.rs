//! Selection and confirmation stay bound to the same instance across re-sorts.
use super::{MUTED, Process, Snapshot, rgb, signal, text, theme, tr};
use eframe::egui::*;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Identity(u32, u64);
impl From<&Process> for Identity {
    fn from(p: &Process) -> Self {
        Self(p.pid, p.start_time)
    }
}
struct Pending {
    process: Process,
    force: bool,
}

#[derive(Default)]
pub(super) struct Actions {
    selected: Option<Identity>,
    confirm: Option<Pending>,
    sent: Option<(Identity, Instant, bool)>,
    feedback: Option<(String, Instant, bool)>,
}

fn action(force: bool) -> &'static str {
    tr(if force { "Force quit" } else { "End process" })
}

impl Actions {
    fn notify(&mut self, msg: String, error: bool) {
        self.feedback = Some((msg, Instant::now(), error));
    }

    pub(super) fn refresh(&mut self, s: &Snapshot) {
        if let Some((id, when, force)) = self.sent {
            let process = s.processes.iter().find(|p| Identity::from(*p) == id);
            let key = if process.is_none_or(|p| matches!(p.state, 'Z' | 'X' | 'x')) {
                "Process exited"
            } else if when.elapsed() > Duration::from_secs(4) {
                if force {
                    "Process is still present"
                } else {
                    "Still running. You can force quit."
                }
            } else {
                return;
            };
            self.sent = None;
            self.notify(format!("PID {}  ·  {}", id.0, tr(key)), false);
        }
    }

    pub(super) fn toolbar(&mut self, ui: &mut Ui, r: Rect, rows: &[&Process]) {
        let selected = rows
            .iter()
            .copied()
            .find(|p| self.selected == Some(Identity::from(*p)));
        if selected.is_none() {
            self.selected = None;
        }
        let enabled = selected.is_some_and(signal::allowed);
        let controls = Rect::from_min_size(r.right_top() - vec2(320., 0.), vec2(320., 30.));
        ui.scope_builder(
            UiBuilder::new()
                .max_rect(controls)
                .layout(Layout::right_to_left(Align::Center)),
            |ui| {
                ui.spacing_mut().item_spacing.x = 6.;
                for force in [true, false] {
                    let label = RichText::new(action(force)).size(13.).color(if force {
                        rgb(0xc53036)
                    } else {
                        theme::accent()
                    });
                    let button = if force {
                        theme::palette().destructive(label)
                    } else {
                        theme::palette().primary(label)
                    }
                    .min_size(vec2(if force { 204. } else { 110. }, 30.))
                    .corner_radius(15);
                    let resp = ui.add_enabled(enabled, button);
                    if resp.clicked()
                        && let Some(p) = selected
                    {
                        self.confirm = Some(Pending {
                            process: p.clone(),
                            force,
                        });
                    }
                    if !enabled {
                        resp.on_disabled_hover_text(tr(if selected.is_some() {
                            "This process is protected or belongs to another user."
                        } else {
                            "Select a process first."
                        }));
                    }
                }
            },
        );
    }

    pub(super) fn row(&mut self, ui: &mut Ui, row: Rect, p: &Process) -> (bool, bool) {
        let id = Identity::from(p);
        let hit = ui.interact(row, ui.id().with(("process", id)), Sense::click());
        if hit.clicked() || hit.secondary_clicked() {
            self.selected = Some(id);
        }
        Popup::context_menu(&hit)
            .frame(vetrune_ui::frames::menu())
            .show(|ui| {
                ui.set_min_width(192.);
                ui.weak(format!("{}  ·  PID {}", p.name, p.pid));
                ui.separator();
                if signal::allowed(p) {
                    for force in [false, true] {
                        let mut title = RichText::new(action(force));
                        if force {
                            title = title.color(rgb(0xc53036));
                        }
                        let button = if force {
                            theme::palette().destructive(title)
                        } else {
                            theme::palette().secondary(title)
                        };
                        if ui.add(button).clicked() {
                            self.confirm = Some(Pending {
                                process: p.clone(),
                                force,
                            });
                            ui.close();
                        }
                    }
                } else {
                    ui.set_max_width(230.);
                    ui.label(tr("This process is protected or belongs to another user."));
                }
            });
        (self.selected == Some(id), hit.hovered())
    }

    pub(super) fn footer(&self, ui: &Ui, at: Pos2) {
        if let Some((message, start, error)) = &self.feedback
            && start.elapsed() < Duration::from_secs(6)
        {
            text(
                ui.painter(),
                at,
                Align2::RIGHT_CENTER,
                message,
                13.,
                if *error {
                    rgb(0xb42128)
                } else {
                    theme::accent()
                },
            );
        } else {
            text(
                ui.painter(),
                at,
                Align2::RIGHT_CENTER,
                tr("100% CPU equals one core"),
                13.,
                rgb(MUTED),
            );
        }
    }

    pub(super) fn dialog(&mut self, ui: &Ui, s: &Snapshot) {
        let Some(Pending { process, force }) = self.confirm.as_ref() else {
            return;
        };
        let current = s
            .processes
            .iter()
            .find(|p| Identity::from(*p) == Identity::from(process));
        let valid = current
            .is_some_and(|p| p.name == process.name && p.uid == process.uid && signal::allowed(p));
        let mut submit = false;
        let ctx = ui.ctx();
        ui.painter()
            .rect_filled(ctx.screen_rect(), 22, Color32::from_black_alpha(87));
        let modal = Modal::new(Id::new("confirm-process"))
            .backdrop_color(Color32::TRANSPARENT)
            .frame(
                vetrune_ui::frames::dialog()
                    .inner_margin(22)
                    .corner_radius(20),
            )
            .show(ctx, |ui| {
                ui.set_width(390.);
                ui.heading(tr(if *force {
                    "Force quit this process?"
                } else {
                    "End this process?"
                }));
                ui.add_space(10.);
                ui.strong(format!(
                    "{}   ·   PID {}   ·   {}",
                    process.name, process.pid, process.user
                ));
                ui.add_space(7.);
                ui.label(tr(if !valid {
                    "The process exited or changed. Select it again."
                } else if *force {
                    "The process will be killed immediately. Unsaved changes may be lost."
                } else {
                    "The process will receive a request to exit. Save your work first."
                }));
                ui.add_space(17.);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if valid {
                        let btn = if *force {
                            theme::palette().destructive(RichText::new(action(*force)).strong())
                        } else {
                            theme::palette().primary(RichText::new(action(*force)).strong())
                        }
                        .corner_radius(16)
                        .min_size(vec2(if *force { 204. } else { 112. }, 32.));
                        if ui.add(btn).clicked() {
                            submit = true;
                        }
                    }
                    if ui
                        .add(
                            theme::palette()
                                .secondary(tr(if valid { "Cancel" } else { "Close" }))
                                .corner_radius(16)
                                .min_size(vec2(90., 32.)),
                        )
                        .clicked()
                    {
                        ui.close();
                    }
                });
            });
        if submit && valid {
            let Pending { process, force } = self.confirm.take().unwrap();
            match signal::send(&process, force) {
                Ok(()) => {
                    self.sent = Some((Identity::from(&process), Instant::now(), force));
                    self.notify(
                        format!(
                            "PID {}  ·  {}",
                            process.pid,
                            tr(if force {
                                "Kill signal sent"
                            } else {
                                "Exit requested"
                            })
                        ),
                        false,
                    );
                }
                Err(e) => {
                    self.sent = None;
                    let why = match e.kind() {
                        std::io::ErrorKind::PermissionDenied => "Permission denied",
                        std::io::ErrorKind::Unsupported => {
                            "Process control is unavailable on this kernel."
                        }
                        std::io::ErrorKind::NotFound => {
                            "The process exited or changed. Select it again."
                        }
                        _ => "Could not send the signal",
                    };
                    self.notify(format!("PID {}  ·  {}", process.pid, tr(why)), true);
                    eprintln!("vetrune-monitor: {e}");
                }
            }
        } else if modal.should_close() {
            self.confirm = None;
        }
    }
}
