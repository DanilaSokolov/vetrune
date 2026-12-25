//! Per-user overrides. Keep the unmultiplied RGB even at zero opacity.
use crate::{controls, i18n::tr, theme};
use eframe::egui::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Tint {
    rgb: [u8; 3],
    opacity: u8,
}
impl Tint {
    fn color(self) -> Color32 {
        let [r, g, b] = self.rgb;
        Color32::from_rgba_unmultiplied(
            r,
            g,
            b,
            ((self.opacity.min(100) as u16 * 255 + 50) / 100) as u8,
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Panels {
    pub dock_size: u8,
    pub dock_transparency: u8,
    pub auto_hide: bool,
    pub hide_delay_ms: u16,
    pub magnification: u8,
    pub animations: bool,
    pub animation_speed: u16,
    pub bounce: bool,
    pub indicators: bool,
    pub tooltips: bool,
    pub controls: [bool; 4],
    pub tray: bool,
    pub layout: bool,
    pub search: bool,
    menu: Option<Tint>,
    dock: Option<Tint>,
    notifications: Option<u8>,
}

impl Default for Panels {
    fn default() -> Self {
        Self {
            dock_size: 68,
            dock_transparency: 0,
            auto_hide: false,
            hide_delay_ms: 600,
            magnification: 52,
            animations: true,
            animation_speed: 100,
            bounce: true,
            indicators: true,
            tooltips: true,
            controls: [true; 4],
            tray: true,
            layout: true,
            search: true,
            menu: None,
            dock: None,
            notifications: None,
        }
    }
}

impl Panels {
    pub(super) fn parse(s: &str) -> Self {
        let mut p: Self = serde_json::from_str(s).unwrap_or_default();
        p.dock_size = p.dock_size.clamp(40, 80);
        p.dock_transparency = p.dock_transparency.min(100);
        p.hide_delay_ms = p.hide_delay_ms.min(2_000);
        p.magnification = p.magnification.clamp(10, 60);
        p.animation_speed = p.animation_speed.clamp(50, 200);
        p.notifications = p.notifications.map(|n| n.min(100));
        for tint in [&mut p.menu, &mut p.dock].into_iter().flatten() {
            tint.opacity = tint.opacity.min(100);
        }
        p
    }

    pub(crate) fn apply(&self, t: &mut theme::Theme) {
        if let Some(c) = self.menu {
            t.menu = c.color();
        }
        if let Some(c) = self.dock {
            t.dock = c.color();
        }
        if let Some(o) = self.notifications {
            t.notification_opacity = o;
        }
    }

    pub(super) fn show(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.strong(tr("panels.title"));
            if ui
                .add_enabled(
                    self != &Self::default(),
                    theme::palette().secondary(tr("panels.reset")),
                )
                .clicked()
            {
                *self = Self::default();
            }
        });
        ui.add_space(6.);
        let (menu, dock, opacity) = theme::inspect(|t| (t.menu, t.dock, t.notification_opacity));
        Grid::new("panel-tints")
            .num_columns(3)
            .spacing(vec2(12., 10.))
            .show(ui, |ui| {
                ui.label(tr("panels.size"));
                ui.label("");
                ui.add(Slider::new(&mut self.dock_size, 40..=80).suffix(" pt"));
                ui.end_row();
                tint(ui, "panels.menu", &mut self.menu, menu, [22, 32, 55]);
                tint(ui, "panels.dock", &mut self.dock, dock, [54, 75, 112]);
                ui.label(tr("panels.notifications"));
                ui.label("");
                let mut n = self.notifications.unwrap_or(opacity);
                if ui.add(Slider::new(&mut n, 0..=100).suffix("%")).changed() {
                    self.notifications = Some(n);
                }
                ui.end_row();
            });
        ui.add_space(6.);
        ui.separator();
        ui.label(tr("panels.items"));
        ui.horizontal_wrapped(|ui| {
            for kind in controls::ALL {
                ui.checkbox(&mut self.controls[kind as usize], tr(kind.title()));
            }
            ui.checkbox(&mut self.tray, tr("panels.tray"));
            ui.checkbox(&mut self.layout, tr("panels.layout"));
            ui.checkbox(&mut self.search, tr("panels.search"));
        });
    }

    pub(crate) fn dock_background(&self, painter: &Painter) -> Painter {
        let mut background = painter.clone();
        background.multiply_opacity(1. - f32::from(self.dock_transparency) / 100.);
        background
    }

    pub(super) fn reset_tints(&mut self) {
        self.dock = None;
        self.menu = None;
        self.notifications = None;
    }

    pub(super) fn show_dock(
        &mut self,
        ui: &mut Ui,
        card: Frame,
        scale: f32,
        magnify: &mut bool,
        wallpaper: Option<&TextureHandle>,
    ) {
        let palette = theme::palette();
        card.show(ui, |ui| {
            ui.set_width(ui.available_width());
            dock_preview(ui, self, *magnify, wallpaper, scale);
            ui.add_space(10. * scale);
            slider(
                ui,
                "panels.size",
                Slider::new(&mut self.dock_size, 40..=80).suffix(" pt"),
            );
            ui.add_space(6.);
            slider(
                ui,
                "panels.transparency",
                Slider::new(&mut self.dock_transparency, 0..=100).suffix("%"),
            );
            ui.add_space(6.);
            ui.horizontal(|ui| {
                let color = theme::inspect(|t| t.dock);
                let mut tint = tint_value(self.dock, color, [54, 75, 112]);
                ui.label(tr("panels.tint"));
                let changed = ui.color_edit_button_srgb(&mut tint.rgb).changed();
                if changed && tint.opacity == 0 {
                    tint.opacity = 35;
                }
                if slider_value(ui, Slider::new(&mut tint.opacity, 0..=100).suffix("%")).changed()
                    || changed
                {
                    self.dock = Some(tint);
                }
            });
            ui.separator();
            palette.toggle(ui, scale, tr("Dock magnification"), magnify);
            if *magnify {
                slider(
                    ui,
                    "panels.magnification",
                    Slider::new(&mut self.magnification, 10..=60).suffix("%"),
                );
            }
            ui.separator();
            palette.toggle(ui, scale, tr("panels.auto_hide"), &mut self.auto_hide);
            if self.auto_hide {
                slider(
                    ui,
                    "panels.hide_delay",
                    Slider::new(&mut self.hide_delay_ms, 0..=2000)
                        .step_by(50.)
                        .suffix(format!(" {}", tr("panels.ms"))),
                );
                ui.small(tr("panels.reveal"));
            }
        });

        ui.add_space(10.);
        card.show(ui, |ui| {
            ui.set_width(ui.available_width());
            palette.toggle(ui, scale, tr("panels.animations"), &mut self.animations);
            if self.animations {
                slider(
                    ui,
                    "panels.animation_speed",
                    Slider::new(&mut self.animation_speed, 50..=200)
                        .step_by(5.)
                        .suffix("%"),
                );
                palette.toggle(ui, scale, tr("panels.bounce"), &mut self.bounce);
            }
            ui.separator();
            palette.toggle(ui, scale, tr("panels.indicators"), &mut self.indicators);
            palette.toggle(ui, scale, tr("panels.tooltips"), &mut self.tooltips);
        });
        ui.add_space(8.);
        let defaults = Self {
            controls: self.controls,
            tray: self.tray,
            layout: self.layout,
            search: self.search,
            menu: self.menu,
            notifications: self.notifications,
            ..Self::default()
        };
        let theme_magnify = theme::inspect(|t| t.magnify);
        if ui
            .add_enabled(
                *self != defaults || *magnify != theme_magnify,
                palette.secondary(tr("panels.reset_dock")),
            )
            .clicked()
        {
            *self = defaults;
            *magnify = theme_magnify;
        }
    }
}

fn slider(ui: &mut Ui, key: &str, value: Slider<'_>) {
    ui.horizontal(|ui| {
        ui.label(tr(key));
        slider_value(ui, value);
    });
}

fn slider_value(ui: &mut Ui, value: Slider<'_>) -> Response {
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        ui.spacing_mut().slider_width = (ui.available_width() - 86.).clamp(84., 210.);
        ui.add(value)
    })
    .inner
}

fn dock_preview(
    ui: &mut Ui,
    panels: &Panels,
    magnify: bool,
    wallpaper: Option<&TextureHandle>,
    scale: f32,
) {
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), 102. * scale), Sense::hover());
    let p = ui.painter_at(rect);
    if let Some(texture) = wallpaper {
        let crop = (rect.height() / rect.width() * texture.aspect_ratio()).min(1.);
        Image::new(texture)
            .corner_radius(12)
            .uv(Rect::from_min_max(
                pos2(0., 0.5 - crop * 0.5),
                pos2(1., 0.5 + crop * 0.5),
            ))
            .paint_at(ui, rect);
    } else {
        p.rect_filled(rect, 12., Color32::from_rgb(50, 100, 176));
    }
    let keys = [
        "files",
        "applications",
        "editor",
        "terminal",
        "calendar",
        "notes",
        "settings",
    ];
    let pitch = (f32::from(panels.dock_size) * 0.55 * scale).min((rect.width() - 34.) / 8.3);
    let center = rect.center() + vec2(0., 9. * scale);
    let focus = response
        .hover_pos()
        .map_or(3., |pt| 3. + (pt.x - center.x) / pitch);
    let mut growth = keys.map(|_| 0.);
    for (i, extra) in growth.iter_mut().enumerate() {
        let d = i as f32 - focus;
        let wave = if magnify { (-d * d * 0.83).exp() } else { 0. };
        let wave = if panels.animations {
            ui.ctx().animate_value_with_time(
                response.id.with(i),
                wave,
                12. / f32::from(panels.animation_speed),
            )
        } else {
            wave
        };
        *extra = wave * pitch * f32::from(panels.magnification) / 100.;
    }
    let width = keys.len() as f32 * pitch + growth.iter().sum::<f32>();
    let dock = Rect::from_center_size(center, vec2(width + 16., pitch + 12.));
    let background = panels.dock_background(&p);
    background.rect_filled(
        dock,
        14.,
        Color32::from_white_alpha(if theme::classic() { 215 } else { 68 }),
    );
    background.rect_filled(
        dock,
        14.,
        panels
            .dock
            .map_or_else(|| theme::inspect(|t| t.dock), Tint::color),
    );
    background.rect_stroke(
        dock,
        14.,
        Stroke::new(1_f32, Color32::from_white_alpha(130)),
        StrokeKind::Inside,
    );
    let mut left = dock.left() + 8.;
    for (key, grow) in keys.into_iter().zip(growth) {
        let side = pitch + grow;
        let x = left + side * 0.5;
        crate::appicons::draw(
            &p,
            Rect::from_center_size(pos2(x, center.y - 1. - grow * 0.53), Vec2::splat(side)),
            key,
        );
        if panels.indicators && key == "settings" {
            p.circle_filled(pos2(x, dock.bottom() - 4.), 1.7, Color32::WHITE);
        }
        left += side;
    }
}

fn tint_value(setting: Option<Tint>, color: Color32, default: [u8; 3]) -> Tint {
    let [r, g, b, a] = color.to_srgba_unmultiplied();
    setting.unwrap_or(Tint {
        rgb: if a == 0 { default } else { [r, g, b] },
        opacity: ((a as u16 * 100 + 127) / 255) as u8,
    })
}

fn tint(ui: &mut Ui, key: &str, setting: &mut Option<Tint>, color: Color32, default: [u8; 3]) {
    let mut v = tint_value(*setting, color, default);
    ui.label(tr(key));
    let changed = ui.color_edit_button_srgb(&mut v.rgb).changed();
    if changed && v.opacity == 0 {
        v.opacity = 35;
    }
    if ui
        .add(Slider::new(&mut v.opacity, 0..=100).suffix("%"))
        .changed()
        || changed
    {
        *setting = Some(v);
    }
    ui.end_row();
}
