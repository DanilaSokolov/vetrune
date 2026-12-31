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

fn refresh_rates(output: &Monitor) -> Vec<u32> {
    let mut rates: Vec<_> = output
        .modes
        .iter()
        .filter(|mode| mode.width == output.mode.width && mode.height == output.mode.height)
        .map(|mode| mode.refresh)
        .collect();
    rates.sort_unstable();
    rates.dedup();
    rates
}

#[derive(Default)]
pub struct DisplayPanel {
    pub(super) scale_control: super::scale_control::ScaleControl,
    profiles: super::profiles::Profiles,
    client: screens::Client,
    snapshot: Option<Snapshot>,
    selected: usize,
    drag_origin: Option<(usize, Pos2)>,
    draft: Option<Vec<Monitor>>,
    message: String,
    last_generation: u64,
}

impl DisplayPanel {
    /// Only poll while the popup is open. Use the same transaction and
    /// confirmation path as Settings, including a preview started elsewhere.
    pub(crate) fn quick(&mut self, ui: &mut Ui) {
        if std::env::var("VETRUNE_NATIVE_DISPLAYS").as_deref() == Ok("1") {
            if let Some(snapshot) = self.client.poll(ui.ctx()).cloned() {
                self.receive(snapshot);
            }
            if let Some(snap) = self.snapshot.clone() {
                if snap.remaining > 0 || snap.presenting {
                    self.actions(ui, &snap);
                    return;
                }
                if !self.message.is_empty() {
                    ui.weak(&self.message);
                }
                self.profiles.show(ui, &snap, &mut self.client, false);
                for (index, output) in snap.outputs.iter().enumerate() {
                    let source = if output.mirror {
                        &snap.outputs[0]
                    } else {
                        output
                    };
                    let scale = source.scale_milli.unwrap_or_else(|| {
                        (super::pixels::automatic(source.mode.width, source.mode.height) * 1000.)
                            .round() as u32
                    });
                    let active = snap
                        .active_refresh
                        .get(index)
                        .copied()
                        .unwrap_or(output.mode.refresh);
                    ui.horizontal_wrapped(|ui| {
                        ui.strong(&output.name);
                        ui.weak(format!(
                            "{} · {}",
                            super::scale_control::format_tenths(scale),
                            hz(active)
                        ));
                        if snap.active_vrr.get(index) == Some(&true) {
                            ui.weak("VRR");
                        }
                    });
                    let rates = refresh_rates(output);
                    if rates.len() > 1 {
                        ui.horizontal_wrapped(|ui| {
                            for rate in rates {
                                let selected = output.mode.refresh == rate;
                                if ui.selectable_label(selected, hz(rate)).clicked() && !selected {
                                    let mut layout = monitors::compact(&snap.outputs);
                                    layout[index].mode.refresh = rate;
                                    self.client.apply(snap.generation, layout);
                                }
                            }
                        });
                    }
                    if active != output.mode.refresh {
                        ui.weak(tr("display.power_rate"));
                    }
                }
            } else {
                ui.weak(tr("Detecting connected displays…"));
            }
        }
        self.scale_control.x11_mode(ui);
    }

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
                        if snapshot.remaining == 0 && !snapshot.presenting {
                            let clean = self.monitors() == snapshot.outputs
                                && self.scale_control.valid_draft();
                            ui.add_enabled_ui(clean, |ui| {
                                self.profiles.show(ui, &snapshot, &mut self.client, true);
                            });
                            ui.separator();
                        }
                        let selected = self.selected;
                        // Scale is part of the mutable display draft. Clone the
                        // primary only for the mirrored read-only presentation;
                        // never overwrite a mirror's own saved scale.
                        let primary = self.monitors().iter().find(|m| !m.mirror).cloned();
                        let scale_control = &mut self.scale_control;
                        if let Some(layout) = self.draft.as_mut()
                            && let Some(monitor) = layout.get_mut(selected)
                        {
                            scale_control.show_monitor(ui, monitor, primary.as_ref());
                            scale_control.x11_mode(ui);
                            ui.separator();
                        }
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
        let monitors = self.monitors().to_vec();
        let mirrors = monitors.iter().filter(|m| m.mirror).count();
        if mirrors > 0 {
            // Mirrors have no independent rectangle. Keep every physical
            // connector selectable even when several share the same image.
            ui.horizontal_wrapped(|ui| {
                for (index, monitor) in monitors.iter().enumerate() {
                    let label = if monitor.mirror {
                        format!("{} · {}", monitor.name, tr("Mirror"))
                    } else {
                        monitor.name.clone()
                    };
                    ui.selectable_value(&mut self.selected, index, label);
                }
            });
        }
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
        let physical: Vec<_> = monitors.iter().filter(|m| !m.mirror).collect();
        let min_x = physical.iter().map(|m| m.x).min().unwrap_or(0) as f32;
        let min_y = physical.iter().map(|m| m.y).min().unwrap_or(0) as f32;
        let max_x = physical
            .iter()
            .map(|m| m.x + m.mode.width as i32)
            .max()
            .unwrap_or(1920) as f32;
        let max_y = physical
            .iter()
            .map(|m| m.y + m.mode.height as i32)
            .max()
            .unwrap_or(1080) as f32;
        let scale = ((rect.width() - 32.) / (max_x - min_x).max(1.))
            .min((rect.height() - 30.) / (max_y - min_y).max(1.))
            .clamp(0.001, 0.28);
        let offset =
            rect.center() - vec2((max_x + min_x) * scale / 2., (max_y + min_y) * scale / 2.);
        let mut order: Vec<_> = (0..monitors.len())
            .filter(|i| !monitors[*i].mirror)
            .collect();
        if let Some((dragged, _)) = self.drag_origin {
            if let Some(position) = order.iter().position(|index| *index == dragged) {
                let dragged = order.remove(position);
                order.push(dragged);
            }
        }
        let mut release = None;
        for index in order {
            let monitor = &monitors[index];
            let tile_rect = Rect::from_min_size(
                offset + vec2(monitor.x as f32, monitor.y as f32) * scale,
                vec2(monitor.mode.width as f32, monitor.mode.height as f32) * scale,
            );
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
            let active = self.selected == index
                || (index == 0 && monitors.get(self.selected).is_some_and(|m| m.mirror));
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
                if index == 0 && mirrors > 0 {
                    format!("{} +{}", monitor.name, mirrors)
                } else {
                    monitor.name.clone()
                },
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
            if layout[index].mirror {
                return;
            }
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
                if let Some((output, rate)) = snapshot
                    .outputs
                    .iter()
                    .zip(&snapshot.active_refresh)
                    .find(|(output, _)| output.name == monitor.name)
                {
                    ui.weak(format!("{} · {}", tr("Active refresh rate"), hz(*rate)));
                    if output.mode.refresh != *rate {
                        ui.weak(tr("display.power_rate"));
                    }
                }
            }
            let gpu = if monitor.gpu.is_empty() {
                tr("Unavailable")
            } else {
                &monitor.gpu
            };
            ui.weak(format!("{} · {}", tr("GPU"), gpu));
        });
        ui.add_space(8.);
        let selected_index = self.selected;
        Grid::new("display-controls")
            .num_columns(2)
            .spacing([12., 9.])
            .show(ui, |ui| {
                ui.label(tr("Resolution"));
                let dimensions = format!("{} × {}", monitor.mode.width, monitor.mode.height);
                let selected = if monitor.automatic {
                    format!("{} · {dimensions}", tr("Automatic"))
                } else {
                    dimensions
                };
                ComboBox::from_id_salt(("mode", selected_index))
                    .selected_text(selected)
                    .show_ui(ui, |ui| {
                        if let Some(mode) = monitor.recommended
                            && ui
                                .selectable_label(
                                    monitor.automatic,
                                    format!(
                                        "{} · {} × {}",
                                        tr("Automatic"),
                                        mode.width,
                                        mode.height
                                    ),
                                )
                                .clicked()
                            && let Some(layout) = self.monitors_mut()
                        {
                            layout[selected_index].automatic = true;
                            layout[selected_index].mode = mode;
                            monitors::arrange(layout, usize::MAX);
                        }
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
                                    !monitor.automatic
                                        && monitor.mode.width == width
                                        && monitor.mode.height == height,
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
                                    layout[selected_index].automatic = false;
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
                        for rate in refresh_rates(&monitor) {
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
                if monitor.mirror {
                    ui.weak(tr("Mirrored display"));
                } else if ui
                    .add(vetrune_ui::action(if self.selected == 0 {
                        tr("Main display")
                    } else {
                        tr("Set as main display")
                    }))
                    .clicked()
                {
                    let selected = self.selected;
                    if selected != 0 {
                        if let Some(monitors) = self.monitors_mut() {
                            monitors::primary(monitors, selected);
                        }
                        self.selected = 0;
                    }
                }
                ui.end_row();
            });
        ui.add_space(8.);
        let selected_index = self.selected;
        let mut mirror = monitor.mirror;
        let mirror_changed = ui
            .add_enabled_ui(selected_index != 0, |ui| {
                crate::theme::palette().toggle(ui, 1., tr("Mirror main display"), &mut mirror)
            })
            .inner
            .changed();
        if mirror_changed {
            if let Some(monitors) = self.monitors_mut() {
                if let Some(current) = monitors.get_mut(selected_index) {
                    current.mirror = mirror;
                    current.x = 0;
                    current.y = 0;
                    if mirror {
                        current.vrr = false;
                    }
                }
                monitors::arrange(monitors, selected_index);
            }
        }
        ui.add_space(5.);
        if monitor.vrr_capable {
            let mut vrr = monitor.vrr && !mirror;
            let vrr_changed = ui
                .add_enabled_ui(!mirror, |ui| {
                    crate::theme::palette().toggle(ui, 1., tr("Variable refresh rate"), &mut vrr)
                })
                .inner
                .changed();
            if vrr_changed
                && let Some(current) = self.monitors_mut().and_then(|m| m.get_mut(selected_index))
            {
                current.vrr = vrr;
            }
            if mirror {
                ui.small(tr("VRR is unavailable while mirroring"));
            } else if vrr
                && let Some(snapshot) = &self.snapshot
                && let Some((_, active)) = snapshot
                    .outputs
                    .iter()
                    .zip(&snapshot.active_vrr)
                    .find(|(m, _)| m.name == monitor.name && m.vrr)
            {
                ui.small(if *active {
                    tr("VRR enabled by driver")
                } else {
                    tr("Driver kept fixed refresh")
                });
            }
        } else {
            ui.weak(tr("Variable refresh unavailable"));
        }
    }

    fn actions(&mut self, ui: &mut Ui, snapshot: &Snapshot) {
        ui.horizontal_wrapped(|ui| {
            if snapshot.presenting {
                ui.strong(tr("projector.active"));
                if ui.add(vetrune_ui::action(tr("projector.stop"))).clicked() {
                    self.client.revert(snapshot.generation);
                }
            } else if snapshot.remaining > 0 {
                ui.strong(format!(
                    "{} {} {}",
                    tr("Reverting in"),
                    snapshot.remaining,
                    tr("sec")
                ));
                if ui
                    .add(crate::theme::palette().primary_action(tr("Keep Changes")))
                    .clicked()
                {
                    self.client.confirm(snapshot.generation);
                }
                if ui.add(vetrune_ui::action(tr("Revert"))).clicked() {
                    self.client.revert(snapshot.generation);
                }
            } else {
                if ui
                    .add(vetrune_ui::action(tr("Reset arrangement")))
                    .clicked()
                    && let Some(layout) = self.monitors_mut()
                {
                    let mut x = 0;
                    for m in layout {
                        if m.mirror {
                            m.x = 0;
                            m.y = 0;
                        } else {
                            m.x = x;
                            m.y = 0;
                            x += m.mode.width as i32;
                        }
                    }
                }
                let changed = self.scale_control.valid_draft()
                    && self.monitors() != snapshot.outputs
                    && monitors::valid(self.monitors());
                if ui
                    .add_enabled(changed, crate::theme::palette().primary_action(tr("Apply")))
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
