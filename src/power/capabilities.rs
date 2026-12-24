//! Read-only power-control capabilities exposed by Linux sysfs.
//!
//! This module only inspects policy and battery files.  It never writes to
//! sysfs, starts a helper, or opens a GPU device, so a capability refresh is
//! safe to run from the desktop's telemetry path.

use serde::Serialize;
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, Default, Serialize)]
pub(crate) struct Capabilities {
    /// Kernel CPU frequency driver, for example `amd-pstate` or `intel_pstate`.
    pub(crate) cpu_scaling_driver: Option<String>,
    /// Current energy-performance preference of the first CPU policy.
    pub(crate) epp: Option<String>,
    /// Values accepted by that policy's EPP sysfs attribute.
    pub(crate) epp_available: Vec<String>,
    #[serde(flatten)]
    pub(crate) hardware: super::hardware::Hardware,
    /// Whether at least one battery exposes a charge threshold control.
    pub(crate) charge_thresholds: bool,
}

/// Read capabilities below a Linux sysfs mount, normally `/sys`.
pub(super) fn read(root: &Path) -> Capabilities {
    let policy = first_policy(root);
    let policy_file = |name: &str| policy.as_ref().and_then(|path| read_trim(&path.join(name)));
    let epp_available = policy
        .as_ref()
        .and_then(|path| read_trim(&path.join("energy_performance_available_preferences")))
        .map(|value| words(&value))
        .unwrap_or_default();

    Capabilities {
        cpu_scaling_driver: policy_file("scaling_driver"),
        epp: policy_file("energy_performance_preference"),
        epp_available,
        hardware: super::hardware::scan(root),
        charge_thresholds: has_charge_threshold(root),
    }
}

fn first_policy(root: &Path) -> Option<PathBuf> {
    let path = root.join("devices/system/cpu/cpufreq");
    fs::read_dir(path)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let index = name.to_str()?.strip_prefix("policy")?.parse::<u32>().ok()?;
            entry.path().is_dir().then(|| (index, entry.path()))
        })
        .min_by_key(|(index, _)| *index)
        .map(|(_, path)| path)
}

fn has_charge_threshold(root: &Path) -> bool {
    let power = root.join("class/power_supply");
    fs::read_dir(power)
        .ok()
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.is_dir())
        .any(|battery| {
            if !read_trim(&battery.join("type"))
                .is_some_and(|kind| kind.eq_ignore_ascii_case("battery"))
                || read_trim(&battery.join("scope"))
                    .is_some_and(|s| s.eq_ignore_ascii_case("device"))
                || read_trim(&battery.join("present")).as_deref() == Some("0")
            {
                return false;
            }
            [
                "charge_control_start_threshold",
                "charge_control_end_threshold",
                "charge_start_threshold",
                "charge_stop_threshold",
            ]
            .into_iter()
            .any(|file| battery.join(file).is_file())
        })
}

fn read_trim(path: &Path) -> Option<String> {
    let value = fs::read_to_string(path).ok()?;
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

fn words(value: &str) -> Vec<String> {
    value.split_whitespace().map(str::to_owned).collect()
}
