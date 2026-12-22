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
}

fn tint(ui: &mut Ui, key: &str, setting: &mut Option<Tint>, color: Color32, default: [u8; 3]) {
    let [r, g, b, a] = color.to_srgba_unmultiplied();
    let mut v = setting.unwrap_or(Tint {
        rgb: if a == 0 { default } else { [r, g, b] },
        opacity: ((a as u16 * 100 + 127) / 255) as u8,
    });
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
