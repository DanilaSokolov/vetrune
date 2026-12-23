//! Vetrune Power. Only the session shell applies profiles. Sampling is read-only.
pub(crate) mod idle;
#[cfg(target_os = "linux")]
mod ppd;
mod profile;
pub use profile::{ProfilePanel, select_profile};
mod history;
mod indicator;
pub(crate) mod sensors;
mod supply;
#[cfg(target_os = "linux")]
mod upower;
pub use history::{Point, recent};
pub use indicator::{Indicator, indicator_button};
pub use supply::{Status, Supply};

use crate::i18n::tr;
use std::{
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(serde::Serialize)]
pub struct Sample {
    pub unix_seconds: u64,
    pub source: &'static str,
    pub supply: Supply,
    pub profile: profile::Plan,
    pub sensors: sensors::Sensors,
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn battery(root: &Path, live: bool) -> (Supply, &'static str) {
    let physical = supply::read(root);
    // DisplayDevice is an aggregate. Keep physical battery counts and AC
    // detection, and only fill gaps from the same direction of energy flow.
    #[cfg(target_os = "linux")]
    if live && let Some(mut display) = upower::read() {
        display.online = physical.online.or(display.online);
        if physical.batteries > 0 {
            display.batteries = physical.batteries;
            display.cycles = if physical.batteries == 1 {
                physical.cycles.or(display.cycles)
            } else {
                None
            };
            display.health = physical.health.or(display.health);
            display.full_wh = display.full_wh.or(physical.full_wh);
            if display.energy_wh == Some(0.) && display.percent.is_some_and(|v| v > 0.) {
                display.energy_wh = None;
            }
            display.energy_wh = display.energy_wh.or(physical.energy_wh);
            display.percent = display.percent.or(physical.percent);
            if display.status == Status::Unknown {
                display.status = physical.status;
            }
            if display.status == physical.status {
                display.watts = display.watts.or(physical.watts);
                display.remaining_minutes =
                    display.remaining_minutes.or(physical.remaining_minutes);
            }
        }
        return (display, "upower");
    }
    let _ = live;
    let source = if physical.batteries == 0 && physical.online.is_none() {
        "unavailable"
    } else {
        "sysfs"
    };
    (physical, source)
}

impl Sample {
    pub fn read(sysfs: Option<&Path>) -> Self {
        let root = sysfs.unwrap_or(Path::new("/sys"));
        let (supply, source) = battery(root, sysfs.is_none());
        Self {
            unix_seconds: now(),
            source,
            profile: profile::Plan::for_supply(&supply),
            supply,
            sensors: sensors::read(root),
        }
    }
}

impl Supply {
    pub fn label(&self) -> &str {
        tr(match self.status {
            _ if self.batteries == 0 => "No system battery detected",
            Status::Charging => "Charging",
            Status::Discharging => "Discharging",
            Status::Full => "Fully charged",
            Status::Idle => "Not charging",
            Status::Unknown => "Battery status unavailable",
        })
    }
    pub fn charge(&self) -> String {
        self.percent
            .map(|p| format!("{p:.0}%"))
            .unwrap_or_else(|| "—".into())
    }
    pub fn time_label(&self) -> &str {
        tr(if self.status == Status::Charging {
            "Time to full"
        } else {
            "Time remaining"
        })
    }
    pub fn time(&self) -> String {
        self.remaining_minutes
            .map(|m| {
                format!(
                    "≈ {} {} {:02} {}",
                    m / 60,
                    tr("power.hour"),
                    m % 60,
                    tr("power.minute")
                )
            })
            .unwrap_or_else(|| "—".into())
    }
    pub fn rate(&self) -> String {
        self.watts
            .map(|w| format!("{w:.1} {}", tr("power.watt")))
            .unwrap_or_else(|| "—".into())
    }
    pub fn rate_label(&self) -> &str {
        tr(match self.status {
            Status::Charging => "Charging power",
            Status::Discharging => "Discharge power",
            _ => "Battery power",
        })
    }
}

fn open_monitor() {
    if let Ok(mut child) = std::env::current_exe()
        .and_then(|exe| std::process::Command::new(exe).arg("--energy").spawn())
    {
        std::thread::spawn(move || child.wait());
    }
}
