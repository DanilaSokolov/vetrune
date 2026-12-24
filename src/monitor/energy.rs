//! Detailed measurements are requested by a visible panel only. All D-Bus,
//! sysfs and history I/O runs outside egui, including the first sample.
use super::{INK, MUTED, rgb, text, tr};
use crate::power::{DischargeMeasurement, Point, Sample, Status};
use eframe::egui::*;
use std::collections::BTreeMap;

const GREEN: u32 = 0x07865e;
const BLUE: u32 = 0x316bd7;

#[derive(Default)]
pub(super) struct Panel {
    current: Option<Sample>,
    history: BTreeMap<u64, Point>,
    measurement: Option<DischargeMeasurement>,
    day: bool,
    watts: bool,
}

impl Panel {
    pub(super) fn update(&mut self, sample: Sample, stored: Vec<Point>) {
        let t = sample.unix_seconds;
        self.history.extend(stored.into_iter().map(|v| (v.at, v)));
        self.history.insert(t, Point::new(t, &sample.supply));
        // Retain fine detail for the last hour, minute resolution further back.
        let mut minute = None;
        self.history.retain(|at, _| {
            if *at > t || t - *at >= 86400 {
                return false;
            }
            if t - *at < 3600 {
                return true;
            }
            minute.replace(*at / 60) != Some(*at / 60)
        });
        self.measurement = crate::power::recent_discharge(self.history.values());
        self.current = Some(sample);
    }
    pub(super) fn show(&mut self, ui: &mut Ui, r: Rect) {
        let p = ui.painter().clone();
        text(
            &p,
            r.right_top() + vec2(-6., 10.),
            Align2::RIGHT_CENTER,
            "Vetrune Power",
            14.,
            rgb(GREEN),
        );
        let Some(sample) = &self.current else {
            text(
                &p,
                r.center(),
                Align2::CENTER_CENTER,
                tr("Reading sensors…"),
                16.,
                rgb(MUTED),
            );
            return;
        };
        let s = &sample.supply;
        let area = Rect::from_min_max(r.min + vec2(0., 47.), r.max - vec2(0., 26.));
        let top = Rect::from_min_max(area.min, area.max - vec2(0., 96.));
        let width = (area.width() * 0.39).clamp(276., 430.);
        let left = Rect::from_min_size(top.min, vec2(width, top.height()));
        let graph = Rect::from_min_max(top.min + vec2(width + 12., 0.), top.max);
        card(&p, left);
        card(&p, graph);
        let body = left.shrink(17.);
        let color = rgb(if s.status == Status::Charging {
            GREEN
        } else if s.percent.is_some_and(|v| v <= 15.) {
            0xd34334
        } else {
            BLUE
        });
        text(
            &p,
            body.left_top() + vec2(0., 14.),
            Align2::LEFT_CENTER,
            s.charge(),
            29.,
            color,
        );
        let status = if s.batteries == 0 {
            tr("No battery")
        } else {
            s.label()
        };
        text(
            &p,
            body.right_top() + vec2(0., 14.),
            Align2::RIGHT_CENTER,
            status,
            13.,
            rgb(MUTED),
        );
        let rail = Rect::from_min_size(body.min + vec2(0., 42.), vec2(body.width(), 7.));
        p.rect_filled(rail, 4, rgb(0xe7edf5));
        if let Some(level) = s.percent {
            let filled = Rect::from_min_size(
                rail.min,
                vec2(rail.width() * level as f32 / 100., rail.height()),
            );
            p.rect_filled(filled, 4, color);
        }
        let source = match s.online {
            Some(true) => tr("External power"),
            Some(false) if s.batteries > 0 => tr("On battery"),
            _ if s.status == Status::Discharging => tr("On battery"),
            _ => "—",
        };
        let energy = match (s.energy_wh, s.full_wh) {
            (Some(now), Some(full)) => format!("{now:.1} / {full:.1} {}", tr("power.wh")),
            (Some(now), _) => format!("{now:.1} {}", tr("power.wh")),
            _ => "—".into(),
        };
        let measured = self
            .measurement
            .map(|value| {
                format!(
                    "{:.1} {} · {:.2} {} · {:.0} {}",
                    value.average_watts,
                    tr("power.watt"),
                    value.watt_hours,
                    tr("power.wh"),
                    value.minutes,
                    tr("power.minute"),
                )
            })
            .unwrap_or_else(|| "—".into());
        let details = [
            (tr("Power source"), source.to_owned()),
            (s.rate_label(), s.rate()),
            (s.time_label(), s.time()),
            (tr("Energy stored"), energy),
            (tr("Measured battery use"), measured),
            (
                tr("Battery health"),
                s.health
                    .map(|h| format!("{h:.0}%"))
                    .unwrap_or_else(|| "—".into()),
            ),
            (
                tr("Cycle count"),
                s.cycles
                    .map(|n| n.to_string())
                    .unwrap_or_else(|| "—".into()),
            ),
        ];
        let step = (body.height() - 59.) / details.len() as f32;
        for (i, (k, v)) in details.into_iter().enumerate() {
            let row = body.min + vec2(0., 59. + (i as f32 + 0.5) * step);
            text(&p, row, Align2::LEFT_CENTER, k, 13., rgb(MUTED));
            text(
                &p,
                pos2(body.right(), row.y),
                Align2::RIGHT_CENTER,
                v,
                if k == tr("Measured battery use") {
                    12.
                } else {
                    13.5
                },
                rgb(INK),
            );
        }
        let inside = graph.shrink(16.);
        ui.scope_builder(
            UiBuilder::new().max_rect(Rect::from_min_size(inside.min, vec2(inside.width(), 30.))),
            |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.;
                    ui.selectable_value(&mut self.watts, false, tr("Charge level"));
                    ui.selectable_value(&mut self.watts, true, tr("Discharge"));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.selectable_value(&mut self.day, true, tr("24 hours"));
                        ui.selectable_value(&mut self.day, false, tr("1 hour"));
                    });
                });
            },
        );
        let span = if self.day { 86400 } else { 3600 };
        let end = sample.unix_seconds;
        let points = self
            .history
            .range(end.saturating_sub(span)..=end)
            .map(|(_, v)| v);
        let values = points.map(|point| {
            (
                end - point.at,
                if self.watts {
                    point.discharge
                } else {
                    point.percent
                },
            )
        });
        let limit = if self.watts {
            values
                .clone()
                .filter_map(|(_, v)| v)
                .fold(1., f64::max)
                .ceil()
        } else {
            100.
        };
        let plot = Rect::from_min_max(inside.min + vec2(48., 53.), inside.max - vec2(6., 27.));
        let unit = if self.watts { tr("power.watt") } else { "%" };
        for i in 0..=4 {
            let t = i as f32 / 4.;
            let y = plot.bottom() - plot.height() * t;
            p.hline(plot.x_range(), y, Stroke::new(1_f32, rgb(0xe6ecf3)));
            let label = if self.watts {
                format!("{:.1} {unit}", limit * t as f64)
            } else {
                format!("{}{unit}", i * 25)
            };
            text(
                &p,
                pos2(plot.left() - 7., y),
                Align2::RIGHT_CENTER,
                label,
                11.5,
                rgb(MUTED),
            );
        }
        let tone = rgb(if self.watts { BLUE } else { GREEN });
        let mut prev: Option<(u64, Pos2)> = None;
        let response = ui.interact(plot, ui.id().with("power-history"), Sense::hover());
        let hover = response.hover_pos();
        let mut nearest = None;
        let mut distance = 10.;
        let mut seen = false;
        for (age, value) in values {
            let Some(v) = value else {
                prev = None;
                continue;
            };
            let here = plot.right_bottom()
                - vec2(
                    plot.width() * age as f32 / span as f32,
                    plot.height() * (v / limit).clamp(0., 1.) as f32,
                );
            if let Some(cursor) = hover {
                let dx = (here.x - cursor.x).abs();
                if dx <= distance {
                    distance = dx;
                    nearest = Some((here, end - age, v));
                }
            }
            if let Some((before, q)) = prev
                && before - age <= 100
            {
                p.line_segment([q, here], Stroke::new(2_f32, tone));
            } else {
                p.circle_filled(here, 2.2, tone);
            }
            seen = true;
            prev = Some((age, here));
        }
        if let Some((_, here)) = prev {
            p.circle_filled(here, 3.2, tone);
        }
        if let Some((point, at, value)) = nearest {
            p.vline(
                point.x,
                plot.y_range(),
                Stroke::new(1_f32, tone.gamma_multiply(0.45)),
            );
            p.circle_filled(point, 4., tone);
            if let Some(date) = chrono::DateTime::from_timestamp(at as i64, 0) {
                let stamp = date.with_timezone(&chrono::Local).format("%H:%M:%S");
                response.on_hover_text_at_pointer(format!("{stamp}   ·   {value:.1} {unit}"));
            }
        }
        if !seen {
            let key = if s.batteries == 0 {
                "No system battery detected"
            } else if self.watts {
                "No discharge readings"
            } else {
                "Charge data unavailable"
            };
            text(
                &p,
                plot.center(),
                Align2::CENTER_CENTER,
                tr(key),
                14.,
                rgb(MUTED),
            );
        }
        text(
            &p,
            plot.left_bottom() + vec2(0., 19.),
            Align2::LEFT_CENTER,
            tr(if self.day {
                "24 hours ago"
            } else {
                "1 hour ago"
            }),
            12.,
            rgb(MUTED),
        );
        text(
            &p,
            plot.right_bottom() + vec2(0., 19.),
            Align2::RIGHT_CENTER,
            tr("Now"),
            12.,
            rgb(MUTED),
        );
        let hw = &sample.sensors;
        let w = (area.width() - 12.) * 0.5;
        for (i, (label, mhz, temp, detail)) in [
            ("CPU", hw.cpu_mhz, hw.cpu_temp_c, tr("Mean frequency")),
            (
                "GPU",
                hw.gpu_mhz,
                hw.gpu_temp_c,
                hw.gpu_name.as_deref().unwrap_or(tr("No active sensor")),
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let rect = Rect::from_min_size(
                area.left_bottom() + vec2(i as f32 * (w + 12.), -84.),
                vec2(w, 84.),
            );
            card(&p, rect);
            let origin = rect.min + vec2(18., 22.);
            text(&p, origin, Align2::LEFT_CENTER, label, 15., rgb(MUTED));
            let line =
                Rect::from_min_max(origin + vec2(44., -14.), rect.right_top() + vec2(-18., 36.));
            text(
                &p.with_clip_rect(line),
                line.right_center(),
                Align2::RIGHT_CENTER,
                detail,
                13.,
                rgb(MUTED),
            );
            let freq = mhz
                .map(|v| format!("{v:.0} {}", tr("power.mhz")))
                .unwrap_or_else(|| "—".into());
            let temp = temp
                .map(|v| format!("{v:.1} °C"))
                .unwrap_or_else(|| "—".into());
            text(
                &p,
                origin + vec2(0., 33.),
                Align2::LEFT_CENTER,
                freq,
                22.,
                rgb(INK),
            );
            text(
                &p,
                rect.right_bottom() - vec2(18., 29.),
                Align2::RIGHT_CENTER,
                temp,
                21.,
                rgb(INK),
            );
        }
        text(
            &p,
            r.left_bottom() + vec2(6., -4.),
            Align2::LEFT_CENTER,
            tr("Battery readings only · Missing sensors appear as a dash"),
            12.,
            rgb(MUTED),
        );
        let src = match sample.source {
            "upower" => "UPower + sysfs",
            "sysfs" => "sysfs",
            _ => "—",
        };
        text(
            &p,
            r.right_bottom() - vec2(6., 4.),
            Align2::RIGHT_CENTER,
            src,
            12.,
            rgb(MUTED),
        );
    }
}
fn card(p: &Painter, r: Rect) {
    p.rect_filled(r.translate(vec2(0., 2.)), 18, Color32::from_black_alpha(9));
    p.rect_filled(r, 18, Color32::from_white_alpha(233));
}
