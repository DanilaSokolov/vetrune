use super::*;
use crate::{
    appicons,
    theme::{self, rgb},
};
use chrono::{DateTime, Local};
use vetrune_ui::frames;

fn primary(text: &str) -> vetrune_ui::ActionButton {
    theme::palette().primary_action(RichText::new(text).size(14.))
}
fn heading(value: &str) -> &str {
    if value.trim().is_empty() {
        tr("(No subject)")
    } else {
        value
    }
}
fn time(timestamp: i64, full: bool) -> String {
    if timestamp == 0 {
        return String::new();
    }
    let Some(dt) = DateTime::from_timestamp(timestamp, 0).map(|v| v.with_timezone(&Local)) else {
        return String::new();
    };
    dt.format(if full {
        "%d.%m.%Y   %H:%M"
    } else if Local::now().date_naive() == dt.date_naive() {
        "%H:%M"
    } else {
        "%d.%m"
    })
    .to_string()
}
fn field(ui: &mut Ui, label: &str, value: &mut String, hint: &str) {
    ui.label(RichText::new(tr(label)).color(rgb(0x555f72)));
    ui.add_sized(
        [ui.available_width(), 28.],
        TextEdit::singleline(value)
            .hint_text(hint)
            .char_limit(320)
            .margin(vec2(8., 5.)),
    );
}
fn server(ui: &mut Ui, label: &str, host: &mut String, port: &mut u16, hint: &str) {
    ui.label(RichText::new(label).color(rgb(0x555f72)));
    ui.horizontal_wrapped(|ui| {
        ui.add_sized(
            [(ui.available_width() - 82.).max(1.), 28.],
            TextEdit::singleline(host)
                .hint_text(hint)
                .char_limit(255)
                .margin(vec2(8., 5.)),
        );
        ui.add_sized([72., 28.], DragValue::new(port).range(1..=65535));
    });
}
impl Mail {
    pub(super) fn show(&mut self, ctx: &Context) {
        CentralPanel::default()
            .frame(
                Frame::NONE
                    .fill(Color32::TRANSPARENT)
                    .corner_radius(24)
                    .inner_margin(7.),
            )
            .show(ctx, |ui| {
                vetrune_ui::window::resizable_frame(ui);
                let r = ui.max_rect();
                let compact = r.width() < 860.;
                let mut sidebar_width = (r.width() * if compact { 0.32 } else { 0.355 }).clamp(
                    if compact { 220. } else { 274. },
                    if compact { 310. } else { 390. },
                );
                // The workspace header shares a row with Compose and the
                // three localized folder tabs need room below it.
                if !self.setup {
                    sidebar_width = sidebar_width.max(284.);
                }
                let split = r.left() + sidebar_width;
                let top = r.top() + 27.;
                let mut rail = r;
                rail.max.x = split;
                theme::palette().sheet(ui, rail, Color32::WHITE, theme::classic());
                ui.painter()
                    .vline(split, r.y_range(), Stroke::new(1_f32, rgb(0xe1e6ed)));
                crate::accessibility::window_controls(ui, pos2(r.left() + 23., top));
                ui.painter().text(
                    pos2(r.left() + 91., top),
                    Align2::LEFT_CENTER,
                    tr("Mail"),
                    FontId::proportional(16.),
                    rgb(0x20252c),
                );
                let drag_end = if self.setup { split } else { split - 119. };
                let drag = Rect::from_min_max(r.min + vec2(80., 0.), pos2(drag_end, top + 20.));
                vetrune_ui::window::drag_area(ui, drag, ui.id().with("drag"));
                if let Some(error) = &self.fatal {
                    ui.centered_and_justified(|ui| {
                        ui.label(format!("{}\n{}", tr("Could not open local mail"), error));
                    });
                    return;
                }
                ui.visuals_mut().extreme_bg_color = rgb(0xf1f4f8);
                ui.visuals_mut().widgets.inactive.bg_stroke = Stroke::new(1_f32, rgb(0xe2e7ee));
                let pane =
                    Rect::from_min_max(pos2(split + 24., r.top() + 18.), r.max - vec2(24., 45.));
                if self.setup {
                    self.setup_view(ui, rail, pane);
                } else {
                    self.workspace(ui, rail, pane);
                }
                let bottom =
                    Rect::from_min_max(pos2(split + 17., r.bottom() - 39.), r.max - vec2(15., 6.));
                let mut line = ui.new_child(
                    UiBuilder::new()
                        .max_rect(bottom)
                        .layout(Layout::left_to_right(Align::Center)),
                );
                if self.failed_save {
                    line.colored_label(Color32::DARK_RED, tr("Save failed"));
                    if line.add(vetrune_ui::action(tr("Retry"))).clicked() {
                        self.save();
                    }
                } else if let Some((job, _)) = &self.job {
                    line.spinner();
                    line.label(tr(match job {
                        Job::Connect => "Connecting…",
                        Job::Send => "Sending…",
                        Job::Read(_) => "Loading message…",
                        Job::Refresh => "Checking mail…",
                    }));
                } else {
                    let status = if !self.status.is_empty() {
                        self.status
                    } else if !self.setup && self.folder != Folder::Inbox {
                        "Stored on this device"
                    } else {
                        ""
                    };
                    let color = if !self.status.is_empty()
                        && self.status != "Accepted by the outgoing server"
                    {
                        rgb(0xbc3f36)
                    } else {
                        rgb(0x637081)
                    };
                    line.add(Label::new(RichText::new(tr(status)).size(13.).color(color)).wrap());
                }
            });
        if let Some(send) = self.confirm {
            self.confirm_dialog(ctx, send);
        }
    }

    fn setup_view(&mut self, ui: &mut Ui, rail: Rect, pane: Rect) {
        let busy = self.job.is_some();
        let mut left = ui.new_child(
            UiBuilder::new()
                .max_rect(rail.shrink2(vec2(22., 0.)))
                .layout(Layout::top_down(Align::Center)),
        );
        left.add_space((rail.height() * 0.30 - 44.).max(55.));
        let (icon, _) = left.allocate_exact_size(Vec2::splat(100.), Sense::hover());
        appicons::draw(left.painter(), icon, "mail");
        left.add_space(10.);
        left.label(
            RichText::new(tr("Vetrune Mail"))
                .size(24.)
                .color(rgb(0x202a3b)),
        );
        left.add_space(10.);
        left.label(
            RichText::new(tr("Use an app password if your provider requires one."))
                .size(14.)
                .color(rgb(0x53627a)),
        );
        left.add_space(9.);
        left.label(
            RichText::new(tr(
                "Your password stays in memory until you disconnect or quit.",
            ))
            .size(13.)
            .color(rgb(0x64748b)),
        );
        left.add_space(20.);
        if left
            .add_enabled(
                !busy,
                theme::palette()
                    .primary_action(tr("Open local mail"))
                    .min_size(vec2(160., 32.)),
            )
            .clicked()
        {
            self.disconnect();
            self.setup = false;
            self.select_folder(Folder::Drafts);
        }
        let mut right = ui.new_child(UiBuilder::new().max_rect(pane));
        right.add_enabled_ui(!busy, |ui| {
            frames::card().show(ui, |ui| {
                ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.add_space(((pane.height() - 433.) / 2.).max(0.));
                        ui.label(
                            RichText::new(tr("Connect your mailbox"))
                                .size(23.)
                                .color(rgb(0x212a39)),
                        );
                        ui.add_space(9.);
                        field(
                            ui,
                            "Email address",
                            &mut self.form.email,
                            "name@example.org",
                        );
                        field(
                            ui,
                            "Mail login",
                            &mut self.form.login,
                            tr("Same as email address"),
                        );
                        server(
                            ui,
                            "IMAP · TLS",
                            &mut self.form.imap,
                            &mut self.form.imap_port,
                            "imap.example.org",
                        );
                        server(
                            ui,
                            "SMTP",
                            &mut self.form.smtp,
                            &mut self.form.smtp_port,
                            "smtp.example.org",
                        );
                        ui.horizontal_wrapped(|ui| {
                            if ui
                                .selectable_label(!self.form.starttls, "TLS · 465")
                                .clicked()
                            {
                                self.form.starttls = false;
                                self.form.smtp_port = 465;
                            }
                            if ui
                                .selectable_label(self.form.starttls, "STARTTLS · 587")
                                .clicked()
                            {
                                self.form.starttls = true;
                                self.form.smtp_port = 587;
                            }
                        });
                        ui.add_space(4.);
                        ui.label(tr("Password"));
                        let pw = ui.add_sized(
                            [ui.available_width(), 29.],
                            TextEdit::singleline(&mut *self.secret)
                                .hint_text(tr("Password"))
                                .password(true)
                                .char_limit(1024)
                                .margin(vec2(8., 5.)),
                        );
                        ui.add_space(10.);
                        let ok = !self.secret.is_empty()
                            && self.form.email.contains('@')
                            && !self.form.imap.trim().is_empty()
                            && !self.form.smtp.trim().is_empty();
                        ui.horizontal_wrapped(|ui| {
                            if ui.add_enabled(ok, primary(tr("Connect"))).clicked()
                                || (ok
                                    && pw.lost_focus()
                                    && ui.input(|i| i.key_pressed(Key::Enter)))
                            {
                                for s in [
                                    &mut self.form.email,
                                    &mut self.form.login,
                                    &mut self.form.imap,
                                    &mut self.form.smtp,
                                ] {
                                    *s = s.trim().to_owned();
                                }
                                self.start(ui.ctx(), Job::Connect);
                            }
                            if !self.password.is_empty()
                                && ui.add(vetrune_ui::action(tr("Cancel"))).clicked()
                            {
                                self.secret.zeroize();
                                self.setup = false;
                                self.status = "";
                            }
                            if !self.password.is_empty()
                                && ui.add(vetrune_ui::action(tr("Disconnect"))).clicked()
                            {
                                self.disconnect();
                            }
                        });
                    });
            });
        });
    }

    fn workspace(&mut self, ui: &mut Ui, rail: Rect, pane: Rect) {
        let busy = self.job.is_some();
        let online = !self.password.is_empty();
        let mut left = ui.new_child(UiBuilder::new().max_rect(rail.shrink2(vec2(12., 12.))));
        left.add_enabled_ui(!busy, |ui| {
            let button =
                Rect::from_min_size(pos2(rail.right() - 119., rail.top() + 12.), vec2(106., 32.));
            if ui.put(button, primary(tr("Compose"))).clicked() {
                self.compose(false);
            }
            ui.add_space(8.);
            ui.horizontal(|ui| {
                let w = (ui.available_width() - 8.) / 3.;
                ui.spacing_mut().item_spacing.x = 4.;
                for (folder, text) in [
                    (Folder::Inbox, "Inbox"),
                    (Folder::Drafts, "Drafts"),
                    (Folder::Sent, "Sent mail"),
                ] {
                    let selected = self.folder == folder;
                    let label = RichText::new(tr(text)).size(12.).color(if selected {
                        rgb(0x1851a3)
                    } else {
                        rgb(0x46536a)
                    });
                    if ui
                        .add_sized(
                            [w, 29.],
                            Button::new(label)
                                .fill(if selected {
                                    Color32::WHITE
                                } else {
                                    Color32::TRANSPARENT
                                })
                                .stroke(Stroke::NONE)
                                .corner_radius(10),
                        )
                        .clicked()
                    {
                        self.select_folder(folder);
                    }
                }
            });
            ui.add_space(8.);
            ui.add_sized(
                [ui.available_width(), 31.],
                TextEdit::singleline(&mut self.query)
                    .hint_text(tr("Search mail"))
                    .margin(vec2(9., 6.)),
            );
            ui.add_space(8.);
            let count = match self.folder {
                Folder::Inbox => self.inbox.len(),
                Folder::Drafts => self.local.drafts.len(),
                Folder::Sent => self.local.sent.len(),
            };
            let query = self.query.trim().to_lowercase();
            let mut selected = None;
            let h = (rail.height() - 155.).max(100.);
            ScrollArea::vertical()
                .max_height(h)
                .id_salt("list")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let mut found = false;
                    for i in 0..count {
                        let (sender, address, subject, date, unread) = match self.folder {
                            Folder::Inbox => {
                                let n = &self.inbox[i];
                                (
                                    n.from.as_str(),
                                    n.address.as_str(),
                                    n.subject.as_str(),
                                    n.date,
                                    n.unread,
                                )
                            }
                            other => {
                                let m = if other == Folder::Drafts {
                                    &self.local.drafts[i]
                                } else {
                                    &self.local.sent[i]
                                };
                                (
                                    if m.to.is_empty() {
                                        tr("No recipient")
                                    } else {
                                        m.to.as_str()
                                    },
                                    m.to.as_str(),
                                    m.subject.as_str(),
                                    m.date,
                                    false,
                                )
                            }
                        };
                        if !query.is_empty()
                            && ![sender, address, subject]
                                .iter()
                                .any(|s| s.to_lowercase().contains(&query))
                        {
                            continue;
                        }
                        found = true;
                        let (r, hit) =
                            ui.allocate_exact_size(vec2(ui.available_width(), 66.), Sense::click());
                        let active = Some(i) == self.index;
                        if active || hit.hovered() {
                            ui.painter().rect_filled(
                                r,
                                12.,
                                if active {
                                    theme::accent()
                                } else {
                                    Color32::from_black_alpha(10)
                                },
                            );
                        }
                        let ink = if active {
                            Color32::WHITE
                        } else {
                            rgb(0x202937)
                        };
                        let sub = if active {
                            Color32::from_white_alpha(225)
                        } else {
                            rgb(0x5e6a7d)
                        };
                        if unread {
                            ui.painter().circle_filled(
                                r.left_top() + vec2(9., 21.),
                                3.5,
                                if active {
                                    Color32::WHITE
                                } else {
                                    theme::accent()
                                },
                            );
                        }
                        ui.painter().text(
                            r.right_top() + vec2(-10., 20.),
                            Align2::RIGHT_CENTER,
                            time(date, false),
                            FontId::proportional(12.),
                            sub,
                        );
                        let mut row = ui.new_child(UiBuilder::new().max_rect(Rect::from_min_max(
                            r.min + vec2(18., 10.),
                            r.max - vec2(9., 7.),
                        )));
                        row.scope(|ui| {
                            ui.set_width((ui.available_width() - 51.).max(1.));
                            ui.add(
                                Label::new(RichText::new(sender).size(15.).color(ink).strong())
                                    .truncate()
                                    .halign(Align::Min)
                                    .sense(Sense::hover()),
                            );
                        });
                        row.add(
                            Label::new(RichText::new(heading(subject)).color(sub).size(13.))
                                .truncate()
                                .sense(Sense::hover()),
                        );
                        if hit.clicked() {
                            selected = Some(i);
                        }
                    }
                    if !found {
                        ui.vertical_centered(|ui| {
                            ui.add_space(21.);
                            ui.weak(tr("No messages"));
                        });
                    }
                });
            if let Some(i) = selected
                && self.save()
            {
                self.index = Some(i);
                self.status = "";
                self.body = None;
                if self.folder == Folder::Inbox && online {
                    self.start(ui.ctx(), Job::Read(self.inbox[i].uid));
                }
            }
        });
        let mut right = ui.new_child(UiBuilder::new().max_rect(pane));
        right.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add_enabled(!busy, vetrune_ui::action(tr("Account")))
                    .clicked()
                    && self.save()
                {
                    self.form = self.local.account.clone();
                    self.secret.zeroize();
                    self.setup = true;
                    self.status = "";
                }
                if online
                    && ui
                        .add_enabled(!busy, vetrune_ui::action(tr("Refresh")))
                        .clicked()
                {
                    self.start(ui.ctx(), Job::Refresh);
                }
                let title = if online {
                    self.local.account.email.as_str()
                } else {
                    tr("Offline")
                };
                ui.add_sized(
                    [ui.available_width(), 28.],
                    Label::new(RichText::new(title).color(rgb(0x536379)).size(14.))
                        .truncate()
                        .halign(Align::Min),
                );
            });
        });
        right.add_space(9.);
        right.separator();
        right.add_space(10.);
        match (self.folder, self.index) {
            (Folder::Drafts, Some(i)) => {
                let refreshing = matches!(self.job, Some((Job::Refresh, _)));
                right.add_enabled_ui(!busy || refreshing, |ui| self.editor(ui, i));
            }
            (Folder::Inbox, Some(i)) => {
                let m = &self.inbox[i];
                let subject = m.subject.clone();
                let address = format!("{}  <{}>", m.from, m.address);
                let date = m.date;
                if reading(
                    &mut right,
                    &subject,
                    &address,
                    date,
                    self.body.as_deref().unwrap_or(""),
                    !busy && online && self.body.is_some(),
                    i,
                ) {
                    self.compose(true);
                }
            }
            (Folder::Sent, Some(i)) => {
                let d = &self.local.sent[i];
                reading(
                    &mut right,
                    &d.subject,
                    &format!("{}  →  {}", d.sender, d.to),
                    d.date,
                    &d.body,
                    false,
                    i,
                );
            }
            _ => {
                right.vertical_centered(|ui| {
                    ui.add_space(pane.height() * 0.24);
                    let (icon, _) = ui.allocate_exact_size(Vec2::splat(75.), Sense::hover());
                    appicons::draw(ui.painter(), icon, "mail");
                    ui.add_space(7.);
                    ui.weak(tr(if !online && self.folder == Folder::Inbox {
                        "Connect to check your inbox"
                    } else {
                        "Select a message or compose a new one"
                    }));
                });
            }
        }
    }

    fn editor(&mut self, ui: &mut Ui, i: usize) {
        let d = &mut self.local.drafts[i];
        let mut changed = false;
        ui.horizontal_wrapped(|ui| {
            ui.heading(tr("New message"));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let ok = self.job.is_none()
                    && !self.password.is_empty()
                    && !d.to.trim().is_empty()
                    && (!d.subject.trim().is_empty() || !d.body.trim().is_empty());
                if ui.add_enabled(ok, primary(tr("Send mail"))).clicked() {
                    self.confirm = Some(true);
                }
                if ui
                    .add(theme::palette().destructive_action(tr("Delete")))
                    .clicked()
                {
                    self.confirm = Some(false);
                }
            });
        });
        ui.add_space(8.);
        changed |= ui
            .add_sized(
                [ui.available_width(), 30.],
                TextEdit::singleline(&mut d.to)
                    .hint_text(tr("Recipient address"))
                    .id_salt(("to", d.date, i))
                    .char_limit(320),
            )
            .changed();
        changed |= ui
            .add_sized(
                [ui.available_width(), 30.],
                TextEdit::singleline(&mut d.subject)
                    .hint_text(tr("Subject"))
                    .id_salt(("subject", d.date, i))
                    .char_limit(500),
            )
            .changed();
        if d.uncertain {
            ui.colored_label(
                Color32::DARK_RED,
                tr("Delivery unknown. Check before resending."),
            );
        }
        ui.add_space(6.);
        changed |= ScrollArea::vertical()
            .id_salt(("edit", i, d.date))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_sized(
                    ui.available_size(),
                    TextEdit::multiline(&mut d.body)
                        .id_salt(("body", i, d.date))
                        .frame(false)
                        .font(FontId::proportional(15.))
                        .hint_text(tr("Message text"))
                        .char_limit(250000),
                )
                .changed()
            })
            .inner;
        if changed {
            self.status = "";
            self.changed();
        }
    }
    fn confirm_dialog(&mut self, ctx: &Context, send: bool) {
        let Some(i) = self.index else {
            self.confirm = None;
            return;
        };
        Modal::new(Id::new("confirm-mail"))
            .frame(frames::dialog())
            .show(ctx, |ui| {
                ui.set_width(360.);
                ui.heading(tr(if send {
                    "Send this message?"
                } else {
                    "Delete draft?"
                }));
                let d = &self.local.drafts[i];
                if send {
                    ui.label(format!("{}  →  {}", self.local.account.email, d.to));
                    if d.uncertain {
                        ui.colored_label(
                            Color32::DARK_RED,
                            tr("Delivery unknown. Check before resending."),
                        );
                    }
                }
                ui.label(heading(&d.subject));
                ui.add_space(10.);
                ui.horizontal(|ui| {
                    if ui.add(vetrune_ui::action(tr("Cancel"))).clicked()
                        || ui.input(|i| i.key_pressed(Key::Escape))
                    {
                        self.confirm = None;
                    }
                    let confirm_action = if send {
                        theme::palette().primary_action(tr("Send mail"))
                    } else {
                        theme::palette().destructive_action(tr("Delete"))
                    };
                    if ui.add(confirm_action).clicked() {
                        self.confirm = None;
                        if send {
                            self.start(ctx, Job::Send);
                        } else {
                            self.local.drafts.remove(i);
                            self.index = None;
                            self.changed();
                            self.save();
                        }
                    }
                });
            });
    }
}

fn reading(
    ui: &mut Ui,
    subject: &str,
    from: &str,
    date: i64,
    body: &str,
    reply: bool,
    index: usize,
) -> bool {
    let mut answer = false;
    ScrollArea::vertical()
        .id_salt(("letter", date, index))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add(
                Label::new(
                    RichText::new(heading(subject))
                        .size(22.)
                        .color(rgb(0x202937)),
                )
                .wrap(),
            );
            ui.add_space(8.);
            ui.label(RichText::new(from).size(14.).strong());
            ui.horizontal(|ui| {
                ui.weak(time(date, true));
                if reply && ui.add(vetrune_ui::action(tr("Reply"))).clicked() {
                    answer = true;
                }
            });
            ui.add_space(16.);
            ui.add(
                Label::new(RichText::new(body).size(15.).color(rgb(0x313b49)))
                    .wrap()
                    .selectable(true),
            );
        });
    answer
}
