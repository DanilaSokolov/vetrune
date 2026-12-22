//! Linux DRM inventory and read-only telemetry shared by Settings and Monitor.
//! All filesystem and driver queries run on callers' worker threads.
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
};
#[cfg(target_os = "linux")]
pub(crate) mod host;
#[cfg(target_os = "linux")]
mod intel;

#[derive(Clone, Debug, Default)]
pub struct Gpu {
    pub id: String,
    pub name: String,
    pub driver: Option<String>,
    pub pci: Option<String>,
    pub link: Option<String>,
    pub total_bytes: Option<u64>,
    pub used_bytes: Option<u64>,
    pub busy_percent: Option<f64>,
    pub temp_c: Option<f64>,
    pub clock_mhz: Option<f64>,
    pub suspended: bool,
    pub host_cores: Option<u32>,
}

#[derive(Default)]
pub struct Sampler {
    names: HashMap<String, String>,
    #[cfg(target_os = "linux")]
    intel: HashMap<String, intel::Counters>,
}

fn read(path: impl AsRef<Path>) -> Option<String> {
    let s = fs::read_to_string(path).ok()?;
    let s = s.trim();
    (!s.is_empty() && !s.chars().any(char::is_control)).then(|| s.to_owned())
}

pub(crate) fn pci_name(vendor: &str, device: &str) -> String {
    let mut label = match vendor {
        "1002" => "AMD",
        "10de" => "NVIDIA",
        "8086" => "Intel",
        "1af4" => "Virtio",
        "15ad" => "VMware",
        "1ab8" => "Parallels",
        _ => "GPU",
    }
    .to_string();
    // hwdata on Arch/Fedora and pci.ids on Debian.
    for path in [
        "/usr/share/hwdata/pci.ids",
        "/usr/share/misc/pci.ids",
        "/usr/share/pci.ids",
    ] {
        let Ok(ids) = fs::read_to_string(path) else {
            continue;
        };
        let mut found = false;
        for line in ids.lines().filter(|s| !s.is_empty() && !s.starts_with('#')) {
            if !line.starts_with('\t') {
                if found {
                    break;
                }
                if let Some((id, name)) = line.split_once(' ') {
                    found = id == vendor;
                    if found && label == "GPU" {
                        label = name.trim().to_owned();
                    }
                }
            } else if found
                && let Some((id, name)) = line[1..].split_once(' ')
                && id == device
            {
                return format!("{label} {}", name.trim());
            }
        }
    }
    format!("{label} {vendor}:{device}")
}

fn pci_id(device: &Path, file: &str) -> Option<String> {
    let input = read(device.join(file))?;
    let id = u16::from_str_radix(input.trim_start_matches("0x"), 16).ok()?;
    Some(format!("{id:04x}"))
}

fn devices() -> Vec<(PathBuf, PathBuf)> {
    let mut cards = Vec::new();
    for entry in fs::read_dir("/sys/class/drm")
        .into_iter()
        .flatten()
        .flatten()
    {
        let name = entry.file_name();
        if !name
            .to_string_lossy()
            .strip_prefix("card")
            .is_some_and(|n| n.parse::<u32>().is_ok())
        {
            continue;
        }
        if let Ok(device) = entry.path().join("device").canonicalize() {
            cards.push((entry.path(), device));
        }
    }
    // Also show unbound devices or an NVIDIA adapter without a DRM node.
    for entry in fs::read_dir("/sys/bus/pci/devices")
        .into_iter()
        .flatten()
        .flatten()
    {
        if !read(entry.path().join("class")).is_some_and(|c| c.starts_with("0x03")) {
            continue;
        }
        if let Ok(device) = entry.path().canonicalize()
            && !cards.iter().any(|(_, d)| d == &device)
        {
            cards.push((entry.path(), device));
        }
    }
    cards.sort_by(|a, b| a.1.cmp(&b.1));
    cards.dedup_by(|a, b| a.1 == b.1);
    cards
}

impl Sampler {
    pub fn sample(&mut self) -> Vec<Gpu> {
        let mut result = Vec::new();
        if let Some(name) = std::env::var("VETRUNE_HOST_GPU")
            .ok()
            .filter(|n| !n.is_empty())
        {
            #[cfg(target_os = "linux")]
            let telemetry = host::sample();
            #[cfg(not(target_os = "linux"))]
            let telemetry: Option<(f64, Option<u64>)> = None;
            result.push(Gpu {
                busy_percent: telemetry.map(|t| t.0),
                used_bytes: telemetry.and_then(|t| t.1),
                id: "macOS".into(),
                name,
                host_cores: std::env::var("VETRUNE_HOST_GPU_CORES")
                    .ok()
                    .and_then(|v| v.parse().ok()),
                ..Default::default()
            });
        }
        let devices = devices();
        // nvidia-smi can initialize other NVIDIA devices in the same machine.
        let allow_smi = !devices
            .iter()
            .any(|(_, d)| pci_id(d, "vendor").as_deref() == Some("10de") && sleeping(d));
        for (card, device) in devices {
            let Some(address) = device.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let driver = fs::read_link(device.join("driver"))
                .ok()
                .and_then(|p| Some(p.file_name()?.to_str()?.to_string()));
            let pci = pci_id(&device, "vendor").zip(pci_id(&device, "device"));
            let suspended = sleeping(&device);
            let name = self
                .names
                .entry(device.to_string_lossy().into_owned())
                .or_insert_with(|| {
                    if !suspended
                        && driver.as_deref() == Some("nvidia")
                        && let Some(model) = nvidia_model(address)
                    {
                        return model;
                    }
                    if let Some((v, d)) = &pci {
                        return pci_name(v, d);
                    }
                    driver.clone().unwrap_or_else(|| address.to_owned())
                })
                .clone();
            let mut info = Gpu {
                id: address.to_owned(),
                name,
                driver,
                suspended,
                pci: pci.map(|(v, d)| format!("{v}:{d}")),
                ..Default::default()
            };
            if !suspended {
                info.link = read(device.join("current_link_speed"))
                    .filter(|s| s.contains("GT/s"))
                    .zip(read(device.join("current_link_width")))
                    .map(|(speed, lanes)| format!("{speed} ×{lanes}"));
                info.total_bytes = read(device.join("mem_info_vram_total"))
                    .and_then(|v| v.parse().ok())
                    .filter(|n| *n > 0);
                info.used_bytes =
                    read(device.join("mem_info_vram_used")).and_then(|v| v.parse().ok());
                info.busy_percent = read(device.join("gpu_busy_percent")).and_then(|v| percent(&v));
                let driver = info.driver.as_deref().unwrap_or_default();
                let sensors = crate::power::sensors::read_gpu(&card, &device, driver);
                info.temp_c = sensors.temp_c;
                info.clock_mhz = sensors.mhz;
                if let Some(name) = sensors.name.filter(|n| n != driver) {
                    info.name = name;
                }
                if driver == "nvidia" && allow_smi {
                    nvidia(&mut info);
                }
                #[cfg(target_os = "linux")]
                if info.driver.as_deref() == Some("i915") && info.busy_percent.is_none() {
                    info.busy_percent = self
                        .intel
                        .entry(info.id.clone())
                        .or_insert_with(|| intel::Counters::open(&device))
                        .sample();
                }
            }
            result.push(info);
        }
        #[cfg(target_os = "linux")]
        self.intel.retain(|id, _| {
            result
                .iter()
                .any(|g| !g.suspended && &g.id == id && g.driver.as_deref() == Some("i915"))
        });
        result
    }
}

fn sleeping(device: &Path) -> bool {
    matches!(
        read(device.join("power/runtime_status")).as_deref(),
        Some("suspended" | "suspending" | "resuming")
    )
}

fn percent(s: &str) -> Option<f64> {
    s.parse().ok().filter(|n| (0.0..=100.).contains(n))
}

fn nvidia_model(address: &str) -> Option<String> {
    let info =
        fs::read_to_string(format!("/proc/driver/nvidia/gpus/{address}/information")).ok()?;
    info.lines()
        .find_map(|l| l.strip_prefix("Model:").map(|v| v.trim().to_owned()))
}

fn nvidia(gpu: &mut Gpu) {
    if !Path::new("/usr/bin/nvidia-smi").is_file() {
        return;
    }
    let Ok(out) = std::process::Command::new("/usr/bin/timeout")
        .args(["-k","0.3","1.5","/usr/bin/nvidia-smi","-i",&gpu.id,
            "--query-gpu=utilization.gpu,memory.used,memory.total,temperature.gpu,clocks.current.graphics,name",
            "--format=csv,noheader,nounits"])
        .env("LC_ALL","C").output() else { return };
    if !out.status.success() {
        return;
    }
    let csv = String::from_utf8_lossy(&out.stdout);
    let fields: Vec<_> = csv.trim().splitn(6, ',').map(str::trim).collect();
    let [busy, used, total, temp, clock, name] = fields.as_slice() else {
        return;
    };
    let mib = |v: &str| v.parse::<u64>().ok()?.checked_mul(1 << 20);
    gpu.busy_percent = percent(busy).or(gpu.busy_percent);
    gpu.used_bytes = mib(used);
    gpu.total_bytes = mib(total);
    gpu.temp_c = temp
        .parse()
        .ok()
        .filter(|v| (-100.0..200.).contains(v))
        .or(gpu.temp_c);
    gpu.clock_mhz = clock
        .parse()
        .ok()
        .filter(|v: &f64| v.is_finite() && *v > 0.);
    if !name.is_empty() && !name.starts_with('[') && *name != "N/A" {
        gpu.name = name.to_string();
    }
}
