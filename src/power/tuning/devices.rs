//! Conservative discovery of devices that can enter a lower-power runtime state.
//!
//! Discovery is deliberately read-only.  The caller is responsible for showing a
//! confirmation and for writing a value through the privileged helper.  This
//! module only returns controls for values whose current state can be restored.

use super::{Kind, Knob, read, writable};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub(super) fn scan(root: &Path, mask: u8, out: &mut Vec<Knob>) {
    let root = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    if mask & Kind::Aspm.bit() != 0 {
        scan_aspm(&root, out);
    }
    if mask & Kind::Usb.bit() != 0 {
        scan_usb(&root, out);
    }
    if mask & (Kind::Nvme.bit() | Kind::Gpu.bit()) == 0 {
        return;
    }

    let pci = root.join("bus/pci/devices");
    let devices = pci_devices(&pci);
    if mask & Kind::Nvme.bit() != 0 {
        scan_nvme(&devices, out);
    }
    if mask & Kind::Gpu.bit() != 0 {
        scan_gpu(&root, &devices, out);
    }
}

fn scan_aspm(root: &Path, out: &mut Vec<Knob>) {
    let path = root.join("module/pcie_aspm/parameters/policy");
    let Some(policy) = read(&path) else { return };
    let choices: Vec<_> = policy
        .split_whitespace()
        .map(|part| part.trim_matches(['[', ']']))
        .collect();
    if !choices.contains(&"powersave") || !writable(&path) {
        return;
    }
    let selected: Vec<_> = policy
        .split_whitespace()
        .filter_map(|part| part.strip_prefix('[')?.strip_suffix(']'))
        .collect();
    if selected.len() != 1 || !matches!(selected[0], "default" | "performance" | "powersave") {
        // A missing or ambiguous active policy is unsafe to change. Never
        // silently replace the more aggressive powersupersave policy.
        return;
    }
    let current = selected[0];
    out.push(Knob {
        kind: Kind::Aspm,
        id: "pcie-aspm".into(),
        path,
        current: current.into(),
        saving: "powersave".into(),
        identity: "pcie:aspm".into(),
        status: None,
    });
}

fn scan_usb(root: &Path, out: &mut Vec<Knob>) {
    let base = root.join("bus/usb/devices");
    let mut entries: Vec<_> = fs::read_dir(base)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_str()?.to_owned();
            // Interfaces have names such as 2-1:1.0.  Runtime PM belongs to
            // the parent USB device, so inspect the parent only once.
            (!name.contains(':') && name.contains('-') && entry.path().is_dir())
                .then_some((name, entry.path()))
        })
        .collect();
    entries.sort_by(|a, b| a.0.cmp(&b.0));

    for (id, device) in entries {
        if !is_idle_uvc_camera(&device) {
            continue;
        }
        let control = device.join("power/control");
        let Some(current) = read(&control).filter(|value| matches!(value.as_str(), "on" | "auto"))
        else {
            continue;
        };
        if !writable(&control) {
            continue;
        }
        let Some(vendor) = read(&device.join("idVendor")) else {
            continue;
        };
        let Some(product) = read(&device.join("idProduct")) else {
            continue;
        };
        let status = read(&device.join("power/runtime_status"));
        // Runtime PM must be exposed by a bound driver. An active device is
        // valid: writing `auto` lets the kernel suspend it after it goes idle.
        // A negative autosuspend delay explicitly disables this capability.
        if !runtime_pm_capable(&device) {
            continue;
        }
        let Some(devnum) = read(&device.join("devnum")) else {
            continue;
        };
        out.push(Knob {
            kind: Kind::Usb,
            id: format!("usb-{id}"),
            path: control,
            current,
            saving: "auto".into(),
            identity: format!("usb:{vendor}:{product}:{devnum}"),
            status,
        });
    }
}

fn is_idle_uvc_camera(device: &Path) -> bool {
    let Ok(entries) = fs::read_dir(device) else {
        return false;
    };
    let mut video = false;
    for entry in entries {
        let Ok(entry) = entry else { return false };
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if !name.contains(':') || !entry.path().is_dir() {
            continue;
        }
        if !read(&entry.path().join("bInterfaceClass"))
            .is_some_and(|s| s.eq_ignore_ascii_case("0e"))
        {
            return false;
        }
        video = true;
    }
    // UVC devices expose video-class interfaces.  A composite device that also
    // exposes HID, mass-storage, hub, or an unknown interface is excluded.
    video
}

fn runtime_pm_capable(device: &Path) -> bool {
    if !device.join("driver").exists() {
        return false;
    }
    if !matches!(
        read(&device.join("power/runtime_status")).as_deref(),
        Some("active" | "suspended")
    ) || read(&device.join("power/runtime_enabled"))
        .is_some_and(|state| state.contains("disabled"))
    {
        return false;
    }
    read(&device.join("power/autosuspend_delay_ms"))
        .and_then(|value| value.parse::<i64>().ok())
        .is_some_and(|delay| delay >= 0)
}

#[derive(Clone)]
struct PciDevice {
    id: String,
    path: PathBuf,
    class: String,
    boot_vga: Option<bool>,
    vendor: Option<String>,
    device: Option<String>,
    control: Option<(PathBuf, String)>,
    runtime_status: Option<String>,
    runtime_enabled: Option<String>,
    driver_bound: bool,
}

fn pci_devices(base: &Path) -> Vec<PciDevice> {
    let mut devices: Vec<_> = fs::read_dir(base)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let id = entry.file_name().to_str()?.to_owned();
            if !valid_pci_id(&id) || !entry.path().is_dir() {
                return None;
            }
            let path = entry.path();
            let class = read(&path.join("class"))?.to_ascii_lowercase();
            if !is_gpu(&class) && !is_nvme(&class) {
                return None;
            }
            let control_path = path.join("power/control");
            let control = read(&control_path)
                .filter(|v| matches!(v.as_str(), "on" | "auto"))
                .map(|current| (control_path, current));
            Some(PciDevice {
                id,
                path,
                class,
                boot_vga: read(&entry.path().join("boot_vga")).and_then(|v| match v.as_str() {
                    "0" => Some(false),
                    "1" => Some(true),
                    _ => None,
                }),
                vendor: read(&entry.path().join("vendor")),
                device: read(&entry.path().join("device")),
                control,
                runtime_status: read(&entry.path().join("power/runtime_status")),
                runtime_enabled: read(&entry.path().join("power/runtime_enabled")),
                driver_bound: entry.path().join("driver").exists(),
            })
        })
        .collect();
    devices.sort_by(|a, b| a.id.cmp(&b.id));
    devices
}

fn scan_nvme(devices: &[PciDevice], out: &mut Vec<Knob>) {
    for device in devices {
        if !is_nvme(&device.class) {
            continue;
        }
        let Some((path, current)) = &device.control else {
            continue;
        };
        if !writable(path) || !pci_runtime_pm_capable(device) {
            continue;
        }
        let vendor = device.vendor.as_deref().unwrap_or("unknown");
        let product = device.device.as_deref().unwrap_or("unknown");
        out.push(Knob {
            kind: Kind::Nvme,
            id: format!("nvme-{}", device.id),
            path: path.clone(),
            current: current.clone(),
            saving: "auto".into(),
            identity: format!("pci:{vendor}:{product}:{}:nvme", device.id),
            status: device.runtime_status.clone(),
        });
    }
}

fn scan_gpu(root: &Path, devices: &[PciDevice], out: &mut Vec<Knob>) {
    // Require a known internal panel on the boot GPU.  A boot_vga bit by itself
    // does not prove that the machine is using an internal display.
    let primary = devices.iter().filter(|device| {
        is_gpu(&device.class)
            && device.boot_vga == Some(true)
            && is_intel_or_amd(device.vendor.as_deref())
            && drm_outputs(root, &device.path).is_some_and(|outputs| outputs.internal_connected)
    });
    if primary.count() != 1 {
        return;
    }
    for device in devices {
        // Intel integrated graphics are not treated as a removable device.
        // AMD and NVIDIA secondary controllers are accepted, including 3D
        // class 0302 devices that do not expose boot_vga.
        let secondary = device.boot_vga == Some(false)
            || (device.boot_vga.is_none()
                && device.class.trim_start_matches("0x").starts_with("030200"));
        if !is_gpu(&device.class)
            || !secondary
            || !is_amd_or_nvidia(device.vendor.as_deref())
            || !is_discrete_class(&device.class)
            || drm_outputs(root, &device.path).is_none_or(|outputs| outputs.connected > 0)
        {
            continue;
        }
        let Some((path, current)) = &device.control else {
            continue;
        };
        if !writable(path) || !pci_runtime_pm_capable(device) {
            continue;
        }
        out.push(Knob {
            kind: Kind::Gpu,
            id: format!("gpu-{}", device.id),
            path: path.clone(),
            current: current.clone(),
            saving: "auto".into(),
            identity: format!(
                "pci:{}:{}:{}:gpu",
                device.vendor.as_deref().unwrap_or("unknown"),
                device.device.as_deref().unwrap_or("unknown"),
                device.id
            ),
            status: device.runtime_status.clone(),
        });
    }
}

fn pci_runtime_pm_capable(device: &PciDevice) -> bool {
    device.driver_bound
        && device
            .runtime_enabled
            .as_deref()
            .is_none_or(|value| !value.contains("disabled"))
        && device
            .runtime_status
            .as_deref()
            .is_some_and(|value| matches!(value, "active" | "suspended"))
}

#[derive(Default)]
struct DrmOutputs {
    internal_connected: bool,
    connected: usize,
}

fn drm_outputs(root: &Path, pci: &Path) -> Option<DrmOutputs> {
    let pci = fs::canonicalize(pci).ok()?;
    let base = root.join("class/drm");
    let entries: Vec<_> = fs::read_dir(base).ok()?.flatten().collect();
    let mut card_found = false;
    let mut outputs = DrmOutputs::default();
    for entry in entries {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if !name.starts_with("card") {
            continue;
        }
        let associated = fs::canonicalize(entry.path())
            .ok()
            .is_some_and(|path| path.starts_with(&pci));
        if !associated {
            continue;
        }
        if !name.contains('-') {
            card_found = true;
            continue;
        }
        let Some(status) = read(&entry.path().join("status")) else {
            return None;
        };
        if !matches!(status.as_str(), "connected" | "disconnected") {
            return None;
        }
        if status == "connected" {
            outputs.connected += 1;
            if name.to_ascii_lowercase().contains("edp") {
                outputs.internal_connected = true;
            }
        }
    }
    card_found.then_some(outputs)
}

fn is_intel_or_amd(vendor: Option<&str>) -> bool {
    vendor.is_some_and(|vendor| matches!(vendor.trim_start_matches("0x"), "8086" | "1002" | "1022"))
}

fn is_amd_or_nvidia(vendor: Option<&str>) -> bool {
    vendor.is_some_and(|vendor| matches!(vendor.trim_start_matches("0x"), "1002" | "1022" | "10de"))
}

fn is_discrete_class(class: &str) -> bool {
    let class = class.trim_start_matches("0x");
    class.starts_with("030000") || class.starts_with("030200")
}

fn is_nvme(class: &str) -> bool {
    class.trim_start_matches("0x").starts_with("010802")
}

fn is_gpu(class: &str) -> bool {
    class.trim_start_matches("0x").starts_with("03")
}

fn valid_pci_id(id: &str) -> bool {
    id.len() == 12
        && id.chars().enumerate().all(|(index, c)| {
            if matches!(index, 4 | 7) {
                c == ':'
            } else if index == 10 {
                c == '.'
            } else {
                c.is_ascii_hexdigit()
            }
        })
}
