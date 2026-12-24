//! Linux power-supply reader used by power-bench.
//!
//! This module only reads sysfs. It does not change any power policy and
//! does not use voltage_now, because that value moves with load and makes a
//! battery comparison noisy. Charge counters are converted with the battery's
//! design voltage when an energy counter is unavailable.

use std::fs;
use std::path::Path;
use std::process::Command;

use super::Reading;

const DEFAULT_SYSFS_ROOT: &str = "/sys/class/power_supply";
const MICRO: f64 = 1_000_000.0;

/// Read the live power-supply state from the host.
pub fn read() -> Result<Reading, String> {
    read_from(Path::new(DEFAULT_SYSFS_ROOT))
}

/// Read the power-supply state below root.
///
/// root is the power-supply directory itself, not its parent. This makes
/// the parser usable with a copied sysfs snapshot while keeping the normal
/// path in read.
pub fn read_from(root: &Path) -> Result<Reading, String> {
    let entries =
        fs::read_dir(root).map_err(|error| format!("cannot read {}: {error}", root.display()))?;

    let mut batteries = Vec::new();
    let mut adapter_online = false;
    let mut adapter_seen = false;

    for entry in entries {
        let entry =
            entry.map_err(|error| format!("cannot enumerate {}: {error}", root.display()))?;
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }

        if read_trimmed(&path.join("scope"))
            .is_some_and(|scope| scope.eq_ignore_ascii_case("device"))
        {
            continue;
        }
        let kind = read_trimmed(&path.join("type")).ok_or("Cannot identify power supply")?;
        if kind.eq_ignore_ascii_case("battery") {
            if read_trimmed(&path.join("present")).is_some_and(|present| present == "0") {
                continue;
            }
            batteries.push(read_battery(&path).map_err(|error| {
                format!("cannot read system battery {}: {error}", path.display())
            })?);
            continue;
        }

        // AC adapters expose online=1. Kernels use Mains, USB, USB_C,
        // Wireless and vendor-specific names for the same online signal.
        if let Some(state) = read_trimmed(&path.join("online")) {
            adapter_seen = true;
            let online = state
                .parse::<u32>()
                .map_err(|_| "Invalid power supply online value")?;
            adapter_online |= online != 0;
        }
    }

    if batteries.is_empty() {
        return Err(format!(
            "no readable battery with energy or charge counters under {}",
            root.display()
        ));
    }

    let energy_wh: f64 = batteries.iter().map(|battery| battery.energy_wh).sum();
    let full_wh: f64 = batteries.iter().map(|battery| battery.full_wh).sum();
    if !(energy_wh.is_finite() && full_wh.is_finite() && full_wh > 0.0) {
        return Err("battery counters are not finite or have no full capacity".to_owned());
    }

    let percent = (energy_wh / full_wh * 100.0).clamp(0.0, 100.0);
    let discharging = batteries.iter().any(|battery| battery.discharging);
    let charging = batteries.iter().any(|battery| battery.charging);

    // A weak charger can coexist with discharge. Require an explicit AC signal.
    if !adapter_seen {
        return Err("Cannot verify AC state. No online counter available".into());
    }
    let on_ac = adapter_online || charging;

    Ok(Reading {
        energy_wh,
        full_wh,
        percent,
        packs: batteries.len() as u32,
        on_ac,
        discharging,
        estimated: batteries.iter().any(|battery| battery.estimated),
    })
}

/// Return a short platform label suitable for a benchmark report.
pub fn os() -> Result<String, String> {
    let distro = read_os_release_name().unwrap_or_else(|| "Linux".to_owned());
    let kernel = Command::new("uname")
        .args(["-s", "-r"])
        .output()
        .map_err(|error| format!("cannot query kernel version: {error}"))?;
    if !kernel.status.success() {
        return Err("uname failed while querying kernel version".to_owned());
    }

    let kernel = String::from_utf8_lossy(&kernel.stdout).trim().to_owned();
    if kernel.is_empty() {
        return Err("uname returned an empty kernel version".to_owned());
    }
    Ok(format!("Linux {distro}; kernel {kernel}"))
}

#[derive(Debug, Clone, Copy)]
struct BatteryReading {
    energy_wh: f64,
    full_wh: f64,
    estimated: bool,
    discharging: bool,
    charging: bool,
}

fn read_battery(path: &Path) -> Result<BatteryReading, String> {
    let status = read_trimmed(&path.join("status")).unwrap_or_default();
    let discharging = status.eq_ignore_ascii_case("discharging");
    let charging = status.eq_ignore_ascii_case("charging");

    // energy_* values are reported in microwatt-hours and are preferred
    // because they already account for the pack's current voltage.
    if let (Some(now), Some(full)) = (
        nonnegative_number(&path.join("energy_now")),
        positive_number(&path.join("energy_full")),
    ) {
        return Ok(BatteryReading {
            energy_wh: now / MICRO,
            full_wh: full / MICRO,
            estimated: false,
            discharging,
            charging,
        });
    }

    // Older drivers expose charge_* in microamp-hours. Convert using the
    // design voltage only. This is marked as an estimate and never uses
    // voltage_now.
    let charge_now = nonnegative_number(&path.join("charge_now")).ok_or_else(|| {
        "energy_now/energy_full or charge_now/charge_full counters are required".to_owned()
    })?;
    let charge_full = positive_number(&path.join("charge_full")).ok_or_else(|| {
        "energy_now/energy_full or charge_now/charge_full counters are required".to_owned()
    })?;
    let design_voltage = positive_number(&path.join("voltage_min_design"))
        .ok_or_else(|| "voltage_min_design is required for charge counters".to_owned())?;

    // charge [microamp-hours] * voltage [microvolts] / 10^12 = Wh.
    let energy_wh = charge_now * design_voltage / 1_000_000_000_000.0;
    let full_wh = charge_full * design_voltage / 1_000_000_000_000.0;
    if !(energy_wh.is_finite() && full_wh.is_finite() && full_wh > 0.0) {
        return Err("battery counters are not finite or have no full capacity".to_owned());
    }

    Ok(BatteryReading {
        energy_wh,
        full_wh,
        estimated: true,
        discharging,
        charging,
    })
}

fn read_trimmed(path: &Path) -> Option<String> {
    fs::read_to_string(path)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

fn positive_number(path: &Path) -> Option<f64> {
    read_trimmed(path)?
        .parse::<f64>()
        .ok()
        .filter(|value| value.is_finite() && *value > 0.0)
}

fn nonnegative_number(path: &Path) -> Option<f64> {
    read_trimmed(path)?
        .parse::<f64>()
        .ok()
        .filter(|value| value.is_finite() && *value >= 0.0)
}
fn read_os_release_name() -> Option<String> {
    let contents = fs::read_to_string("/etc/os-release").ok()?;
    let value = contents
        .lines()
        .find_map(|line| line.strip_prefix("PRETTY_NAME="))
        .or_else(|| contents.lines().find_map(|line| line.strip_prefix("NAME=")))?;
    Some(unquote(value))
}

fn unquote(value: &str) -> String {
    let value = value.trim();
    if value.len() >= 2
        && ((value.starts_with('"') && value.ends_with('"'))
            || (value.starts_with('\'') && value.ends_with('\'')))
    {
        value[1..value.len() - 1].to_owned()
    } else {
        value.to_owned()
    }
}
