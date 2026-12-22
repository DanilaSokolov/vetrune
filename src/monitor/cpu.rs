//! Keep independent, bounded histories keyed by the kernel's CPU numbers.
use super::{HISTORY, INK, MUTED, Snapshot, rgb, text, theme, tr};
use crate::preferences;
use eframe::egui::*;
use std::collections::{BTreeMap, VecDeque};

pub(super) struct CpuView {
    logical: bool,
    expanded: bool,
    series: BTreeMap<u32, VecDeque<Option<f32>>>,
    save_error: bool,
}
impl Default for CpuView {
    fn default() -> Self {
        Self {
            logical: std::fs::read_to_string(preferences::path("monitor-cpu"))
                .is_ok_and(|s| s.trim() == "logical"),
            expanded: false,
            series: BTreeMap::new(),
            save_error: false,
        }
    }
}

impl CpuView {
    pub(super) fn expanded(&self) -> bool {
        self.expanded
    }
    pub(super) fn clear(&mut self) {
        self.series.clear();
    }
    pub(super) fn sample(&mut self, s: &Snapshot) {
        let mut old = std::mem::take(&mut self.series);
        for &(id, val) in &s.logical {
            let mut line = old.remove(&id).unwrap_or_default();
            if line.len() == HISTORY {
                line.pop_front();
            }
            line.push_back(val);
            self.series.insert(id, line);
        }
    }
    fn menu(&mut self, ui: &mut Ui) {
        ui.set_min_width(198.);
        ui.label(RichText::new(tr("CPU graph")).small().color(rgb(MUTED)));
        ui.separator();
        for (mode, key) in [(false, "Overall utilization"), (true, "Logical processors")] {
            if ui.radio(self.logical == mode, tr(key)).clicked() {
                self.logical = mode;
                self.save_error =
                    preferences::write("monitor-cpu", if mode { b"logical" } else { b"overall" })
                        .is_err();
                ui.close();
            }
        }
        ui.separator();
        if ui
            .button(tr(if self.expanded {
                "Show all resources"
            } else {
                "Expand CPU graph"
            }))
            .clicked()
        {
            self.expanded = !self.expanded;
            ui.close();
        }
    }
    /// Returns true when we painted the grid in place of the aggregate graph.
    pub(super) fn show(&mut self, ui: &mut Ui, card: Rect, s: &Snapshot) -> bool {
        let center = card.right_top() + vec2(-31., 23.);
        let scope = if self.logical && s.container {
            "Linux VM CPUs"
        } else if self.logical {
            "Logical processors"
        } else {
            "Processor"
        };
        text(
            ui.painter(),
            card.min + vec2(20., 23.),
            Align2::LEFT_CENTER,
            tr(scope),
            16.,
            rgb(MUTED),
        );
        if self.logical {
            text(
                ui.painter(),
                center - vec2(26., 0.),
                Align2::RIGHT_CENTER,
                self.series.len(),
                14.,
                theme::accent(),
            );
        }
        // The scroll area can capture clicks in the logical-CPU grid. Observe
        // a secondary click on the whole card, respecting other UI layers.
        let hit = ui.interact(card, ui.id().with("cpu-card"), Sense::hover());
        let open = ui.rect_contains_pointer(card) && ui.input(|i| i.pointer.secondary_clicked());
        Popup::context_menu(&hit)
            .frame(vetrune_ui::frames::menu())
            .open_memory(open.then_some(SetOpenCommand::Bool(true)))
            .show(|ui| self.menu(ui));
        let button = ui
            .interact(
                Rect::from_center_size(center, vec2(36., 27.)),
                ui.id().with("cpu-options"),
                Sense::click(),
            )
            .on_hover_cursor(CursorIcon::PointingHand);
        ui.painter().rect_filled(
            button.rect,
            14,
            if button.hovered() {
                rgb(0xdce7fa)
            } else {
                rgb(0xeff3fa)
            },
        );
        for x in [-6., 0., 6.] {
            ui.painter()
                .circle_filled(center + vec2(x, 0.), 1.6, theme::accent());
        }
        Popup::menu(&button)
            .frame(vetrune_ui::frames::menu())
            .show(|ui| self.menu(ui));
        if self.save_error {
            text(
                ui.painter(),
                card.center_bottom() - vec2(0., 9.),
                Align2::CENTER_CENTER,
                tr("Could not save graph mode"),
                11.,
                Color32::DARK_RED,
            );
        }
        if !self.logical {
            return false;
        }
        let bounds = Rect::from_min_max(
            card.min + vec2(14., 44.),
            card.max - vec2(14., if self.save_error { 22. } else { 14. }),
        );
        if self.series.is_empty() {
            text(
                ui.painter(),
                bounds.center(),
                Align2::CENTER_CENTER,
                tr("CPU data unavailable"),
                14.,
                rgb(MUTED),
            );
            return true;
        }
        let count = self.series.len();
        let ideal = (count as f32 * bounds.aspect_ratio() / 1.8).sqrt().round() as usize;
        let columns = ideal
            .clamp(1, count)
            .min(((bounds.width() - 10.) / 80.).floor().max(1.) as usize);
        let rows = count.div_ceil(columns);
        let gap = 5.;
        let height = ((bounds.height() - 1. + gap) / rows as f32 - gap).max(39.);
        ui.scope_builder(UiBuilder::new().max_rect(bounds), |ui| {
            ui.spacing_mut().item_spacing = vec2(gap, gap);
            ScrollArea::vertical()
                .id_salt("logical-cpus")
                .auto_shrink([false, false])
                .show_rows(ui, height, rows, |ui, range| {
                    let width = ((ui.available_width() - 10. + gap) / columns as f32 - gap).max(1.);
                    let mut lines = self.series.iter().skip(range.start * columns);
                    for _ in range {
                        let (_, row) = ui.allocate_space(vec2(ui.available_width(), height));
                        for col in 0..columns {
                            let Some((&id, line)) = lines.next() else {
                                break;
                            };
                            let tile = Rect::from_min_size(
                                row.min + vec2((width + gap) * col as f32, 0.),
                                vec2(width, height),
                            );
                            plot(ui.painter(), tile, id, line);
                        }
                    }
                });
        });
        true
    }
}

fn plot(p: &Painter, tile: Rect, id: u32, line: &VecDeque<Option<f32>>) {
    let accent = theme::accent();
    p.rect_filled(tile, 8, rgb(0xf3f7fd));
    p.rect_stroke(
        tile,
        8,
        Stroke::new(1_f32, accent.gamma_multiply(0.18)),
        StrokeKind::Inside,
    );
    let graph = Rect::from_min_max(tile.min + vec2(5., 19.), tile.max - vec2(5., 5.));
    let percent = line
        .back()
        .copied()
        .flatten()
        .map(|v| format!("{v:.0}%"))
        .unwrap_or_else(|| "—".into());
    let font = if tile.width() < 90. { 11. } else { 12.5 };
    text(
        p,
        tile.min + vec2(6., 10.),
        Align2::LEFT_CENTER,
        format!("{} {id}", tr("CPU")),
        font,
        rgb(MUTED),
    );
    text(
        p,
        tile.right_top() + vec2(-6., 10.),
        Align2::RIGHT_CENTER,
        percent,
        font,
        rgb(INK),
    );
    for j in 1..=3 {
        p.hline(
            graph.x_range(),
            graph.top() + graph.height() * j as f32 / 4.,
            Stroke::new(1_f32, accent.gamma_multiply(0.08)),
        );
    }
    let mut previous = None;
    let mut mesh = Mesh::default();
    let mut strokes = Vec::with_capacity(line.len());
    for (n, point) in line.iter().rev().enumerate() {
        let Some(load) = point else {
            previous = None;
            continue;
        };
        let q = graph.right_bottom()
            - vec2(
                n as f32 * graph.width() / (HISTORY - 1) as f32,
                load.clamp(0., 100.) * graph.height() / 100.,
            );
        let i = mesh.vertices.len() as u32;
        mesh.colored_vertex(q, accent.gamma_multiply(0.33));
        mesh.colored_vertex(pos2(q.x, graph.bottom()), accent.gamma_multiply(0.08));
        if let Some(last) = previous {
            mesh.add_triangle(i - 2, i - 1, i);
            mesh.add_triangle(i - 1, i + 1, i);
            strokes.push(Shape::line_segment(
                [last, q],
                Stroke::new(1.35_f32, accent),
            ));
        }
        if n == 0 {
            p.circle_filled(q, 1.8, accent);
        }
        previous = Some(q);
    }
    if !mesh.indices.is_empty() {
        p.add(Shape::mesh(mesh));
    }
    p.extend(strokes);
}
