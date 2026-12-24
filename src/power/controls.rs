//! Opt-in hardware controls. Neither sampling nor switching a plan writes them.
use super::{
    capabilities::{self, Capabilities},
    hardware::{Battery, Cpu},
};
use crate::{i18n::tr, theme};
use eframe::egui::{self, ComboBox, Frame, Slider, Ui};
use std::{
    path::Path,
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver, TryRecvError},
};

const HELPER: &str = "/usr/lib/vetrune/vetrune-power-helper";
const PKEXEC: &str = "/usr/bin/pkexec";
type Args = Vec<String>;
type Reply = (Capabilities, Option<&'static str>);

#[derive(Default)]
pub(super) struct Panel {
    data: Option<Capabilities>,
    pending: Option<Receiver<Reply>>,
    status: Option<&'static str>,
    cpu: usize,
    battery: usize,
    limits: [u64; 2],
    charge: [Option<u64>; 2],
    platform: String,
    #[cfg(target_os = "linux")]
    selected: u8,
    #[cfg(target_os = "linux")]
    session_watch: crate::watch::Watch,
    #[cfg(target_os = "linux")]
    session: super::optimization::Status,
}

fn execute(args: Args) -> &'static str {
    let result = Command::new(PKEXEC)
        .args(["--disable-internal-agent", HELPER])
        .args(args)
        .stdin(Stdio::null())
        .status();
    match result.ok().and_then(|s| s.code()) {
        Some(0) => "power.applied",
        Some(2) => "power.unsupported_control",
        Some(3) => "power.stale",
        Some(4) => "power.invalid_range",
        Some(6) => "power.partial",
        Some(7) => "power.busy",
        Some(126 | 127) => "power.auth",
        _ => "power.write_failed",
    }
}

impl Panel {
    pub(super) fn busy(&self) -> bool {
        self.pending.is_some()
    }

    pub(super) fn hide(&mut self) {
        self.poll();
        if !self.busy() {
            *self = Self::default();
        }
    }

    fn start(&mut self, ui: &Ui, command: Option<Args>) {
        let (tx, rx) = mpsc::channel();
        self.pending = Some(rx);
        self.status = Some(match command.as_deref() {
            None => "power.checking",
            Some([_, _, action]) if action == "boost" => "power.boost_pending",
            _ => "power.applying",
        });
        let ctx = ui.ctx().clone();
        std::thread::spawn(move || {
            let status = command.map(execute);
            let _ = tx.send((capabilities::read(Path::new("/sys")), status));
            ctx.request_repaint();
        });
    }

    fn poll(&mut self) {
        let Some(rx) = &self.pending else { return };
        let (data, status) = match rx.try_recv() {
            Ok(reply) => reply,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                (Capabilities::default(), Some("power.write_failed"))
            }
        };
        self.pending = None;
        self.status = status;
        let hw = &data.hardware;
        let old = self.data.as_ref().map(|d| &d.hardware);
        // Keep selection by device ID across hotplug, never by enumeration order.
        self.cpu = old
            .and_then(|d| d.cpus.get(self.cpu))
            .and_then(|c| hw.cpus.iter().position(|v| v.id == c.id))
            .unwrap_or(0);
        self.battery = old
            .and_then(|d| d.batteries.get(self.battery))
            .and_then(|b| hw.batteries.iter().position(|v| v.id == b.id))
            .unwrap_or(0);
        if let Some(c) = hw.cpus.get(self.cpu) {
            self.limits = [c.min, c.max];
        }
        if let Some(b) = hw.batteries.get(self.battery) {
            self.charge = [b.start, b.end];
        }
        self.platform = hw.platform_profile.clone().unwrap_or_default();
        self.data = Some(data);
    }

    pub(super) fn show(&mut self, ui: &mut Ui, card: Frame, managed: bool) {
        self.poll();
        if self.data.is_none() && !self.busy() {
            self.start(ui, None);
        }
        let busy = self.busy();
        let mut command = None;
        let mut refresh = false;
        #[cfg(target_os = "linux")]
        if let Some(path) = super::optimization::path(false)
            && self.session_watch.update(ui.ctx(), &[path])
        {
            self.session = super::optimization::status();
            if self.session.selected != 0 {
                self.selected = self.session.selected;
            }
        }
        card.show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.strong(tr("power.capabilities_heading"));
                refresh = ui
                    .add_enabled(!busy, theme::palette().secondary(tr("Refresh")))
                    .clicked();
            });
            if self.data.is_none()
                && let Some(key) = self.status
            {
                ui.label(tr(key));
            }
            let Some(data) = &self.data else { return };
            let hw = &data.hardware;
            let installed = Path::new(HELPER).is_file() && Path::new(PKEXEC).is_file();
            let writable = hw.cpus.iter().any(|c| c.writable)
                || hw.platform_writable
                || hw
                    .batteries
                    .iter()
                    .any(|b| b.start_writable || b.end_writable)
                || hw.fans.iter().any(|f| f.writable);
            #[cfg(target_os = "linux")]
            let writable = writable || !data.optimizations.is_empty();
            ui.weak(tr(if !writable {
                "power.read_only"
            } else if managed {
                "power.managed_externally"
            } else if !installed {
                "power.no_helper"
            } else {
                "power.manual_help"
            }));
            let enabled = installed && !busy && !managed;
            #[cfg(target_os = "linux")]
            let enabled = enabled && self.session.selected == 0;
            if hw.cpus.is_empty()
                && let Some(driver) = &data.cpu_scaling_driver
            {
                ui.horizontal_wrapped(|ui| {
                    ui.label(tr("power.cpu_driver"));
                    ui.weak(driver);
                });
            }
            if let Some(epp) = &data.epp {
                ui.horizontal_wrapped(|ui| {
                    ui.label(tr("power.epp"));
                    ui.weak(epp).on_hover_text(data.epp_available.join(", "));
                });
            }
            if !hw.cpus.is_empty() {
                heading(ui, "cpu", "power.frequency");
                if select(
                    ui,
                    "cpu-policy",
                    &mut self.cpu,
                    hw.cpus.iter().map(|x| x.id.as_str()),
                ) {
                    let c = &hw.cpus[self.cpu];
                    self.limits = [c.min, c.max];
                }
                let cpu = &hw.cpus[self.cpu];
                ui.horizontal_wrapped(|ui| {
                    ui.label(&cpu.driver);
                    if let Some(cur) = cpu.current {
                        ui.weak(mhz(cur as f64));
                    }
                    ui.weak(format!(
                        "({} – {})",
                        mhz(cpu.low as f64),
                        mhz(cpu.high as f64)
                    ));
                });
                if let Some(args) = cpu_controls(ui, cpu, &mut self.limits, enabled) {
                    command = Some(args);
                }
            }
            if !hw.batteries.is_empty() {
                heading(ui, "charging", "power.charge_thresholds");
                if select(
                    ui,
                    "power-batteries",
                    &mut self.battery,
                    hw.batteries.iter().map(|x| x.id.as_str()),
                ) {
                    let b = &hw.batteries[self.battery];
                    self.charge = [b.start, b.end];
                }
                if let Some(args) =
                    battery_controls(ui, &hw.batteries[self.battery], &mut self.charge, enabled)
                {
                    command = Some(args);
                }
            }
            if let Some(current) = &hw.platform_profile {
                heading(ui, "thermometer", "power.platform_profile");
                ui.weak(tr("power.platform_help"));
                ui.horizontal_wrapped(|ui| {
                    if hw.platform_writable {
                        ui.add_enabled_ui(enabled, |ui| {
                            ComboBox::from_id_salt("acpi-profile")
                                .selected_text(&self.platform)
                                .show_ui(ui, |ui| {
                                    for option in &hw.platform_profile_available {
                                        ui.selectable_value(
                                            &mut self.platform,
                                            option.clone(),
                                            option,
                                        );
                                    }
                                })
                        });
                        if apply(ui, enabled && *current != self.platform) {
                            command = Some(vec![
                                "platform".into(),
                                current.clone(),
                                self.platform.clone(),
                            ]);
                        }
                    } else {
                        ui.label(current);
                    }
                });
            }
            if !hw.fans.is_empty() {
                heading(ui, "fan", "power.fans");
            }
            for fan in &hw.fans {
                ui.horizontal_wrapped(|ui| {
                    let name = if fan.name.is_empty() {
                        &fan.id
                    } else {
                        &fan.name
                    };
                    ui.label(format!("{} · #{}", name, fan.channel));
                    if let Some(speed) = fan.rpm {
                        ui.weak(format!("{} {}", speed, tr("power.rpm")));
                    }
                    if fan.writable {
                        let (label, action) = if fan.mode == Some(2) {
                            ("power.boost", "boost")
                        } else {
                            ("power.restore_auto", "auto")
                        };
                        if ui
                            .add_enabled(enabled, theme::palette().secondary(tr(label)))
                            .clicked()
                        {
                            command = Some(vec!["fan".into(), fan.id.clone(), action.into()]);
                        }
                    }
                });
            }
            if hw.cpus.is_empty()
                && hw.fans.is_empty()
                && hw.batteries.is_empty()
                && hw.platform_profile.is_none()
                && !writable
            {
                ui.label(tr("power.not_detected"));
            }
            if let Some(key) = self.status {
                ui.separator();
                ui.label(tr(key));
            }
            #[cfg(target_os = "linux")]
            {
                ui.separator();
                if let Some(selection) = super::optimization_ui::show(
                    ui,
                    &mut self.selected,
                    &data.optimizations,
                    &self.session,
                    enabled && super::optimization::path(true).is_some(),
                ) && super::optimization::request(selection).is_err()
                {
                    self.status = Some("power.save_error");
                }
            }
        });
        if command.is_some() || refresh {
            self.start(ui, command);
            ui.ctx().request_repaint();
        }
    }
}

fn heading(ui: &mut Ui, icon: &str, key: &str) {
    ui.add_space(6.);
    ui.separator();
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(21.), egui::Sense::hover());
        crate::glyph::draw(ui.painter(), rect.center(), 20., icon, theme::accent());
        ui.strong(tr(key));
    });
}

fn select<'a>(
    ui: &mut Ui,
    key: &str,
    selected: &mut usize,
    names: impl Iterator<Item = &'a str> + Clone,
) -> bool {
    let before = *selected;
    let label = names.clone().nth(before).unwrap_or_default();
    if names.clone().count() == 1 {
        ui.label(label);
    } else {
        ComboBox::from_id_salt(key)
            .selected_text(label)
            .show_ui(ui, |ui| {
                for (idx, name) in names.enumerate() {
                    ui.selectable_value(selected, idx, name);
                }
            });
    }
    before != *selected
}

fn apply(ui: &mut Ui, enabled: bool) -> bool {
    ui.add_enabled(
        enabled,
        theme::palette()
            .primary(tr("Apply"))
            .min_size(egui::vec2(105., 27.)),
    )
    .clicked()
}

fn mhz(khz: f64) -> String {
    format!("{} MHz", khz.round() / 1000.)
}

fn cpu_controls(ui: &mut Ui, cpu: &Cpu, limits: &mut [u64; 2], enabled: bool) -> Option<Args> {
    if !cpu.writable {
        ui.weak(format!("{} – {} kHz", cpu.min, cpu.max));
        return None;
    }
    ui.add_enabled_ui(enabled, |ui| {
        for (value, key) in limits.iter_mut().zip(["power.min", "power.max"]) {
            let response = ui.add(
                Slider::new(value, cpu.low..=cpu.high)
                    .custom_formatter(|v, _| mhz(v))
                    .custom_parser(|s| {
                        Some(s.trim_end_matches("MHz").trim().parse::<f64>().ok()? * 1000.)
                    })
                    .text(tr(key)),
            );
            if response.changed()
                && let Some(&nearest) = cpu
                    .frequencies
                    .iter()
                    .filter(|v| (cpu.low..=cpu.high).contains(v))
                    .min_by_key(|v| v.abs_diff(*value))
            {
                *value = nearest;
            }
        }
    });
    let [min, max] = *limits;
    if min > max {
        ui.label(tr("power.invalid_cpu"));
        return None;
    }
    apply(ui, enabled && [min, max] != [cpu.min, cpu.max]).then(|| {
        vec![
            "cpu".into(),
            cpu.id.clone(),
            cpu.min.to_string(),
            cpu.max.to_string(),
            min.to_string(),
            max.to_string(),
        ]
    })
}

fn battery_controls(
    ui: &mut Ui,
    bat: &Battery,
    charge: &mut [Option<u64>; 2],
    enabled: bool,
) -> Option<Args> {
    for (i, key, writable, range) in [
        (0, "power.charge_start", bat.start_writable, 0..=99),
        (1, "power.charge_end", bat.end_writable, 1..=100),
    ] {
        if let Some(value) = &mut charge[i] {
            ui.add_enabled(
                enabled && writable,
                Slider::new(value, range).suffix("%").text(tr(key)),
            );
        }
    }
    if !bat.start_writable && !bat.end_writable {
        ui.weak(tr("power.read_only"));
        return None;
    }
    if charge[0].unwrap_or(0) >= charge[1].unwrap_or(100) {
        ui.label(tr("power.invalid_range"));
        return None;
    }
    apply(ui, enabled && *charge != [bat.start, bat.end]).then(|| {
        let mut args = vec!["charge".into(), bat.id.clone()];
        args.extend(
            [bat.start, bat.end, charge[0], charge[1]]
                .map(|v| v.map_or_else(|| "-".into(), |n| n.to_string())),
        );
        args
    })
}
