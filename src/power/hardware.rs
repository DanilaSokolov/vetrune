//! Read-only discovery of controls exposed by the kernel for Vetrune Power.
//!
//! This module never writes sysfs and never opens a device.  It reports only
//! the standard cpufreq, power-supply and hwmon attributes that a separate,
//! privileged helper may later choose to use.  In particular, `Fan::writable`
//! is true only for a named thinkpad-acpi hwmon device.  Generic hwmon files
//! are telemetry-only because their `pwm*_enable` semantics are vendor-
//! specific and a write can interfere with firmware thermal protection.

use serde::Serialize;
use std::{fs, path::Path};

#[derive(Clone, Debug, Default, Serialize)]
pub(crate) struct Hardware {
    pub(crate) cpus: Vec<Cpu>,
    pub(crate) batteries: Vec<Battery>,
    pub(crate) fans: Vec<Fan>,
    pub(crate) platform_profile: Option<String>,
    pub(crate) platform_profile_available: Vec<String>,
    pub(crate) platform_writable: bool,
}

#[derive(Clone, Debug, Default, Serialize)]
pub(crate) struct Cpu {
    pub(crate) id: String,
    pub(crate) driver: String,
    /// Requested policy bounds, in kHz.
    pub(crate) min: u64,
    pub(crate) max: u64,
    /// Hardware-reported bounds, in kHz.
    pub(crate) low: u64,
    pub(crate) high: u64,
    pub(crate) current: Option<u64>,
    pub(crate) frequencies: Vec<u64>,
    /// Both policy bounds have the sysfs write bit set. This is not a check of
    /// the current user's access and does not imply the helper is authorized.
    pub(crate) writable: bool,
}

#[derive(Clone, Debug, Default, Serialize)]
pub(crate) struct Battery {
    pub(crate) id: String,
    pub(crate) start: Option<u64>,
    pub(crate) end: Option<u64>,
    pub(crate) start_writable: bool,
    pub(crate) end_writable: bool,
}

#[derive(Clone, Debug, Default, Serialize)]
pub(crate) struct Fan {
    pub(crate) id: String,
    pub(crate) channel: u32,
    pub(crate) name: String,
    pub(crate) rpm: Option<u64>,
    pub(crate) mode: Option<u64>,
    /// Writable fan control is deliberately restricted to verified
    /// thinkpad-acpi hwmon entries. Generic hwmon devices remain read-only.
    pub(crate) writable: bool,
}

/// Scan kernel interfaces below `root`, normally `/sys`.
pub(crate) fn scan(root: &Path) -> Hardware {
    let platform = root.join("firmware/acpi/platform_profile");
    let platform_profile = read_trim(&platform);
    let platform_profile_available: Vec<_> =
        read_trim(&root.join("firmware/acpi/platform_profile_choices"))
            .unwrap_or_default()
            .split_whitespace()
            .filter(|s| {
                matches!(
                    *s,
                    "low-power"
                        | "cool"
                        | "quiet"
                        | "balanced"
                        | "balanced-performance"
                        | "performance"
                        | "max-power"
                )
            })
            .map(str::to_owned)
            .collect();
    Hardware {
        platform_writable: platform_profile
            .as_ref()
            .is_some_and(|p| platform_profile_available.contains(p))
            && write_bit(&platform),
        platform_profile,
        platform_profile_available,
        cpus: scan_cpus(root),
        batteries: scan_batteries(root),
        fans: scan_fans(root),
    }
}

fn scan_cpus(root: &Path) -> Vec<Cpu> {
    let base = root.join("devices/system/cpu/cpufreq");
    let mut policies = read_dirs(&base, valid_policy_id);
    policies.sort_by_key(|(id, _)| numeric_suffix(id, "policy").unwrap_or(u32::MAX));
    policies
        .into_iter()
        .filter_map(|(id, path)| {
            let driver = read_trim(&path.join("scaling_driver"))?;
            let min_path = path.join("scaling_min_freq");
            let max_path = path.join("scaling_max_freq");
            let mut cpu = Cpu {
                id,
                driver,
                min: read_u64(&min_path)?,
                max: read_u64(&max_path)?,
                low: read_u64(&path.join("cpuinfo_min_freq"))?,
                high: read_u64(&path.join("cpuinfo_max_freq"))?,
                current: read_u64(&path.join("scaling_cur_freq")),
                frequencies: read_trim(&path.join("scaling_available_frequencies"))
                    .map(|value| values(&value))
                    .unwrap_or_default(),
                writable: write_bit(&min_path) && write_bit(&max_path),
            };
            cpu.writable &= cpu.low > 0
                && cpu.low <= cpu.min
                && cpu.min <= cpu.max
                && cpu.max <= cpu.high
                && cpu.low < cpu.high;
            cpu.frequencies.sort_unstable();
            cpu.frequencies.dedup();
            Some(cpu)
        })
        .collect()
}

fn scan_batteries(root: &Path) -> Vec<Battery> {
    let base = root.join("class/power_supply");
    let mut entries = read_dirs(&base, valid_component_id);
    entries.sort_by(|(a, _), (b, _)| a.cmp(b));
    entries
        .into_iter()
        .filter_map(|(id, path)| {
            if !read_trim(&path.join("type"))
                .is_some_and(|value| value.eq_ignore_ascii_case("battery"))
                || read_trim(&path.join("scope"))
                    .is_some_and(|value| value.eq_ignore_ascii_case("device"))
                || read_u64(&path.join("present")) == Some(0)
            {
                return None;
            }
            let start_path = threshold_path(&path, "charge_control_start_threshold");
            let end_path = threshold_path(&path, "charge_control_end_threshold");
            if start_path.is_none() && end_path.is_none() {
                return None;
            }
            let start = start_path.as_deref().and_then(read_u64);
            let end = end_path.as_deref().and_then(read_u64);
            let valid = start_path.is_some() == start.is_some()
                && end_path.is_some() == end.is_some()
                && start.unwrap_or(0) < end.unwrap_or(100)
                && end.unwrap_or(100) <= 100;
            Some(Battery {
                id,
                start,
                end,
                start_writable: valid && start_path.as_deref().is_some_and(write_bit),
                end_writable: valid && end_path.as_deref().is_some_and(write_bit),
            })
        })
        .collect()
}

fn scan_fans(root: &Path) -> Vec<Fan> {
    let base = root.join("class/hwmon");
    let mut devices = read_dirs(&base, valid_hwmon_id);
    devices.sort_by_key(|(id, _)| numeric_suffix(id, "hwmon").unwrap_or(u32::MAX));
    let mut fans = Vec::new();
    for (id, path) in devices {
        let name = read_trim(&path.join("name")).unwrap_or_default();
        let trusted = matches!(
            name.to_ascii_lowercase().as_str(),
            "thinkpad" | "thinkpad_acpi"
        );
        let mut channels: Vec<_> = fs::read_dir(&path)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let file = e.file_name();
                let file = file.to_str()?;
                numeric_suffix(file.strip_suffix("_input")?, "fan")
            })
            .collect();
        channels.sort_unstable();
        for channel in channels {
            let rpm_path = path.join(format!("fan{channel}_input"));
            let mode_path = path.join(format!("pwm{channel}_enable"));
            let rpm = read_u64(&rpm_path);
            let mode = read_u64(&mode_path);
            if rpm.is_none() && mode.is_none() {
                continue;
            }
            fans.push(Fan {
                id: id.clone(),
                channel,
                name: name.clone(),
                rpm,
                mode,
                writable: trusted
                    && channel == 1
                    && matches!(mode, Some(1 | 2))
                    && write_bit(&mode_path)
                    && thinkpad_control(root, mode),
            });
        }
    }
    fans
}

pub(crate) const WATCHDOG: &str = "bus/platform/drivers/thinkpad_hwmon/fan_watchdog";
pub(crate) const FAN: &str = "/proc/acpi/ibm/fan";

fn thinkpad_control(root: &Path, mode: Option<u64>) -> bool {
    // Never mix a diagnostics snapshot with the host's procfs.
    if root != Path::new("/sys")
        || !matches!(
            read_trim(&root.join("module/thinkpad_acpi/parameters/fan_control")).as_deref(),
            Some("Y" | "1")
        )
    {
        return false;
    }
    let watchdog = root.join(WATCHDOG);
    let info = read_trim(Path::new(FAN)).unwrap_or_default();
    info.lines()
        .any(|line| line.starts_with("commands:") && line.contains("0-7, auto"))
        && write_bit(Path::new(FAN))
        && (mode == Some(1) || (write_bit(&watchdog) && read_u64(&watchdog) == Some(0)))
}

fn threshold_path(base: &Path, name: &str) -> Option<std::path::PathBuf> {
    let path = base.join(name);
    path.is_file().then_some(path)
}

fn read_dirs(base: &Path, valid: fn(&str) -> bool) -> Vec<(String, std::path::PathBuf)> {
    fs::read_dir(base)
        .ok()
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let id = entry.file_name().to_str()?.to_owned();
            valid(&id)
                .then(|| (id, entry.path()))
                .filter(|(_, path)| path.is_dir())
        })
        .collect()
}

fn valid_policy_id(id: &str) -> bool {
    numeric_suffix(id, "policy").is_some()
}

fn valid_hwmon_id(id: &str) -> bool {
    numeric_suffix(id, "hwmon").is_some()
}

fn valid_component_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id != "."
        && id != ".."
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
}

fn numeric_suffix(id: &str, prefix: &str) -> Option<u32> {
    let suffix = id.strip_prefix(prefix)?;
    (!suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_digit()))
        .then(|| suffix.parse().ok())
        .flatten()
}

fn read_trim(path: &Path) -> Option<String> {
    let value = fs::read_to_string(path).ok()?;
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

fn read_u64(path: &Path) -> Option<u64> {
    read_trim(path)?.parse().ok()
}

fn values(value: &str) -> Vec<u64> {
    value
        .split_whitespace()
        .filter_map(|part| part.parse().ok())
        .collect()
}

#[cfg(unix)]
fn write_bit(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path)
        .map(|metadata| metadata.permissions().mode() & 0o200 != 0)
        .unwrap_or(false)
}

#[cfg(not(unix))]
fn write_bit(_: &Path) -> bool {
    false
}
