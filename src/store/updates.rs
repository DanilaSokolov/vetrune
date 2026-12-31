//! System updates. Only the interactive terminal starts a transaction.
use crate::{
    i18n::tr,
    packages::updates::{self, Group, SecuritySnapshot, Snapshot},
    theme,
};
use eframe::egui::*;
use std::{
    process::Command,
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MaintenanceOp {
    Paccache,
    Mirrors,
}

fn load_history() -> Vec<(i64, String, bool)> {
    std::fs::read(crate::preferences::path("update-history.json"))
        .ok()
        .filter(|bytes| bytes.len() <= 16384)
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

#[derive(Default)]
pub(super) struct Panel {
    pub open: bool,
    automatic: bool,
    data: Option<Snapshot>,
    security: Option<SecuritySnapshot>,
    hardware: (String, String, bool),
    checking: Option<Receiver<Result<Snapshot, &'static str>>>,
    security_checking: Option<Receiver<Result<SecuritySnapshot, &'static str>>>,
    upgrading: Option<Receiver<bool>>,
    maintenance: Option<(MaintenanceOp, Receiver<Result<String, &'static str>>)>,
    maintenance_result: Option<Result<(MaintenanceOp, String), &'static str>>,
    upgrade_failed: bool,
    firmware_confirm: bool,
    history: Vec<(i64, String, bool)>,
    error: Option<&'static str>,
    security_error: Option<&'static str>,
    refresh_pending: bool,
    paccache_confirm: bool,
    query: String,
    filtered_rows: Option<Vec<usize>>,
}

impl Panel {
    pub fn upgrading(&self) -> bool {
        self.upgrading.is_some() || self.maintenance.is_some()
    }
    pub fn show(&mut self, ctx: &Context) {
        self.open = true;
        self.history = load_history();
        self.hardware = updates::hardware();
        self.automatic = updates::enabled();
        self.data = updates::cached();
        self.security = updates::security_cached();
        self.filtered_rows = None;
        if self
            .data
            .as_ref()
            .is_none_or(|d| updates::age(d) >= updates::INTERVAL)
        {
            self.check(ctx);
        }
        if updates::security_available()
            && self
                .security
                .as_ref()
                .is_none_or(|snapshot| updates::security_age(snapshot) >= updates::INTERVAL)
        {
            self.check_security(ctx);
        }
    }
    fn check(&mut self, ctx: &Context) {
        if self.checking.is_some() || self.upgrading.is_some() || self.maintenance.is_some() {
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
    fn check_security(&mut self, ctx: &Context) {
        if self.security_checking.is_some() || !updates::security_available() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.security_error = None;
        self.security_checking = Some(rx);
        let ctx = ctx.clone();
        thread::spawn(move || {
            let _ = tx.send(updates::security_check());
            ctx.request_repaint();
        });
    }
    fn start_maintenance(&mut self, ctx: &Context, operation: MaintenanceOp) {
        if self.maintenance.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.maintenance = Some((operation, rx));
        self.maintenance_result = None;
        let ctx = ctx.clone();
        thread::spawn(move || {
            let result = match operation {
                MaintenanceOp::Paccache => updates::paccache(),
                MaintenanceOp::Mirrors => updates::mirror_speeds(),
            };
            let _ = tx.send(result);
            ctx.request_repaint();
        });
    }
    fn actions(&mut self, ui: &mut Ui, working: bool, current: bool) {
        if ui
            .add_enabled(!working, vetrune_ui::action(tr("updates.check")))
            .clicked()
        {
            self.check(ui.ctx());
            self.check_security(ui.ctx());
        }
        if ui
            .add_enabled(
                !working && current && self.error.is_none(),
                theme::palette().primary_action(tr("updates.upgrade")),
            )
            .clicked()
        {
            self.upgrade(ui.ctx(), "--system-upgrade");
        }
        if updates::backend() == Some(updates::Backend::Apt)
            && ui
                .add_enabled(!working, vetrune_ui::action(tr("updates.refresh")))
                .clicked()
        {
            self.upgrade(ui.ctx(), "--refresh-apt");
        }
        if updates::firmware_available()
            && ui
                .add_enabled(!working, vetrune_ui::action(tr("updates.devices")))
                .clicked()
        {
            self.upgrade(ui.ctx(), "--firmware-check");
        }
        if updates::firmware_available()
            && ui
                .add_enabled(!working, vetrune_ui::action(tr("updates.install_devices")))
                .clicked()
        {
            self.firmware_confirm = true;
        }
        if updates::backend() == Some(updates::Backend::Pacman)
            && ui
                .add_enabled(
                    !working && updates::paccache_available(),
                    vetrune_ui::action(tr("updates.paccache")),
                )
                .clicked()
        {
            self.paccache_confirm = true;
        }
        if updates::backend() == Some(updates::Backend::Pacman)
            && ui
                .add_enabled(
                    !working && updates::available(),
                    vetrune_ui::action(tr("updates.reflector")),
                )
                .clicked()
        {
            self.start_maintenance(ui.ctx(), MaintenanceOp::Mirrors);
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
    fn upgrade(&mut self, ctx: &Context, operation: &'static str) {
        if updates::busy() {
            self.error = Some("updates.busy");
            return;
        }
        let Ok(mut child) =
            std::env::current_exe().and_then(|exe| Command::new(exe).arg(operation).spawn())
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
            let name = match operation {
                "--firmware-check" => "updates.devices",
                "--firmware-update" => "updates.install_devices",
                "--refresh-apt" => "updates.refresh",
                _ => "updates.upgrade",
            };
            let mut entries = load_history();
            entries.insert(0, (chrono::Utc::now().timestamp(), name.to_string(), ok));
            entries.truncate(25);
            if let Ok(bytes) = serde_json::to_vec(&entries) {
                let _ = crate::preferences::write("update-history.json", &bytes);
            }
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
            self.history = load_history();
            self.data = None;
            self.filtered_rows = None;
            if !self.refresh_pending {
                self.check(ctx);
            }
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
        if let Some((operation, rx)) = &self.maintenance {
            match rx.try_recv() {
                Ok(Ok(output)) => {
                    self.maintenance_result = Some(Ok((*operation, output)));
                }
                Ok(Err(message)) => self.maintenance_result = Some(Err(message)),
                Err(TryRecvError::Disconnected) => {
                    self.maintenance_result = Some(Err("updates.maintenance_failed"))
                }
                Err(TryRecvError::Empty) => return,
            }
            self.maintenance = None;
        }
        if let Some(rx) = &self.security_checking {
            match rx.try_recv() {
                Ok(Ok(data)) => self.security = Some(data),
                Ok(Err("security.missing")) => {}
                Ok(Err(message)) => self.security_error = Some(message),
                Err(TryRecvError::Disconnected) => self.security_error = Some("security.failed"),
                Err(TryRecvError::Empty) => return,
            }
            self.security_checking = None;
        }
        if self.refresh_pending {
            self.refresh_pending = false;
            self.data = None;
            self.security = None;
            self.filtered_rows = None;
            if self.open {
                self.check(ctx);
                self.check_security(ctx);
            }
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
        let arch = updates::backend() == Some(updates::Backend::Pacman);
        if let Some(platform) = updates::backend() {
            ui.strong(format!(
                "Vetrune {} · {}",
                env!("CARGO_PKG_VERSION"),
                platform.name()
            ));
            ui.small(tr(match platform {
                updates::Backend::Pacman => "updates.scope",
                updates::Backend::Apt => "updates.scope.apt",
                updates::Backend::Dnf => "updates.scope.dnf",
            }));
        }
        if self.data.as_ref().is_some_and(|s| !s.rows.is_empty()) {
            ui.small(tr(if arch {
                "updates.confirm"
            } else {
                "updates.review"
            }));
            if arch {
                ui.hyperlink_to(tr("updates.news"), "https://archlinux.org/news/");
            }
        }
        if self.upgrade_failed {
            ui.colored_label(Color32::from_rgb(179, 61, 50), tr("updates.incomplete"));
        }
        if !self.history.is_empty() {
            ui.collapsing(tr("updates.history"), |ui| {
                for (stamp, name, ok) in &self.history {
                    if let Some(time) = chrono::DateTime::from_timestamp(*stamp, 0) {
                        let time = time.with_timezone(&chrono::Local).format("%d.%m.%Y %H:%M");
                        let status = tr(if *ok {
                            "updates.success"
                        } else {
                            "updates.failure"
                        });
                        ui.label(format!("{time} · {} · {status}", tr(name)));
                    }
                }
            });
        }
        if let Some(result) = &self.maintenance_result {
            match result {
                Ok((MaintenanceOp::Paccache, _)) => {
                    ui.colored_label(Color32::from_rgb(34, 124, 80), tr("updates.paccache.done"));
                }
                Ok((MaintenanceOp::Mirrors, output)) => {
                    ui.colored_label(Color32::from_rgb(34, 124, 80), tr("updates.reflector.done"));
                    if !output.trim().is_empty() {
                        ui.monospace(output.trim());
                    }
                }
                Err(err) => {
                    ui.colored_label(Color32::from_rgb(179, 61, 50), tr(err));
                }
            }
        }
        if let Some(err) = self.error {
            ui.colored_label(Color32::from_rgb(179, 61, 50), tr(err));
        }
    }
    fn security_details(&self, ui: &mut Ui) {
        if updates::security_available() {
            ui.horizontal_wrapped(|ui| {
                ui.strong(tr("updates.security"));
                if self.security_checking.is_some() {
                    ui.spinner();
                    ui.small(tr("updates.security.checking"));
                } else if let Some(error) = self.security_error {
                    ui.colored_label(Color32::from_rgb(179, 61, 50), tr(error));
                } else if let Some(snapshot) = &self.security {
                    if snapshot.advisories.is_empty() {
                        ui.small(tr("updates.security.none"));
                    } else {
                        ui.colored_label(
                            Color32::from_rgb(179, 61, 50),
                            format!("{}", snapshot.advisories.len()),
                        );
                    }
                }
            });
            if let Some(snapshot) = &self.security {
                for advisory in &snapshot.advisories {
                    let detail = advisory
                        .detail
                        .strip_prefix(&advisory.package)
                        .and_then(|s| s.strip_prefix(':'))
                        .unwrap_or(&advisory.detail)
                        .trim();
                    ui.add_space(4.);
                    ui.strong(&advisory.package);
                    ui.add(
                        Label::new(
                            RichText::new(detail)
                                .size(13.)
                                .color(Color32::from_rgb(159, 64, 51)),
                        )
                        .wrap(),
                    );
                }
            }
        }
    }
    pub fn content(&mut self, ui: &mut Ui) {
        let compact = vetrune_ui::layout::compact(ui, 620.);
        let working =
            self.checking.is_some() || self.upgrading.is_some() || self.maintenance.is_some();
        let current = self
            .data
            .as_ref()
            .is_some_and(|s| !s.rows.is_empty() && updates::age(s) < updates::INTERVAL);
        ui.horizontal_wrapped(|ui| self.actions(ui, working, current));
        ui.add_space(6.);
        let row_height = if compact { 87. } else { 68. };
        let has_rows = self.data.as_ref().is_some_and(|data| !data.rows.is_empty());
        let reserved = if has_rows { row_height * 2. + 42. } else { 36. };
        let settings_height = (ui.available_height() - reserved).max(48.);
        ScrollArea::vertical()
            .id_salt("arch-update-settings")
            .min_scrolled_height(0.)
            .max_height(settings_height)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                self.settings(ui, compact);
                ui.separator();
                self.security_details(ui);
            });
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
                            query.is_empty()
                                || row.name.to_lowercase().contains(&query)
                                || row.summary.to_lowercase().contains(&query)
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
                        let versions = format!("{}  →  {}", row.old, row.new);
                        ui.set_width(rect.width());
                        ui.add_space(4.);
                        ui.horizontal(|ui| {
                            ui.add_sized(
                                [if compact { 78. } else { 92. }, 22.],
                                Label::new(RichText::new(tr(label)).size(12.).color(color))
                                    .truncate(),
                            );
                            let width = ui.available_width();
                            ui.add_sized(
                                [if compact { width } else { width * 0.46 }, 22.],
                                Label::new(RichText::new(&row.name).strong())
                                    .halign(Align::Min)
                                    .truncate(),
                            )
                            .on_hover_text(&row.name);
                            if !compact {
                                ui.add_sized(
                                    [ui.available_width().max(1.), 22.],
                                    Label::new(versions.as_str()).halign(Align::Max).truncate(),
                                )
                                .on_hover_text(&versions);
                            }
                        });
                        if compact {
                            ui.add_sized(
                                [ui.available_width(), 19.],
                                Label::new(versions.as_str()).halign(Align::Min).truncate(),
                            )
                            .on_hover_text(&versions);
                        }
                        if !row.summary.is_empty() {
                            let mut job = text::LayoutJob::simple(
                                row.summary.clone(),
                                FontId::proportional(13.),
                                ui.visuals().weak_text_color(),
                                rect.width(),
                            );
                            job.wrap.max_rows = 2;
                            ui.add(Label::new(job).wrap()).on_hover_text(&row.summary);
                        }
                        ui.painter().hline(
                            rect.x_range(),
                            rect.bottom() - 1.,
                            ui.visuals().widgets.noninteractive.bg_stroke,
                        );
                    },
                );
            }
        }
        if self.firmware_confirm {
            let dialog = Modal::new(Id::new("fwupd-confirm"))
                .frame(vetrune_ui::frames::dialog())
                .show(ui.ctx(), |ui| {
                    ui.set_width((ui.ctx().screen_rect().width() - 60.).clamp(100., 430.));
                    ui.heading(tr("updates.install_devices"));
                    ui.label(tr("updates.devices.warn"));
                    ui.monospace("fwupdmgr update");
                    ui.horizontal_wrapped(|ui| {
                        if ui.add(vetrune_ui::action(tr("Cancel"))).clicked() {
                            self.firmware_confirm = false;
                        }
                        if ui
                            .add_enabled(
                                !working,
                                theme::palette().primary_action(tr("updates.continue")),
                            )
                            .clicked()
                        {
                            self.firmware_confirm = false;
                            self.upgrade(ui.ctx(), "--firmware-update");
                        }
                    });
                });
            if dialog.should_close() {
                self.firmware_confirm = false;
            }
        }
        if self.paccache_confirm {
            let dialog = Modal::new(Id::new("paccache-confirm"))
                .frame(vetrune_ui::frames::dialog())
                .show(ui.ctx(), |ui| {
                    ui.set_width((ui.ctx().screen_rect().width() - 60.).clamp(100., 430.));
                    ui.heading(tr("updates.paccache"));
                    ui.label(tr("updates.paccache.confirm"));
                    ui.monospace("pkexec paccache --remove --keep 3 --nocolor");
                    ui.label(tr("updates.paccache.keep"));
                    ui.add_space(10.);
                    ui.horizontal_wrapped(|ui| {
                        if ui.add(vetrune_ui::action(tr("Cancel"))).clicked() {
                            self.paccache_confirm = false;
                        }
                        if ui
                            .add(theme::palette().primary_action(tr("updates.continue")))
                            .clicked()
                        {
                            self.paccache_confirm = false;
                            self.start_maintenance(ui.ctx(), MaintenanceOp::Paccache);
                        }
                    });
                });
            if dialog.should_close() {
                self.paccache_confirm = false;
            }
        }
    }

    pub(super) fn on_arch_event(&mut self, ctx: &Context) {
        self.data = None;
        self.security = None;
        self.filtered_rows = None;
        self.error = None;
        // Let a running worker release the private sync DB before checking again.
        self.refresh_pending = true;
        ctx.request_repaint();
    }
}
