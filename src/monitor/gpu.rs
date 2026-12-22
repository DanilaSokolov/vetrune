//! GPU cards and bounded load histories for the System Monitor.
//!
//! Values are supplied by the shared graphics backend. This module never
//! derives utilization, memory, temperature, or clock values itself: absent
//! backend values stay absent in both the summary and the graph.
use super::{HISTORY, MUTED, bytes, rgb, text, theme, tr};
use crate::graphics::Gpu;
use eframe::egui::*;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

struct Series {
    samples: VecDeque<Option<f64>>,
}

#[derive(Default)]
pub(super) struct View {
    current: Option<Vec<Gpu>>,
    series: BTreeMap<String, Series>,
}

impl View {
    pub(super) fn clear(&mut self) {
        self.current = None;
        self.series.clear();
    }

    pub(super) fn sample(&mut self, gpus: Vec<Gpu>) {
        let ids = gpus
            .iter()
            .map(|gpu| gpu.id.clone())
            .collect::<BTreeSet<_>>();
        self.series.retain(|id, _| ids.contains(id));
        for gpu in &gpus {
            let line = self.series.entry(gpu.id.clone()).or_insert_with(|| Series {
                samples: VecDeque::with_capacity(HISTORY),
            });
            if line.samples.len() == HISTORY {
                line.samples.pop_front();
            }
            // Preserve a missing busy value as a gap in the graph.
            line.samples.push_back(gpu.busy_percent);
        }
        self.current = Some(gpus);
    }

    pub(super) fn show(&self, ui: &mut Ui, area: Rect) {
        let Some(gpus) = &self.current else {
            text(
                ui.painter(),
                area.center(),
                Align2::CENTER_CENTER,
                tr("Sampling GPU data…"),
                15.,
                rgb(MUTED),
            );
            return;
        };
        if gpus.is_empty() {
            text(
                ui.painter(),
                area.center(),
                Align2::CENTER_CENTER,
                tr("No GPUs detected"),
                15.,
                rgb(MUTED),
            );
            return;
        }

        let columns = if gpus.len() > 1 && area.width() >= 970. {
            2usize
        } else {
            1usize
        };
        let gap = 14.;
        let width =
            ((area.width() - gap * (columns.saturating_sub(1) as f32)) / columns as f32).max(1.);
        let height = if gpus.len() == 1 {
            (area.height() - 8.).max(234.)
        } else {
            234.
        };
        ScrollArea::vertical()
            .id_salt("gpu-cards")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for row in 0..gpus.len().div_ceil(columns) {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        for column in 0..columns {
                            let index = row * columns + column;
                            if let Some(gpu) = gpus.get(index) {
                                let (rect, _) =
                                    ui.allocate_exact_size(vec2(width, height), Sense::hover());
                                card(ui.painter(), rect, gpu, self.series.get(&gpu.id));
                            } else {
                                ui.allocate_space(vec2(width, height));
                            }
                        }
                    });
                    ui.add_space(gap);
                }
            });
    }
}

fn card(p: &Painter, card: Rect, gpu: &Gpu, series: Option<&Series>) {
    p.rect_filled(
        card.translate(vec2(0., 2.)),
        18,
        Color32::from_black_alpha(9),
    );
    p.rect_filled(card, 18, Color32::from_white_alpha(233));

    let start = card.min + vec2(20., 23.);
    let name = if gpu.name.trim().is_empty() {
        tr("GPU")
    } else {
        gpu.name.as_str()
    };
    let host = gpu.id == "macOS";
    let mut job = eframe::egui::text::LayoutJob::simple_singleline(
        name.to_owned(),
        FontId::proportional(16.),
        rgb(super::INK),
    );
    job.wrap = eframe::egui::text::TextWrapping::truncate_at_width((card.width() - 222.).max(100.));
    let label = p.layout_job(job);
    p.galley(
        start - vec2(0., label.size().y / 2.),
        label,
        rgb(super::INK),
    );
    let driver = gpu
        .driver
        .as_deref()
        .filter(|driver| !driver.is_empty())
        .unwrap_or_else(|| tr("Unavailable"));
    let mut details = if host {
        vec!["macOS".to_owned()]
    } else {
        vec![format!("{}  {driver}", tr("Driver"))]
    };
    if gpu.suspended {
        details.push(tr("Suspended").to_owned());
    }
    if !details.is_empty() {
        text(
            p,
            card.right_top() - vec2(20., -23.),
            Align2::RIGHT_CENTER,
            details.join(" · "),
            12.,
            rgb(MUTED),
        );
    }

    let load = gpu
        .busy_percent
        .map(|value| format!("{value:.1}%"))
        .unwrap_or_else(|| tr("Unavailable").to_owned());
    text(
        p,
        start + vec2(0., 35.),
        Align2::LEFT_CENTER,
        tr("GPU load"),
        12.,
        rgb(MUTED),
    );
    text(
        p,
        start + vec2(0., 57.),
        Align2::LEFT_CENTER,
        load,
        23.,
        theme::accent(),
    );

    let memory = match (gpu.used_bytes, gpu.total_bytes) {
        (Some(used), Some(total)) => format!("{} / {}", bytes(used as f64), bytes(total as f64)),
        (Some(used), None) => bytes(used as f64),
        (None, Some(total)) => format!("{} / {}", tr("Unavailable"), bytes(total as f64)),
        (None, None) => tr("Unavailable").to_owned(),
    };
    text(
        p,
        card.right_top() - vec2(20., -57.),
        Align2::RIGHT_CENTER,
        format!(
            "{}  {memory}",
            tr(if host {
                "GPU system memory in use"
            } else {
                "GPU memory"
            })
        ),
        12.,
        rgb(MUTED),
    );

    let mut stats = Vec::new();
    if host {
        stats.push(tr("Physical host").to_owned());
        if let Some(cores) = gpu.host_cores {
            stats.push(format!("{}  {cores}", tr("GPU cores")));
        }
    } else {
        stats.push(format!(
            "{}  {}",
            tr("Temperature"),
            gpu.temp_c
                .map(|value| format!("{value:.1} °C"))
                .unwrap_or_else(|| tr("Unavailable").to_owned())
        ));
        stats.push(format!(
            "{}  {}",
            tr("Clock"),
            gpu.clock_mhz
                .map(|value| format!("{value:.0} MHz"))
                .unwrap_or_else(|| tr("Unavailable").to_owned())
        ));
    }
    text(
        p,
        card.right_top() + vec2(-20., 80.),
        Align2::RIGHT_CENTER,
        stats.join("   ·   "),
        12.,
        rgb(MUTED),
    );

    let graph = Rect::from_min_max(card.min + vec2(21., 106.), card.max - vec2(62., 31.));
    for (ratio, label) in [(0., "100%"), (0.5, "50%"), (1., "0%")] {
        text(
            p,
            pos2(graph.right() + 10., graph.top() + graph.height() * ratio),
            Align2::LEFT_CENTER,
            label,
            11.,
            rgb(MUTED),
        );
    }
    text(
        p,
        graph.left_bottom() + vec2(0., 15.),
        Align2::LEFT_CENTER,
        tr("Last 60 seconds"),
        11.,
        rgb(MUTED),
    );
    for row in 0..=4 {
        p.hline(
            graph.x_range(),
            graph.top() + graph.height() * row as f32 / 4.,
            Stroke::new(1_f32, rgb(0xe7edf5)),
        );
    }
    let Some(series) = series.filter(|s| s.samples.iter().any(Option::is_some)) else {
        text(
            p,
            graph.center(),
            Align2::CENTER_CENTER,
            tr("GPU data unavailable"),
            12.,
            rgb(MUTED),
        );
        return;
    };
    let mut previous = None;
    for (n, point) in series.samples.iter().rev().enumerate() {
        let Some(load) = point else {
            previous = None;
            continue;
        };
        let current = graph.right_bottom()
            - vec2(
                graph.width() * n as f32 / (HISTORY - 1) as f32,
                graph.height() * (load / 100.).clamp(0., 1.) as f32,
            );
        if let Some(last) = previous {
            p.line_segment([last, current], Stroke::new(2_f32, theme::accent()));
        }
        if n == 0 {
            p.circle_filled(current, 3.2, theme::accent());
        }
        previous = Some(current);
    }
}
