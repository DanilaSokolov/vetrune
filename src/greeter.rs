//! Vetrune login surface. Authentication is deliberately kept outside this UI.

use eframe::egui::{
    self, Align2, Color32, Context, FontId, Frame, Layout, Pos2, Rect, Stroke, StrokeKind,
    TextEdit, TextureHandle, Vec2, ViewportCommand,
};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use zeroize::Zeroize;

/// Start the full-screen greeter. In demo mode all editable controls are
/// disabled and the action is only a visual preview.
pub fn run(demo: bool) -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Vetrune Login")
            .with_app_id("vetrune-greeter")
            .with_inner_size(crate::display::viewport())
            .with_fullscreen(true)
            .with_decorations(false)
            .with_resizable(false),
        ..Default::default()
    };
    eframe::run_native(
        "vetrune-greeter",
        options,
        Box::new(move |cc| {
            crate::install_fonts(&cc.egui_ctx);
            cc.egui_ctx.set_visuals(egui::Visuals::dark());
            let (background, _) = crate::landscape(&cc.egui_ctx, 0);
            let client = (!demo).then(|| crate::login::Client::new(cc.egui_ctx.clone()));
            Ok(Box::new(Greeter {
                demo,
                background,
                client,
                username: String::new(),
                answer: String::new(),
                prompt: String::new(),
                feedback: String::new(),
                secret: true,
                awaiting: false,
                busy: false,
                focus: true,
                cancelling: false,
                fingerprint: false,
                russian: crate::i18n::ru(),
            }))
        }),
    )
}

struct Greeter {
    demo: bool,
    background: TextureHandle,
    client: Option<crate::login::Client>,
    username: String,
    answer: String,
    prompt: String,
    feedback: String,
    secret: bool,
    awaiting: bool,
    busy: bool,
    focus: bool,
    cancelling: bool,
    /// Set only when PAM/fprintd reports a fingerprint operation. This is a
    /// visual state hint, never an authentication result.
    fingerprint: bool,
    russian: bool,
}

impl Greeter {
    fn text(&self, key: &'static str) -> &'static str {
        crate::i18n::for_language(key, self.russian)
    }

    fn reset(&mut self) {
        self.answer.zeroize();
        self.prompt.clear();
        self.feedback.clear();
        self.awaiting = false;
        self.secret = true;
        self.busy = false;
        self.focus = true;
        self.cancelling = false;
        self.fingerprint = false;
    }
    fn poll(&mut self, ctx: &Context) {
        use crate::login::Status;
        while let Some(status) = self.client.as_ref().and_then(|c| c.poll()) {
            match status {
                Status::Started => {
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                    return;
                }
                Status::Idle => self.reset(),
                Status::Error(text) => {
                    self.reset();
                    self.feedback = text;
                }
                _ if self.cancelling => continue,
                Status::Info(text) => {
                    self.fingerprint = looks_like_fingerprint(&text);
                    self.feedback = text;
                }
                Status::Prompt { text, secret } => {
                    self.answer.zeroize();
                    self.prompt = text;
                    self.secret = secret;
                    self.fingerprint = false;
                    self.feedback.clear();
                    self.awaiting = true;
                    self.busy = false;
                    self.focus = true;
                }
            }
        }
    }

    fn submit(&mut self) {
        if self.demo || self.busy {
            return;
        }
        self.feedback.clear();
        let Some(client) = &self.client else { return };
        if self.awaiting {
            client.respond(std::mem::take(&mut self.answer));
        } else {
            let name = self.username.trim();
            if name.is_empty() {
                self.focus = true;
                return;
            }
            client.begin(name.to_owned());
        }
        self.busy = true;
    }
}
impl Drop for Greeter {
    fn drop(&mut self) {
        self.answer.zeroize();
    }
}
impl eframe::App for Greeter {
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        self.poll(ctx);
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            if self.demo {
                ctx.send_viewport_cmd(ViewportCommand::Close);
                return;
            }
            if self.awaiting && !self.busy {
                self.answer.zeroize();
                self.busy = true;
                self.cancelling = true;
                if let Some(client) = &self.client {
                    client.cancel();
                }
            }
        }
        let now = local_time(self.russian);
        egui::CentralPanel::default()
            .frame(Frame::NONE)
            .show(ctx, |ui| {
                let bounds = ui.max_rect();
                let painter = ui.painter();
                painter.image(
                    self.background.id(),
                    bounds,
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1., 1.)),
                    Color32::WHITE,
                );
                painter.rect_filled(bounds, 0., Color32::from_black_alpha(24));

                painter.text(
                    Pos2::new(
                        bounds.center().x,
                        bounds.top() + (bounds.height() * 0.135).min(142.),
                    ),
                    Align2::CENTER_CENTER,
                    now.time,
                    FontId::proportional((bounds.height() * 0.12).clamp(64., 110.)),
                    Color32::from_white_alpha(238),
                );
                painter.text(
                    Pos2::new(
                        bounds.center().x,
                        bounds.top()
                            + (bounds.height() * 0.135).min(142.)
                            + (bounds.height() * 0.09).clamp(58., 82.),
                    ),
                    Align2::CENTER_CENTER,
                    now.date,
                    FontId::proportional(22.),
                    Color32::from_white_alpha(222),
                );

                let card = Rect::from_center_size(
                    Pos2::new(bounds.center().x, bounds.bottom() - 192.),
                    Vec2::new(350., 252.),
                );
                painter.rect(
                    card,
                    28.,
                    Color32::from_rgba_unmultiplied(18, 40, 92, 92),
                    Stroke::new(1_f32, Color32::from_white_alpha(85)),
                    StrokeKind::Inside,
                );
                let avatar_center = Pos2::new(card.center().x, card.top() + 49.);
                if self.fingerprint {
                    draw_fingerprint(painter, avatar_center);
                } else if !self.awaiting {
                    crate::brand::draw(painter, avatar_center, 76.);
                } else {
                    draw_avatar(painter, avatar_center);
                }

                let inner = Rect::from_min_max(
                    card.min + Vec2::new(26., 93.),
                    card.max - Vec2::new(26., 10.),
                );
                ui.scope_builder(egui::UiBuilder::new().max_rect(inner), |ui| {
                    ui.with_layout(Layout::top_down(egui::Align::Center), |ui| {
                        let heading = if self.awaiting {
                            self.username.trim()
                        } else {
                            self.text("Vetrune Desktop")
                        };
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(heading)
                                    .color(Color32::WHITE)
                                    .size(16.)
                                    .strong(),
                            )
                            .truncate(),
                        );
                        ui.add_space(6.);
                        let hint = if self.fingerprint && !self.awaiting {
                            self.text("Touch fingerprint sensor").to_owned()
                        } else if !self.awaiting {
                            self.text("Username").to_owned()
                        } else if self.prompt.is_empty() {
                            self.text("Password").to_owned()
                        } else {
                            self.prompt.clone()
                        };
                        let field = if self.awaiting {
                            &mut self.answer
                        } else {
                            &mut self.username
                        };
                        let style = ui.visuals_mut();
                        style.extreme_bg_color = Color32::from_black_alpha(52);
                        style.widgets.inactive.corner_radius = 17.into();
                        style.widgets.hovered.corner_radius = 17.into();
                        style.widgets.active.corner_radius = 17.into();
                        style.disabled_alpha = 0.86;
                        let response = ui.add_enabled(
                            !self.demo && !self.busy,
                            TextEdit::singleline(field)
                                .id_salt(("login", self.awaiting))
                                .password(self.awaiting && self.secret)
                                .char_limit(1024)
                                .hint_text(
                                    egui::RichText::new(hint).color(Color32::from_white_alpha(218)),
                                )
                                .desired_width(inner.width() - 28.)
                                .margin(egui::Margin::symmetric(14, 9)),
                        );
                        if self.focus && !self.demo {
                            response.request_focus();
                            self.focus = false;
                        }
                        let enter =
                            response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        ui.add_space(6.);
                        let label = if self.demo {
                            self.text("Preview · Esc to close")
                        } else if self.busy {
                            if self.fingerprint {
                                self.text("Touch fingerprint sensor")
                            } else {
                                "…"
                            }
                        } else if self.awaiting {
                            self.text("Sign in")
                        } else {
                            self.text("Continue")
                        };
                        let click = ui
                            .add_sized(
                                [inner.width(), 34.],
                                egui::Button::new(
                                    egui::RichText::new(label)
                                        .color(Color32::from_rgb(25, 47, 84))
                                        .strong(),
                                )
                                .corner_radius(16)
                                .fill(Color32::from_white_alpha(226))
                                .stroke(Stroke::NONE),
                            )
                            .clicked();
                        if click && self.demo {
                            ctx.send_viewport_cmd(ViewportCommand::Close);
                        } else if click || enter {
                            self.submit();
                        }
                        if !self.feedback.is_empty() {
                            ui.label(
                                egui::RichText::new(&self.feedback)
                                    .color(Color32::WHITE)
                                    .size(12.),
                            );
                        } else if self.fingerprint {
                            ui.label(self.text("Touch fingerprint sensor"));
                        } else if self.awaiting {
                            ui.label(self.text("Esc · Change user"));
                        }
                    });
                });

                let lang = Rect::from_center_size(
                    Pos2::new(bounds.center().x + 8., card.bottom() + 28.),
                    Vec2::new(92., 28.),
                );
                ui.scope_builder(egui::UiBuilder::new().max_rect(lang), |ui| {
                    ui.horizontal(|ui| {
                        if ui.selectable_label(self.russian, "RU").clicked() {
                            self.russian = true;
                        }
                        ui.label("·");
                        if ui.selectable_label(!self.russian, "EN").clicked() {
                            self.russian = false;
                        }
                    });
                });
            });

        let elapsed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        ctx.request_repaint_after(Duration::from_millis(
            60001 - (elapsed.as_millis() % 60000) as u64,
        ));
    }
}

struct LocalTime {
    time: String,
    date: String,
}

fn local_time(russian: bool) -> LocalTime {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs()) as libc::time_t;
    let mut tm = std::mem::MaybeUninit::<libc::tm>::zeroed();
    let valid = unsafe { libc::localtime_r(&seconds, tm.as_mut_ptr()).is_null() == false };
    if !valid {
        return LocalTime {
            time: "00:00".into(),
            date: String::new(),
        };
    }
    let tm = unsafe { tm.assume_init() };
    let hour = tm.tm_hour;
    let minute = tm.tm_min;

    let weekdays = [
        "date.weekday.0",
        "date.weekday.1",
        "date.weekday.2",
        "date.weekday.3",
        "date.weekday.4",
        "date.weekday.5",
        "date.weekday.6",
    ];
    let months = [
        "date.month.1",
        "date.month.2",
        "date.month.3",
        "date.month.4",
        "date.month.5",
        "date.month.6",
        "date.month.7",
        "date.month.8",
        "date.month.9",
        "date.month.10",
        "date.month.11",
        "date.month.12",
    ];
    let weekday = crate::i18n::for_language(weekdays[tm.tm_wday as usize], russian);
    let month = crate::i18n::for_language(months[tm.tm_mon as usize], russian);
    let date = if russian {
        format!("{}, {} {}", weekday, tm.tm_mday, month)
    } else {
        format!("{}, {} {}", weekday, month, tm.tm_mday)
    };
    LocalTime {
        time: format!("{hour:02}:{minute:02}"),
        date,
    }
}

fn looks_like_fingerprint(text: &str) -> bool {
    let text = text.to_lowercase();
    [
        "finger",
        "fprint",
        "swipe your",
        "biometric",
        "палец",
        "пальц",
        "отпечат",
        "сканер",
    ]
    .iter()
    .any(|needle| text.contains(needle))
}

fn draw_fingerprint(painter: &egui::Painter, center: Pos2) {
    painter.circle_filled(center, 36., Color32::from_rgb(228, 235, 244));
    crate::glyph::draw(
        painter,
        center,
        52.,
        "fingerprint",
        Color32::from_rgb(34, 95, 112),
    );
}

fn draw_avatar(painter: &egui::Painter, center: Pos2) {
    painter.circle_filled(center, 38., Color32::from_white_alpha(54));
    painter.circle_filled(center, 36., Color32::from_rgb(228, 235, 244));
    painter.circle_filled(
        center - Vec2::new(0., 8.),
        11.,
        Color32::from_rgb(108, 133, 159),
    );
    painter.add(egui::Shape::convex_polygon(
        vec![
            center + Vec2::new(-22., 24.),
            center + Vec2::new(-16., 9.),
            center + Vec2::new(0., 3.),
            center + Vec2::new(16., 9.),
            center + Vec2::new(22., 24.),
        ],
        Color32::from_rgb(108, 133, 159),
        Stroke::NONE,
    ));
}
