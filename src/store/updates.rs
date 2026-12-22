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
            self.check(ctx);
        }
        if let Some(rx) = &self.checking {
            match rx.try_recv() {
                Ok(Ok(data)) => {
                    self.data = Some(data);
                    self.hardware = updates::hardware();
                }
                Ok(Err(message)) => self.error = Some(message),
                Err(TryRecvError::Disconnected) => self.error = Some("updates.failed"),
                Err(TryRecvError::Empty) => return,
            }
            self.checking = None;
        }
    }
    pub fn content(&mut self, ui: &mut Ui) {
        let working = self.checking.is_some() || self.upgrading.is_some();
        let current = self
            .data
            .as_ref()
            .is_some_and(|s| !s.rows.is_empty() && updates::age(s) < updates::INTERVAL);
        ui.horizontal_wrapped(|ui| {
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
        });
        ui.add_space(6.);
        ui.horizontal_wrapped(|ui| {
            ui.strong(tr("updates.running_kernel"));
            ui.monospace(&self.hardware.0);
            if !self.hardware.1.is_empty() {
                ui.strong("GPU");
                ui.monospace(&self.hardware.1);
            }
        });
        if self.hardware.2 {
            ui.colored_label(Color32::from_rgb(147, 85, 4), tr("updates.restart"));
        }
        if ui
            .checkbox(&mut self.automatic, tr("updates.auto"))
            .changed()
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
        ui.separator();
        if let Some(data) = &self.data {
            if data.rows.is_empty() {
                if self.error.is_none() && !working && updates::age(data) < updates::INTERVAL {
                    ui.heading(tr("updates.none"));
                }
            } else {
                ui.horizontal(|ui| {
                    ui.strong(format!("{} · {}", tr("updates.title"), data.rows.len()));
                    ui.add(
                        TextEdit::singleline(&mut self.query)
                            .hint_text(tr("updates.filter"))
                            .desired_width(ui.available_width().min(260.))
                            .char_limit(96),
                    );
                });
                let filter = self.query.trim().to_lowercase();
                let rows = data
                    .rows
                    .iter()
                    .filter(|row| row.name.to_lowercase().contains(&filter))
                    .collect::<Vec<_>>();
                if rows.is_empty() {
                    ui.label(tr("updates.no_match"));
                }
                ScrollArea::vertical()
                    .id_salt("arch-updates")
                    .auto_shrink([false, false])
                    .show_rows(ui, 29., rows.len(), |ui, range| {
                        for i in range {
                            let row = rows[i];
                            let label = match row.group {
                                Group::Kernel => "updates.kernel",
                                Group::Driver => "updates.driver",
                                Group::Firmware => "updates.firmware",
                                Group::Other => "updates.package",
                            };
                            let width = ui.available_width();
                            ui.horizontal(|ui| {
                                let color = if row.group == Group::Other {
                                    ui.visuals().weak_text_color()
                                } else {
                                    theme::accent()
                                };
                                ui.add_sized(
                                    [95., 25.],
                                    Label::new(RichText::new(tr(label)).size(12.).color(color))
                                        .truncate(),
                                );
                                ui.add_sized(
                                    [width * 0.31, 25.],
                                    Label::new(RichText::new(&row.name).strong()).truncate(),
                                )
                                .on_hover_text(&row.name);
                                let versions = format!("{} → {}", row.old, row.new);
                                ui.add_sized(
                                    [ui.available_width().max(1.), 25.],
                                    Label::new(versions.clone()).truncate(),
                                )
                                .on_hover_text(versions);
                            });
                        }
                    });
            }
        }
        if self.confirm {
            let dialog = Modal::new(Id::new("arch-upgrade-confirm"))
                .frame(vetrune_ui::frames::dialog())
                .show(ui.ctx(), |ui| {
                    ui.set_width(420.);
                    ui.heading(tr("updates.upgrade"));
                    ui.label(tr("updates.confirm"));
                    ui.monospace("sudo pacman -Syu");
                    ui.hyperlink_to(tr("updates.news"), "https://archlinux.org/news/");
                    ui.add_space(10.);
                    ui.horizontal(|ui| {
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
