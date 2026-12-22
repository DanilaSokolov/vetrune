//! Arch system updates. Only the interactive terminal starts a transaction.
use crate::{
    i18n::tr,
    packages::updates::{self, Group, Snapshot},
    theme,
};
use eframe::egui::*;
use std::{
    process::Command,
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
};

#[derive(Default)]
pub(super) struct Panel {
    pub open: bool,
    automatic: bool,
    data: Option<Snapshot>,
    hardware: (String, String, bool),
    checking: Option<Receiver<Result<Snapshot, &'static str>>>,
    upgrading: Option<Receiver<bool>>,
    upgrade_failed: bool,
    error: Option<&'static str>,
    confirm: bool,
    query: String,
    filtered_rows: Option<Vec<usize>>,
}

impl Panel {
    pub fn upgrading(&self) -> bool {
        self.upgrading.is_some()
    }
    pub fn show(&mut self, ctx: &Context) {
        self.open = true;
        self.hardware = updates::hardware();
        self.automatic = updates::enabled();
        self.data = updates::cached();
        self.filtered_rows = None;
        if self
            .data
            .as_ref()
            .is_none_or(|d| updates::age(d) >= updates::INTERVAL)
        {
            self.check(ctx);
        }
    }
    fn check(&mut self, ctx: &Context) {
        if self.checking.is_some() || self.upgrading.is_some() {
            return;
        }
        self.error = None;
        let (tx, rx) = mpsc::channel();
        self.checking = Some(rx);
        let ctx = ctx.clone();
        thread::spawn(move || {
            let _ = tx.send(updates::check());
            ctx.request_repaint();
        });
    }
    fn actions(&mut self, ui: &mut Ui, working: bool, current: bool) {
        if ui
            .add_enabled(!working, theme::palette().secondary(tr("updates.check")))
            .clicked()
        {
            self.check(ui.ctx());
        }
        if ui
            .add_enabled(
                !working && current && self.error.is_none(),
                theme::palette().primary(tr("updates.upgrade")),
            )
            .clicked()
        {
            self.confirm = true;
        }
        if working {
            ui.spinner();
            ui.label(tr(if self.upgrading.is_some() {
                "updates.running"
            } else {
                "updates.checking"
            }));
        } else if let Some(d) = &self.data
            && let Some(time) = chrono::DateTime::from_timestamp(d.checked as i64, 0)
        {
            ui.small(format!(
                "{} {}",
                tr("updates.checked"),
                time.with_timezone(&chrono::Local).format("%d.%m %H:%M")
            ));
        }
    }
    fn upgrade(&mut self, ctx: &Context) {
        if updates::busy() {
            self.error = Some("updates.busy");
            return;
        }
        let Ok(mut child) =
            std::env::current_exe().and_then(|exe| Command::new(exe).arg("--arch-upgrade").spawn())
        else {
            self.error = Some("updates.launch");
            return;
        };
        let (tx, rx) = mpsc::channel();
        self.upgrading = Some(rx);
        self.upgrade_failed = false;
        let ctx = ctx.clone();
        thread::spawn(move || {
            let ok = child.wait().is_ok_and(|status| status.success());
            let _ = tx.send(ok);
            ctx.request_repaint();
        });
    }
    pub fn poll(&mut self, ctx: &Context) {
        if let Some(rx) = &self.upgrading {
            self.upgrade_failed = match rx.try_recv() {
                Ok(success) => !success,
                Err(TryRecvError::Disconnected) => true,
                Err(TryRecvError::Empty) => return,
            };
            self.upgrading = None;
            self.data = None;
            self.filtered_rows = None;
            self.check(ctx);
        }
        if let Some(rx) = &self.checking {
            match rx.try_recv() {
                Ok(Ok(data)) => {
                    self.data = Some(data);
                    self.filtered_rows = None;
                    self.hardware = updates::hardware();
                }
                Ok(Err(message)) => self.error = Some(message),
                Err(TryRecvError::Disconnected) => self.error = Some("updates.failed"),
                Err(TryRecvError::Empty) => return,
            }
            self.checking = None;
        }
    }
    fn settings(&mut self, ui: &mut Ui, compact: bool) {
        ui.horizontal_wrapped(|ui| {
            if !self.hardware.0.is_empty() {
                ui.strong(tr("updates.running_kernel"));
                ui.monospace(&self.hardware.0);
            }
            if !self.hardware.1.is_empty() {
                ui.strong("GPU");
                ui.monospace(&self.hardware.1);
            }
        });
        if self.hardware.2 {
            ui.colored_label(Color32::from_rgb(147, 85, 4), tr("updates.restart"));
        }
        let automatic = if compact {
            ui.add_sized(
                [ui.available_width(), 36.],
                Checkbox::new(&mut self.automatic, tr("updates.auto")),
            )
        } else {
            ui.checkbox(&mut self.automatic, tr("updates.auto"))
        };
        if automatic.changed()
            && crate::preferences::write(updates::AUTO, if self.automatic { b"1" } else { b"0" })
                .is_err()
        {
            self.automatic = updates::enabled();
            self.error = Some("updates.save");
        }
        ui.small(tr("updates.scope"));
        if self.upgrade_failed {
            ui.colored_label(Color32::from_rgb(179, 61, 50), tr("updates.incomplete"));
        }
        if let Some(err) = self.error {
            ui.colored_label(Color32::from_rgb(179, 61, 50), tr(err));
        }
    }
    pub fn content(&mut self, ui: &mut Ui) {
        let compact = vetrune_ui::layout::compact(ui, 620.);
        let working = self.checking.is_some() || self.upgrading.is_some();
        let current = self
            .data
            .as_ref()
            .is_some_and(|s| !s.rows.is_empty() && updates::age(s) < updates::INTERVAL);
        ui.horizontal_wrapped(|ui| self.actions(ui, working, current));
        ui.add_space(6.);
        let row_height = if compact { 50. } else { 29. };
        let has_rows = self.data.as_ref().is_some_and(|data| !data.rows.is_empty());
        if has_rows || ui.available_height() < 290. {
            let reserved = if has_rows { row_height * 2. + 42. } else { 36. };
            let settings_height = (ui.available_height() - reserved).max(48.);
            ScrollArea::vertical()
                .id_salt("arch-update-settings")
                .min_scrolled_height(0.)
                .max_height(settings_height)
                .auto_shrink([false, true])
                .show(ui, |ui| self.settings(ui, compact));
        } else {
            self.settings(ui, compact);
        }
        ui.separator();
        if let Some(data) = &self.data {
            if data.rows.is_empty() {
                if self.error.is_none() && !working && updates::age(data) < updates::INTERVAL {
                    ui.heading(tr("updates.none"));
                }
            } else {
                ui.horizontal_wrapped(|ui| {
                    ui.strong(format!("{} · {}", tr("updates.title"), data.rows.len()));
                    if ui
                        .add(
                            TextEdit::singleline(&mut self.query)
                                .hint_text(tr("updates.filter"))
                                .desired_width(ui.available_width().min(260.))
                                .char_limit(96),
                        )
                        .changed()
                    {
                        self.filtered_rows = None;
                    }
                });
                let indices = self.filtered_rows.get_or_insert_with(|| {
                    let query = self.query.trim().to_lowercase();
                    data.rows
                        .iter()
                        .enumerate()
                        .filter(|(_, row)| {
                            query.is_empty() || row.name.to_lowercase().contains(&query)
                        })
                        .map(|(index, _)| index)
                        .collect()
                });
                if indices.is_empty() {
                    ui.label(tr("updates.no_match"));
                }
                vetrune_ui::layout::virtual_list(
                    ui,
                    ("arch-updates", &self.query),
                    row_height,
                    indices.len(),
                    |ui, i, rect| {
                        let row = &data.rows[indices[i]];
                        let label = match row.group {
                            Group::Kernel => "updates.kernel",
                            Group::Driver => "updates.driver",
                            Group::Firmware => "updates.firmware",
                            Group::Other => "updates.package",
                        };
                        let color = if row.group == Group::Other {
                            ui.visuals().weak_text_color()
                        } else {
                            theme::accent()
                        };
                        let versions = format!("{}  ->  {}", row.old, row.new);
                        ui.set_width(rect.width());
                        if compact {
                            ui.vertical(|ui| {
                                ui.horizontal(|ui| {
                                    ui.add_sized(
                                        [ui.available_width().min(105.), 22.],
                                        Label::new(RichText::new(tr(label)).size(12.).color(color))
                                            .truncate(),
                                    );
                                    ui.add_sized(
                                        [ui.available_width().max(1.), 22.],
                                        Label::new(RichText::new(&row.name).strong())
                                            .halign(Align::Min)
                                            .truncate(),
                                    )
                                    .on_hover_text(&row.name);
                                });
                                ui.add_sized(
                                    [ui.available_width().max(1.), 22.],
                                    Label::new(versions.as_str()).halign(Align::Min).truncate(),
                                )
                                .on_hover_text(versions);
                            });
                        } else {
                            ui.horizontal(|ui| {
                                ui.add_sized(
                                    [95., 25.],
                                    Label::new(RichText::new(tr(label)).size(12.).color(color))
                                        .truncate(),
                                );
                                ui.add_sized(
                                    [rect.width() * 0.31, 25.],
                                    Label::new(RichText::new(&row.name).strong())
                                        .halign(Align::Min)
                                        .truncate(),
                                )
                                .on_hover_text(&row.name);
                                ui.add_sized(
                                    [ui.available_width().max(1.), 25.],
                                    Label::new(versions.as_str()).halign(Align::Min).truncate(),
                                )
                                .on_hover_text(versions);
                            });
                        }
                    },
                );
            }
        }
        if self.confirm {
            let dialog = Modal::new(Id::new("arch-upgrade-confirm"))
                .frame(vetrune_ui::frames::dialog())
                .show(ui.ctx(), |ui| {
                    ui.set_width((ui.ctx().screen_rect().width() - 60.).clamp(100., 420.));
                    ui.heading(tr("updates.upgrade"));
                    ui.label(tr("updates.confirm"));
                    ui.monospace("sudo pacman -Syu");
                    ui.hyperlink_to(tr("updates.news"), "https://archlinux.org/news/");
                    ui.add_space(10.);
                    ui.horizontal_wrapped(|ui| {
                        if ui.button(tr("Cancel")).clicked() {
                            self.confirm = false;
                        }
                        if ui
                            .add(theme::palette().primary(tr("updates.continue")))
                            .clicked()
                        {
                            self.confirm = false;
                            self.upgrade(ui.ctx());
                        }
                    });
                });
            if dialog.should_close() {
                self.confirm = false;
            }
        }
    }
}
