use super::*;
use crate::{theme, theme::rgb};
use vetrune_ui::{action, frames, glyph};

impl Tab {
    fn label(self) -> &'static str {
        tr(match self {
            Self::Print => "print.document",
            Self::Queue => "print.queue",
            Self::Printers => "print.printers",
            Self::Scan => "print.scan",
        })
    }
}
fn area(ui: &mut Ui, rect: Rect, show: impl FnOnce(&mut Ui)) {
    ui.scope_builder(UiBuilder::new().max_rect(rect), |ui| {
        ui.set_clip_rect(ui.clip_rect().intersect(rect));
        show(ui);
    });
}
fn caption(ui: &mut Ui, key: &str) {
    ui.label(RichText::new(tr(key)).color(rgb(0x576577)).size(13.));
}
fn card(ui: &mut Ui, content: impl FnOnce(&mut Ui)) {
    frames::card().show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 8.;
        content(ui);
    });
    ui.add_space(10.);
}

impl PrintApp {
    pub(super) fn panel(&mut self, ui: &mut Ui) {
        vetrune_ui::window::resizable_frame(ui);
        let r = ui.max_rect();
        let ctx = ui.ctx().clone();
        let split = r.left() + (r.width() * 0.215).clamp(174., 225.);
        let mut rail = r;
        rail.max.x = split;
        let palette = theme::palette();
        palette.sheet(ui, rail, rgb(0xf6f8fc), theme::classic());
        vetrune_ui::window::drag_area(
            ui,
            Rect::from_min_max(r.min + vec2(80., 0.), pos2(r.right() - 82., r.top() + 54.)),
            ui.id().with("print-drag"),
        );
        crate::accessibility::window_controls(ui, r.min + vec2(23., 27.));
        let p = ui.painter();
        crate::appicons::draw(
            p,
            Rect::from_center_size(r.min + vec2(32., 83.), Vec2::splat(36.)),
            "print",
        );
        p.text(
            r.min + vec2(56., 83.),
            Align2::LEFT_CENTER,
            "Vetrune Print",
            FontId::proportional(16.),
            rgb(0x1a2536),
        );
        p.text(
            pos2(split + 22., r.top() + 30.),
            Align2::LEFT_CENTER,
            self.tab.label(),
            FontId::proportional(22.),
            rgb(0x192437),
        );
        let busy = self.cups.is_some() || self.scanner.worker.is_some() || self.chooser.is_some();
        let locked = (self.cups.is_some() && !self.refreshing)
            || self.scanner.worker.is_some()
            || self.chooser.is_some();
        if busy {
            ui.put(
                Rect::from_center_size(pos2(r.right() - 34., r.top() + 30.), Vec2::splat(22.)),
                Spinner::new(),
            );
        } else if palette
            .icon_button_at(
                ui,
                ui.id().with("refresh"),
                pos2(r.right() - 34., r.top() + 30.),
                "refresh",
                tr("Refresh"),
                false,
            )
            .clicked()
        {
            self.clear();
            if self.tab == Tab::Scan {
                self.list_scanners(&ctx)
            } else {
                self.command(&ctx, Action::Refresh)
            }
        }
        area(
            ui,
            Rect::from_min_max(rail.min + vec2(10., 116.), rail.max - vec2(10., 10.)),
            |ui| {
                ui.add_enabled_ui(!locked, |ui| {
                    for (tab, key) in [
                        (Tab::Print, "file"),
                        (Tab::Queue, "list"),
                        (Tab::Printers, "printer"),
                        (Tab::Scan, "camera"),
                    ] {
                        let (row, hit) =
                            ui.allocate_exact_size(vec2(ui.available_width(), 39.), Sense::click());
                        let active = self.tab == tab;
                        hit.widget_info(|| {
                            WidgetInfo::selected(
                                WidgetType::SelectableLabel,
                                !locked,
                                active,
                                tab.label(),
                            )
                        });
                        let color = if active {
                            theme::accent()
                        } else {
                            rgb(0x354356)
                        };
                        let p = ui.painter();
                        if active || hit.hovered() {
                            p.rect_filled(
                                row,
                                10,
                                if active {
                                    theme::accent().gamma_multiply(0.115)
                                } else {
                                    Color32::from_black_alpha(10)
                                },
                            );
                        }
                        glyph::draw(p, row.left_center() + vec2(20., 0.), 18., key, color);
                        p.text(
                            row.left_center() + vec2(38., 0.),
                            Align2::LEFT_CENTER,
                            tab.label(),
                            FontId::proportional(15.),
                            color,
                        );
                        if tab == Tab::Queue && !self.snapshot.jobs.is_empty() {
                            p.text(
                                row.right_center() - vec2(11., 0.),
                                Align2::RIGHT_CENTER,
                                self.snapshot.jobs.len(),
                                FontId::proportional(14.),
                                color,
                            );
                        }
                        if hit.clicked() && !active {
                            self.switch(&ctx, tab);
                        }
                    }
                });
            },
        );
        let body = Rect::from_min_max(pos2(split + 12., r.top() + 56.), r.max - vec2(12., 45.));
        if matches!(self.tab, Tab::Print | Tab::Scan) {
            let boundary = body.right() - (body.width() * 0.42).clamp(259., 350.);
            let mut canvas = body;
            canvas.max.x = boundary - 6.;
            area(ui, canvas.shrink(8.), |ui| self.preview_panel(ui));
            let mut settings = body;
            settings.min.x = boundary;
            area(ui, settings, |ui| {
                ScrollArea::vertical()
                    .id_salt(("options", self.tab as u8))
                    .show(ui, |ui| {
                        Frame::NONE.inner_margin(9).show(ui, |ui| {
                            if self.tab == Tab::Print {
                                self.print_options(ui)
                            } else {
                                self.scan_options(ui)
                            }
                        });
                    });
            });
        } else {
            area(ui, body, |ui| {
                ScrollArea::vertical()
                    .id_salt(("devices", self.tab as u8))
                    .show(ui, |ui| {
                        Frame::NONE.inner_margin(10).show(ui, |ui| {
                            if self.tab == Tab::Queue {
                                self.jobs(ui)
                            } else {
                                self.printers(ui)
                            }
                        });
                    });
            });
        }
        let failure = if !self.error.is_empty() {
            &self.error
        } else if self.tab != Tab::Scan {
            &self.cups_error
        } else {
            ""
        };
        let (msg, color) = if !failure.is_empty() {
            (failure, rgb(0xb83239))
        } else if !self.notice.is_empty() {
            (self.notice.as_str(), rgb(0x137555))
        } else {
            (
                tr(match self.tab {
                    Tab::Print => "print.hint",
                    Tab::Scan => "print.scan_hint",
                    Tab::Queue => "print.queue_hint",
                    Tab::Printers => "print.admin",
                }),
                rgb(0x5c697c),
            )
        };
        let footer = Rect::from_min_max(pos2(split + 21., r.bottom() - 40.), r.max - vec2(18., 5.));
        ui.put(
            footer,
            Label::new(RichText::new(msg).size(13.).color(color)).truncate(),
        )
        .on_hover_text(msg);
    }

    fn preview_panel(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let scan = self.tab == Tab::Scan;
        let s = &mut self.scanner;
        let preview = &self.preview;
        let r = ui.max_rect();
        let mut stage = r;
        stage.max.y -= 46.;
        let p = ui.painter();
        p.rect_filled(stage, 16, rgb(0xe6ebf3));
        let texture = if scan {
            s.pages.get(s.index).map(|page| &page.texture)
        } else if let Some(document::Content::Image(texture)) = &preview.content {
            Some(texture)
        } else {
            None
        };
        let text = if !scan && let Some(document::Content::Text(text)) = &preview.content {
            Some(text)
        } else {
            None
        };
        if texture.is_some() || text.is_some() {
            let size = texture.map_or(vec2(210., 297.), |t| t.size_vec2());
            let fit = stage.shrink(20.).size() / size;
            let sheet = Rect::from_center_size(stage.center(), size * fit.x.min(fit.y));
            p.rect_filled(
                sheet.translate(vec2(0., 3.)).expand(2.),
                3,
                Color32::from_black_alpha(14),
            );
            p.rect_filled(sheet, 1, Color32::WHITE);
            if let Some(t) = texture {
                p.image(
                    t.id(),
                    sheet,
                    Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                    Color32::WHITE,
                );
            } else if let Some(text) = text {
                let inner = sheet.shrink(14.);
                let galley = p.layout(
                    text.clone(),
                    FontId::monospace(11.),
                    rgb(0x273041),
                    inner.width(),
                );
                p.with_clip_rect(inner)
                    .galley(inner.min, galley, rgb(0x273041));
            }
        } else if !scan && preview.loading() {
            ui.put(
                Rect::from_center_size(stage.center(), Vec2::splat(28.)),
                Spinner::new(),
            );
        } else {
            glyph::draw(
                p,
                stage.center() - vec2(0., 26.),
                39.,
                if scan { "camera" } else { "file" },
                theme::accent(),
            );
            let message = if scan {
                tr("print.empty_scan")
            } else if !preview.error.is_empty() {
                &preview.error
            } else {
                tr("print.drop")
            };
            let label = Rect::from_center_size(
                stage.center() + vec2(0., 27.),
                vec2(stage.width() - 24., 60.),
            );
            ui.put(
                label,
                Label::new(RichText::new(message).color(rgb(0x506078))).wrap(),
            );
        }
        let (index, n) = if scan {
            (s.index, s.pages.len())
        } else {
            (preview.page.saturating_sub(1), preview.count)
        };
        let controls = Rect::from_min_max(pos2(r.left(), stage.bottom() + 7.), r.max);
        area(ui, controls, |ui| {
            ui.horizontal_centered(|ui| {
                let mut target = index;
                if n > 1 {
                    if theme::palette()
                        .icon_button(ui, "back", tr("print.previous"), false)
                        .clicked()
                    {
                        target = index.saturating_sub(1);
                    }
                    ui.label(format!("{} / {n}", index + 1));
                    if theme::palette()
                        .icon_button(ui, "forward", tr("print.next"), false)
                        .clicked()
                    {
                        target = (index + 1).min(n - 1);
                    }
                }
                if scan {
                    s.index = target;
                    if n > 0 {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.add_enabled_ui(s.worker.is_none(), |ui| {
                                if theme::palette()
                                    .icon_button(ui, "trash", tr("print.delete_page"), false)
                                    .clicked()
                                {
                                    let old = s.pages.remove(s.index);
                                    let _ = std::fs::remove_file(old.file);
                                    s.index = s.index.min(s.pages.len().saturating_sub(1));
                                    s.dirty = !s.pages.is_empty();
                                    s.saved = None;
                                } else if n > 1 {
                                    let next = theme::palette()
                                        .icon_button(ui, "redo", tr("print.later"), false)
                                        .clicked()
                                        && s.index + 1 < n;
                                    let prev = theme::palette()
                                        .icon_button(ui, "undo", tr("print.earlier"), false)
                                        .clicked()
                                        && s.index > 0;
                                    if next || prev {
                                        let to = if next { s.index + 1 } else { s.index - 1 };
                                        s.pages.swap(s.index, to);
                                        s.index = to;
                                        s.dirty = true;
                                    }
                                }
                            });
                        });
                    }
                } else if let Some(file) = &self.file {
                    if target != index {
                        self.preview.load(&ctx, file.clone(), target + 1);
                    }
                    ui.add(
                        Label::new(file.file_name().unwrap_or_default().to_string_lossy())
                            .truncate(),
                    )
                    .on_hover_text(file.display().to_string());
                }
            });
        });
    }
    fn print_options(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let ready = (self.cups.is_none() || self.refreshing)
            && self.chooser.is_none()
            && !self.preview.loading()
            && self.cups_error.is_empty();
        let wide = vec2(ui.available_width(), 36.);
        if ui
            .add_enabled(
                self.chooser.is_none() && !self.printing,
                action(tr("print.choose")).min_size(wide),
            )
            .clicked()
        {
            self.chooser = spawn(&ctx, || print_file(false));
        }
        ui.add_space(12.);
        card(ui, |ui| {
            caption(ui, "print.printer");
            if self.snapshot.printers.is_empty() {
                if !self.refreshing && ui.add(action(tr("print.add"))).clicked() {
                    self.switch(&ctx, Tab::Printers);
                    self.adding = true;
                }
            } else {
                ComboBox::from_id_salt("printer")
                    .width(ui.available_width())
                    .truncate()
                    .selected_text(&self.printer)
                    .show_ui(ui, |ui| {
                        for printer in &self.snapshot.printers {
                            ui.selectable_value(
                                &mut self.printer,
                                printer.name.clone(),
                                &printer.name,
                            );
                        }
                    });
                if self
                    .snapshot
                    .printers
                    .iter()
                    .any(|p| p.name == self.printer && p.paused)
                {
                    ui.colored_label(rgb(0xac621b), tr("print.paused"));
                }
            }
            let o = &mut self.options;
            ui.horizontal(|ui| {
                ui.label(tr("print.copies"));
                ui.add(DragValue::new(&mut o.copies).range(1..=999).speed(0.1));
            });
            caption(ui, "print.paper");
            ComboBox::from_id_salt("paper")
                .width(ui.available_width())
                .selected_text(if o.paper.is_empty() {
                    tr("print.auto")
                } else {
                    &o.paper
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut o.paper, String::new(), tr("print.auto"));
                    for name in ["A4", "A5", "Letter", "Legal"] {
                        ui.selectable_value(&mut o.paper, name.into(), name);
                    }
                });
            caption(ui, "print.pages");
            ui.add(
                TextEdit::singleline(&mut o.pages)
                    .char_limit(256)
                    .desired_width(f32::INFINITY)
                    .hint_text(tr("print.range")),
            );
            if !o.pages.is_empty() && !cups::valid_pages(o.pages.trim()) {
                ui.colored_label(rgb(0xb83239), tr("print.bad_range"));
            }
            ui.checkbox(&mut o.color, tr("print.color"));
            ui.checkbox(&mut o.duplex, tr("print.duplex"));
        });
        let o = &self.options;
        let valid = ready
            && !self.printer.is_empty()
            && self.file.is_some()
            && (o.pages.is_empty() || cups::valid_pages(o.pages.trim()));
        if ui
            .add_enabled(
                valid,
                theme::palette()
                    .primary_action(tr("print.send"))
                    .min_size(wide),
            )
            .clicked()
            && let Some(path) = self.file.clone()
        {
            self.command(
                &ctx,
                Action::Print(cups::Ticket {
                    printer: self.printer.clone(),
                    path,
                    copies: o.copies,
                    color: o.color,
                    duplex: o.duplex,
                    paper: o.paper.clone(),
                    pages: o.pages.trim().into(),
                }),
            );
        }
    }

    fn scan_options(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let s = &mut self.scanner;
        let ready = s.worker.is_none();
        let empty = s.pages.is_empty();
        let wide = vec2(ui.available_width(), 36.);
        card(ui, |ui| {
            caption(ui, "print.scanner");
            let label = |d: &scan::Device| format!("{} · {}", d.label, d.id);
            let selected = s
                .devices
                .iter()
                .find(|d| d.id == s.id)
                .map(label)
                .unwrap_or_else(|| "—".into());
            ComboBox::from_id_salt("scanner")
                .width(ui.available_width())
                .selected_text(&selected)
                .truncate()
                .show_ui(ui, |ui| {
                    for d in &s.devices {
                        ui.selectable_value(&mut s.id, d.id.clone(), label(d));
                    }
                })
                .response
                .on_hover_text(selected);
            caption(ui, "print.resolution");
            ComboBox::from_id_salt("resolution")
                .width(ui.available_width())
                .selected_text(format!("{} dpi", s.dpi))
                .show_ui(ui, |ui| {
                    for dpi in [150, 200, 300, 600] {
                        ui.selectable_value(&mut s.dpi, dpi, format!("{dpi} dpi"));
                    }
                });
            ui.checkbox(&mut s.color, tr("print.color"));
        });
        if let Some(stop) = &s.stop {
            if ui.add(action(tr("print.stop")).min_size(wide)).clicked() {
                stop.store(true, Ordering::Relaxed);
            }
        } else if s.devices.is_empty() {
            if ui
                .add_enabled(ready, action(tr("print.find_scan")).min_size(wide))
                .clicked()
            {
                self.list_scanners(&ctx);
            }
        } else if ui
            .add_enabled(
                ready,
                theme::palette()
                    .primary_action(tr(if empty {
                        "print.capture"
                    } else {
                        "print.another"
                    }))
                    .min_size(wide),
            )
            .clicked()
        {
            self.capture(&ctx);
        }
        ui.add_space(8.);
        if ui
            .add_enabled(!empty && ready, action(tr("print.save")).min_size(wide))
            .clicked()
        {
            self.save_pdf(&ctx);
        }
        if !empty {
            ui.add_space(8.);
            if !self.scanner.dirty
                && let Some(path) = self.scanner.saved.clone()
            {
                if ui
                    .add_enabled(ready, action(tr("print.print_pdf")).min_size(wide))
                    .clicked()
                {
                    self.switch(&ctx, Tab::Print);
                    self.select(&ctx, path);
                }
                ui.add_space(8.);
            }
            if ui
                .add_enabled(ready, action(tr("print.new")).min_size(wide))
                .clicked()
            {
                if self.scanner.dirty {
                    self.confirm = Some(Confirm::Clear);
                } else {
                    self.reset_scan();
                }
            }
        }
    }
    fn reset_scan(&mut self) {
        self.scanner.pages.clear();
        self.scanner.dirty = false;
        self.scanner.index = 0;
        self.scanner.saved = None;
        self.scanner.cache = None;
        self.clear();
    }
    fn jobs(&mut self, ui: &mut Ui) {
        use cups::JobStatus::*;
        if self.snapshot.jobs.is_empty()
            && self.cups_error.is_empty()
            && (!self.refreshing || self.refresh.is_some())
        {
            card(ui, |ui| {
                ui.label(tr("print.queue_empty"));
            });
        }
        let mut command = None;
        for job in &self.snapshot.jobs {
            ui.push_id(&job.id, |ui| {
                card(ui, |ui| {
                    let state = match job.status {
                        Queued => "print.waiting",
                        Held => "print.held",
                        Printing => "print.running",
                    };
                    ui.label(RichText::new(&job.id).size(17.).strong());
                    ui.label(format!(
                        "{}  ·  {}  ·  {} KiB",
                        tr(state),
                        job.owner,
                        job.size.div_ceil(1024)
                    ));
                    ui.add_enabled_ui(self.cups.is_none() || self.refreshing, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            let held = job.status == Held;
                            if ui
                                .add(action(tr(if held { "print.resume" } else { "print.hold" })))
                                .clicked()
                            {
                                command = Some(Action::Hold(job.id.clone(), !held));
                            }
                            if ui.add(action(tr("print.cancel_job"))).clicked() {
                                self.confirm = Some(Confirm::Cancel(job.id.clone()));
                            }
                        })
                    });
                })
            });
        }
        if let Some(action) = command {
            self.command(ui.ctx(), action);
        }
    }
    fn printers(&mut self, ui: &mut Ui) {
        let mut command = None;
        let ready = self.cups.is_none() || self.refreshing;
        if !self.adding {
            if ui
                .add(theme::palette().primary_action(tr("print.add")))
                .clicked()
            {
                self.adding = true;
                self.clear();
            }
            ui.add_space(12.);
        } else {
            card(ui, |ui| {
                ui.strong(tr("print.add"));
                caption(ui, "print.name");
                ui.add(
                    TextEdit::singleline(&mut self.printer_name)
                        .char_limit(127)
                        .desired_width(f32::INFINITY)
                        .hint_text("Office"),
                );
                caption(ui, "print.address");
                ui.add(
                    TextEdit::singleline(&mut self.uri)
                        .char_limit(2048)
                        .desired_width(f32::INFINITY)
                        .hint_text("ipps://printer.local/ipp/print"),
                );
                for uri in &self.discovery {
                    if ui.selectable_label(&self.uri == uri, uri).clicked() {
                        self.uri = uri.clone();
                    }
                }
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(
                            ready
                                && !self.printer_name.trim().is_empty()
                                && !self.uri.trim().is_empty(),
                            theme::palette().primary_action(tr("print.connect")),
                        )
                        .clicked()
                    {
                        command = Some(Action::Add(
                            self.printer_name.trim().into(),
                            self.uri.trim().into(),
                        ));
                    }
                    if ui
                        .add_enabled(ready, action(tr("print.discover")))
                        .clicked()
                    {
                        command = Some(Action::Discover);
                    }
                    if ui.add_enabled(ready, action(tr("Cancel"))).clicked() {
                        self.adding = false;
                        self.clear();
                    }
                });
            });
        }
        for printer in &self.snapshot.printers {
            ui.push_id(&printer.name, |ui| {
                card(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(&printer.name).size(17.).strong());
                        if printer.default {
                            ui.colored_label(theme::accent(), tr("print.default"));
                        }
                    });
                    ui.label(tr(printer.status));
                    ui.add_enabled_ui(ready, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            if !printer.default && ui.add(action(tr("print.set_default"))).clicked()
                            {
                                command = Some(Action::Default(printer.name.clone()));
                            }
                            if ui
                                .add(action(tr(if printer.paused {
                                    "print.resume"
                                } else {
                                    "print.hold"
                                })))
                                .clicked()
                            {
                                command =
                                    Some(Action::Pause(printer.name.clone(), !printer.paused));
                            }
                            if ui.add(action(tr("Delete"))).clicked() {
                                self.confirm = Some(Confirm::Remove(printer.name.clone()));
                            }
                        })
                    });
                })
            });
        }
        if let Some(action) = command {
            self.command(ui.ctx(), action);
        }
    }
    pub(super) fn confirmation(&mut self, ctx: &Context) {
        let Some(confirm) = &self.confirm else { return };
        let (title, message, label) = match confirm {
            Confirm::Remove(name) => ("print.remove", name.as_str(), "Delete"),
            Confirm::Cancel(job) => ("print.cancel_job", job.as_str(), "print.cancel_yes"),
            Confirm::Close | Confirm::Clear => {
                ("print.unsaved", tr("print.discard_hint"), "print.discard")
            }
        };
        let mut accept = false;
        let mut back = false;
        let modal = Modal::new(Id::new("print-confirm"))
            .frame(frames::dialog())
            .show(ctx, |ui| {
                ui.set_max_width(380.);
                ui.heading(tr(title));
                ui.label(message);
                ui.add_space(13.);
                ui.horizontal_wrapped(|ui| {
                    back = ui.add(action(tr("print.back"))).clicked();
                    accept = ui
                        .add(theme::palette().destructive_action(tr(label)))
                        .clicked();
                });
            });
        if accept {
            match self.confirm.take().unwrap() {
                Confirm::Remove(name) => self.command(ctx, Action::Remove(name)),
                Confirm::Cancel(job) => self.command(ctx, Action::Cancel(job)),
                Confirm::Close => {
                    self.closing = true;
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
                Confirm::Clear => self.reset_scan(),
            }
        } else if back || modal.should_close() {
            self.confirm = None;
        }
    }
}
