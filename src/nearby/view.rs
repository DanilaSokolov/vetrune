use super::*;
use crate::{
    browser::size,
    theme::{self, rgb},
};
use eframe::egui::*;
use vetrune_ui::{action, frames, glyph};

fn heading(ui: &mut Ui, key: &str, icon: &str) {
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(38., 38.), Sense::hover());
        ui.painter()
            .rect_filled(r, 11, theme::accent().gamma_multiply(0.12));
        glyph::draw(ui.painter(), r.center(), 22., icon, theme::accent());
        ui.add_space(3.);
        ui.label(RichText::new(tr(key)).size(19.).strong());
    });
}

impl Nearby {
    fn peers(&self) -> Vec<Peer> {
        self.session
            .as_ref()
            .map(|s| s.peers.lock().unwrap().clone())
            .unwrap_or_default()
    }
    pub fn height(&self) -> f32 {
        let count = if self.visible() {
            self.session
                .as_ref()
                .unwrap()
                .peers
                .lock()
                .unwrap()
                .len()
                .min(4)
        } else {
            0
        };
        36. + count as f32 * 31.
    }
    pub fn sidebar(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        home: &Path,
        places: &crate::places::Places,
    ) {
        let peers = if self.visible() {
            self.peers()
        } else {
            Vec::new()
        };
        for index in 0..=peers.len().min(4) {
            let peer = index.checked_sub(1).map(|n| &peers[n]);
            let row = Rect::from_min_size(
                rect.min + vec2(0., 31. * index as f32),
                vec2(rect.width(), 31.),
            );
            let hit = ui.interact(
                row,
                ui.id().with(("nearby", peer.map(|p| p.addr))),
                Sense::click(),
            );
            let label = peer.map_or(tr("nearby.title"), |p| p.name.as_str());
            hit.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, label));
            let p = ui.painter();
            let hover = hit.dnd_hover_payload::<PathBuf>().is_some();
            if hover || hit.hovered() {
                p.rect_filled(
                    row,
                    8,
                    theme::accent().gamma_multiply(if hover { 0.2 } else { 0.09 }),
                );
            }
            let offset = if peer.is_some() { 28. } else { 15. };
            let tint = theme::accent();
            glyph::draw(
                p,
                row.left_center() + vec2(offset, 0.),
                17.,
                if peer.is_some() { "monitor" } else { "share" },
                tint,
            );
            let mut title = text::LayoutJob::simple_singleline(
                label.into(),
                FontId::proportional(if peer.is_some() { 13. } else { 14. }),
                if peer.is_some() { rgb(0x27364a) } else { tint },
            );
            title.wrap = text::TextWrapping::truncate_at_width(row.width() - offset - 33.);
            let galley = p.layout_job(title);
            p.galley(
                row.left_center() + vec2(offset + 17., -galley.size().y / 2.),
                galley,
                tint,
            );
            if peer.is_none() && self.visible() {
                p.circle_filled(row.right_center() - vec2(9., 0.), 4., rgb(0x119365));
            }
            if let Some(file) = hit.dnd_release_payload::<PathBuf>() {
                if !local(&file, home, places) {
                    self.result = Some(Err("nearby.invalid"));
                } else if let Some(peer) = peer {
                    self.send(ui.ctx(), peer.clone(), (*file).clone());
                } else {
                    self.browse(ui.ctx(), Some((*file).clone()));
                }
            } else if hit.clicked() {
                self.browse(ui.ctx(), None);
            }
            hit.on_hover_text(peer.map_or_else(
                || {
                    tr(if self.visible() {
                        "nearby.active"
                    } else {
                        "nearby.drop"
                    })
                    .into()
                },
                |p| format!("{} · {}", p.name, p.addr.ip()),
            ));
        }
    }
    fn devices(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        heading(ui, "nearby.title", "share");
        let mut visible = self.visible();
        let current = self.session.as_ref().map(|s| s.lan.clone());
        let mut selected = current.clone().or_else(|| self.networks.first().cloned());
        ui.horizontal(|ui| {
            ui.label(RichText::new(hostname()).strong());
            if self.networks.len() > 1 {
                ComboBox::from_id_salt("nearby-lan")
                    .selected_text(
                        selected
                            .as_ref()
                            .map(|l| format!("{} · {}", l.name, l.ip))
                            .unwrap_or_default(),
                    )
                    .show_ui(ui, |ui| {
                        for lan in &self.networks {
                            ui.selectable_value(
                                &mut selected,
                                Some(lan.clone()),
                                format!("{} · {}", lan.name, lan.ip),
                            );
                        }
                    });
            } else if let Some(lan) = &selected {
                ui.weak(lan.ip.to_string());
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if theme::palette()
                    .icon_button(ui, "refresh", tr("Refresh"), false)
                    .clicked()
                {
                    self.networks = lan::interfaces();
                    selected = self
                        .networks
                        .iter()
                        .find(|l| Some(*l) == current.as_ref())
                        .or(self.networks.first())
                        .cloned();
                    if selected != current {
                        visible = false;
                    }
                    self.session = None;
                    self.message.clear();
                }
            });
        });
        let change = ui
            .add_enabled(
                selected.is_some(),
                Checkbox::new(&mut visible, tr("nearby.visible")),
            )
            .changed();
        if let Some(lan) = selected
            && (change
                || (self.session.is_none() && self.message.is_empty())
                || current.as_ref().is_some_and(|old| *old != lan))
        {
            self.configure(&ctx, lan, visible);
        }
        if self.visible() {
            ui.label(
                RichText::new(tr("nearby.active"))
                    .color(rgb(0x127651))
                    .size(13.),
            );
        }
        ui.separator();
        ui.horizontal(|ui| {
            if ui
                .add_enabled(self.choosing.is_none(), action(tr("nearby.choose")))
                .clicked()
            {
                self.choose(&ctx);
            }
            if let Some(file) = &self.file {
                ui.add(
                    Label::new(file.file_name().unwrap_or_default().to_string_lossy()).truncate(),
                )
                .on_hover_text(file.display().to_string());
            } else {
                ui.weak(tr("nearby.drop"));
            }
        });
        if !self.message.is_empty() {
            ui.colored_label(rgb(0xb13440), &self.message);
        }
        ui.strong(tr("nearby.devices"));
        let peers = self.peers();
        if self.networks.is_empty() {
            ui.label(tr("nearby.no_lan"));
        } else if peers.is_empty() {
            ui.label(tr("nearby.none"));
        } else {
            ScrollArea::vertical()
                .id_salt("nearby-devices")
                .auto_shrink([false, true])
                .max_height((ctx.screen_rect().height() - 348.).clamp(65., 207.))
                .show(ui, |ui| {
                    for peer in peers {
                        ui.push_id((peer.addr, &peer.fingerprint), |ui| {
                            Frame::new()
                                .fill(rgb(0xf0f5fb))
                                .corner_radius(12)
                                .inner_margin(10)
                                .show(ui, |ui| {
                                    ui.set_min_width(ui.available_width());
                                    ui.horizontal(|ui| {
                                        let (r, _) =
                                            ui.allocate_exact_size(vec2(31., 36.), Sense::hover());
                                        glyph::draw(
                                            ui.painter(),
                                            r.center(),
                                            23.,
                                            "monitor",
                                            theme::accent(),
                                        );
                                        ui.allocate_ui_with_layout(
                                            vec2((ui.available_width() - 124.).max(120.), 36.),
                                            Layout::top_down(Align::Min),
                                            |ui| {
                                                ui.set_min_width(ui.available_width());
                                                ui.add(
                                                    Label::new(RichText::new(&peer.name).strong())
                                                        .truncate(),
                                                )
                                                .on_hover_text(&peer.name);
                                                ui.weak(peer.addr.ip().to_string());
                                            },
                                        );
                                        if ui
                                            .add_enabled(
                                                self.file.is_some() && self.choosing.is_none(),
                                                theme::palette().primary_action(tr("nearby.offer")),
                                            )
                                            .clicked()
                                            && let Some(file) = self.file.take()
                                        {
                                            self.send(&ctx, peer.clone(), file);
                                        }
                                    });
                                });
                        });
                    }
                });
        }
        ui.horizontal(|ui| {
            if ui
                .add_enabled(self.choosing.is_none(), action(tr("nearby.close")))
                .clicked()
            {
                self.close_panel();
            }
        });
    }
    pub fn show(&mut self, ctx: &Context) -> Option<PathBuf> {
        let mut reveal = None;
        if let Some(job) = self.job.as_mut()
            && (!job.incoming || job.offer.is_some())
        {
            let modal = Modal::new(Id::new("nearby-job"))
                .frame(frames::dialog())
                .show(ctx, |ui| {
                    ui.set_width(404.);
                    ui.spacing_mut().item_spacing.y = 10.;
                    heading(
                        ui,
                        if job.incoming {
                            "nearby.receive"
                        } else {
                            "nearby.outgoing"
                        },
                        if job.incoming { "downloads" } else { "send" },
                    );
                    if let Some(offer) = &mut job.offer {
                        ui.label(RichText::new(format!("{}  ·  {}", offer.name, job.ip)).strong());
                        ui.add(
                            Label::new(format!("{}  ·  {}", offer.file, size(offer.size))).wrap(),
                        );
                        if offer.decision.is_some() {
                            ui.label(tr("nearby.compare"));
                            Frame::new()
                                .inner_margin(9)
                                .corner_radius(12)
                                .fill(rgb(0xeaf3ff))
                                .show(ui, |ui| {
                                    ui.set_min_width(ui.available_width());
                                    ui.vertical_centered(|ui| {
                                        ui.label(
                                            RichText::new(&offer.code)
                                                .monospace()
                                                .size(28.)
                                                .color(rgb(0x125bb7)),
                                        );
                                    });
                                });
                            if job.incoming {
                                ui.weak(tr("nearby.destination"));
                            }
                            ui.horizontal(|ui| {
                                if ui.add(action(tr("nearby.decline"))).clicked() {
                                    let _ = offer.decision.take().unwrap().try_send(false);
                                }
                                if ui
                                    .add(theme::palette().primary_action(tr(if job.incoming {
                                        "nearby.accept"
                                    } else {
                                        "nearby.confirm"
                                    })))
                                    .clicked()
                                {
                                    let _ = offer.decision.take().unwrap().try_send(true);
                                }
                            });
                            return;
                        }
                        let done = job.signal.bytes.load(Ordering::Relaxed);
                        if done == 0 {
                            ui.label(tr("nearby.wait"));
                        } else {
                            ui.add(
                                ProgressBar::new(done as f32 / offer.size.max(1) as f32)
                                    .text(format!("{} / {}", size(done), size(offer.size))),
                            );
                        }
                    } else {
                        ui.label(tr("nearby.connecting"));
                    }
                    if ui.add(action(tr("Cancel"))).clicked() {
                        job.signal.cancel();
                    }
                });
            if modal.should_close() {
                job.signal.cancel();
            }
        } else if let Some(result) = &self.result {
            let modal = Modal::new(Id::new("nearby-result"))
                .frame(frames::dialog())
                .show(ctx, |ui| {
                    ui.set_width(390.);
                    ui.spacing_mut().item_spacing.y = 10.;
                    match result {
                        Ok(path) => {
                            heading(
                                ui,
                                if path.is_some() {
                                    "nearby.saved"
                                } else {
                                    "nearby.sent"
                                },
                                "check",
                            );
                            if let Some(path) = path {
                                ui.label(path.display().to_string());
                                if ui
                                    .add(theme::palette().primary_action(tr("nearby.reveal")))
                                    .clicked()
                                {
                                    reveal = Some(path.clone());
                                }
                            }
                        }
                        Err(error) => {
                            heading(ui, "nearby.title", "info");
                            ui.label(tr(error));
                        }
                    }
                    ui.add(action(tr("nearby.close"))).clicked()
                });
            if modal.inner || modal.should_close() || reveal.is_some() {
                self.result = None;
            }
        } else if self.open {
            let modal = Modal::new(Id::new("nearby-panel"))
                .frame(frames::dialog())
                .show(ctx, |ui| {
                    ui.set_width(438.);
                    ui.spacing_mut().item_spacing.y = 8.;
                    self.devices(ui);
                });
            if modal.should_close() && self.choosing.is_none() {
                self.close_panel();
            }
        }
        reveal
    }
}
