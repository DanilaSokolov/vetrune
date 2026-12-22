//! A bounded, session-only notification history. Only the quiet-mode preference
//! is persisted. Popup menus take precedence over passive notification banners.
mod bus;
use crate::{i18n::tr, theme::rgb};
use bus::{Bus, Event, Notice};
use eframe::egui::*;
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

pub fn send(app: &str, icon: &str, title: &str, body: &str) {
    bus::notify(tr(app).into(), icon.into(), title.into(), body.into());
}

pub fn center_id() -> Id {
    Id::new("vetrune-notifications")
}

pub fn banner_id() -> Id {
    Id::new("vetrune-banner")
}

struct Entry {
    notice: Notice,
    time: String,
    expires: Option<Instant>,
    live: bool,
    unread: bool,
}

#[derive(Default)]
pub struct Center {
    bus: Option<Bus>,
    history: VecDeque<Entry>,
    updates: Option<crate::packages::updates::Monitor>,
    quiet: bool,
    unavailable: bool,
    save_error: bool,
    banner: Option<u32>,
}

enum Action {
    Dismiss,
    Invoke(String),
    Hide,
}

impl Center {
    pub fn update(&mut self, ctx: &Context) {
        if self.bus.is_none() {
            self.quiet = std::fs::read(crate::preferences::path("quiet")).is_ok_and(|v| v == b"1");
            self.bus = Some(Bus::start(ctx));
            self.updates = crate::packages::updates::Monitor::new();
        }
        // D-Bus notification IDs start at one. Reserve zero for the local
        // update notice, so a client cannot supply an executable action.
        if let Some((title, body)) = self.updates.as_mut().and_then(|m| m.poll(ctx)) {
            self.push(Notice {
                id: 0,
                app: tr("App Store").into(),
                icon: "store".into(),
                title,
                body,
                actions: vec![("default".into(), tr("updates.title").into())],
                timeout: 9000,
                urgency: 1,
                transient: false,
            });
        }
        for _ in 0..256 {
            match self.bus.as_ref().and_then(Bus::poll) {
                Some(Event::Show(n)) => self.push(n),
                Some(Event::Close(0)) => continue,
                Some(Event::Close(id)) => self.remove(id, 3),
                Some(Event::Unavailable) => self.unavailable = true,
                None => break,
            }
        }
        let now = Instant::now();
        for e in &mut self.history {
            let Some(deadline) = e.expires else { continue };
            if deadline > now {
                ctx.request_repaint_after(deadline - now);
            } else {
                let id = e.notice.id;
                if self.banner == Some(id) {
                    self.banner = None;
                }
                if id == 0 {
                    e.expires = None;
                    continue;
                }
                e.live = false;
                e.expires = None;
                e.notice.actions.clear();
                if let Some(bus) = &self.bus {
                    bus.closed(id, 1);
                }
            }
        }
        self.history
            .retain(|item| item.live || !item.notice.transient);
    }

    fn push(&mut self, n: Notice) {
        self.history.retain(|item| item.notice.id != n.id);
        if self.history.len() >= 50 {
            self.remove(self.history.back().unwrap().notice.id, 4);
        }
        let expires = match n.timeout {
            0 => None,
            ..0 if n.urgency == 2 => None,
            ..0 => Some(Instant::now() + Duration::from_secs(6)),
            ms => Some(Instant::now() + Duration::from_millis(ms as u64)),
        };
        if !self.quiet {
            self.banner = Some(n.id);
        }
        self.history.push_front(Entry {
            notice: n,
            time: chrono::Local::now().format("%H:%M").to_string(),
            expires,
            live: true,
            unread: true,
        });
    }

    fn remove(&mut self, id: u32, reason: u32) {
        if self.banner == Some(id) {
            self.banner = None;
        }
        if let Some(i) = self.history.iter().position(|item| item.notice.id == id)
            && let Some(entry) = self.history.remove(i)
            && entry.live
            && id != 0
            && let Some(bus) = &self.bus
        {
            bus.closed(id, reason);
        }
    }

    fn act(&mut self, id: u32, action: Action) {
        match action {
            Action::Hide => {
                self.banner = None;
            }
            Action::Dismiss => self.remove(id, 2),
            Action::Invoke(key) => {
                if id == 0 {
                    if let Ok(mut child) = std::env::current_exe().and_then(|exe| {
                        std::process::Command::new(exe)
                            .arg("--arch-updates")
                            .spawn()
                    }) {
                        std::thread::spawn(move || {
                            let _ = child.wait();
                        });
                    }
                } else if let Some(bus) = &self.bus {
                    bus.invoke(id, key);
                }
                self.remove(id, 2);
            }
        }
    }

    pub fn bell(&mut self, ui: &mut Ui, frame: Frame) {
        let (r, hit) = ui.allocate_exact_size(vec2(28., 28.), Sense::click());
        if hit.hovered() {
            ui.painter()
                .rect_filled(r, 8, Color32::from_white_alpha(40));
        }
        bell_icon(ui.painter(), r.center(), Color32::WHITE, self.quiet);
        if self.history.iter().any(|e| e.unread) {
            ui.painter()
                .circle_filled(r.center() + vec2(6., -6.), 3.6, rgb(0xff514c));
        }
        let hit = hit.on_hover_text(tr("Notifications"));
        let opacity = crate::theme::inspect(|t| t.notification_opacity);
        Popup::menu(&hit)
            .id(center_id())
            .frame(glass(frame, opacity))
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.set_width(353.);
                prepare_notification(ui, opacity);
                self.banner = None;
                for item in &mut self.history {
                    item.unread = false;
                }
                ui.horizontal(|ui| {
                    ui.heading(tr("Notifications"));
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
                        }
                    });
                });
                ui.add_space(5.);
                if crate::theme::palette()
                    .toggle(ui, 1., tr("Do Not Disturb"), &mut self.quiet)
                    .changed()
                {
                    self.save_error =
                        crate::preferences::write("quiet", if self.quiet { b"1" } else { b"0" })
                            .is_err();
                }
                if self.save_error {
                    ui.colored_label(Color32::DARK_RED, tr("Save failed"));
                }
                ui.add_space(8.);
                if self.unavailable {
                    ui.label(tr("Notification service unavailable"));
                } else if self.history.is_empty() {
                    ui.vertical_centered(|ui| {
                        ui.add_space(22.);
                        ui.label(tr("No notifications"));
                        ui.add_space(22.);
                    });
                }
                let mut action = None;
                ScrollArea::vertical()
                    .max_height((ui.ctx().screen_rect().height() - 184.).clamp(160., 540.))
                    .show(ui, |ui| {
                        for entry in &self.history {
                            let card = Frame::new()
                                .fill(Color32::from_white_alpha(opacity / 2))
                                .stroke(Stroke::new(1_f32, Color32::from_white_alpha(opacity)))
                                .corner_radius(14)
                                .inner_margin(11)
                                .show(ui, |ui| card(ui, entry, false));
                            if let Some(a) = card.inner {
                                action = Some((entry.notice.id, a));
                            }
                            ui.add_space(4.);
                        }
                    });
                if let Some((id, action)) = action {
                    self.act(id, action);
                }
            });
    }

    pub fn banner(&mut self, ctx: &Context) -> Option<Rect> {
        if Popup::is_any_open(ctx) {
            return None;
        }
        let id = self.banner?;
        let entry = self.history.iter().find(|e| e.notice.id == id)?;
        let response = Area::new(banner_id())
            .order(Order::Foreground)
            .movable(false)
            .anchor(Align2::RIGHT_TOP, [-14., 42.])
            .default_width(358.)
            .show(ctx, |ui| {
                let opacity = crate::theme::inspect(|t| t.notification_opacity);
                glass(Frame::new().corner_radius(18).inner_margin(14), opacity)
                    .show(ui, |ui| {
                        ui.set_width(330.);
                        card(ui, entry, true)
                    })
                    .inner
            });
        if let Some(action) = response.inner {
            self.act(id, action);
            ctx.request_repaint();
        }
        Some(response.response.rect)
    }
}

use vetrune_ui::frames::glass;

// Sample only when the wallpaper changes. Keep a small luminance map rather
// than retaining a second full-resolution image or reading back the GPU.
const GRID: usize = 64;
const BACKDROP: &str = "notification-backdrop";
pub fn remember_wallpaper(ctx: &Context, pixels: &[Color32], (w, h): (usize, usize)) {
    let mut map = Vec::with_capacity(GRID * GRID);
    for y in 0..GRID {
        for x in 0..GRID {
            let i = (2 * x + 1) * w / (2 * GRID);
            let j = (2 * y + 1) * h / (2 * GRID);
            let c = pixels[j * w + i];
            map.push(
                (0.21 * f32::from(c.r()) + 0.72 * f32::from(c.g()) + 0.07 * f32::from(c.b())) as u8,
            );
        }
    }
    ctx.data_mut(|d| d.insert_temp(Id::new(BACKDROP), std::sync::Arc::<[u8]>::from(map)));
}

fn prepare_notification(ui: &mut Ui, opacity: u8) {
    let dark = opacity < 50 && {
        let pos = ui.next_widget_position() + vec2(100., 24.);
        let screen = ui.ctx().screen_rect();
        let cell = |v: f32| ((v * GRID as f32) as usize).min(GRID - 1);
        let index = cell((pos.y - screen.top()) / screen.height()) * GRID
            + cell((pos.x - screen.left()) / screen.width());
        let luma = ui
            .ctx()
            .data(|d| d.get_temp::<std::sync::Arc<[u8]>>(Id::new(BACKDROP)))
            .map_or(0, |map| u32::from(map[index]));
        let tint = u32::from(opacity);
        luma * (100 - tint) + 250 * tint < 12500
    };
    let visuals = ui.visuals_mut();
    *visuals = if dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };
    crate::theme::palette().style_visuals(visuals);
    visuals.override_text_color = Some(if dark { Color32::WHITE } else { rgb(0x161f30) });
    visuals.widgets.inactive.weak_bg_fill = if dark {
        Color32::from_black_alpha(65)
    } else {
        Color32::from_white_alpha(90)
    };
}

fn bell_icon(p: &Painter, c: Pos2, color: Color32, quiet: bool) {
    let stroke = Stroke::new(1.55_f32, color);
    let offsets = [
        (-7., 4.),
        (-5., 1.),
        (-4.6, -3.),
        (-3.5, -5.),
        (-1.5, -6.3),
        (1.5, -6.3),
        (3.5, -5.),
        (4.6, -3.),
        (5., 1.),
        (7., 4.),
        (-7., 4.),
    ];
    p.add(Shape::line(
        offsets.into_iter().map(|(x, y)| c + vec2(x, y)).collect(),
        stroke,
    ));
    p.line_segment([c + vec2(-1.2, 6.5), c + vec2(1.2, 6.5)], stroke);
    if quiet {
        p.line_segment([c - vec2(8., 8.), c + vec2(8., 8.)], stroke);
    }
}

fn card(ui: &mut Ui, entry: &Entry, compact: bool) -> Option<Action> {
    const HEADING_SIZE: f32 = 15.;
    prepare_notification(ui, crate::theme::inspect(|t| t.notification_opacity));
    let ink = |color| {
        if ui.visuals().dark_mode {
            Color32::WHITE
        } else {
            rgb(color)
        }
    };
    let (meta, title, body) = (ink(0x26354a), ink(0x111925), ink(0x1c293a));
    let n = &entry.notice;
    let mut action = None;
    ui.push_id(n.id, |ui| {
        let width = ui.available_width();
        let start = ui.next_widget_position();
        let icon = Rect::from_min_size(start, Vec2::splat(42.));
        match n.icon.trim_start_matches("vetrune-") {
            "apps" => crate::appicons::launcher(ui.painter(), icon),
            key @ ("mail" | "store" | "calendar" | "notes" | "settings" | "files" | "editor"
            | "terminal" | "monitor" | "applications" | "tour" | "trash" | "trash-full"
            | "downloads") => crate::appicons::draw(ui.painter(), icon, key),
            _ => {
                ui.painter().rect_filled(
                    icon.shrink(3.),
                    10.,
                    if n.urgency == 2 {
                        rgb(0xd5363a)
                    } else {
                        crate::theme::accent()
                    },
                );
                bell_icon(ui.painter(), icon.center(), Color32::WHITE, false);
            }
        }
        let available = width - 49.;
        ui.horizontal_top(|ui| {
            ui.add_space(49.);
            ui.vertical(|ui| {
                ui.set_width(available);
                ui.horizontal(|ui| {
                    ui.scope(|ui| {
                        ui.set_width(available - 78.);
                        // egui's strong() changes the color only. Embolden the active
                        // typeface without requiring a separate bundled bold font.
                        let (pos, text, response) =
                            Label::new(RichText::new(&n.app).size(HEADING_SIZE).color(title))
                                .truncate()
                                .halign(Align::Min)
                                .layout_in_ui(ui);
                        response
                            .widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, &n.app));
                        ui.painter().galley(pos, text.clone(), title);
                        ui.painter().galley(pos + vec2(0.75, 0.), text, title);
                    });
                    ui.label(RichText::new(&entry.time).size(11.).color(meta));
                    if ui
                        .add(Button::new("×").frame(false))
                        .on_hover_text(tr("Dismiss"))
                        .clicked()
                    {
                        action = Some(Action::Dismiss);
                    }
                });
                ui.add(
                    Label::new(RichText::new(&n.title).size(HEADING_SIZE).color(title)).wrap_mode(
                        if compact {
                            TextWrapMode::Truncate
                        } else {
                            TextWrapMode::Wrap
                        },
                    ),
                );
                if !n.body.is_empty() {
                    let text = if compact {
                        n.body.lines().next().unwrap_or_default()
                    } else {
                        &n.body
                    };
                    ui.add(
                        Label::new(RichText::new(text).size(13.).color(body)).wrap_mode(
                            if compact {
                                TextWrapMode::Truncate
                            } else {
                                TextWrapMode::Wrap
                            },
                        ),
                    );
                }
            });
        });
        let mut main = Rect::from_min_max(start, pos2(start.x + width - 24., ui.cursor().top()));
        main.max.y = main.max.y.max(icon.bottom());
        if let Some((key, _)) = n.actions.iter().find(|(k, _)| k == "default") {
            if ui
                .interact(main, ui.id().with("default"), Sense::click())
                .on_hover_cursor(CursorIcon::PointingHand)
                .clicked()
            {
                action = Some(Action::Invoke(key.clone()));
            }
        } else if compact
            && ui
                .interact(main, ui.id().with("hide"), Sense::click())
                .clicked()
        {
            action = Some(Action::Hide);
        }
        if !n.actions.iter().any(|(key, _)| key != "default") {
            return;
        }
        ui.horizontal_wrapped(|ui| {
            for (key, text) in n
                .actions
                .iter()
                .filter(|(k, _)| k != "default")
                .take(if compact { 2 } else { 16 })
            {
                let label = text.chars().take(30).collect::<String>();
                if ui.button(label).clicked() {
                    action = Some(Action::Invoke(key.clone()));
                }
            }
        });
    });
    action
}
