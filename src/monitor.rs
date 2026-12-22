//! Live resource history and a searchable process table with confirmed exit actions.
mod actions;
mod cpu;
mod energy;
mod gpu;
mod sample;
mod signal;
use crate::{
    i18n::{self, tr},
    theme::{self, rgb},
};
use eframe::egui::*;
use sample::{Process, Sampler, Snapshot};
use std::{collections::VecDeque, sync::mpsc, time::Duration};

const HISTORY: usize = 60;
const INK: u32 = 0x15243b;
const MUTED: u32 = 0x56667a;
type Rates = [Option<f64>; 6];
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Overview,
    Processes,
    Energy,
    Gpu,
}
enum Update {
    Activity(std::io::Result<Snapshot>),
    Energy(crate::power::Sample, Vec<crate::power::Point>),
    Gpu(Vec<crate::graphics::Gpu>),
}
struct Monitor {
    inbox: mpsc::Receiver<Update>,
    history: VecDeque<Rates>,
    cpu: cpu::CpuView,
    current: Option<Snapshot>,
    error: Option<String>,
    tab: Tab,
    energy: energy::Panel,
    gpu: gpu::View,
    table: Table,
    watch: crate::watch::Watch,
    sampling: mpsc::Sender<Option<Tab>>,
    last_request: Option<Tab>,
}
pub fn run(energy: bool) -> eframe::Result {
    let opts = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_app_id("vetrune-monitor")
            .with_title(tr("System Monitor"))
            .with_inner_size(crate::display::window([890., 584.]))
            .with_min_inner_size(crate::display::minimum([756., 496.]))
            .with_decorations(false)
            .with_transparent(true),
        ..Default::default()
    };
    eframe::run_native(
        "vetrune-monitor",
        opts,
        Box::new(move |cc| {
            crate::theme::init(&cc.egui_ctx);
            let ctx = cc.egui_ctx.clone();
            let (tx, inbox) = mpsc::sync_channel(1);
            let (sampling, requests) = mpsc::channel();
            std::thread::spawn(move || {
                let mut sampler = Sampler::default();
                let mut gpu_sampler = crate::graphics::Sampler::default();
                let mut active = None;
                let mut last_energy = 0;
                loop {
                    let Some(tab) = active else {
                        let Ok(next) = requests.recv() else { break };
                        active = next;
                        continue;
                    };
                    let (result, period) = if tab == Tab::Gpu {
                        (Update::Gpu(gpu_sampler.sample()), 1)
                    } else if tab == Tab::Energy {
                        let sample = crate::power::Sample::read(None);
                        let recent = if sample.unix_seconds.abs_diff(last_energy) > 60 {
                            crate::power::recent()
                        } else {
                            Vec::new()
                        };
                        last_energy = sample.unix_seconds;
                        (Update::Energy(sample, recent), 5)
                    } else {
                        (
                            Update::Activity(sampler.sample_with_processes(tab == Tab::Processes)),
                            1,
                        )
                    };
                    if tx.send(result).is_err() {
                        break;
                    }
                    ctx.request_repaint_after(Duration::from_millis(1));
                    match requests.recv_timeout(Duration::from_secs(period)) {
                        Ok(next) => {
                            if next.is_none() || next == Some(Tab::Energy) {
                                sampler = Sampler::default();
                            }
                            if next != Some(Tab::Gpu) {
                                gpu_sampler = crate::graphics::Sampler::default();
                            }
                            active = next;
                        }
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        Err(mpsc::RecvTimeoutError::Timeout) => (),
                    }
                }
            });
            Ok(Box::new(Monitor {
                inbox,
                history: VecDeque::new(),
                cpu: Default::default(),
                current: None,
                error: None,
                tab: if energy {
                    Tab::Energy
                } else if std::env::args_os().nth(2).is_some_and(|v| v == "--gpu") {
                    Tab::Gpu
                } else {
                    Tab::Overview
                },
                energy: Default::default(),
                gpu: Default::default(),
                table: Table {
                    query: String::new(),
                    column: 4,
                    descending: true,
                    actions: Default::default(),
                },
                watch: Default::default(),
                sampling,
                last_request: None,
            }))
        }),
    )
}

fn text(p: &Painter, point: Pos2, anchor: Align2, s: impl ToString, size: f32, color: Color32) {
    p.text(point, anchor, s, FontId::proportional(size), color);
}
fn bytes(mut n: f64) -> String {
    let mut unit = "B";
    for suffix in ["KiB", "MiB", "GiB", "TiB"] {
        if n < 1024. {
            break;
        }
        n /= 1024.;
        unit = suffix;
    }
    format!("{n:.1} {}", tr(unit))
}
fn speed(n: Option<f64>) -> String {
    n.map(|v| format!("{}{}", bytes(v), tr("/s")))
        .unwrap_or_else(|| "—".into())
}
impl eframe::App for Monitor {
    fn clear_color(&self, _: &Visuals) -> [f32; 4] {
        [0.; 4]
    }
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        let minimized = ctx.input(|input| input.viewport().minimized.unwrap_or(false));
        if i18n::changed(&mut self.watch, ctx, vec![]) {
            i18n::refresh();
        }
        while let Ok(result) = self.inbox.try_recv() {
            match result {
                Update::Energy(sample, stored) => self.energy.update(sample, stored),
                Update::Gpu(gpus) => self.gpu.sample(gpus),
                Update::Activity(Ok(s)) => {
                    self.error = None;
                    let mem = (s.memory_total > 0)
                        .then(|| 100. * s.memory_used as f64 / s.memory_total as f64);
                    if self.history.len() == HISTORY {
                        self.history.pop_front();
                    }
                    self.history.push_back([
                        s.cpu.map(f64::from),
                        mem,
                        s.read_bps,
                        s.write_bps,
                        s.rx_bps,
                        s.tx_bps,
                    ]);
                    self.table.actions.refresh(&s);
                    self.cpu.sample(&s);
                    self.current = Some(s);
                }
                Update::Activity(Err(e)) => {
                    self.current = None;
                    self.error = Some(e.to_string());
                    self.history.clear();
                    self.cpu.clear();
                }
            }
        }
        CentralPanel::default()
            .frame(theme::palette().window().inner_margin(18))
            .show(ctx, |ui| {
                vetrune_ui::window::resizable_frame(ui);
                let r = ui.max_rect();
                let top = r.min + vec2(0., 10.);
                let tabs = Rect::from_center_size(
                    pos2(r.center().x.max(r.left() + 462.), top.y),
                    vec2(413., 34.),
                );
                let drag =
                    Rect::from_min_max(top + vec2(74., -18.), pos2(tabs.left() - 5., top.y + 20.));
                vetrune_ui::window::drag_area(ui, drag, ui.id().with("title"));
                crate::accessibility::window_controls(ui, top + vec2(6., 0.));
                text(
                    ui.painter(),
                    top + vec2(78., 0.),
                    Align2::LEFT_CENTER,
                    tr("System Monitor"),
                    15.,
                    rgb(INK),
                );
                ui.painter().rect_filled(tabs, 17, rgb(0xdfe6ef));
                for (i, (key, kind)) in [
                    ("Overview", Tab::Overview),
                    ("Processes", Tab::Processes),
                    ("Energy", Tab::Energy),
                    ("GPU", Tab::Gpu),
                ]
                .into_iter()
                .enumerate()
                {
                    let tab = Rect::from_min_size(
                        tabs.min + vec2(3. + i as f32 * 102., 3.),
                        vec2(101., 28.),
                    );
                    let resp = ui
                        .interact(tab, ui.id().with(key), Sense::click())
                        .on_hover_cursor(CursorIcon::PointingHand);
                    if resp.clicked() {
                        self.tab = kind;
                    }
                    let selected = self.tab == kind;
                    if selected || resp.hovered() {
                        ui.painter().rect_filled(
                            tab,
                            14,
                            if selected {
                                Color32::WHITE
                            } else {
                                Color32::from_white_alpha(99)
                            },
                        );
                    }
                    text(
                        ui.painter(),
                        tab.center(),
                        Align2::CENTER_CENTER,
                        tr(key),
                        14.,
                        if selected { rgb(INK) } else { rgb(MUTED) },
                    );
                }
                let request = (!minimized).then_some(self.tab);
                if self.last_request != request {
                    if self.last_request.is_none()
                        || matches!(self.last_request, Some(Tab::Energy | Tab::Gpu))
                    {
                        self.history.clear();
                        self.cpu.clear();
                        self.current = None;
                    }
                    if self.last_request == Some(Tab::Gpu) || request == Some(Tab::Gpu) {
                        self.gpu.clear();
                    }
                    self.last_request = request;
                    let _ = self.sampling.send(request);
                }
                let area = Rect::from_min_max(r.min + vec2(0., 49.), r.max - vec2(0., 30.));
                if self.tab == Tab::Energy {
                    if !minimized {
                        self.energy.show(ui, r);
                    }
                    return;
                }
                if self.tab == Tab::Gpu {
                    if !minimized {
                        ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
                            ui.set_clip_rect(area);
                            self.gpu.show(ui, area);
                        });
                    }
                    return;
                }
                let Some(s) = &self.current else {
                    let msg = self
                        .error
                        .as_ref()
                        .map(|e| format!("{} · {e}", tr("System data unavailable")))
                        .unwrap_or_else(|| tr("Sampling system activity…").into());
                    text(
                        ui.painter(),
                        r.center(),
                        Align2::CENTER_CENTER,
                        msg,
                        15.,
                        rgb(MUTED),
                    );
                    return;
                };
                let scope = if s.container {
                    "Container"
                } else {
                    "Linux system"
                };
                let label = ui.painter().text(
                    r.right_top() + vec2(-6., 10.),
                    Align2::RIGHT_CENTER,
                    tr(scope),
                    FontId::proportional(14.),
                    rgb(MUTED),
                );
                ui.painter()
                    .circle_filled(label.left_center() - vec2(11., 0.), 4., rgb(0x19ac70));
                if self.tab == Tab::Processes {
                    self.table.show(ui, area, s);
                } else {
                    overview(ui, area, s, &self.history, &mut self.cpu);
                }
                let foot = format!(
                    "{}  {}     ·     {}  {}",
                    tr("Processes"),
                    s.process_count,
                    tr("CPU capacity"),
                    s.cpus
                );
                text(
                    ui.painter(),
                    r.left_bottom() + vec2(8., -4.),
                    Align2::LEFT_CENTER,
                    foot,
                    13.,
                    rgb(MUTED),
                );
                let status = r.right_bottom() - vec2(8., 4.);
                if self.tab == Tab::Processes {
                    self.table.actions.footer(ui, status);
                    self.table.actions.dialog(ui, s);
                } else {
                    text(
                        ui.painter(),
                        status,
                        Align2::RIGHT_CENTER,
                        tr("Last 60 seconds"),
                        13.,
                        rgb(MUTED),
                    );
                }
            });
    }
}
fn overview(ui: &mut Ui, r: Rect, s: &Snapshot, history: &VecDeque<Rates>, cpu: &mut cpu::CpuView) {
    let p = &ui.painter().clone();
    let expanded = cpu.expanded();
    let size = if expanded {
        r.size()
    } else {
        (r.size() - vec2(14., 14.)) / 2.
    };
    let colors = [
        theme::accent(),
        rgb(0x8154db),
        rgb(0xdb7409),
        rgb(0xbe456e),
        rgb(0x009974),
        rgb(0x2174db),
    ];
    for (i, (label, k)) in [
        ("Processor", 0),
        ("Memory", 1),
        ("Disk activity", 2),
        ("Network", 4),
    ]
    .into_iter()
    .enumerate()
    {
        if expanded && i != 0 {
            break;
        }
        let card = Rect::from_min_size(
            r.min
                + vec2(
                    (i % 2) as f32 * (size.x + 14.),
                    (i / 2) as f32 * (size.y + 14.),
                ),
            size,
        );
        p.rect_filled(
            card.translate(vec2(0., 2.)),
            18,
            Color32::from_black_alpha(9),
        );
        p.rect_filled(card, 18, Color32::from_white_alpha(233));
        let start = card.min + vec2(21., 23.);
        let y = start.y + 36.;
        if i == 0 {
            if cpu.show(ui, card, s) {
                continue;
            }
        } else {
            text(p, start, Align2::LEFT_CENTER, tr(label), 16., rgb(MUTED));
        }
        let graph = Rect::from_min_max(card.min + vec2(20., 87.), card.max - vec2(20., 18.));
        let mut ceiling = 100.;
        if k < 2 {
            let value = if k == 0 {
                s.cpu
                    .map(|n| format!("{n:.1}%"))
                    .unwrap_or_else(|| "—".into())
            } else if s.memory_total > 0 {
                format!(
                    "{} / {}",
                    bytes(s.memory_used as f64),
                    bytes(s.memory_total as f64)
                )
            } else {
                "—".into()
            };
            text(
                p,
                pos2(start.x, y),
                Align2::LEFT_CENTER,
                value,
                26.,
                colors[k],
            );
        } else {
            let keys = if k == 2 {
                ["Read", "Write"]
            } else {
                ["Received", "Sent"]
            };
            ceiling = history
                .iter()
                .flat_map(|a| [a[k], a[k + 1]])
                .flatten()
                .fold(1., f64::max)
                * 1.1;
            for (j, key) in keys.into_iter().enumerate() {
                let x = start.x + j as f32 * size.x * 0.46;
                let val = history.back().and_then(|a| a[k + j]);
                p.circle_filled(pos2(x + 4., y - 11.), 3.5, colors[k + j]);
                text(
                    p,
                    pos2(x + 14., y - 11.),
                    Align2::LEFT_CENTER,
                    tr(key),
                    12.,
                    rgb(MUTED),
                );
                text(
                    p,
                    pos2(x, y + 10.),
                    Align2::LEFT_CENTER,
                    speed(val),
                    18.,
                    rgb(INK),
                );
            }
        }
        for j in 0..=4 {
            let y = graph.top() + graph.height() * j as f32 / 4.;
            p.hline(graph.x_range(), y, Stroke::new(1_f32, rgb(0xe7edf5)));
        }
        for channel in k..=if k < 2 { k } else { k + 1 } {
            let color = colors[channel];
            let mut prev: Option<Pos2> = None;
            for (n, row) in history.iter().rev().enumerate() {
                let Some(val) = row[channel] else {
                    prev = None;
                    continue;
                };
                let pt = graph.right_bottom()
                    - vec2(
                        graph.width() * n as f32 / (HISTORY - 1) as f32,
                        graph.height() * (val / ceiling).clamp(0., 1.) as f32,
                    );
                if let Some(q) = prev {
                    let mut mesh = Mesh::default();
                    for v in [pt, q] {
                        mesh.colored_vertex(v, color.gamma_multiply(0.20));
                        mesh.colored_vertex(pos2(v.x, graph.bottom()), color.gamma_multiply(0.025));
                    }
                    mesh.add_triangle(0, 1, 2);
                    mesh.add_triangle(1, 2, 3);
                    p.add(Shape::mesh(mesh));
                    p.line_segment([q, pt], Stroke::new(2_f32, color));
                }
                if n == 0 {
                    p.circle_filled(pt, 3.4, color);
                }
                prev = Some(pt);
            }
        }
    }
}

struct Table {
    query: String,
    column: usize,
    descending: bool,
    actions: actions::Actions,
}
fn state_name(state: char) -> String {
    tr(match state {
        'S' => "Sleeping",
        'R' => "Running",
        'I' => "Idle",
        'Z' => "Zombie",
        'D' => "Disk sleep",
        'T' | 't' => "Stopped",
        _ => return state.to_string(),
    })
    .to_owned()
}

impl Table {
    fn show(&mut self, ui: &mut Ui, r: Rect, s: &Snapshot) {
        let search = Rect::from_min_size(r.min, vec2(273., 30.));
        let response = ui.put(
            search,
            TextEdit::singleline(&mut self.query)
                .hint_text(tr("Search by name, user or PID"))
                .margin(Margin::symmetric(10, 6)),
        );
        if ui.input(|i| i.modifiers.command && i.key_pressed(Key::F)) {
            response.request_focus();
        }
        let needle = self.query.trim().to_lowercase();
        let mut rows: Vec<&Process> = s
            .processes
            .iter()
            .filter(|a| {
                needle.is_empty()
                    || a.name.to_lowercase().contains(&needle)
                    || a.user.to_lowercase().contains(&needle)
                    || a.pid.to_string().contains(&needle)
            })
            .collect();
        self.actions.toolbar(ui, r, &rows);
        text(
            ui.painter(),
            r.min + vec2(284., 15.),
            Align2::LEFT_CENTER,
            format!("{} / {}", rows.len(), s.process_count),
            14.,
            rgb(MUTED),
        );
        let area = Rect::from_min_max(r.min + vec2(0., 41.), r.max);
        ui.painter()
            .rect_filled(area, 15, Color32::from_white_alpha(227));
        let x = |n: usize| {
            area.left() + 12. + [0., 0.27, 0.36, 0.5, 0.73, 0.845, 1.][n] * (area.width() - 32.)
        };
        let header =
            |n: usize, y: f32| Rect::from_min_max(pos2(x(n), y), pos2(x(n + 1) - 5., y + 30.));
        for (i, key) in ["Process name", "PID", "User", "State", "CPU %", "Memory"]
            .into_iter()
            .enumerate()
        {
            let cell = header(i, area.top() + 2.);
            let resp = ui
                .interact(cell, ui.id().with(("sort", i)), Sense::click())
                .on_hover_cursor(CursorIcon::PointingHand);
            if resp.clicked() {
                self.descending = if self.column == i {
                    !self.descending
                } else {
                    i >= 4
                };
                self.column = i;
            }
            let active = self.column == i;
            let title = format!(
                "{}{}",
                tr(key),
                if !active {
                    ""
                } else if self.descending {
                    " ↓"
                } else {
                    " ↑"
                }
            );
            text(
                &ui.painter().with_clip_rect(cell),
                cell.left_center(),
                Align2::LEFT_CENTER,
                title,
                13.,
                if active || resp.hovered() {
                    theme::accent()
                } else {
                    rgb(MUTED)
                },
            );
        }
        rows.sort_unstable_by(|a, b| {
            let order = match self.column {
                0 => a.name.cmp(&b.name),
                1 => a.pid.cmp(&b.pid),
                2 => a.user.cmp(&b.user),
                3 => a.state.cmp(&b.state),
                4 => a.cpu.unwrap_or(-1.).total_cmp(&b.cpu.unwrap_or(-1.)),
                _ => a.rss.cmp(&b.rss),
            };
            (if self.descending {
                order.reverse()
            } else {
                order
            })
            .then(a.pid.cmp(&b.pid))
        });
        let body = Rect::from_min_max(area.min + vec2(0., 34.), area.max - vec2(0., 6.));
        if rows.is_empty() {
            text(
                ui.painter(),
                body.center(),
                Align2::CENTER_CENTER,
                tr("No matching processes"),
                15.,
                rgb(MUTED),
            );
            return;
        }
        ui.scope_builder(UiBuilder::new().max_rect(body), |ui| {
            vetrune_ui::layout::virtual_list(
                ui,
                ("processes", self.column, self.descending, &needle),
                30.,
                rows.len(),
                |ui, index, row| {
                    let proc = rows[index];
                    let (selected, hover) = self.actions.row(ui, row, proc);
                    if selected || index % 2 == 0 || hover {
                        ui.painter().rect_filled(
                            row.shrink2(vec2(4., 0.)),
                            6,
                            if selected {
                                theme::accent().gamma_multiply(0.21)
                            } else if hover {
                                theme::accent().gamma_multiply(0.10)
                            } else {
                                rgb(0xf2f5fa)
                            },
                        );
                    }
                    let cpu = proc
                        .cpu
                        .map(|v| format!("{v:.1}"))
                        .unwrap_or_else(|| "—".into());
                    for (i, value) in [
                        proc.name.clone(),
                        proc.pid.to_string(),
                        proc.user.clone(),
                        state_name(proc.state),
                        cpu,
                        bytes(proc.rss as f64),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        let cell = header(i, row.top());
                        let p = ui.painter().with_clip_rect(cell.intersect(ui.clip_rect()));
                        let color = if i == 4 && proc.cpu.unwrap_or_default() >= 1. {
                            theme::accent()
                        } else {
                            rgb(INK)
                        };
                        text(
                            &p,
                            cell.left_center(),
                            Align2::LEFT_CENTER,
                            &value,
                            13.5,
                            color,
                        );
                        if value.chars().count() as f32 * 8. > cell.width() {
                            ui.interact(cell, ui.id().with((proc.pid, i)), Sense::hover())
                                .on_hover_text(value);
                        }
                    }
                },
            );
        });
    }
}
