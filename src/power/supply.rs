//! Battery and external-power telemetry from Linux power-supply sysfs.
//!
//! The reader intentionally uses only files exposed by the kernel.  Missing or
//! unsupported attributes are reported as `None`, so a machine without a
//! battery remains a valid result instead of producing synthetic values.

use serde::{Deserialize, Serialize};
use std::{fs, path::Path};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Status {
    #[default]
    Unknown,
    Charging,
    Discharging,
    Full,
    Idle,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Supply {
    pub batteries: usize,
    /// Whether a non-battery power supply reports that it is online.
    /// `None` means that no online-capable supply was exposed by sysfs.
    pub online: Option<bool>,
    /// Current lid state from UPower, when the machine exposes a lid.
    /// This is telemetry only.  Suspend and lid policy remain logind's job.
    pub lid_closed: Option<bool>,
    pub status: Status,
    pub percent: Option<f64>,
    /// Absolute battery transfer rate in watts.  This is charging or
    /// discharging power, not total system consumption.
    pub watts: Option<f64>,
    pub energy_wh: Option<f64>,
    pub full_wh: Option<f64>,
    pub health: Option<f64>,
    pub cycles: Option<u64>,
    pub remaining_minutes: Option<u64>,
}

#[derive(Clone, Copy, Debug, Default)]
struct Battery {
    status: Status,
    capacity: Option<f64>,
    now_wh: Option<f64>,
    full_wh: Option<f64>,
    design_wh: Option<f64>,
    watts: Option<f64>,
    cycles: Option<u64>,
    time_to_empty: Option<u64>,
    time_to_full: Option<u64>,
}

/// Read the battery and charger state below `root`, normally `/sys`.
pub fn read(root: &Path) -> Supply {
    let power_supply = root.join("class/power_supply");
    let Ok(entries) = fs::read_dir(power_supply) else {
        return Supply::default();
    };

    let mut batteries = Vec::new();
    let mut online_values = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if text(&path, "scope").is_some_and(|v| v.eq_ignore_ascii_case("device")) {
            continue;
        }
        if text(&path, "type").is_some_and(|kind| kind.eq_ignore_ascii_case("battery")) {
            if integer(&path, "present") != Some(0) {
                batteries.push(read_battery(&path));
            }
        } else if let Some(value @ (0 | 1)) = integer(&path, "online") {
            online_values.push(value == 1);
        }
    }
    let online = (!online_values.is_empty()).then(|| online_values.into_iter().any(|v| v));
    let mut result = Supply {
        batteries: batteries.len(),
        online,
        ..Supply::default()
    };
    if batteries.is_empty() {
        return result;
    }

    result.energy_wh = complete_sum(&batteries, |b| b.now_wh);
    result.full_wh = complete_sum(&batteries, |b| b.full_wh);
    result.health = match (result.full_wh, complete_sum(&batteries, |b| b.design_wh)) {
        (Some(full), Some(design)) if design > 0.0 => {
            Some((100.0 * full / design).clamp(0.0, 100.0))
        }
        _ => None,
    };
    result.percent = match (result.energy_wh, result.full_wh) {
        (Some(now), Some(full)) if full > 0.0 => Some((100.0 * now / full).clamp(0.0, 100.0)),
        _ => complete_average(&batteries, |b| b.capacity).map(|value| value.clamp(0.0, 100.0)),
    };
    result.status = aggregate_status(&batteries);
    result.cycles = (batteries.len() == 1)
        .then(|| batteries[0].cycles)
        .flatten();
    if matches!(result.status, Status::Charging | Status::Discharging) {
        result.watts = complete_sum(&batteries, |b| match b.status {
            Status::Idle | Status::Full => Some(0.),
            _ => b.watts,
        })
        .filter(|value| value.is_finite() && *value > 0.0);
        result.remaining_minutes = transfer_minutes(&batteries, &result);
    }
    result
}

fn read_battery(path: &Path) -> Battery {
    let status = match text(path, "status").as_deref() {
        Some(value) if value.eq_ignore_ascii_case("charging") => Status::Charging,
        Some(value) if value.eq_ignore_ascii_case("discharging") => Status::Discharging,
        Some(value) if value.eq_ignore_ascii_case("full") => Status::Full,
        Some(value)
            if value.eq_ignore_ascii_case("not charging") || value.eq_ignore_ascii_case("idle") =>
        {
            Status::Idle
        }
        _ => Status::Unknown,
    };
    let voltage_now = positive(path, "voltage_now").map(|value| value / 1_000_000.0);
    // Charge counters are in µAh.  Use the same design voltage for both
    // present and full charge so their ratio stays internally consistent.
    let charge_voltage = positive(path, "voltage_min_design")
        .map(|value| value / 1_000_000.0)
        .or(voltage_now);
    let now_wh = nonnegative(path, "energy_now")
        .map(|value| value / 1_000_000.0)
        .or_else(|| charge_wh(path, "charge_now", charge_voltage));
    let full_wh = nonnegative(path, "energy_full")
        .map(|value| value / 1_000_000.0)
        .or_else(|| charge_wh(path, "charge_full", charge_voltage))
        .filter(|v| *v > 0.);
    let design_wh = nonnegative(path, "energy_full_design")
        .map(|value| value / 1_000_000.0)
        .or_else(|| charge_wh(path, "charge_full_design", charge_voltage))
        .filter(|v| *v > 0.);
    let watts = magnitude(path, "power_now")
        .filter(|v| *v > 0.)
        .map(|value| value / 1_000_000.0)
        .or_else(|| {
            let current = magnitude(path, "current_now")? / 1_000_000.0;
            Some(current * voltage_now?)
        })
        .filter(|value| value.is_finite() && *value > 0.0)
        .filter(|_| matches!(status, Status::Charging | Status::Discharging));
    Battery {
        status,
        capacity: percentage(path, "capacity").or_else(|| {
            let charge = nonnegative(path, "charge_now")?;
            Some(100. * charge / positive(path, "charge_full")?)
        }),
        now_wh,
        full_wh,
        design_wh,
        watts,
        cycles: nonnegative_u64(path, "cycle_count"),
        time_to_empty: nonnegative_u64(path, "time_to_empty_now"),
        time_to_full: nonnegative_u64(path, "time_to_full_now"),
    }
}

fn aggregate_status(batteries: &[Battery]) -> Status {
    let charging = batteries.iter().any(|b| b.status == Status::Charging);
    let discharging = batteries.iter().any(|b| b.status == Status::Discharging);
    if charging && discharging {
        return Status::Unknown;
    }
    if discharging {
        return Status::Discharging;
    }
    if charging {
        return Status::Charging;
    }
    if batteries.iter().all(|b| b.status == Status::Full) {
        return Status::Full;
    }
    if batteries
        .iter()
        .all(|b| b.status == Status::Idle || b.status == Status::Full)
    {
        return Status::Idle;
    }
    Status::Unknown
}

fn text(path: &Path, name: &str) -> Option<String> {
    fs::read_to_string(path.join(name))
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

fn integer(path: &Path, name: &str) -> Option<i64> {
    text(path, name)?.parse().ok()
}

fn positive(path: &Path, name: &str) -> Option<f64> {
    let value = integer(path, name)? as f64;
    (value > 0.0).then_some(value)
}

fn charge_wh(path: &Path, name: &str, voltage: Option<f64>) -> Option<f64> {
    Some(nonnegative(path, name)? / 1_000_000.0 * voltage?)
}

fn percentage(path: &Path, name: &str) -> Option<f64> {
    integer(path, name)
        .map(|value| value as f64)
        .filter(|value| (0.0..=100.0).contains(value))
}

fn nonnegative(path: &Path, name: &str) -> Option<f64> {
    let value = integer(path, name)? as f64;
    (value >= 0.0).then_some(value)
}

fn nonnegative_u64(path: &Path, name: &str) -> Option<u64> {
    let value = integer(path, name)?;
    u64::try_from(value).ok()
}

fn magnitude(path: &Path, name: &str) -> Option<f64> {
    Some((integer(path, name)? as f64).abs())
}

fn complete_average(batteries: &[Battery], field: fn(&Battery) -> Option<f64>) -> Option<f64> {
    Some(complete_sum(batteries, field)? / batteries.len() as f64)
}

fn complete_sum(batteries: &[Battery], field: fn(&Battery) -> Option<f64>) -> Option<f64> {
    batteries.iter().map(field).sum()
}

fn transfer_minutes(batteries: &[Battery], supply: &Supply) -> Option<u64> {
    if let [b] = batteries {
        let seconds = match b.status {
            Status::Discharging => b.time_to_empty,
            Status::Charging => b.time_to_full,
            _ => None,
        };
        if let Some(seconds) = seconds.filter(|v| *v > 0) {
            return Some(seconds.div_ceil(60));
        }
    }
    let energy = supply.energy_wh?;
    let remaining = match supply.status {
        Status::Discharging => energy,
        Status::Charging => (supply.full_wh? - energy).max(0.0),
        _ => return None,
    };
    Some((remaining / supply.watts? * 60.).round() as u64)
}
