//! Both panel buttons share one popup and one history, even in a detached viewport.
use super::{
    Action, Center, Entry, bell_icon, card, center_id, glass, prepare_notification, rgb, tr,
};
use chrono::{Datelike, Local};
use eframe::egui::*;

impl Center {
    /// Returns true when the user requests the full Calendar application.
    pub(crate) fn bell(&mut self, ui: &mut Ui, clock: Response) -> bool {
        let (r, hit) = ui.allocate_exact_size(vec2(28., 28.), Sense::click());
        let open = Popup::is_id_open(ui.ctx(), center_id());
        if hit.hovered() || open {
            ui.painter()
                .rect_filled(r, 8, Color32::from_white_alpha(40));
        }
        bell_icon(ui.painter(), r.center(), Color32::WHITE, self.quiet);
        let unread = self.history.iter().filter(|e| e.unread).count();
        if unread > 0 && !open {
            ui.painter()
                .circle_filled(r.center() + vec2(6., -6.), 3.6, rgb(0xff514c));
        }
        let label = format!("{} · {unread}", tr("Notifications"));
        hit.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, &label));
        let button = hit.on_hover_text(label).union(clock);
        let width = (ui.ctx().screen_rect().width() - 28.).clamp(260., 376.);
        let mut calendar = false;
        Popup::from_toggle_button_response(&button)
            .id(center_id())
            .anchor(button.rect.translate(vec2(-14., 0.)))
            .align(RectAlign::BOTTOM_END)
            .align_alternatives(&[])
            .gap(10.)
            .width(width)
            .layout(Layout::top_down(Align::Min))
            .frame(Frame::NONE)
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.set_width(width);
                if ui.ctx().screen_rect().height() < 100. {
                    // The compositor expands the 32pt menu surface on the next pass.
                    return;
                }
                self.banner = None;
                for e in &mut self.history {
                    e.unread = false;
                }
                let opacity = crate::theme::inspect(|t| t.notification_opacity).max(86);
                prepare_notification(ui, opacity);
                ui.spacing_mut().item_spacing = vec2(6., 4.);
                let tile = glass(Frame::new().corner_radius(20).inner_margin(14), opacity);
                let height = (ui.ctx().screen_rect().bottom() - ui.cursor().top() - 18.).max(90.);
                // Popup remembers the initial 32pt panel's layout. Recompute
                // the scroll budget after the detached viewport has grown.
                ui.set_max_height(height);
                ScrollArea::vertical()
                    .id_salt("center-scroll")
                    .min_scrolled_height(height)
                    .max_height(height)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        calendar = tile.show(ui, week).inner;
                        ui.add_space(5.);
                        tile.show(ui, |ui| self.header(ui));
                        self.groups(ui, tile);
                    });
            });
        if calendar {
            Popup::close_id(ui.ctx(), center_id());
        }
        calendar
    }

    fn header(&mut self, ui: &mut Ui) {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.heading(tr("Notifications"));
            ui.label(RichText::new(self.history.len().to_string()).color(crate::theme::accent()));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add_enabled(
                        !self.history.is_empty(),
                        crate::theme::palette().secondary(tr("Clear all")),
                    )
                    .clicked()
                {
                    while let Some(item) = self.history.front() {
                        self.remove(item.notice.id, 2);
                    }
                    self.expanded.clear();
                }
            });
        });
        ui.add_space(4.);
        if crate::theme::palette()
            .toggle(ui, 1., tr("Do Not Disturb"), &mut self.quiet)
            .changed()
        {
            self.save_error =
                crate::preferences::write("quiet", if self.quiet { b"1" } else { b"0" }).is_err();
        }
        if self.save_error {
            ui.colored_label(Color32::DARK_RED, tr("Save failed"));
        }
        if self.unavailable {
            ui.label(tr("Notification service unavailable"));
        } else if self.history.is_empty() {
            ui.separator();
            ui.vertical_centered(|ui| {
                ui.add_space(16.);
                ui.label(tr("No notifications"));
                ui.add_space(16.);
            });
        }
    }

    fn groups(&mut self, ui: &mut Ui, tile: Frame) {
        // At most 50 entries. Preserve most-recent-first order both between
        // applications and within a group. Keep references until after drawing.
        let mut groups: Vec<(&str, Vec<&Entry>)> = Vec::new();
        for entry in &self.history {
            let app = entry.notice.app.as_str();
            if let Some((_, entries)) = groups.iter_mut().find(|(name, _)| *name == app) {
                entries.push(entry);
            } else {
                groups.push((app, vec![entry]));
            }
        }
        self.expanded.retain(|key| {
            groups
                .iter()
                .any(|(app, items)| key == app && items.len() > 1)
        });
        let mut pending = Vec::new();
        for (app, entries) in groups {
            ui.add_space(5.);
            ui.push_id(app, |ui| {
                let expanded = self.expanded.contains(app);
                tile.show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    if entries.len() > 1 {
                        ui.horizontal(|ui| {
                            let text = if expanded {
                                tr("Show less")
                            } else {
                                tr("Show all")
                            };
                            if ui.button(format!("{text} ({})", entries.len())).clicked() {
                                if expanded {
                                    self.expanded.remove(app);
                                } else {
                                    self.expanded.insert(app.to_owned());
                                }
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui.small_button(tr("Clear group")).clicked() {
                                    pending.extend(
                                        entries.iter().map(|e| (e.notice.id, Action::Dismiss)),
                                    );
                                }
                            });
                        });
                        ui.separator();
                    }
                    for (index, entry) in entries.iter().enumerate() {
                        if index > 0 {
                            if !expanded {
                                break;
                            }
                            ui.separator();
                        }
                        if let Some(action) = card(ui, entry, false) {
                            pending.push((entry.notice.id, action));
                        }
                    }
                });
            });
        }
        for (id, action) in pending {
            if matches!(action, Action::Invoke(_)) {
                Popup::close_id(ui.ctx(), center_id());
            }
            self.act(id, action);
        }
    }
}

// Whole week is a single keyboard-accessible shortcut to the calendar.
fn week(ui: &mut Ui) -> bool {
    let today = Local::now().date_naive();
    let start = today - chrono::Days::new(today.weekday().num_days_from_monday().into());
    let (r, hit) = ui.allocate_exact_size(vec2(ui.available_width(), 87.), Sense::click());
    hit.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, tr("Open calendar")));
    let p = ui.painter();
    let c = crate::theme::accent();
    let title = format!(
        "{} {}",
        tr(crate::calendar::month_name(today.month())),
        today.year()
    );
    p.text(
        r.left_top(),
        Align2::LEFT_TOP,
        title,
        FontId::proportional(19.),
        rgb(0x192839),
    );
    p.text(
        r.right_top() - vec2(4., 0.),
        Align2::RIGHT_TOP,
        "›",
        FontId::proportional(19.),
        c,
    );
    for (i, key) in ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]
        .iter()
        .enumerate()
    {
        let date = start + chrono::Days::new(i as u64);
        let x = r.left() + r.width() * (i as f32 + 0.5) / 7.;
        p.text(
            pos2(x, r.top() + 39.),
            Align2::CENTER_CENTER,
            tr(key),
            FontId::proportional(12.),
            rgb(0x556275),
        );
        let center = pos2(x, r.top() + 68.);
        let color = if date == today {
            p.circle_filled(center, 15., c);
            Color32::WHITE
        } else {
            rgb(0x192839)
        };
        p.text(
            center,
            Align2::CENTER_CENTER,
            date.day().to_string(),
            FontId::proportional(15.),
            color,
        );
    }
    hit.on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(tr("Open calendar"))
        .clicked()
}
