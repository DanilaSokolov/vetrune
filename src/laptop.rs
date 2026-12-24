//! Snapshot once per wizard. DMI labels the laptop, PCI selects packages.
//! Never force a module or change the Live system.
use crate::i18n::tr;
use eframe::egui::Ui;
use serde::Serialize;
use std::{collections::BTreeSet, fs, path::Path};

#[derive(Default, Serialize)]
pub struct Hardware {
    model: String,
    family: Option<&'static str>,
    portable: bool,
    battery: bool,
    platform_profiles: String,
    modules: Vec<String>,
    devices: Vec<Device>,
    cpu: Option<&'static str>,
}

#[derive(Serialize)]
struct Device {
    kind: &'static str,
    vendor: u16,
    pci_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    gpu_name: Option<String>,
    driver: Option<String>,
}

fn read(root: &Path, file: &str) -> String {
    fs::read_to_string(root.join(file))
        .unwrap_or_default()
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(128)
        .collect()
}

// Some DMI fields include the model and a dotted revision in one string.
// A bare firmware version or a longer, unrelated model must not match.
fn sdnb_m16ia(field: &str) -> bool {
    let upper = field.to_ascii_uppercase();
    let id = upper.strip_prefix("SDEVICES LLC ").unwrap_or(&upper);
    if id == "SDNB-M16IA" {
        return true;
    }
    let Some(revision) = id.strip_prefix("SDNB-M16IA_V") else {
        return false;
    };
    let mut parts = revision.split('.');
    (0..3).all(|_| {
        parts
            .next()
            .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
    }) && parts.next().is_none()
}

fn family(vendor: &str, fields: &[String], model: &str) -> Option<&'static str> {
    if fields.iter().any(|s| sdnb_m16ia(s)) {
        return Some("SDEVICES SDNB-M16iA");
    }
    let maker = vendor.to_ascii_uppercase();
    let name = model.to_ascii_uppercase();
    // A generic S14 name is ambiguous. Require the brand and match entire
    // DMI fields separately, so a version string cannot extend a model name.
    let ninkear = maker
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|s| s == "NINKEAR");
    let mut base_s14 = false;
    for field in fields {
        let compact = field.to_ascii_uppercase().replace([' ', '-', '_'], "");
        match compact
            .strip_prefix("NINKEAR")
            .or_else(|| ninkear.then_some(compact.as_str()))
        {
            Some("S14PRO") => return Some("Ninkear S14 Pro"),
            Some("S14") => base_s14 = true,
            _ => {}
        }
    }
    if base_s14 {
        return Some("Ninkear S14");
    }

    if maker.contains("LENOVO") && name.contains("THINKPAD") {
        return Some("Lenovo ThinkPad");
    }
    if maker.contains("ASUS") {
        if name.contains("ZEPHYRUS") {
            return Some("ASUS ROG Zephyrus");
        }
        if name.contains("ROG") {
            return Some("ASUS ROG");
        }
    }
    if maker.contains("DELL") {
        for (pattern, family) in [
            ("XPS 13", "Dell XPS 13"),
            ("XPS 15", "Dell XPS 15"),
            ("XPS 16", "Dell XPS 16"),
            ("XPS 93", "Dell XPS 13"),
            ("XPS 95", "Dell XPS 15"),
            ("XPS 9640", "Dell XPS 16"),
        ] {
            if name.contains(pattern) {
                return Some(family);
            }
        }
        if name
            .split_whitespace()
            .any(|word| matches!(word, "G3" | "G5" | "G7" | "G15" | "G16"))
        {
            return Some("Dell G Series");
        }
    }
    None
}

pub(crate) fn identify(root: &Path) -> (String, Option<&'static str>) {
    let dmi = root.join("class/dmi/id");
    let vendor = read(&dmi, "sys_vendor");
    let mut names = Vec::new();
    for field in ["product_name", "product_version", "product_family"] {
        let name = read(&dmi, field);
        if !matches!(
            name.as_str(),
            "" | "Not Specified" | "Default string" | "To be filled by O.E.M."
        ) && !names.contains(&name)
        {
            names.push(name);
        }
    }
    if names.is_empty()
        || (vendor.eq_ignore_ascii_case("SDEVICES LLC")
            && !names
                .iter()
                .any(|s| s.to_ascii_uppercase().contains("SDNB-")))
    {
        for field in ["board_name", "bios_version"] {
            let value = read(&dmi, field);
            if sdnb_m16ia(&value) {
                names.push(value);
                break;
            }
        }
    }
    let model = names.join(" · ");
    let family = family(&vendor, &names, &model);
    (model, family)
}

impl Hardware {
    pub fn scan(root: &Path) -> Self {
        let dmi = root.join("class/dmi/id");
        let (model, family) = identify(root);
        let battery = fs::read_dir(root.join("class/power_supply"))
            .into_iter()
            .flatten()
            .flatten()
            .any(|e| {
                read(&e.path(), "type") == "Battery"
                    && read(&e.path(), "scope") != "Device"
                    && read(&e.path(), "present") != "0"
            });
        let portable = battery
            || matches!(
                read(&dmi, "chassis_type").as_str(),
                "8" | "9" | "10" | "14" | "30" | "31" | "32"
            )
            || family.is_some_and(|f| f != "ASUS ROG");
        let modules = [
            "thinkpad_acpi",
            "asus_wmi",
            "asus_nb_wmi",
            "asus_armoury",
            "dell_laptop",
            "dell_wmi",
            "dell_smm_hwmon",
            "alienware_wmi",
            "intel_pstate",
            "amd_pstate",
            "vetrune_power",
        ]
        .into_iter()
        .filter(|m| root.join("module").join(m).is_dir())
        .map(str::to_owned)
        .collect();
        let mut devices = vec![];
        for entry in fs::read_dir(root.join("bus/pci/devices"))
            .into_iter()
            .flatten()
            .flatten()
        {
            let path = entry.path();
            let hex =
                |file| u32::from_str_radix(read(&path, file).trim_start_matches("0x"), 16).ok();
            let (Some(class), Some(vendor), Some(id)) =
                (hex("class"), hex("vendor"), hex("device"))
            else {
                continue;
            };
            let kind = match class >> 8 {
                0x0280 => "WLAN",
                0x0200 => "Ethernet",
                0x0401 | 0x0403 | 0x0480 => "Audio",
                0x0300..=0x03ff => "GPU",
                _ => continue,
            };
            let driver = fs::read_link(path.join("driver"))
                .ok()
                .and_then(|p| Some(p.file_name()?.to_str()?.to_owned()));
            // Integrated Radeon devices can share a PCI ID. Prefer the
            // driver's product name and never infer a GPU from the laptop.
            let pci_id = format!("{vendor:04x}:{id:04x}");
            let gpu_name = (kind == "GPU")
                .then(|| {
                    ["product_name", "label"]
                        .into_iter()
                        .map(|field| read(&path, field))
                        .find(|value| !value.is_empty())
                        .unwrap_or_else(|| {
                            crate::graphics::pci_name(
                                &format!("{vendor:04x}"),
                                &format!("{id:04x}"),
                            )
                        })
                })
                .filter(|label| !label.ends_with(&pci_id));
            devices.push(Device {
                kind,
                vendor: vendor as u16,
                pci_id,
                gpu_name,
                driver,
            });
        }
        devices.sort_by(|a, b| a.pci_id.cmp(&b.pci_id));
        let cpu = if root == Path::new("/sys") {
            fs::read_to_string("/proc/cpuinfo")
                .unwrap_or_default()
                .lines()
                .find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    if k.trim() != "vendor_id" {
                        return None;
                    }
                    match v.trim() {
                        "GenuineIntel" => Some("Intel"),
                        "AuthenticAMD" => Some("AMD"),
                        _ => None,
                    }
                })
        } else {
            None
        };
        Self {
            model,
            family,
            portable,
            battery,
            modules,
            devices,
            cpu,
            platform_profiles: read(root, "firmware/acpi/platform_profile_choices"),
        }
    }

    fn recommendations(&self, os: Os) -> BTreeSet<&'static str> {
        let mut packages = BTreeSet::new();
        if !self.portable {
            return packages;
        }
        let mut add = |arch: &'static str, debian: &'static str, fedora: &'static str| {
            let name = match os {
                Os::Arch => arch,
                Os::Debian => debian,
                Os::Fedora => fedora,
            };
            if !name.is_empty() {
                packages.insert(name);
            }
        };
        // Arch's base image already selects CPU microcode and linux-firmware.
        match self.cpu {
            Some("Intel") => add("", "intel-microcode", "microcode_ctl"),
            Some("AMD") => add("", "amd64-microcode", "amd-ucode-firmware"),
            _ => {}
        }
        for d in &self.devices {
            match (d.kind, d.vendor) {
                ("GPU", 0x8086) => add(
                    "intel-media-driver",
                    "intel-media-va-driver",
                    "libva-intel-media-driver",
                ),
                // Arch ships the Radeon VA-API driver in the base mesa package.
                ("GPU", 0x1002) => add("", "mesa-va-drivers", "mesa-va-drivers"),
                ("Audio", 0x8086 | 0x1022) => {
                    add("alsa-ucm-conf", "alsa-ucm-conf", "alsa-ucm");
                    if d.vendor == 0x8086 || d.driver.as_deref().is_some_and(|s| s.contains("sof"))
                    {
                        add("sof-firmware", "firmware-sof-signed", "alsa-sof-firmware");
                    }
                }
                ("WLAN", 0x8086) => add("", "firmware-iwlwifi", "iwlwifi-mvm-firmware"),
                ("WLAN", 0x168c | 0x17cb) => add("", "firmware-atheros", "atheros-firmware"),
                ("WLAN", 0x14c3) => add("", "firmware-mediatek", "mt7xxx-firmware"),
                ("WLAN", 0x10ec) | ("Ethernet", 0x10ec) => {
                    add("", "firmware-realtek", "realtek-firmware")
                }
                ("WLAN", 0x14e4) => add("", "firmware-brcm80211", "brcmfmac-firmware"),
                _ => {}
            }
        }
        packages
    }

    pub fn report(&self) -> serde_json::Value {
        serde_json::json!({"hardware": self, "candidates": {
            "arch": self.recommendations(Os::Arch),"debian": self.recommendations(Os::Debian),
            "fedora": self.recommendations(Os::Fedora)}})
    }
}

#[derive(Clone, Copy)]
pub enum Os {
    Arch,
    Debian,
    Fedora,
}

pub struct Plan {
    hardware: Hardware,
    suggested: BTreeSet<&'static str>,
    available: Option<BTreeSet<&'static str>>,
    pub boost: bool,
}

impl Plan {
    pub fn new(os: Os, preview: bool) -> Self {
        let hardware = if preview {
            Hardware::default()
        } else {
            Hardware::scan(Path::new("/sys"))
        };
        Self {
            suggested: hardware.recommendations(os),
            boost: hardware.battery,
            hardware,
            available: None,
        }
    }

    // Do not introduce a competing power manager to an existing installation.
    pub fn fresh_install(&mut self, os: Os) {
        if self.hardware.battery {
            self.suggested.insert("upower");
            self.suggested.insert("iw");
            self.suggested.insert(match os {
                Os::Fedora => "tuned-ppd",
                Os::Debian | Os::Arch => "power-profiles-daemon",
            });
        }
    }

    // Keep the optional software list and the driver page in sync. Never
    // reselect a package after the user has unchecked it.
    pub fn seed(&mut self, has: impl Fn(&str) -> bool, selected: &mut BTreeSet<String>) {
        if self.available.is_some() {
            return;
        }
        let available: BTreeSet<_> = self.suggested.iter().copied().filter(|p| has(p)).collect();
        selected.extend(
            available
                .iter()
                .take(64usize.saturating_sub(selected.len()))
                .map(|p| p.to_string()),
        );
        self.available = Some(available);
    }

    pub fn show(&self, ui: &mut Ui, selected: &mut BTreeSet<String>) {
        let h = &self.hardware;
        if !h.portable {
            return;
        }
        ui.separator();
        ui.strong(h.family.unwrap_or_else(|| tr("Laptop hardware")));
        if !h.model.is_empty() {
            ui.small(&h.model);
        }
        for d in &h.devices {
            ui.small(format!(
                "{}  ·  {}  ·  {}",
                d.gpu_name.as_deref().unwrap_or(d.kind),
                d.pci_id,
                d.driver
                    .as_deref()
                    .unwrap_or_else(|| tr("No driver bound in Live"))
            ));
        }
        if !h.modules.is_empty() {
            ui.small(h.modules.join(", "));
        }
        if !h.platform_profiles.is_empty() {
            ui.small(format!("ACPI  ·  {}", h.platform_profiles));
        }
        if !self.suggested.is_empty() {
            ui.label(tr("Optional firmware, audio and video packages"));
        }
        for &name in &self.suggested {
            if let Some(available) = &self.available {
                if !available.contains(name) {
                    ui.weak(format!("{name}  ·  {}", tr("Missing from local catalog")));
                    continue;
                }
                let mut enabled = selected.contains(name);
                if ui
                    .add_enabled(
                        enabled || selected.len() < 64,
                        eframe::egui::Checkbox::new(&mut enabled, name),
                    )
                    .changed()
                {
                    if enabled {
                        selected.insert(name.into());
                    } else {
                        selected.remove(name);
                    }
                }
            } else {
                ui.spinner();
                break;
            }
        }
    }

    pub fn power(&mut self, ui: &mut Ui) {
        if self.hardware.battery {
            ui.checkbox(
                &mut self.boost,
                tr("Performance on AC, Power Saver on battery"),
            );
            ui.small(tr(
                "When disabled, AC uses Balanced. System profile support depends on the hardware.",
            ));
        }
    }
}
