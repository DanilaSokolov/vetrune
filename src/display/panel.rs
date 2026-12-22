//! Native display arrangement panel.
//!
//! The compositor owns the monitor state. This module only renders the
//! macOS-like editor and sends immutable snapshots through `screens::Client`.

use crate::{
    i18n::tr,
    monitors::{self, Monitor, Snapshot},
    screens,
};
use eframe::egui::*;
use std::time::Duration;

fn hz(rate: u32) -> String {
    let value = format!("{:.3}", rate as f64 / 1000.);
    format!(
        "{} {}",
        value.trim_end_matches('0').trim_end_matches('.'),
        tr("Hz")
    )
}

#[derive(Default)]
pub struct DisplayPanel {
    client: screens::Client,
    snapshot: Option<Snapshot>,
    selected: usize,
    drag_origin: Option<(usize, Pos2)>,
    draft: Option<Vec<Monitor>>,
    message: String,
    last_generation: u64,
}

impl DisplayPanel {
    /// Returns true when the native display page is active. Docker keeps the
    /// old single-resolution page and never enters this panel.
    pub fn show(&mut self, ui: &mut Ui) -> bool {
        if std::env::var("VETRUNE_NATIVE_DISPLAYS").as_deref() != Ok("1") {
            return false;
        }
        if let Some(snapshot) = self.client.poll(ui.ctx()).cloned() {
            self.receive(snapshot);
        }
        if self.snapshot.is_none() {
            ui.heading(tr("Displays"));
            ui.label(tr("Detecting connected displays…"));
            ui.ctx().request_repaint_after(Duration::from_millis(250));
            return true;
        }
        self.render(ui);
        true
    }

    fn receive(&mut self, snapshot: Snapshot) {
        let older_generation = snapshot.generation < self.last_generation;
        if older_generation && snapshot.error.is_empty() {
            return;
        }
        self.last_generation = self.last_generation.max(snapshot.generation);
        if snapshot.error.is_empty() {
            self.message.clear();
        } else {
            self.message = match snapshot.error.as_str() {
                "stale" => tr("Display state changed. Review the new arrangement.").to_owned(),
                "failed" | "invalid" => tr("Could not apply display changes.").to_owned(),
                "save" => tr("Could not save display arrangement.").to_owned(),
                "busy" => tr("The display service is busy.").to_owned(),
                "reverted" => tr("Display changes reverted.").to_owned(),
                "disconnected" => tr("A display was disconnected.").to_owned(),
                _ => snapshot.error.clone(),
            };
        }
        let generation_changed = !older_generation
            && self
                .snapshot
                .as_ref()
                .is_none_or(|current| current.generation != snapshot.generation);
        if older_generation {
            return;
        }
        if self.draft.is_none() || generation_changed {
            self.drag_origin = None;
            let selected = self.monitors().get(self.selected).map(|m| &m.name);
            self.selected = snapshot
                .outputs
                .iter()
                .position(|m| Some(&m.name) == selected)
                .unwrap_or(0);
            self.draft = Some(snapshot.outputs.clone());
        }
        self.snapshot = Some(snapshot);
    }

    fn monitors(&self) -> &[Monitor] {
        self.draft
            .as_deref()
            .or_else(|| self.snapshot.as_ref().map(|s| s.outputs.as_slice()))
            .unwrap_or(&[])
    }

    fn monitors_mut(&mut self) -> Option<&mut Vec<Monitor>> {
        self.draft.as_mut()
    }

    fn render(&mut self, ui: &mut Ui) {
        let Some(snapshot) = self.snapshot.clone() else {
            return;
        };
        if snapshot.remaining > 0 {
            self.actions(ui, &snapshot);
            ui.separator();
        }
        ScrollArea::vertical()
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add_enabled_ui(snapshot.remaining == 0, |ui| {
                    ui.vertical(|ui| {
                        ui.strong(tr("Arrange Displays"));
                        ui.label(
                            RichText::new(tr("Drag displays to arrange them"))
                                .small()
                                .weak(),
                        );
                        ui.add_space(7.);
                        self.arrangement(ui);
                        ui.add_space(10.);
                        self.mode_controls(ui);
                    });
                });
                if snapshot.remaining == 0 {
                    ui.add_space(10.);
                    self.actions(ui, &snapshot);
                }
            });
    }

    fn arrangement(&mut self, ui: &mut Ui) {
        let (rect, _) = ui.allocate_exact_size(
            vec2(
                ui.available_width(),
                (ui.available_height() * 0.44).clamp(120., 255.),
            ),
            Sense::hover(),
        );
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 12., Color32::from_rgb(219, 228, 242));
        painter.rect_stroke(
            rect,
            12.,
            Stroke::new(1_f32, Color32::from_white_alpha(210)),
            StrokeKind::Inside,
        );
        let min_x = self.monitors().iter().map(|m| m.x).min().unwrap_or(0) as f32;
        let min_y = self.monitors().iter().map(|m| m.y).min().unwrap_or(0) as f32;
        let max_x = self
            .monitors()
            .iter()
            .map(|m| m.x + m.mode.width as i32)
            .max()
            .unwrap_or(1920) as f32;
        let max_y = self
            .monitors()
            .iter()
            .map(|m| m.y + m.mode.height as i32)
            .max()
            .unwrap_or(1080) as f32;
        let scale = ((rect.width() - 32.) / (max_x - min_x).max(1.))
            .min((rect.height() - 30.) / (max_y - min_y).max(1.))
            .clamp(0.001, 0.28);
        let offset =
            rect.center() - vec2((max_x + min_x) * scale / 2., (max_y + min_y) * scale / 2.);
        let mut order: Vec<_> = (0..self.monitors().len()).collect();
        order.sort_by_key(|i| self.drag_origin.is_some_and(|(n, _)| n == *i));
        let mut release = None;
        for index in order {
            let monitor = &self.monitors()[index];
            let top_left = offset + vec2(monitor.x as f32, monitor.y as f32) * scale;
            let tile_rect = Rect::from_min_size(
                top_left,
                vec2(monitor.mode.width as f32, monitor.mode.height as f32) * scale,
            );
            let name = monitor.name.clone();
            let id = ui.make_persistent_id(("display-tile", index));
            let response = ui.interact(tile_rect, id, Sense::click_and_drag());
            if response.clicked() {
                self.selected = index;
            }
            if response.drag_started() {
                self.selected = index;
                self.drag_origin = ui
                    .input(|i| i.pointer.press_origin())
                    .map(|pos| (index, pos));
            }
            let delta = self
                .drag_origin
                .filter(|(moved, _)| *moved == index)
                .and_then(|(_, start)| ui.input(|i| i.pointer.latest_pos()).map(|p| p - start))
                .unwrap_or_default();
            let tile_rect = tile_rect.translate(delta).shrink(1.5);
            if response.drag_stopped() {
                release = Some((index, delta / scale));
                self.drag_origin = None;
            }
            let active = self.selected == index;
            painter.rect_filled(
                tile_rect,
                8.,
                if active {
                    crate::theme::accent()
                } else {
                    Color32::from_rgb(86, 104, 135)
                },
            );
            painter.rect_stroke(
                tile_rect,
                8.,
                Stroke::new(
                    2_f32,
                    if active {
                        Color32::WHITE
                    } else {
                        Color32::from_white_alpha(90)
                    },
                ),
                StrokeKind::Inside,
            );
            let painter = painter.with_clip_rect(rect.intersect(tile_rect));
            if index == 0 {
                painter.rect_filled(
                    Rect::from_min_size(tile_rect.min, vec2(tile_rect.width(), 5.)),
                    3.,
                    Color32::WHITE,
                );
            }
            painter.text(
                tile_rect.center(),
                Align2::CENTER_CENTER,
                &name,
                FontId::proportional(12.),
                Color32::WHITE,
            );
            if index == 0 && tile_rect.height() > 52. && tile_rect.width() > 70. {
                painter.text(
                    tile_rect.left_top() + vec2(7., 6.),
                    Align2::LEFT_TOP,
                    tr("Main"),
                    FontId::proportional(9.),
                    Color32::WHITE,
                );
            }
        }
        if let Some((index, delta)) = release
            && let Some(layout) = self.monitors_mut()
        {
            layout[index].x += delta.x.round() as i32;
            layout[index].y += delta.y.round() as i32;
            monitors::arrange(layout, index);
            ui.ctx().request_repaint();
        }
    }

    fn mode_controls(&mut self, ui: &mut Ui) {
        let Some(monitor) = self.monitors().get(self.selected).cloned() else {
            return;
        };
        ui.horizontal_wrapped(|ui| {
            ui.strong(&monitor.name);
            ui.label(
                RichText::new(tr("Connected"))
                    .small()
                    .color(Color32::from_rgb(32, 150, 80)),
            );
            if let Some(snapshot) = &self.snapshot {
                // A draft can change the primary monitor and reorder outputs.
                if let Some((_, rate)) = snapshot
                    .outputs
                    .iter()
                    .zip(&snapshot.active_refresh)
                    .find(|(output, _)| output.name == monitor.name)
                {
                    ui.weak(format!("{} · {}", tr("Active refresh rate"), hz(*rate)));
                }
            }
        });
        ui.add_space(8.);
        let selected_index = self.selected;
        Grid::new("display-controls")
            .num_columns(2)
            .spacing([12., 9.])
            .show(ui, |ui| {
                ui.label(tr("Resolution"));
                let selected = format!("{} × {}", monitor.mode.width, monitor.mode.height);
                ComboBox::from_id_salt(("mode", selected_index))
                    .selected_text(selected)
                    .show_ui(ui, |ui| {
                        let mut resolutions = Vec::new();
                        for mode in &monitor.modes {
                            let dimensions = (mode.width, mode.height);
                            if !resolutions.contains(&dimensions) {
                                resolutions.push(dimensions);
                            }
                        }
                        for (width, height) in resolutions {
                            if ui
                                .selectable_label(
                                    monitor.mode.width == width && monitor.mode.height == height,
                                    format!("{} × {}", width, height),
                                )
                                .clicked()
                            {
                                let mode = monitor
                                    .modes
                                    .iter()
                                    .filter(|m| m.width == width && m.height == height)
                                    .min_by_key(|m| m.refresh.abs_diff(monitor.mode.refresh))
                                    .copied();
                                if let (Some(mode), Some(layout)) = (mode, self.monitors_mut()) {
                                    layout[selected_index].mode = mode;
                                    monitors::arrange(layout, usize::MAX);
                                }
                            }
                        }
                    });
                ui.end_row();
                ui.label(tr("Refresh rate"));
                ComboBox::from_id_salt(("refresh", selected_index))
                    .selected_text(hz(monitor.mode.refresh))
                    .show_ui(ui, |ui| {
                        let mut rates: Vec<_> = monitor
                            .modes
                            .iter()
                            .filter(|m| {
                                m.width == monitor.mode.width && m.height == monitor.mode.height
                            })
                            .map(|m| m.refresh)
                            .collect();
                        rates.sort_unstable();
                        rates.dedup();
                        for rate in rates {
                            if ui
                                .selectable_label(monitor.mode.refresh == rate, hz(rate))
                                .clicked()
                            {
                                if let Some(current) =
                                    self.monitors_mut().and_then(|m| m.get_mut(selected_index))
                                {
                                    current.mode.refresh = rate;
                                }
                            }
                        }
                    });
                ui.end_row();
                ui.label(tr("Primary display"));
                if ui
                    .button(if self.selected == 0 {
                        tr("Main display")
                    } else {
                        tr("Set as main display")
                    })
                    .clicked()
                {
                    let selected = self.selected;
                    if let Some(monitors) = self.monitors_mut() {
                        monitors::primary(monitors, selected);
                    }
                    self.selected = 0;
                }
                ui.end_row();
            });
    }

    fn actions(&mut self, ui: &mut Ui, snapshot: &Snapshot) {
        ui.horizontal_wrapped(|ui| {
            if snapshot.remaining > 0 {
                ui.strong(format!(
                    "{} {} {}",
                    tr("Reverting in"),
                    snapshot.remaining,
                    tr("sec")
                ));
                if ui.button(tr("Keep Changes")).clicked() {
                    self.client.confirm(snapshot.generation);
                }
                if ui.button(tr("Revert")).clicked() {
                    self.client.revert(snapshot.generation);
                }
            } else {
                if ui.button(tr("Reset arrangement")).clicked()
                    && let Some(layout) = self.monitors_mut()
                {
                    let mut x = 0;
                    for m in layout {
                        m.x = x;
                        m.y = 0;
                        x += m.mode.width as i32;
                    }
                }
                let changed =
                    self.monitors() != snapshot.outputs && monitors::valid(self.monitors());
                if ui
                    .add_enabled(
                        changed,
                        Button::new(tr("Apply")).fill(crate::theme::accent()),
                    )
                    .clicked()
                {
                    self.client
                        .apply(snapshot.generation, self.monitors().to_vec());
                }
            }
        });
        if !self.message.is_empty() {
            ui.add_space(7.);
            ui.label(RichText::new(&self.message).small().weak());
        }
    }
}
