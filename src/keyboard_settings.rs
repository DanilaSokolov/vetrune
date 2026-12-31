use crate::i18n::tr;
use crate::keyboard::{Action, Binding, CapsLock, KEYS, Keyboard};
use eframe::egui::{self, Color32, RichText, ScrollArea, Ui};

/// Keyboard and layout controls embedded in the System Settings application.
///
/// A draft is kept separate from the last saved configuration. Validation runs
/// while editing, and the compositor is reloaded only after Apply is pressed.
#[derive(Default)]
pub struct Settings {
    loaded: bool,
    saved: Keyboard,
    draft: Keyboard,
    defaults: Keyboard,
    layout: String,
    feed: crate::windows::Feed,
    read_error: Option<String>,
    error: Option<(&'static str, String)>,
    layout_error: Option<String>,
}

impl Settings {
    pub fn show(&mut self, ui: &mut egui::Ui, card: egui::Frame, scale: f32) {
        if !self.loaded {
            self.load();
        }
        if crate::windows::wayland()
            && let Some((layout, _, _)) = self.feed.take(ui.ctx())
        {
            self.layout = layout;
            self.layout_error = None;
        }

        card.show(ui, |ui| {
            ui.set_width(ui.available_width());
            self.layout_controls(ui, scale);
            ui.add_space(8. * scale);
            ui.spacing_mut().slider_width = (ui.available_width() - 250. * scale).clamp(120., 360.);
            egui::Grid::new("keyboard-repeat")
                .spacing([14., 6.])
                .show(ui, |ui| {
                    ui.label(tr("keyboard.repeat"));
                    ui.add(
                        egui::Slider::new(&mut self.draft.rate, 0..=60).custom_formatter(|v, _| {
                            if v == 0. {
                                tr("keyboard.disabled").into()
                            } else {
                                format!("{v:.0} {}", tr("keyboard.hz"))
                            }
                        }),
                    );
                    ui.end_row();
                    ui.label(tr("keyboard.delay"));
                    ui.add_enabled(
                        self.draft.rate > 0,
                        egui::Slider::new(&mut self.draft.delay, 100..=1500)
                            .suffix(format!(" {}", tr("keyboard.ms"))),
                    );
                    ui.end_row();
                });
            ui.add_space(8. * scale);
            ui.separator();
            ui.add_space(4. * scale);
            ui.horizontal(|ui| {
                ui.strong(tr("keyboard.shortcuts"));
                if self.draft != self.saved {
                    ui.colored_label(crate::theme::accent(), tr("keyboard.unsaved"));
                }
            });
            ui.add_space(5. * scale);

            let max_height = (ui.available_height() - 84. * scale).max(92.);
            ScrollArea::vertical()
                .id_salt("keyboard-shortcuts")
                .auto_shrink([false, false])
                .max_height(max_height)
                .show(ui, |ui| self.bindings(ui, scale));

            ui.add_space(4. * scale);
            // Keep errors in a fixed-height area so validation does not make
            // the shortcut list jump when the draft changes.
            ui.allocate_ui(egui::vec2(ui.available_width(), 30. * scale), |ui| {
                if let Some(error) = &self.read_error {
                    ui.colored_label(Color32::DARK_RED, tr("keyboard.read_failed"))
                        .on_hover_text(error);
                } else if let Some(error) = &self.layout_error {
                    ui.colored_label(Color32::DARK_RED, tr("keyboard.no_layout"))
                        .on_hover_text(error);
                } else if let Some(error) = self.validation_error() {
                    let mut message = tr(&error).to_string();
                    if let Some((first, second)) = self.draft.conflict() {
                        message = format!(
                            "{} · {} / {}",
                            tr("keyboard.conflict"),
                            tr(first.title()),
                            tr(second.title())
                        );
                    }
                    ui.colored_label(Color32::DARK_RED, message);
                } else if let Some((key, error)) = &self.error {
                    ui.colored_label(Color32::DARK_RED, tr(key))
                        .on_hover_text(error);
                } else {
                    ui.weak(tr("keyboard.subtitle"));
                }
            });

            ui.add_space(4. * scale);
            ui.horizontal(|ui| {
                ui.spacing_mut().interact_size.y = 27. * scale;
                if ui
                    .add(vetrune_ui::action(tr("keyboard.reset_all")))
                    .clicked()
                {
                    self.draft = self.defaults.clone();
                    self.read_error = None;
                    self.error = None;
                }
                let can_apply = self.read_error.is_none() && self.validation_error().is_none();
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let apply =
                        crate::theme::palette().primary_action(RichText::new(tr("Apply")).strong());
                    if ui.add_enabled(can_apply, apply).clicked() {
                        self.apply();
                    }
                });
            });
        });
    }

    fn load(&mut self) {
        self.loaded = true;
        match Keyboard::load() {
            Ok(config) => {
                self.saved = config.clone();
                self.draft = config;
            }
            Err(error) => {
                self.read_error = Some(error);
                self.saved = self.defaults.clone();
                self.draft = self.defaults.clone();
            }
        }
    }

    fn layout_controls(&mut self, ui: &mut Ui, scale: f32) {
        ui.horizontal_wrapped(|ui| {
            ui.strong(tr("keyboard.layout"));
            if !crate::windows::wayland() {
                ui.weak(tr("keyboard.no_layout"));
                return;
            }
            for (code, label) in [("EN", "keyboard.english"), ("RU", "keyboard.russian")] {
                let selected = self.layout.eq_ignore_ascii_case(code);
                if ui
                    .selectable_label(selected, RichText::new(tr(label)).size(13. * scale))
                    .clicked()
                {
                    match crate::windows::keyboard_command(&format!("layout-set {code}")) {
                        Ok(layout) => {
                            self.layout = layout;
                            self.layout_error = None;
                        }
                        Err(error) => self.layout_error = Some(error),
                    }
                }
            }
        });

        ui.horizontal_wrapped(|ui| {
            ui.label(tr("keyboard.caps_lock"));
            let mut caps_lock = self.draft.caps_lock;
            egui::ComboBox::from_id_salt("keyboard-caps-lock")
                .selected_text(tr(caps_lock.title()))
                .width((180. * scale).max(120.))
                .show_ui(ui, |ui| {
                    for option in CapsLock::ALL {
                        ui.selectable_value(&mut caps_lock, option, tr(option.title()));
                    }
                });
            self.draft.caps_lock = caps_lock;
        });
    }

    fn bindings(&mut self, ui: &mut Ui, scale: f32) {
        for action in Action::ALL {
            let title = tr(action.title());
            let current = self.draft.bindings.get(&action).cloned();
            let mut remove = false;
            let mut reset = false;
            let mut enable = false;

            let frame = vetrune_ui::frames::card()
                .corner_radius(10)
                .inner_margin(8.);
            frame.show(ui, |ui| {
                ui.set_width(ui.available_width());
                let narrow = ui.available_width() < 520. * scale;
                let mut actions = |ui: &mut Ui| {
                    if current.is_some()
                        && ui.add(vetrune_ui::action(tr("keyboard.disable"))).clicked()
                    {
                        remove = true;
                    }
                    if ui.add(vetrune_ui::action(tr("keyboard.reset"))).clicked() {
                        reset = true;
                    }
                    if current.is_none()
                        && ui.add(vetrune_ui::action(tr("keyboard.enable"))).clicked()
                    {
                        enable = true;
                    }
                };
                if narrow {
                    ui.label(RichText::new(title).strong().size(14. * scale));
                    ui.horizontal_wrapped(&mut actions);
                } else {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(title).strong().size(14. * scale));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            actions(ui);
                        });
                    });
                }

                if action == Action::Lock && !crate::windows::can_lock() {
                    ui.weak(tr("keyboard.lock_unavailable"));
                }
                let Some(mut binding) = current else {
                    ui.weak(tr("keyboard.disabled"));
                    return;
                };
                ui.add_space(3.);
                ui.horizontal_wrapped(|ui| {
                    modifier(ui, &mut binding.ctrl, "Ctrl", scale);
                    modifier(ui, &mut binding.alt, "Alt", scale);
                    modifier(ui, &mut binding.shift, "Shift", scale);
                    modifier(ui, &mut binding.logo, "Super", scale);
                    egui::ComboBox::from_id_salt(("keyboard-key", action.title()))
                        .selected_text(binding.to_string())
                        .width((ui.available_width() - 8.).clamp(90., 180.))
                        .show_ui(ui, |ui| {
                            for key in KEYS {
                                ui.selectable_value(&mut binding.key, (*key).into(), *key);
                            }
                        });
                });
                if !remove && !reset && !enable {
                    self.draft.bindings.insert(action, binding);
                }
            });

            if remove {
                self.draft.bindings.remove(&action);
            } else if reset {
                if let Some(binding) = self.defaults.bindings.get(&action) {
                    self.draft.bindings.insert(action, binding.clone());
                } else {
                    self.draft.bindings.remove(&action);
                }
            } else if enable {
                let binding = self.default_binding(action);
                self.draft.bindings.insert(action, binding);
            }
            ui.add_space(5. * scale);
        }
    }

    fn default_binding(&self, action: Action) -> Binding {
        self.defaults
            .bindings
            .get(&action)
            .cloned()
            .unwrap_or_default()
    }

    fn validation_error(&self) -> Option<String> {
        self.draft.validate().err()
    }

    fn apply(&mut self) {
        if let Err(error) = self.draft.save() {
            self.error = Some(("keyboard.save_failed", error));
            return;
        }
        self.saved = self.draft.clone();
        self.error = crate::windows::keyboard_command("keyboard-reload")
            .err()
            .map(|e| ("keyboard.reload_failed", e));
    }
}

fn modifier(ui: &mut Ui, value: &mut bool, label: &str, scale: f32) {
    let response = ui.selectable_label(*value, RichText::new(label).size(12. * scale));
    if response.clicked() {
        *value = !*value;
    }
}
