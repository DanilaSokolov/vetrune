//! Read-only power-control capabilities exposed by Linux sysfs.
//!
//! Only the hardware card and explicit diagnostics enumerate controls. Live
//! Wi-Fi detection may run iw, never in the periodic battery sampler.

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
    #[cfg(target_os = "linux")]
    pub(crate) optimizations: Vec<super::tuning::Knob>,
    #[cfg(target_os = "linux")]
    pub(crate) iw_installed: Option<bool>,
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

    let hardware = super::hardware::scan(root);
    Capabilities {
        cpu_scaling_driver: policy_file("scaling_driver"),
        epp: policy_file("energy_performance_preference"),
        epp_available,
        charge_thresholds: !hardware.batteries.is_empty(),
        #[cfg(target_os = "linux")]
        optimizations: super::tuning::scan(root, u8::MAX),
        #[cfg(target_os = "linux")]
        iw_installed: (root == Path::new("/sys")).then(super::tuning::wifi_available),
        hardware,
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

fn read_trim(path: &Path) -> Option<String> {
    let value = fs::read_to_string(path).ok()?;
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

fn words(value: &str) -> Vec<String> {
    value.split_whitespace().map(str::to_owned).collect()
}
