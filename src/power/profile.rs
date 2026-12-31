//! Only the session's selected backend writes to the compositor and power service.
//! Other processes publish a user choice and read the last acknowledged result.
use super::{Status, Supply, history};
use crate::{i18n::tr, preferences};
use eframe::egui::*;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Read, Write},
    os::unix::net::UnixStream,
    path::PathBuf,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const KEY: &str = "power-profile";
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Mode {
    #[default]
    Automatic,
    PowerSaver,
    Endurance,
    Balanced,
    Performance,
    AutoBoost,
    Adaptive,
}
const ALL: [Mode; 7] = [
    Mode::Automatic,
    Mode::PowerSaver,
    Mode::Endurance,
    Mode::Balanced,
    Mode::Performance,
    Mode::AutoBoost,
    Mode::Adaptive,
];

impl Mode {
    fn name(self) -> &'static str {
        match self {
            Self::Automatic => "automatic",
            Self::PowerSaver => "power-saver",
            Self::Endurance => "endurance",
            Self::Balanced => "balanced",
            Self::Performance => "performance",
            Self::AutoBoost => "auto-boost",
            Self::Adaptive => "adaptive",
        }
    }
    fn label(self) -> &'static str {
        tr(match self {
            Self::Automatic => "power.auto",
            Self::PowerSaver => "power.saver",
            Self::Endurance => "power.endurance",
            Self::Balanced => "power.balanced",
            Self::Performance => "power.performance",
            Self::AutoBoost => "power.auto_boost",
            Self::Adaptive => "power.adaptive",
        })
    }
    fn detail(self) -> &'static str {
        tr(match self {
            Self::Automatic => "power.auto.help",
            Self::PowerSaver => "power.saver.help",
            Self::Endurance => "power.endurance.help",
            Self::Balanced => "power.balanced.help",
            Self::Performance => "power.performance.help",
            Self::AutoBoost => "power.auto_boost.help",
            Self::Adaptive => "power.adaptive.help",
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
struct Choice {
    mode: Mode,
    #[serde(default)]
    experimental: bool,
    // An explicit retry is distinguishable from a routine telemetry refresh.
    revision: u64,
}
impl Choice {
    fn load() -> Self {
        let mut choice = fs::read(preferences::path(KEY))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_else(|| {
                static SYSTEM_DEFAULT: std::sync::OnceLock<Choice> = std::sync::OnceLock::new();
                *SYSTEM_DEFAULT.get_or_init(|| {
                    if fs::read_to_string("/etc/vetrune-power-profile")
                        .is_ok_and(|value| value.trim() == "auto-boost")
                    {
                        Self {
                            mode: Mode::AutoBoost,
                            experimental: false,
                            revision: 0,
                        }
                    } else {
                        Self::default()
                    }
                })
            });
        if !choice.experimental && choice.mode == Mode::Adaptive {
            choice.mode = Mode::Automatic;
        }
        choice
    }
    fn save(mode: Mode, experimental: bool) -> io::Result<Self> {
        if mode == Mode::Adaptive && !experimental {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Adaptive requires experimental Vetrune Power",
            ));
        }
        let revision = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos() as u64;
        let choice = Self {
            mode,
            revision,
            experimental,
        };
        preferences::write(KEY, &serde_json::to_vec(&choice)?)?;
        Ok(choice)
    }
}

pub(super) fn experimental() -> bool {
    Choice::load().experimental
}

#[cfg(target_os = "linux")]
pub(crate) fn set_experimental(enabled: bool) -> io::Result<()> {
    let mode = Choice::load().mode;
    let mode = if !enabled && mode == Mode::Adaptive {
        Mode::Automatic
    } else {
        mode
    };
    Choice::save(mode, enabled).map(|_| ())
}

pub fn select_profile(value: &str) -> io::Result<()> {
    let mode = ALL
        .into_iter()
        .find(|m| m.name() == value)
        .ok_or(io::ErrorKind::InvalidInput)?;
    Choice::save(mode, experimental()).map(|_| ())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    selected: Mode,
    target: Mode,
    fps_limit: u32,
}
impl Plan {
    pub(super) fn for_supply(supply: &Supply) -> Self {
        Self::resolve(Choice::load().mode, supply, false)
    }
    fn resolve(selected: Mode, supply: &Supply, was_low: bool) -> Self {
        // A weak adapter can be online while the laptop still draws battery power.
        let draining = supply.status == Status::Discharging
            || (supply.online == Some(false) && supply.batteries > 0);
        let automatic = matches!(selected, Mode::Automatic | Mode::AutoBoost | Mode::Adaptive);
        // Use separate entry and exit thresholds to avoid oscillating when a
        // battery gauge changes by a few points. Manual profiles always win.
        let low = automatic
            && draining
            && supply
                .percent
                .is_some_and(|p| if was_low { p < 20.0 } else { p <= 15.0 });
        let target = match selected {
            Mode::Endurance => Mode::PowerSaver,
            _ if automatic && draining => Mode::PowerSaver,
            Mode::AutoBoost if super::adaptive::on_ac(supply) => Mode::Performance,
            Mode::Automatic | Mode::AutoBoost | Mode::Adaptive => Mode::Balanced,
            other => other,
        };
        let fps_limit = match target {
            Mode::PowerSaver if low || selected == Mode::Endurance => 30,
            Mode::PowerSaver => 60,
            Mode::Performance => 180,
            _ => 90,
        };
        Self {
            selected,
            target,
            fps_limit,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum SystemProfile {
    Active(Mode),
    ManagedExternally,
    Held,
    Unavailable,
    Unsupported,
    Denied,
    Timeout,
    Failed,
}

#[cfg(target_os = "linux")]
fn system(target: Option<Mode>) -> SystemProfile {
    use super::ppd::{self, Failure};
    match ppd::sync(target.map(Mode::name)) {
        Ok(id) => ALL
            .into_iter()
            .find(|m| {
                m.name() == id
                    && matches!(*m, Mode::PowerSaver | Mode::Balanced | Mode::Performance)
            })
            .map_or(SystemProfile::Failed, SystemProfile::Active),
        Err(Failure::ManagedExternally) => SystemProfile::ManagedExternally,
        Err(Failure::Held) => SystemProfile::Held,
        Err(Failure::Unavailable) => SystemProfile::Unavailable,
        Err(Failure::Unsupported) => SystemProfile::Unsupported,
        Err(Failure::Denied) => SystemProfile::Denied,
        Err(Failure::Timeout) => SystemProfile::Timeout,
        Err(Failure::Failed) => SystemProfile::Failed,
    }
}
#[cfg(not(target_os = "linux"))]
fn system(_: Option<Mode>) -> SystemProfile {
    SystemProfile::Unavailable
}

fn set_fps(limit: u32) -> io::Result<bool> {
    let Some(socket) = std::env::var_os("VETRUNE_SOCKET") else {
        return Ok(false);
    };
    let mut stream = UnixStream::connect(socket)?;
    let timeout = Some(Duration::from_millis(650));
    stream.set_read_timeout(timeout)?;
    stream.set_write_timeout(timeout)?;
    writeln!(stream, "power-fps {limit}")?;
    let mut answer = String::new();
    stream.take(32).read_to_string(&mut answer)?;
    Ok(answer.trim() == "ok")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Report {
    choice: Choice,
    #[serde(default)]
    daemon: bool,
    #[serde(default)]
    kernel_events: bool,
    plan: Plan,
    compositor: bool,
    system: SystemProfile,
}
#[cfg(target_os = "linux")]
impl Report {
    pub(super) fn battery_policy(self, supply: &Supply) -> Option<(u8, bool)> {
        if !self.choice.experimental {
            return None;
        }
        if !self.compositor
            || matches!(
                self.system,
                SystemProfile::ManagedExternally
                    | SystemProfile::Held
                    | SystemProfile::Denied
                    | SystemProfile::Timeout
                    | SystemProfile::Failed
            )
        {
            return Some((b'X', false));
        }
        if self.plan.target != Mode::PowerSaver || supply.status != Status::Discharging {
            return Some((b'W', false));
        }
        if matches!(self.system, SystemProfile::Active(mode) if mode != Mode::PowerSaver) {
            return Some((b'X', false));
        }
        Some((
            b'B',
            self.choice.mode == Mode::Adaptive && self.plan.fps_limit > 30,
        ))
    }
}
fn status_path() -> Option<PathBuf> {
    Some(history::runtime()?.join("vetrune-power-status.json"))
}

pub(super) fn last_report() -> Option<Report> {
    std::env::var_os("VETRUNE_SOCKET")?;
    let report: Report = serde_json::from_slice(&fs::read(status_path()?).ok()?).ok()?;
    (report.choice == Choice::load()).then_some(report)
}

#[derive(Default)]
pub(super) struct Controller {
    last: Option<Report>,
    checked: Option<std::time::Instant>,
    pending_apply: bool,
    load: super::adaptive::Load,
}
impl Controller {
    pub(super) fn track_load(&self, supply: &Supply) -> bool {
        self.last
            .is_some_and(|r| r.daemon && r.choice.mode == Mode::Adaptive)
            && super::adaptive::on_ac(supply)
    }

    pub(super) fn update(
        &mut self,
        supply: &Supply,
        daemon: bool,
        kernel_events: bool,
    ) -> Option<Report> {
        let choice = Choice::load();
        let was_low = self
            .last
            .is_some_and(|r| r.choice == choice && r.plan.fps_limit == 30);
        let mut plan = Plan::resolve(choice.mode, supply, was_low);
        if daemon && choice.mode == Mode::Adaptive && self.load.boost(supply) {
            plan.target = Mode::Performance;
            plan.fps_limit = 180;
        } else if choice.mode != Mode::Adaptive {
            self.load = Default::default();
        }
        let changed = self
            .last
            .is_none_or(|r| r.choice != choice || r.plan.target != plan.target);
        let cap_changed = self.last.is_none_or(|r| r.plan.fps_limit != plan.fps_limit);
        let mut report = self.last.unwrap_or(Report {
            choice,
            daemon,
            kernel_events,
            plan,
            compositor: false,
            system: SystemProfile::Unavailable,
        });
        report.choice = choice;
        report.daemon = daemon;
        report.kernel_events = kernel_events;
        report.plan = plan;
        if changed {
            vetrune_log::info("profile_changed");
        }
        if changed || cap_changed || !report.compositor {
            let prior = report.compositor;
            report.compositor = set_fps(plan.fps_limit).unwrap_or(false);
            if prior != report.compositor || changed || cap_changed {
                if report.compositor {
                    vetrune_log::debug("profile_applied");
                } else {
                    vetrune_log::warn("power_apply_failed");
                }
            }
        }
        // A missed compositor acknowledgement must not consume the user's
        // profile request. A low-charge FPS change alone never writes to PPD.
        self.pending_apply |= changed;
        // Do not continually override changes made by other system utilities.
        if (!choice.experimental || report.compositor)
            && (self.pending_apply
                || self
                    .checked
                    .is_none_or(|at| at.elapsed() >= Duration::from_secs(60)))
        {
            let apply = self.pending_apply
                || matches!(
                    report.system,
                    SystemProfile::Unavailable | SystemProfile::Held
                );
            let mut active = system(apply.then_some(plan.target));
            self.pending_apply = false;
            if apply
                && matches!(choice.mode, Mode::AutoBoost | Mode::Adaptive)
                && plan.target == Mode::Performance
                && active == SystemProfile::Unsupported
            {
                // AutoBoost is a Vetrune policy, never a Power Profiles daemon
                // profile. If Performance is unavailable, use the daemon's
                // ordinary Balanced profile and report what was actually set.
                active = system(Some(Mode::Balanced));
            }
            if apply
                || !matches!(
                    report.system,
                    SystemProfile::Unsupported | SystemProfile::Denied
                )
                || active == SystemProfile::Active(plan.target)
            {
                report.system = active;
            }
            self.checked = Some(std::time::Instant::now());
        }
        if self.last == Some(report) {
            return None;
        }
        self.last = Some(report);
        if let Some(path) = status_path()
            && let Ok(data) = serde_json::to_vec(&report)
            && let Err(e) = preferences::replace_file(&path, &data)
        {
            eprintln!("Vetrune Power: {e}");
        }
        Some(report)
    }
}

#[derive(Default)]
pub struct ProfilePanel {
    choice: Choice,
    report: Option<Report>,
    watch: crate::watch::Watch,
    failed: bool,
    paths: Vec<PathBuf>,
    idle: super::idle::Panel,
    hardware: super::controls::Panel,
}
impl ProfilePanel {
    pub(super) fn observe(&mut self, ctx: &Context, settings: bool) -> bool {
        if self.paths.is_empty() {
            self.paths.push(preferences::path(KEY));
            if settings {
                self.paths.extend(status_path());
            }
            #[cfg(target_os = "linux")]
            if !settings {
                self.paths.extend(super::optimization::path(true));
            }
        }
        if !self.watch.update(ctx, &self.paths) {
            return false;
        }
        self.choice = Choice::load();
        if settings && let Some(path) = self.paths.get(1) {
            self.report = fs::read(path)
                .ok()
                .and_then(|bytes| serde_json::from_slice(&bytes).ok());
        }
        true
    }
    pub(super) fn received(&mut self, report: Report) {
        self.report = Some(report)
    }
    fn select(&mut self, mode: Mode) {
        self.failed = match Choice::save(mode, experimental()) {
            Ok(choice) => {
                self.choice = choice;
                false
            }
            Err(_) => true,
        };
    }
    fn status(&self, ui: &mut Ui) {
        if self.failed {
            ui.colored_label(Color32::DARK_RED, tr("power.save_error"));
        }
        let Some(report) = self.report.filter(|r| r.choice == self.choice) else {
            ui.weak(tr(
                if !cfg!(target_os = "linux")
                    || self.paths.len() == 1 && std::env::var_os("VETRUNE_SOCKET").is_none()
                {
                    "power.session"
                } else {
                    "power.wait"
                },
            ));
            return;
        };
        if self.choice.experimental {
            ui.weak(tr(if report.daemon {
                "power.daemon.active"
            } else {
                "power.daemon.fallback"
            }));
            if report.daemon {
                ui.weak(tr(if report.kernel_events {
                    "power.kernel.active"
                } else {
                    "power.kernel.fallback"
                }));
            }
        }
        if report.compositor {
            ui.label(format!(
                "Vetrune  ·  {}  ·  {} {} FPS",
                report.plan.target.label(),
                tr("power.limit"),
                report.plan.fps_limit
            ));
            if report.plan.fps_limit == 30 && self.choice.mode != Mode::Endurance {
                ui.weak(tr("power.low_reserve"));
            }
        } else {
            ui.weak(tr("power.no_compositor"));
        }
        let message = match report.system {
            SystemProfile::Active(mode) => {
                ui.label(format!("Linux  ·  {}", mode.label()));
                if mode == report.plan.target {
                    return;
                }
                "power.external"
            }
            SystemProfile::ManagedExternally => "power.managed_externally",
            SystemProfile::Held => "power.held",
            SystemProfile::Unavailable => "power.unavailable",
            SystemProfile::Unsupported => "power.unsupported",
            SystemProfile::Denied => "power.denied",
            SystemProfile::Timeout => "power.timeout",
            SystemProfile::Failed => "power.failed",
        };
        ui.add(
            Label::new(
                RichText::new(tr(message))
                    .small()
                    .color(Color32::from_rgb(128, 80, 27)),
            )
            .wrap(),
        );
    }
    pub(crate) fn menu(&mut self, ui: &mut Ui) {
        ui.strong(tr("power.heading"));
        for mode in ALL {
            if mode == Mode::Adaptive && !self.choice.experimental {
                continue;
            }
            if ui
                .selectable_label(self.choice.mode == mode, mode.label())
                .clicked()
            {
                self.select(mode)
            }
        }
        self.status(ui);
    }
    pub fn settings(&mut self, ui: &mut Ui, card: Frame, scale: f32) {
        self.observe(ui.ctx(), true);
        ScrollArea::vertical()
            .id_salt("power-settings")
            .auto_shrink([false, true])
            .show(ui, |ui| {
                card.show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        ui.strong("Vetrune Power");
                        if ui
                            .add(crate::theme::palette().primary_action(tr("Open energy monitor")))
                            .clicked()
                        {
                            super::open_monitor();
                        }
                    });
                    ui.add_space(7. * scale);
                    #[cfg(target_os = "linux")]
                    {
                        let mut enabled = self.choice.experimental;
                        if ui
                            .add_enabled_ui(!self.hardware.busy(), |ui| {
                                crate::theme::palette().toggle(
                                    ui,
                                    scale,
                                    tr("power.experimental"),
                                    &mut enabled,
                                )
                            })
                            .inner
                            .changed()
                        {
                            self.failed = set_experimental(enabled).is_err();
                            self.choice = Choice::load();
                        }
                        ui.add(
                            Label::new(
                                RichText::new(tr("power.experimental.help"))
                                    .size(12. * scale)
                                    .weak(),
                            )
                            .wrap(),
                        );
                        ui.add_space(7. * scale);
                    }
                    for mode in ALL {
                        if mode == Mode::Adaptive && !self.choice.experimental {
                            continue;
                        }
                        let selected = self.choice.mode == mode;
                        let (rect, response) = ui.allocate_exact_size(
                            vec2(ui.available_width(), 59. * scale),
                            Sense::click(),
                        );
                        let response = response.on_hover_cursor(CursorIcon::PointingHand);
                        if response.clicked() {
                            self.select(mode)
                        }
                        let accent = crate::theme::accent();
                        let p = ui.painter();
                        if selected || response.hovered() {
                            p.rect_filled(
                                rect,
                                11,
                                if selected {
                                    crate::theme::selection()
                                } else {
                                    Color32::from_black_alpha(9)
                                },
                            );
                        }
                        let ring = rect.left_center() + vec2(17. * scale, 0.);
                        p.circle_stroke(
                            ring,
                            7. * scale,
                            Stroke::new(1.5 * scale, if selected { accent } else { Color32::GRAY }),
                        );
                        if selected {
                            p.circle_filled(ring, 4. * scale, accent);
                        }
                        let start = ring + vec2(18. * scale, 0.);
                        p.text(
                            start - vec2(0., 10. * scale),
                            Align2::LEFT_CENTER,
                            mode.label(),
                            FontId::proportional(15. * scale),
                            Color32::from_rgb(26, 37, 54),
                        );
                        p.text(
                            start + vec2(0., 10. * scale),
                            Align2::LEFT_CENTER,
                            mode.detail(),
                            FontId::proportional(12.5 * scale),
                            Color32::from_rgb(76, 90, 108),
                        );
                    }
                });
                ui.add_space(9. * scale);
                card.show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    self.status(ui);
                });
                ui.add_space(9. * scale);
                self.idle.show(ui, card, scale);
                if self.choice.experimental {
                    ui.add_space(9. * scale);
                    let managed = self
                        .report
                        .as_ref()
                        .is_some_and(|r| r.system == SystemProfile::ManagedExternally);
                    self.hardware.show(ui, card, managed);
                } else {
                    self.hardware.hide();
                }
            });
    }
}
