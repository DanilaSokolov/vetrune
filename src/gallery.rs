//! Interactive examples of the shipped components. All preview state stays in this window.
use crate::{
    appicons, display,
    i18n::{self, tr},
    watch::Watch,
};
use eframe::egui::*;
use vetrune_ui::{Palette, frames, glyph, rgb, window};

pub const ID: &str = "vetrune-ui-gallery";
pub const TITLE: &str = "Vetrune UI Gallery";
const NAV: [(&str, &str); 5] = [
    ("grid", "Overview"),
    ("list", "gallery.controls"),
    ("star", "gallery.icons"),
    ("columns", "gallery.surfaces"),
    ("clock", "gallery.motion"),
];
const COLORS: [(u32, &str); 6] = [
    (0x3264ed, "gallery.blue"),
    (0x8157e5, "gallery.purple"),
    (0xcc397c, "gallery.pink"),
    (0xe2552e, "gallery.orange"),
    (0x0a916b, "gallery.green"),
    (0x293451, "gallery.ink"),
];

pub fn launch() -> std::io::Result<()> {
    let mut child = std::process::Command::new(std::env::current_exe()?)
        .arg("--ui-gallery")
        .spawn()?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

pub fn run() -> eframe::Result {
    let viewport = ViewportBuilder::default()
        .with_app_id(ID)
        .with_title(TITLE)
        .with_icon(crate::brand::icon())
        .with_decorations(false)
        .with_transparent(true)
        .with_inner_size(display::window([1000., 648.]))
        .with_min_inner_size(display::minimum([730., 500.]));
    eframe::run_native(
        ID,
        eframe::NativeOptions {
            viewport,
            ..Default::default()
        },
        Box::new(|cc| {
            crate::theme::init(&cc.egui_ctx);
            Ok(Box::new(Gallery::default()))
        }),
    )
}

#[derive(Default)]
struct Gallery {
    watch: Watch,
    page: usize,
    demo: Preview,
    dialog: bool,
    query: String,
    notice: Option<(&'static str, f64)>,
}

struct Preview {
    classic: bool,
    color: usize,
    zoom: i32,
    motion: bool,
    notifications: bool,
    disabled: bool,
    mode: usize,
    icon: &'static str,
    size: f32,
    duration: f32,
    expanded: bool,
    text: String,
}
impl Default for Preview {
    fn default() -> Self {
        Self {
            classic: false,
            color: 0,
            zoom: 100,
            motion: true,
            notifications: false,
            disabled: false,
            mode: 0,
            icon: "star",
            size: 26.,
            duration: 0.4,
            expanded: false,
            text: String::new(),
        }
    }
}
impl Preview {
    fn palette(&self) -> Palette {
        Palette {
            accent: rgb(COLORS[self.color].0),
            sidebar: rgb(0xe9eef9),
            ..Palette::default()
        }
    }
}

fn label(ui: &mut Ui, key: &str) {
    ui.label(
        RichText::new(tr(key))
            .size(16.)
            .strong()
            .color(rgb(0x172440)),
    );
    ui.add_space(6.);
}

fn card(ui: &mut Ui, title: &str, body: impl FnOnce(&mut Ui)) {
    frames::card().inner_margin(17).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.set_min_height(104.);
        label(ui, title);
        body(ui);
    });
}

fn focus(ui: &Ui, hit: &Response, color: Color32) {
    if hit.has_focus() {
        ui.painter().rect_stroke(
            hit.rect.shrink(1.),
            9,
            Stroke::new(2_f32, color),
            StrokeKind::Inside,
        );
    }
}

fn banner(ui: &mut Ui, accent: Color32) -> bool {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 165.), Sense::hover());
    let p = ui.painter_at(r);
    let mut path = Vec::new();
    epaint::tessellator::path::rounded_rectangle(&mut path, r, 19.0_f32.into());
    let mut outline = epaint::tessellator::Path::default();
    outline.add_line_loop(&path);
    let mut mesh = Mesh::default();
    outline.fill(1.0, Color32::WHITE, &mut mesh);
    for v in &mut mesh.vertices {
        let t = (v.pos.x - r.left()) / r.width();
        let shade = rgb(0x111b46).lerp_to_gamma(accent, (t * 1.2).min(1.));
        v.color = shade
            .lerp_to_gamma(rgb(0x9263fa), t * t * 0.6)
            .gamma_multiply(v.color.a() as f32 / 255.);
    }
    p.add(Shape::mesh(mesh));
    let c = r.right_center() - vec2(r.width().min(690.) * 0.21, 0.);
    for j in -3..=3 {
        for i in -6..=6 {
            let pt = c + vec2(i as f32 * 21., j as f32 * 21.);
            if r.shrink(12.).contains(pt) {
                p.circle_filled(pt, 1.1, Color32::from_white_alpha(66));
            }
        }
    }
    let scale = (r.width() / 600.).min(1.);
    for n in 0..3 {
        let center = c + vec2(0., 30. - 30. * n as f32);
        let mut pts = Vec::new();
        for k in 0..4 {
            for j in 0..=7 {
                let a = (k as f32 + j as f32 / 7.) * std::f32::consts::FRAC_PI_2;
                let x = 43. * (if k == 0 || k == 3 { 1. } else { -1. }) + 13. * a.cos();
                let y = 43. * (if k < 2 { 1. } else { -1. }) + 13. * a.sin();
                pts.push(center + vec2((x - y) * 0.91, (x + y) * 0.42) * scale);
            }
        }
        let tint = [rgb(0x4132ad), rgb(0x5baaff), rgb(0xe5f5ff)][n];
        p.add(Shape::convex_polygon(
            pts.iter().map(|q| *q + vec2(0., 5.)).collect(),
            tint.gamma_multiply(0.7),
            Stroke::NONE,
        ));
        p.add(Shape::convex_polygon(
            pts,
            tint,
            Stroke::new(1.3_f32, Color32::from_white_alpha(170)),
        ));
    }
    for x in [-1., 1.] {
        for y in [-1., 1.] {
            let t = c - vec2(0., 30.) + vec2((x - y) * 13., (x + y) * 6.) * scale;
            p.add(Shape::convex_polygon(
                vec![
                    t - vec2(21., 0.) * scale,
                    t - vec2(0., 9.5) * scale,
                    t + vec2(21., 0.) * scale,
                    t + vec2(0., 9.5) * scale,
                ],
                accent,
                Stroke::NONE,
            ));
        }
    }
    let mut content = ui.new_child(UiBuilder::new().max_rect(r.shrink2(vec2(24., 18.))));
    let ui = &mut content;
    {
        ui.label(
            RichText::new("Vetrune UI")
                .size(32.)
                .strong()
                .color(Color32::WHITE),
        );
        ui.label(
            RichText::new(tr("gallery.subtitle"))
                .size(14.)
                .color(rgb(0xdce7ff)),
        );
        ui.add_space(10.);
        ui.add(
            Button::new(
                RichText::new(tr("gallery.browse"))
                    .color(rgb(0x223057))
                    .size(14.),
            )
            .fill(Color32::WHITE)
            .stroke(Stroke::NONE)
            .corner_radius(16)
            .min_size(vec2(123., 32.)),
        )
        .clicked()
    }
}

impl Gallery {
    fn notify(&mut self, ui: &Ui, key: &'static str) {
        self.notice = Some((key, ui.input(|i| i.time) + 1.8));
    }

    fn sidebar(&mut self, ui: &mut Ui, palette: Palette) {
        let a = ui.max_rect();
        crate::accessibility::window_controls(ui, a.min + vec2(9., 12.));
        window::drag_area(
            ui,
            Rect::from_min_max(a.min + vec2(64., -4.), a.right_top() + vec2(0., 30.)),
            ui.id().with("rail"),
        );
        ui.add_space(45.);
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(Vec2::splat(34.), Sense::hover());
            appicons::draw(ui.painter(), r, "ui-gallery");
            ui.label(
                RichText::new("UI Gallery")
                    .size(19.)
                    .strong()
                    .color(rgb(0x192947)),
            );
        });
        ui.add_space(18.);
        for (index, (key, name)) in NAV.iter().copied().enumerate() {
            let (r, h) = ui.allocate_exact_size(vec2(ui.available_width(), 37.), Sense::click());
            if h.clicked() {
                self.page = index;
            }
            let active = self.page == index;
            h.widget_info(|| {
                WidgetInfo::selected(
                    WidgetType::SelectableLabel,
                    ui.is_enabled(),
                    active,
                    tr(name),
                )
            });
            if active || h.hovered() {
                ui.painter().rect_filled(
                    r,
                    10,
                    if active {
                        palette.accent
                    } else {
                        Color32::from_white_alpha(173)
                    },
                );
            }
            let ink = if active {
                Color32::WHITE
            } else {
                rgb(0x344665)
            };
            glyph::draw(ui.painter(), r.left_center() + vec2(19., 0.), 18., key, ink);
            ui.painter().text(
                r.left_center() + vec2(38., 0.),
                Align2::LEFT_CENTER,
                tr(name),
                FontId::proportional(14.),
                ink,
            );
            focus(
                ui,
                &h,
                if active {
                    Color32::WHITE
                } else {
                    palette.accent
                },
            );
        }
        ui.add_space((a.bottom() - ui.cursor().top() - 135.).max(8.));
        ui.label(
            RichText::new(tr("gallery.accent"))
                .size(13.)
                .color(rgb(0x4e5d78)),
        );
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.;
            for (i, (color, name)) in COLORS.iter().enumerate() {
                let (r, h) = ui.allocate_exact_size(vec2(24., 29.), Sense::click());
                if h.clicked() {
                    self.demo.color = i;
                }
                let on = self.demo.color == i;
                h.widget_info(|| {
                    WidgetInfo::selected(WidgetType::RadioButton, ui.is_enabled(), on, tr(name))
                });
                ui.painter().circle_filled(r.center(), 9.5, rgb(*color));
                if on || h.has_focus() || h.hovered() {
                    ui.painter()
                        .circle_stroke(r.center(), 11.6, Stroke::new(1.5_f32, rgb(*color)));
                }
                h.on_hover_text(tr(name));
            }
        });
        ui.add_space(7.);
        ui.label(
            RichText::new(tr("gallery.zoom"))
                .size(13.)
                .color(rgb(0x4e5d78)),
        );
        frames::pill().show(ui, |ui| {
            ui.horizontal(|ui| {
                for delta in [-10, 10] {
                    if delta > 0 {
                        ui.add_sized([65., 26.], Label::new(format!("{}%", self.demo.zoom)));
                    }
                    let h = ui.add_enabled(
                        (80..=120).contains(&(self.demo.zoom + delta)),
                        Button::new(if delta < 0 { "−" } else { "+" })
                            .frame(false)
                            .min_size(vec2(30., 26.)),
                    );
                    h.widget_info(|| {
                        WidgetInfo::labeled(
                            WidgetType::Button,
                            h.enabled(),
                            tr(if delta < 0 {
                                "gallery.out"
                            } else {
                                "gallery.in"
                            }),
                        )
                    });
                    if h.clicked() {
                        self.demo.zoom += delta;
                    }
                }
            });
        });
    }

    fn controls(&mut self, ui: &mut Ui, pal: Palette, full: bool) {
        let two = ui.available_width() >= 550.;
        let mut cards = |ui: &mut Ui, i: usize| {
            if i == 0 {
                card(ui, "gallery.buttons", |ui| {
                    ui.add_space(12.);
                    ui.add_enabled_ui(!self.demo.disabled, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            if ui
                                .add(
                                    pal.primary(tr("gallery.try"))
                                        .min_size(vec2(109., 34.))
                                        .corner_radius(17),
                                )
                                .clicked()
                            {
                                self.notify(ui, "gallery.done");
                            }
                            if ui
                                .add(
                                    Button::new(tr("gallery.dialog"))
                                        .min_size(vec2(95., 34.))
                                        .corner_radius(17),
                                )
                                .clicked()
                            {
                                self.dialog = true;
                            }
                        });
                    });
                });
            } else {
                card(ui, "gallery.toggles", |ui| {
                    ui.spacing_mut().item_spacing.y = 0.;
                    pal.toggle(ui, 0.96, tr("gallery.motion"), &mut self.demo.motion);
                    if pal
                        .toggle(ui, 0.96, tr("gallery.alerts"), &mut self.demo.notifications)
                        .changed()
                        && self.demo.notifications
                    {
                        self.notify(ui, "gallery.done");
                    }
                });
            }
        };
        if two {
            ui.columns(2, |cols| {
                cards(&mut cols[0], 0);
                cards(&mut cols[1], 1);
            });
        } else {
            cards(ui, 0);
            cards(ui, 1);
        }
        if full {
            card(ui, "gallery.states", |ui| {
                pal.toggle(ui, 1., tr("gallery.disabled"), &mut self.demo.disabled);
                ui.horizontal_wrapped(|ui| {
                    ui.label(tr("gallery.field"));
                    ui.add_enabled(
                        !self.demo.disabled,
                        TextEdit::singleline(&mut self.demo.text)
                            .hint_text(tr("gallery.type"))
                            .desired_width(210.),
                    );
                    if ui.button(tr("gallery.clear")).clicked() {
                        self.demo.text.clear();
                    }
                });
            });
        }
        card(ui, "gallery.toolbar", |ui| {
            ui.horizontal_wrapped(|ui| {
                frames::pill().show(ui, |ui| {
                    ui.horizontal(|ui| {
                        for (i, (key, name)) in [
                            ("grid", "Grid"),
                            ("list", "List"),
                            ("columns", "Columns"),
                            ("gallery", "Gallery"),
                        ]
                        .into_iter()
                        .enumerate()
                        {
                            if pal
                                .icon_button(ui, key, tr(name), i == self.demo.mode)
                                .clicked()
                            {
                                self.demo.mode = i;
                            }
                        }
                    });
                });
                ui.add_space(12.);
                let (r, _) = ui.allocate_exact_size(vec2(77., 43.), Sense::hover());
                let n = [4, 1, 3, 2][self.demo.mode];
                let m = [2, 4, 1, 1][self.demo.mode];
                for i in 0..n {
                    for j in 0..m {
                        let step = vec2(r.width() / n as f32, r.height() / m as f32);
                        let rect =
                            Rect::from_min_size(r.min + step * vec2(i as f32, j as f32), step)
                                .shrink(1.6);
                        ui.painter().rect_filled(
                            rect,
                            3,
                            if i + j == 0 {
                                pal.accent
                            } else {
                                pal.selection()
                            },
                        );
                    }
                }
                ui.label(tr(["Grid", "List", "Columns", "Gallery"][self.demo.mode]));
            });
        });
    }

    fn icons(&mut self, ui: &mut Ui, pal: Palette) {
        card(ui, "gallery.icons", |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.add(
                    TextEdit::singleline(&mut self.query)
                        .hint_text(tr("gallery.find"))
                        .desired_width(180.),
                );
                ui.add(
                    Slider::new(&mut self.demo.size, 16.0..=42.0)
                        .text(tr("gallery.size"))
                        .fixed_decimals(0),
                );
            });
            ui.horizontal_wrapped(|ui| {
                let (r, _) = ui.allocate_exact_size(Vec2::splat(46.), Sense::hover());
                glyph::draw(
                    ui.painter(),
                    r.center(),
                    self.demo.size,
                    self.demo.icon,
                    pal.accent,
                );
                ui.monospace(self.demo.icon);
                if ui.button(tr("gallery.copy")).clicked() {
                    ui.ctx().copy_text(self.demo.icon.to_owned());
                    self.notify(ui, "gallery.copied");
                }
                ui.weak(format!("{} · {}", tr("gallery.icons"), glyph::KEYS.len()));
            });
        });
        let query = self.query.trim().to_lowercase();
        let mut found = false;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::splat(8.);
            for &key in glyph::KEYS {
                let id = format!("glyph.{key}");
                let name = tr(&id);
                if !key.contains(&query)
                    && !name.to_lowercase().contains(&query)
                    && !crate::i18n::for_language(&id, !crate::i18n::ru())
                        .to_lowercase()
                        .contains(&query)
                {
                    continue;
                }
                found = true;
                let (r, h) = ui.allocate_exact_size(vec2(83., 76.), Sense::click());
                if h.clicked() {
                    self.demo.icon = key;
                }
                let on = key == self.demo.icon;
                h.widget_info(|| {
                    WidgetInfo::selected(WidgetType::SelectableLabel, ui.is_enabled(), on, name)
                });
                if !ui.is_rect_visible(r) {
                    continue;
                }
                ui.painter().rect_filled(
                    r,
                    12,
                    if on || h.hovered() {
                        pal.selection()
                    } else {
                        Color32::WHITE
                    },
                );
                focus(ui, &h, pal.accent);
                glyph::draw(
                    ui.painter(),
                    r.center() - vec2(0., 9.),
                    self.demo.size,
                    key,
                    if on { pal.accent } else { rgb(0x30415e) },
                );
                ui.painter().text(
                    r.center_bottom() - vec2(0., 13.),
                    Align2::CENTER_CENTER,
                    key,
                    FontId::proportional(if key.len() > 10 { 10. } else { 12. }),
                    rgb(0x4b5d77),
                );
                h.on_hover_text(name);
            }
        });
        if !found {
            ui.label(tr("gallery.empty"));
        }
    }

    fn surfaces(&mut self, ui: &mut Ui, pal: Palette) {
        card(ui, "gallery.surfaces", |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui.add(pal.primary(tr("gallery.showDialog"))).clicked() {
                    self.dialog = true;
                }
                let trigger = ui.button(tr("gallery.showMenu"));
                Popup::menu(&trigger).frame(frames::menu()).show(|ui| {
                    for (i, (key, name)) in COLORS.iter().enumerate() {
                        if ui
                            .selectable_label(
                                i == self.demo.color,
                                RichText::new(tr(name)).color(rgb(*key)),
                            )
                            .clicked()
                        {
                            self.demo.color = i;
                            ui.close();
                        }
                    }
                });
            });
            ui.label(tr("gallery.isolated"));
        });
        card(ui, "gallery.window", |ui| {
            ui.label(tr("gallery.windowHelp"));
            ui.add_space(8.);
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 173.), Sense::hover());
            ui.painter().rect_filled(r, 18, pal.selection());
            ui.scope_builder(UiBuilder::new().max_rect(r.shrink(15.)), |ui| {
                let side =
                    Rect::from_min_size(ui.max_rect().min, vec2(117., ui.max_rect().height()));
                Palette {
                    sidebar: Color32::from_white_alpha(92),
                    ..pal
                }
                .sheet(ui, side, Color32::WHITE, self.demo.classic);
                for i in 0..3 {
                    ui.painter().rect_filled(
                        Rect::from_min_size(
                            side.min + vec2(14., 18. + i as f32 * 25.),
                            vec2(82., 12.),
                        ),
                        6,
                        if i == 0 {
                            pal.accent
                        } else {
                            Color32::from_black_alpha(24)
                        },
                    );
                }
                for i in 0..3 {
                    ui.painter().rect_filled(
                        Rect::from_min_size(
                            side.right_top() + vec2(20., 16. + i as f32 * 39.),
                            vec2((r.width() - 190.).max(20.), 32.),
                        ),
                        9,
                        pal.selection(),
                    );
                }
            });
        });
    }

    fn motion(&mut self, ui: &mut Ui, pal: Palette) {
        card(ui, "gallery.motion", |ui| {
            pal.toggle(ui, 1., tr("gallery.motionActive"), &mut self.demo.motion);
            ui.add(
                Slider::new(&mut self.demo.duration, 0.15..=1.5)
                    .suffix(" s")
                    .text(tr("gallery.duration")),
            );
            if ui
                .add(pal.primary(tr("gallery.play")).min_size(vec2(145., 34.)))
                .clicked()
            {
                self.demo.expanded = !self.demo.expanded;
            }
            let t = ui.ctx().animate_bool_with_time(
                ui.id().with("motion"),
                self.demo.expanded,
                if self.demo.motion {
                    self.demo.duration
                } else {
                    0.
                },
            );
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 213.), Sense::hover());
            ui.painter().rect_filled(r, 16, pal.selection());
            let c = pos2(
                eframe::egui::lerp(r.left() + 64.0..=r.right() - 64.0, t),
                r.center().y - 41. * (t * std::f32::consts::PI).sin(),
            );
            let size = 60. + t * 44.;
            appicons::draw(
                ui.painter(),
                Rect::from_center_size(c, Vec2::splat(size)),
                "ui-gallery",
            );
        });
    }
}

impl eframe::App for Gallery {
    fn clear_color(&self, _: &Visuals) -> [f32; 4] {
        [0.; 4]
    }
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        if i18n::changed(&mut self.watch, ctx, vec![]) {
            i18n::refresh();
        }
        let pal = self.demo.palette();
        let zoom = display::scale() * self.demo.zoom as f32 / 100.;
        if (ctx.zoom_factor() - zoom).abs() > 0.001 {
            ctx.set_zoom_factor(zoom);
        }
        if ctx.style().visuals.hyperlink_color != pal.accent {
            pal.apply(ctx);
        }
        CentralPanel::default()
            .frame(Frame::NONE.inner_margin(7))
            .show(ctx, |ui| {
                let side =
                    Rect::from_min_size(ui.max_rect().min, vec2(202., ui.max_rect().height()));
                pal.sheet(ui, side, rgb(0xf6f8fd), self.demo.classic);
                if !self.dialog {
                    window::resizable_frame(ui);
                }
                ui.style_mut().visuals.override_text_color = Some(rgb(0x233453));
                ui.spacing_mut().button_padding = vec2(12., 6.);
                ui.style_mut().animation_time = if self.demo.motion { 0.14 } else { 0.001 };
                ui.scope_builder(UiBuilder::new().max_rect(side.shrink(14.)), |ui| {
                    ScrollArea::vertical()
                        .id_salt("navigation")
                        .auto_shrink([false, false])
                        .show(ui, |ui| self.sidebar(ui, pal));
                });
                let main = Rect::from_min_max(
                    side.right_top() + vec2(24., 10.),
                    ui.max_rect().max - vec2(21., 10.),
                );
                ui.scope_builder(UiBuilder::new().max_rect(main), |ui| {
                    ui.horizontal(|ui| {
                        ui.set_height(42.);
                        if ui.available_width() > 464. {
                            ui.label(RichText::new(tr(NAV[self.page].1)).size(23.).strong());
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.button(tr("gallery.reset")).clicked() {
                                self.demo = Preview::default();
                                self.query.clear();
                                self.notify(ui, "gallery.resetDone");
                            }
                            frames::pill().show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 1.;
                                    for (classic, name) in [(true, "Classic"), (false, "Vetrune")] {
                                        if ui
                                            .selectable_label(
                                                self.demo.classic == classic,
                                                tr(name),
                                            )
                                            .clicked()
                                        {
                                            self.demo.classic = classic;
                                        }
                                    }
                                });
                            });
                            let drag = ui.available_rect_before_wrap();
                            if drag.is_positive() {
                                window::title_bar(&ui.interact(
                                    drag,
                                    ui.id().with("title"),
                                    Sense::click_and_drag(),
                                ));
                            }
                        });
                    });
                    ui.add_space(11.);
                    ScrollArea::vertical()
                        .id_salt(("content", self.page))
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width() - 4.);
                            ui.spacing_mut().item_spacing.y = 12.;
                            ui.spacing_mut().item_spacing.x = 14.;
                            let original = ui.spacing().item_spacing.y;
                            if self.page == 0 {
                                ui.spacing_mut().item_spacing.y = 3.;
                                if ui.available_width() > 475. && banner(ui, pal.accent) {
                                    self.page = 1;
                                }
                                ui.spacing_mut().item_spacing.y = original;
                                ui.add_space(10.);
                            }
                            match self.page {
                                0 | 1 => self.controls(ui, pal, self.page == 1),
                                2 => self.icons(ui, pal),
                                3 => self.surfaces(ui, pal),
                                _ => self.motion(ui, pal),
                            }
                            ui.add_space(6.);
                        });
                });
                if let Some((msg, until)) = self.notice {
                    let remaining = until - ui.input(|i| i.time);
                    if remaining > 0. {
                        let r = Rect::from_center_size(
                            main.center_bottom() - vec2(0., 22.),
                            vec2(main.width().min(300.), 35.),
                        );
                        let p = ctx
                            .layer_painter(LayerId::new(Order::Tooltip, Id::new("gallery-notice")));
                        p.rect_filled(r, 18, rgb(0x1b2945));
                        p.text(
                            r.center(),
                            Align2::CENTER_CENTER,
                            tr(msg),
                            FontId::proportional(14.),
                            Color32::WHITE,
                        );
                        ctx.request_repaint_after(std::time::Duration::from_secs_f64(remaining));
                    } else {
                        self.notice = None;
                    }
                }
            });
        if self.dialog {
            let modal = Modal::new(Id::new("example-dialog"))
                .frame(frames::dialog())
                .show(ctx, |ui| {
                    ui.set_width(325.);
                    label(ui, "gallery.dialog");
                    ui.label(tr("gallery.isolated"));
                    ui.add_space(14.);
                    ui.horizontal(|ui| {
                        if ui.add(pal.primary(tr("gallery.confirm"))).clicked() {
                            self.dialog = false;
                            self.notify(ui, "gallery.done");
                        }
                        if ui.button(tr("Cancel")).clicked() {
                            self.dialog = false;
                        }
                    });
                });
            if modal.should_close() {
                self.dialog = false;
            }
        }
    }
}
