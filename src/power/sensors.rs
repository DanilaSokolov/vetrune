//! Low-cost Linux sensor reads used by Vetrune Power.
//!
//! This module reads sysfs only.  It never invokes a helper process, and a
//! missing or malformed sysfs value is represented by `None` instead of a
//! fabricated reading.

use serde::Serialize;
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Sensors {
    pub cpu_mhz: Option<f64>,
    pub cpu_temp_c: Option<f64>,
    pub gpu_mhz: Option<f64>,
    pub gpu_temp_c: Option<f64>,
    pub gpu_name: Option<String>,
}

/// Read the sensors below a Linux sysfs mount, normally `/sys`.
pub fn read(root: &Path) -> Sensors {
    let (gpu_mhz, gpu_temp_c, gpu_name) = active_gpu(root)
        .map(|gpu| (gpu.mhz, gpu.temp_c, gpu.name))
        .unwrap_or_default();
    Sensors {
        cpu_mhz: average_cpu_mhz(root),
        cpu_temp_c: cpu_temperature(root),
        gpu_mhz,
        gpu_temp_c,
        gpu_name,
    }
}

fn read_number(path: &Path) -> Option<f64> {
    let value = fs::read_to_string(path).ok()?.trim().parse::<f64>().ok()?;
    value.is_finite().then_some(value)
}

// sysfs class entries are symlinks. Follow only matching device names.
fn child_dirs(root: &Path) -> Vec<PathBuf> {
    let mut paths: Vec<_> = fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|p| p.is_dir())
        .collect();
    paths.sort();
    paths
}

fn numbered(path: &Path, prefix: &str) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_prefix(prefix))
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

fn average_cpu_mhz(root: &Path) -> Option<f64> {
    let cpu = root.join("devices/system/cpu");
    for (dir, prefix) in [(cpu.join("cpufreq"), "policy"), (cpu.clone(), "cpu")] {
        let mut count = 0;
        let mut total = 0.;
        for entry in child_dirs(&dir).into_iter().filter(|p| numbered(p, prefix)) {
            let path = if prefix == "policy" {
                entry
            } else {
                entry.join("cpufreq")
            };
            if let Some(khz) = ["scaling_cur_freq", "cpuinfo_cur_freq"]
                .into_iter()
                .find_map(|f| read_number(&path.join(f)).filter(|v| *v > 0.))
            {
                total += khz;
                count += 1;
            }
        }
        if count > 0 {
            return Some(total / 1000. / f64::from(count));
        }
    }
    None
}

fn cpu_temperature(root: &Path) -> Option<f64> {
    let mut values = Vec::new();

    let thermal_root = root.join("class/thermal");
    for zone in child_dirs(&thermal_root).into_iter().filter(|path| {
        path.file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with("thermal_zone"))
    }) {
        let kind = fs::read_to_string(zone.join("type"))
            .unwrap_or_default()
            .to_lowercase();
        if is_cpu_source(&kind) {
            add_millidegrees(&mut values, &zone.join("temp"));
        }
    }

    let hwmon_root = root.join("class/hwmon");
    for hwmon in child_dirs(&hwmon_root) {
        let name = fs::read_to_string(hwmon.join("name"))
            .unwrap_or_default()
            .to_lowercase();
        // Avoid polling labels of unrelated controllers and disks.
        if is_cpu_source(&name) {
            for input in temp_inputs(&hwmon) {
                add_millidegrees(&mut values, &input);
            }
        }
    }
    values.into_iter().reduce(f64::max)
}

fn is_cpu_source(value: &str) -> bool {
    [
        "coretemp",
        "k10temp",
        "zenpower",
        "cpu_thermal",
        "cpu-thermal",
        "x86_pkg_temp",
    ]
    .into_iter()
    .any(|part| value.contains(part))
}

fn add_millidegrees(values: &mut Vec<f64>, path: &Path) {
    if let Some(value) = read_number(path).filter(|value| (-100_000. ..=200_000.).contains(value)) {
        values.push(value / 1000.);
    }
}

fn temp_inputs(root: &Path) -> Vec<PathBuf> {
    let mut paths = fs::read_dir(root)
        .ok()
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("temp") && name.ends_with("_input"))
        })
        .collect::<Vec<_>>();
    paths.sort();
    paths
}

#[derive(Default)]
pub(crate) struct Gpu {
    pub mhz: Option<f64>,
    pub temp_c: Option<f64>,
    pub name: Option<String>,
}

fn active_gpu(root: &Path) -> Option<Gpu> {
    let drm_root = root.join("class/drm");
    for card in child_dirs(&drm_root)
        .into_iter()
        .filter(|path| numbered(path, "card"))
    {
        let device = card.join("device");
        // runtime_status is intentionally read before touching GPU hwmon or
        // clock files.  A suspended discrete adapter must stay suspended.
        let Some(status) = fs::read_to_string(device.join("power/runtime_status")).ok() else {
            continue;
        };
        if status.trim() != "active" {
            continue;
        }
        let driver = fs::read_link(device.join("driver")).ok().and_then(|path| {
            path.file_name()
                .map(|name| name.to_string_lossy().to_lowercase())
        });
        if !matches!(driver.as_deref(), Some("i915") | Some("amdgpu")) {
            continue;
        }
        return Some(read_gpu(&card, &device, driver.as_deref()?));
    }
    None
}

pub(crate) fn read_gpu(card: &Path, device: &Path, driver: &str) -> Gpu {
    let mhz = match driver {
        "i915" => [
            card.join("gt/gt0/rps_act_freq_mhz"),
            card.join("gt_act_freq_mhz"),
            card.join("gt/gt0/rps_cur_freq_mhz"),
            card.join("gt_cur_freq_mhz"),
        ]
        .into_iter()
        .find_map(|path| read_number(&path).filter(|value| *value > 0.)),
        "amdgpu" => fs::read_to_string(device.join("pp_dpm_sclk"))
            .ok()
            .and_then(|states| {
                let selected = states.lines().find(|line| line.contains('*'))?;
                selected
                    .to_ascii_lowercase()
                    .split_whitespace()
                    .find_map(|s| {
                        s.trim_end_matches('*')
                            .strip_suffix("mhz")?
                            .parse::<f64>()
                            .ok()
                            .filter(|v| v.is_finite() && *v > 0.)
                    })
            }),
        _ => None,
    };
    let temp_c = child_dirs(&device.join("hwmon"))
        .into_iter()
        .flat_map(|hwmon| temp_inputs(&hwmon))
        .filter_map(|path| read_number(&path).map(|value| value / 1000.))
        .filter(|value| (-100. ..=200.).contains(value))
        .reduce(f64::max);
    let name = ["product_name", "label"]
        .into_iter()
        .find_map(|file| fs::read_to_string(device.join(file)).ok())
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    Gpu {
        mhz,
        temp_c,
        name: name.or_else(|| Some(driver.to_owned())),
    }
}
