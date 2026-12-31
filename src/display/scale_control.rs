//! Fractional interface scale control for the Displays settings page.
//!
//! The nested preview applies the preference immediately. Native outputs
//! use the display panel’s shared Apply / Keep / Revert transaction.

use crate::i18n::tr;
use eframe::egui::{self, Ui};

const MIN_TENTHS: u32 = 750;
const MAX_TENTHS: u32 = 3000;
const PRESETS: &[u32] = &[750, 900, 1000, 1100, 1250, 1500, 1750, 2000];

#[derive(Default)]
pub(super) struct ScaleControl {
    x11_whole: Option<bool>,
    x11_watch: crate::watch::Watch,
    x11_error: Option<String>,
    value: String,
    last_scale: Option<u32>,
    /// The draft monitor whose input is currently visible in the DRM panel.
    /// Keep the monitor name as part of the key so changing the selection
    /// cannot leave the previous display's percentage in the editor.
    monitor: Option<(String, Option<u32>)>,
    before_edit: Option<Option<u32>>,
    trial: Option<Trial>,
    error: Option<String>,
    notice: Option<String>,
}

struct Trial {
    old: Option<u32>,
    next: u32,
    deadline: std::time::Instant,
}

impl Drop for ScaleControl {
    fn drop(&mut self) {
        if let Some(trial) = self.trial.take() {
            super::pixels::reload();
            if super::pixels::override_tenths() == Some(trial.next) {
                let _ = super::persist_scale(trial.old);
            }
        }
    }
}

impl ScaleControl {
    pub(super) fn x11_mode(&mut self, ui: &mut Ui) {
        if !super::fractional_scale_mode()
            || std::env::var("VETRUNE_INTEGRATED_X11").as_deref() == Ok("0")
            || matches!(
                std::env::var("VETRUNE_XWAYLAND").as_deref(),
                Ok("0" | "false" | "off" | "satellite")
            )
            || std::env::var("VETRUNE_XWAYLAND_SCALE").as_deref() == Ok("legacy")
        {
            return;
        }
        if self.x11_watch.update(
            ui.ctx(),
            &[crate::preferences::path(super::pixels::X11_FILE)],
        ) {
            self.x11_whole = Some(super::pixels::x11_whole_ui());
        }
        let current = *self
            .x11_whole
            .get_or_insert_with(super::pixels::x11_whole_ui);
        let mut next = current;
        ui.add_space(6.);
        ui.strong(tr("scale.x11"));
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut next, true, tr("scale.x11_whole"));
            ui.selectable_value(&mut next, false, tr("scale.x11_native"));
        });
        if next != current {
            let mode = if next { "whole" } else { "native" };
            match crate::preferences::write(super::pixels::X11_FILE, mode.as_bytes()) {
                Ok(()) => {
                    self.x11_whole = Some(next);
                    self.x11_error = None;
                    crate::windows::session_command("scale-reload");
                }
                Err(e) => self.x11_error = Some(format!("{} · {e}", tr("scale.apply_error"))),
            }
        }
        ui.weak(tr(if self.x11_whole == Some(true) {
            "scale.x11_whole_hint"
        } else {
            "scale.x11_native_hint"
        }));
        ui.weak(tr("scale.x11_restart"));
        if let Some(error) = &self.x11_error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
    }

    // Keep a way back even if the selected scale makes Settings too large.
    pub(super) fn confirm(&mut self, ctx: &egui::Context) {
        let Some(trial) = self.trial.as_ref() else {
            return;
        };
        if super::pixels::override_tenths() != Some(trial.next) {
            self.trial = None;
            return;
        }
        let remaining = trial
            .deadline
            .saturating_duration_since(std::time::Instant::now());
        let mut cancel = remaining.is_zero() || ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let mut keep = false;
        if !cancel {
            egui::Modal::new(egui::Id::new("scale-confirm")).show(ctx, |ui| {
                ui.set_max_width(250.);
                ui.strong(tr("scale.keep_question"));
                ui.label(format!(
                    "{} {} {}",
                    tr("scale.reverting"),
                    remaining.as_secs() + 1,
                    tr("scale.seconds")
                ));
                ui.horizontal_wrapped(|ui| {
                    cancel = ui.add(vetrune_ui::action(tr("scale.revert"))).clicked();
                    keep = ui.add(vetrune_ui::action(tr("scale.keep"))).clicked();
                });
            });
            ctx.request_repaint_after(std::time::Duration::from_secs(1).min(remaining));
        }
        if cancel {
            let old = trial.old;
            if let Err(e) = super::apply_scale(ctx, old) {
                self.error = Some(format!("{} · {e}", tr("scale.apply_error")));
                return;
            }
            self.value = old.map(format_tenths).unwrap_or_default();
            self.notice = None;
            self.trial = None;
        } else if keep {
            self.trial = None;
        }
    }

    pub(super) fn show(&mut self, ui: &mut Ui, w: u32, h: u32) {
        let setting = super::pixels::override_tenths();
        if self.last_scale != setting {
            self.last_scale = setting;
            self.value = setting.map(format_tenths).unwrap_or_default();
            self.error = None;
            self.notice = None;
        }

        let automatic = (super::pixels::automatic(w, h) * 100.).clamp(1., 1000.);
        let current = super::pixels::override_tenths()
            .map(|tenths| format_tenths(tenths))
            .unwrap_or_else(|| format_percent(automatic));
        ui.horizontal_wrapped(|ui| {
            ui.strong(tr("scale.current"));
            ui.strong(current);
            ui.weak(format!(
                "{} {}",
                tr("scale.automatic"),
                format_percent(automatic)
            ));
        });

        ui.add_space(5.);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 5.;
            let width = if ui.available_width() < 386. { 4 } else { 8 };
            let cell = ((ui.available_width() + 5.) / width as f32 - 5.)
                .floor()
                .clamp(40., 72.);
            for &tenths in PRESETS {
                if ui
                    .add(
                        egui::Button::new(format_tenths(tenths))
                            .min_size(egui::vec2(cell, 26.))
                            .selected(super::pixels::override_tenths() == Some(tenths)),
                    )
                    .on_hover_text(tr("scale.apply_hint"))
                    .clicked()
                {
                    self.apply(ui, Some(tenths));
                }
            }
        });

        ui.add_space(5.);
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("scale.manual"));
            let input = ui
                .add(
                    egui::TextEdit::singleline(&mut self.value)
                        .desired_width(102.)
                        .hint_text(tr("scale.manual_hint"))
                        .char_limit(16),
                )
                .on_hover_text(tr("scale.manual_help"));
            let enter = input.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
            if ui.add(vetrune_ui::action(tr("scale.apply"))).clicked() || enter {
                self.apply_manual(ui);
            }
            if ui.add(vetrune_ui::action(tr("scale.auto"))).clicked() {
                self.apply(ui, None);
                if self.error.is_none() {
                    self.value.clear();
                }
            }
        });

        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        if let Some(notice) = &self.notice {
            ui.weak(notice);
        }
    }

    /// Edit one monitor in the native DRM display draft.
    ///
    /// This deliberately does not call `apply_scale`: the display panel owns
    /// the transaction and its Apply/Confirm/Revert flow. A mirrored output is
    /// read-only here and displays the primary's effective scale while keeping
    /// its own stored `scale_milli` untouched in the draft.
    pub(super) fn show_monitor(
        &mut self,
        ui: &mut Ui,
        monitor: &mut crate::monitors::Monitor,
        primary: Option<&crate::monitors::Monitor>,
    ) {
        self.sync_monitor(monitor);

        if monitor.mirror {
            let Some(primary) = primary else {
                ui.weak(tr("scale.inherited_unavailable"));
                return;
            };
            let automatic = automatic_percent(primary.mode.width, primary.mode.height);
            let effective = primary
                .scale_milli
                .map(format_tenths)
                .unwrap_or_else(|| format_percent(automatic));
            ui.horizontal_wrapped(|ui| {
                ui.strong(tr("scale.display"));
                ui.strong(&monitor.name);
                ui.weak(tr("scale.inherited"));
            });
            ui.horizontal_wrapped(|ui| {
                ui.label(tr("scale.current"));
                ui.strong(effective);
                ui.weak(format!("{} {}", tr("scale.inherited_from"), primary.name));
            });
            ui.weak(tr("scale.mirror_hint"));
            return;
        }

        let automatic = automatic_percent(monitor.mode.width, monitor.mode.height);
        let current = monitor
            .scale_milli
            .map(format_tenths)
            .unwrap_or_else(|| format_percent(automatic));
        ui.horizontal_wrapped(|ui| {
            ui.strong(tr("scale.display"));
            ui.strong(&monitor.name);
        });
        ui.horizontal_wrapped(|ui| {
            ui.strong(tr("scale.current"));
            ui.strong(current);
            ui.weak(format!(
                "{} {}",
                tr("scale.automatic"),
                format_percent(automatic)
            ));
        });

        ui.add_space(5.);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 5.;
            let width = if ui.available_width() < 386. { 4 } else { 8 };
            let cell = ((ui.available_width() + 5.) / width as f32 - 5.)
                .floor()
                .clamp(40., 72.);
            for &tenths in PRESETS {
                if ui
                    .add(
                        egui::Button::new(format_tenths(tenths))
                            .min_size(egui::vec2(cell, 26.))
                            .selected(monitor.scale_milli == Some(tenths)),
                    )
                    .on_hover_text(tr("scale.defer_hint"))
                    .clicked()
                {
                    self.set_monitor_scale(monitor, Some(tenths));
                }
            }
        });

        ui.add_space(5.);
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("scale.manual"));
            let input = ui
                .add(
                    egui::TextEdit::singleline(&mut self.value)
                        .desired_width(102.)
                        .hint_text(tr("scale.manual_hint"))
                        .char_limit(16),
                )
                .on_hover_text(tr("scale.manual_help"));
            let enter = input.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
            if input.changed() || enter {
                let previous = *self.before_edit.get_or_insert(monitor.scale_milli);
                match parse_tenths(&self.value) {
                    Some(tenths) => {
                        // Keep the editable text and caret intact while typing.
                        monitor.scale_milli = Some(tenths);
                        self.monitor = Some((monitor.name.clone(), monitor.scale_milli));
                        self.error = None;
                        self.notice = Some(tr("scale.pending_notice").to_owned());
                        if enter {
                            self.value = format_tenths(tenths);
                        }
                    }
                    None => {
                        // An invalid suffix must not silently commit a valid
                        // prefix when the user switches to another display.
                        monitor.scale_milli = previous;
                        self.monitor = Some((monitor.name.clone(), previous));
                        self.notice = None;
                        self.error = Some(tr("scale.invalid").to_owned());
                    }
                }
            }
            if input.lost_focus() {
                self.before_edit = None;
            }
            if ui.add(vetrune_ui::action(tr("scale.auto"))).clicked() {
                self.set_monitor_scale(monitor, None);
            }
        });

        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        if let Some(notice) = &self.notice {
            ui.weak(notice);
        }
    }

    pub(super) fn valid_draft(&self) -> bool {
        self.error.is_none()
    }

    fn sync_monitor(&mut self, monitor: &crate::monitors::Monitor) {
        let key = (monitor.name.clone(), monitor.scale_milli);
        if self.monitor.as_ref() != Some(&key) {
            self.before_edit = None;
            self.monitor = Some(key);
            self.value = monitor.scale_milli.map(format_tenths).unwrap_or_default();
            self.error = None;
            self.notice = None;
        }
    }

    fn set_monitor_scale(&mut self, monitor: &mut crate::monitors::Monitor, value: Option<u32>) {
        self.before_edit = None;
        monitor.scale_milli = value;
        self.monitor = Some((monitor.name.clone(), value));
        self.value = value.map(format_tenths).unwrap_or_default();
        self.error = None;
        self.notice = Some(tr("scale.pending_notice").to_owned());
    }

    fn apply_manual(&mut self, ui: &mut Ui) {
        match parse_tenths(&self.value) {
            Some(tenths) => self.apply(ui, Some(tenths)),
            None => {
                self.notice = None;
                self.error = Some(tr("scale.invalid").to_owned());
            }
        }
    }

    fn apply(&mut self, ui: &mut Ui, value: Option<u32>) {
        let old = super::pixels::override_tenths();
        match super::apply_scale(ui.ctx(), value) {
            Ok(()) => {
                self.error = None;
                self.last_scale = value;
                self.notice = Some(tr("scale.applied").to_owned());
                if let Some(tenths) = value {
                    self.value = format_tenths(tenths);
                    let (w, h) = super::size();
                    let zoom = tenths as f32 / 1000.;
                    if old != value && (w as f32 / zoom < 760. || h as f32 / zoom < 560.) {
                        self.trial = Some(Trial {
                            old,
                            next: tenths,
                            deadline: std::time::Instant::now()
                                + std::time::Duration::from_secs(15),
                        });
                    }
                }
            }
            Err(error) => {
                self.notice = None;
                self.error = Some(format!("{} · {error}", tr("scale.apply_error")));
            }
        }
    }
}

pub(super) fn format_tenths(tenths: u32) -> String {
    if tenths % 10 == 0 {
        format!("{}%", tenths / 10)
    } else {
        format!(
            "{}{}{}%",
            tenths / 10,
            if crate::i18n::ru() { "," } else { "." },
            tenths % 10
        )
    }
}

fn format_percent(percent: f32) -> String {
    let tenths = (percent * 10.)
        .round()
        .clamp(MIN_TENTHS as f32, MAX_TENTHS as f32) as u32;
    format_tenths(tenths)
}

fn automatic_percent(w: u32, h: u32) -> f32 {
    super::pixels::automatic(w, h) * 100.
}

fn parse_tenths(input: &str) -> Option<u32> {
    let mut value = input.trim();
    if let Some(stripped) = value.strip_suffix('%') {
        value = stripped.trim_end();
    }
    if value.is_empty() || value.contains('%') {
        return None;
    }
    let mut parts = value.split(['.', ',']);
    let whole = parts.next()?;
    let fraction = parts.next();
    if parts.next().is_some()
        || whole.is_empty()
        || !whole.bytes().all(|byte| byte.is_ascii_digit())
        || fraction.is_some_and(|fraction| {
            fraction.len() != 1 || !fraction.bytes().all(|byte| byte.is_ascii_digit())
        })
    {
        return None;
    }
    let whole = whole.parse::<u32>().ok()?;
    let tenth = fraction
        .map(|fraction| fraction.as_bytes()[0] - b'0')
        .unwrap_or(0) as u32;
    let tenths = whole.checked_mul(10)?.checked_add(tenth)?;
    (MIN_TENTHS..=MAX_TENTHS)
        .contains(&tenths)
        .then_some(tenths)
}
