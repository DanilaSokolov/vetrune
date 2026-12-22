//! The installer opts in each new account by seeding the first-login marker.
//! An existing Linux account never starts a tour merely because it upgraded.
use crate::{
    i18n::{self, tr},
    preferences, theme, tour_art,
};
use eframe::egui::*;
use std::{
    fs, io,
    process::Command,
    time::{Duration, Instant},
};

const TITLE: [&str; 5] = [
    "Welcome to Vetrune",
    "Find an app or a file",
    "Make room for your work",
    "Control your desktop",
    "Ready to explore",
];
const TEXT: [&str; 5] = [
    "The top bar shows your active app. Your favorite apps and open windows live in the Dock below.",
    "tour.apps",
    "tour.windows",
    "Use the top right corner for Wi-Fi, Bluetooth, brightness and volume. Choose a wallpaper and display resolution in Settings.",
    "tour.layout",
];

fn resume() -> Option<usize> {
    let text = fs::read_to_string(preferences::path("tour")).ok()?;
    text.trim()
        .strip_prefix("pending:")?
        .parse::<usize>()
        .ok()
        .filter(|n| *n < TITLE.len())
}

pub fn launch(first_login: bool) -> io::Result<()> {
    if first_login && resume().is_none() {
        return Ok(());
    }
    let mut child = Command::new(std::env::current_exe()?)
        .arg(if first_login { "--welcome" } else { "--tour" })
        .spawn()?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

struct Tour {
    keyboard: crate::keyboard::Keyboard,
    page: usize,
    first_login: bool,
    pending: bool,
    started: Instant,
    watch: crate::watch::Watch,
    error: String,
}

pub fn run(first_login: bool) -> eframe::Result {
    let initial = resume();
    if first_login && initial.is_none() {
        return Ok(());
    }
    let viewport = ViewportBuilder::default()
        .with_app_id("vetrune-tour")
        .with_title(tr("Desktop Tour"))
        .with_decorations(false);
    let opts = eframe::NativeOptions {
        viewport: if first_login {
            viewport
                .with_inner_size(crate::display::viewport())
                .with_fullscreen(true)
        } else {
            viewport
                .with_inner_size(crate::display::window([740., 540.]))
                .with_min_inner_size(crate::display::window([680., 510.]))
                .with_transparent(true)
        },
        ..Default::default()
    };
    eframe::run_native(
        "vetrune-tour",
        opts,
        Box::new(move |cc| {
            crate::install_fonts(&cc.egui_ctx);
            cc.egui_ctx.set_visuals(Visuals::light());
            Ok(Box::new(Tour {
                keyboard: Default::default(),
                page: if first_login { initial.unwrap_or(0) } else { 0 },
                first_login,
                pending: initial.is_some(),
                started: Instant::now(),
                watch: Default::default(),
                error: String::new(),
            }))
        }),
    )
}

impl Tour {
    fn description(&self) -> String {
        use crate::keyboard::Action;
        let action = match self.page {
            1 => Action::Apps,
            2 => Action::Next,
            4 => Action::Layout,
            _ => return tr(TEXT[self.page]).to_owned(),
        };
        let text = TEXT[self.page];
        match self.keyboard.bindings.get(&action) {
            Some(binding) if crate::windows::wayland() => {
                tr(text).replace("{key}", &binding.to_string())
            }
            _ => tr(&format!("{text}.mouse")).to_owned(),
        }
    }

    fn go(&mut self, ctx: &Context, page: usize) {
        if page == self.page {
            return;
        }
        if page >= TITLE.len() {
            self.dismiss(ctx, "done");
            return;
        }
        self.page = page;
        self.started = Instant::now();
        if self.pending
            && let Err(e) = preferences::write("tour", format!("pending:{page}\n").as_bytes())
        {
            self.error = e.to_string();
        }
        ctx.request_repaint();
    }
    fn dismiss(&mut self, ctx: &Context, outcome: &str) {
        if self.pending {
            if let Err(e) = preferences::write("tour", outcome.as_bytes()) {
                self.error = e.to_string();
                return;
            }
            self.pending = false;
        }
        ctx.send_viewport_cmd(ViewportCommand::Close);
    }
}

impl eframe::App for Tour {
    fn clear_color(&self, _: &Visuals) -> [f32; 4] {
        [0.; 4]
    }
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        if i18n::changed(
            &mut self.watch,
            ctx,
            vec![preferences::path(crate::keyboard::FILE)],
        ) {
            self.keyboard = crate::keyboard::Keyboard::load().unwrap_or_default();
            i18n::refresh();
        }
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.dismiss(ctx, "skipped");
            return;
        }
        if ctx.input(|i| i.key_pressed(Key::ArrowRight) || i.key_pressed(Key::Enter)) {
            self.go(ctx, self.page + 1);
        }
        if ctx.input(|i| i.key_pressed(Key::ArrowLeft)) {
            self.go(ctx, self.page.saturating_sub(1));
        }
        if self.pending && ctx.input(|i| i.viewport().close_requested()) {
            let _ = preferences::write("tour", b"skipped");
            self.pending = false;
        }
        let full = self.first_login;
        CentralPanel::default()
            .frame(
                Frame::default()
                    .fill(theme::rgb(0xf6f8fc))
                    .corner_radius(if full { 0 } else { 22 })
                    .inner_margin(if full { 0 } else { 18 }),
            )
            .show(ctx, |ui| {
                let screen = ui.max_rect();
                // egui already accounts for the output's HiDPI scale.
                let scale = if full {
                    (screen.width() / 1100.)
                        .min(screen.height() / 780.)
                        .min(1.4)
                } else {
                    1.
                };
                let area = if full {
                    Rect::from_center_size(screen.center(), vec2(960., 674.) * scale)
                } else {
                    screen
                };
                let top = area.min;
                if !full {
                    let title = Rect::from_min_max(
                        top + vec2(78., -10.),
                        area.right_top() + vec2(-115., 26.),
                    );
                    if ui
                        .interact(title, ui.id().with("title"), Sense::drag())
                        .drag_started()
                    {
                        ctx.send_viewport_cmd(ViewportCommand::StartDrag);
                    }
                    crate::material::lights(ui, top + vec2(8., 7.));
                }
                let header = if full { 17. } else { 14. } * scale;
                ui.painter().text(
                    top + vec2(area.width() / 2., 7. * scale),
                    Align2::CENTER_CENTER,
                    tr("Desktop Tour"),
                    FontId::proportional(header),
                    theme::rgb(0x526077),
                );
                if self.page + 1 < TITLE.len()
                    && ui
                        .put(
                            Rect::from_min_size(
                                area.right_top() + vec2(-107., -7.) * scale,
                                vec2(106., 29.) * scale,
                            ),
                            Button::new(RichText::new(tr("Skip tour")).size(header)).frame(false),
                        )
                        .clicked()
                {
                    self.dismiss(ctx, "skipped");
                }
                let center = area.center();
                let middle = Rect::from_min_max(top + vec2(10., 36.), area.max - vec2(10., 54.));
                let art = if full {
                    Rect::from_min_size(
                        top + vec2(0., 50.) * scale,
                        vec2(area.width(), area.width() / tour_art::ASPECT),
                    )
                } else {
                    Rect::from_center_size(
                        pos2(center.x, middle.top() + middle.height() * 0.31),
                        vec2(middle.width().min(710.), (middle.height() * 0.62).min(275.)),
                    )
                };
                let t = (self.started.elapsed().as_secs_f32() / 0.24).min(1.);
                let offset = vec2(0., 10. * (1. - t).powi(3));
                if t < 1. {
                    ctx.request_repaint_after(Duration::from_millis(8));
                }
                tour_art::draw(ui.painter(), art.translate(offset), self.page);
                let caption = if full {
                    Rect::from_min_max(
                        pos2(center.x - 360. * scale, art.bottom() + 32. * scale),
                        area.max - vec2(120., 68.) * scale,
                    )
                } else {
                    Rect::from_min_max(
                        pos2(center.x - 301., art.bottom() + 17.),
                        pos2(center.x + 301., middle.bottom()),
                    )
                };
                ui.scope_builder(UiBuilder::new().max_rect(caption), |ui| {
                    ui.vertical_centered(|ui| {
                        ui.label(
                            RichText::new(tr(TITLE[self.page]))
                                .size(if full { 36. * scale } else { 27. })
                                .strong()
                                .color(theme::rgb(0x132339)),
                        );
                        ui.add_space(9. * scale);
                        ui.label(
                            RichText::new(self.description())
                                .size(if full { 20. * scale } else { 16. })
                                .color(theme::rgb(0x435068)),
                        );
                        if !self.error.is_empty() {
                            ui.colored_label(Color32::DARK_RED, &self.error);
                        }
                    });
                });
                let y = area.bottom() - 21. * scale;
                for i in 0..TITLE.len() {
                    let dot = pos2(center.x + (i as f32 - 2.) * 20. * scale, y);
                    let hit = ui.interact(
                        Rect::from_center_size(dot, vec2(19., 26.) * scale),
                        ui.id().with(("step", i)),
                        Sense::click(),
                    );
                    let active = i == self.page;
                    ui.painter().circle_filled(
                        dot,
                        if active { 4.8 } else { 3.6 } * scale,
                        if active || hit.hovered() {
                            theme::accent()
                        } else {
                            theme::rgb(0xc8d1de)
                        },
                    );
                    if hit.clicked() {
                        self.go(ctx, i);
                    }
                }
                let button_height = if full { 44. * scale } else { 36. };
                let button_size = if full { 17. * scale } else { 15. };
                if self.page > 0
                    && ui
                        .put(
                            Rect::from_min_size(
                                pos2(area.left() + 6., y - button_height / 2.),
                                vec2(106. * scale, button_height),
                            ),
                            Button::new(RichText::new(tr("Back")).size(button_size))
                                .corner_radius(button_height / 2.),
                        )
                        .clicked()
                {
                    self.go(ctx, self.page - 1);
                }
                let key = match self.page {
                    0 => "Start tour",
                    4 => "Get started",
                    _ => "Next",
                };
                let primary = Button::new(
                    RichText::new(tr(key))
                        .size(button_size)
                        .color(Color32::WHITE),
                )
                .fill(theme::accent())
                .corner_radius(button_height / 2.);
                if ui
                    .put(
                        Rect::from_min_size(
                            pos2(area.right() - 156. * scale, y - button_height / 2.),
                            vec2(150. * scale, button_height),
                        ),
                        primary,
                    )
                    .clicked()
                {
                    self.go(ctx, self.page + 1);
                }
            });
    }
}
