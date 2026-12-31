//! Shared Debian/Fedora component selection for the graphical setup wizard.
//!
//! Repository discovery is read-only and runs off the UI thread. Installation
//! code receives only validated package names from [`Selection::packages`].
use crate::i18n::tr;
use eframe::egui::*;
use std::{
    collections::BTreeSet,
    fs,
    process::Command,
    sync::mpsc::{self, Receiver, TryRecvError},
};

const MAX_NAME: usize = 96;
const MAX_EXTRA: usize = 64;
const ROW_HEIGHT: f32 = 29.;

const DEBIAN_RECOMMENDED: &[&str] = &[
    "firefox-esr",
    "network-manager",
    "pipewire",
    "pipewire-pulse",
    "pulseaudio-utils",
    "wireplumber",
    "bluez",
    "libspa-0.2-bluetooth",
    "network-manager-openvpn",
    "xdg-desktop-portal",
    "xdg-desktop-portal-wlr",
    "grim",
    "slurp",
    "fonts-dejavu",
];
const FEDORA_RECOMMENDED: &[&str] = &[
    "firefox",
    "NetworkManager",
    "pipewire",
    "pipewire-pulseaudio",
    "pulseaudio-utils",
    "wireplumber",
    "bluez",
    "NetworkManager-openvpn",
    "xdg-desktop-portal",
    "xdg-desktop-portal-wlr",
    "grim",
    "slurp",
    "dejavu-sans-fonts",
];

const DEBIAN_DRIVERS: &[&str] = &[
    "mesa-vulkan-drivers",
    "libgl1-mesa-dri",
    "firmware-amd-graphics",
    "firmware-intel-graphics",
    "firmware-nvidia-graphics",
];
const FEDORA_DRIVERS: &[&str] = &[
    "mesa-vulkan-drivers",
    "mesa-dri-drivers",
    "amd-gpu-firmware",
    "intel-gpu-firmware",
    "nvidia-gpu-firmware",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kernel {
    Current,
    DebianAmd64,
    DebianRtAmd64,
    Fedora,
    FedoraDebug,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DriverMode {
    Automatic,
    Manual,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GpuVendor {
    Intel,
    Amd,
    Nvidia,
    Other,
}

#[derive(Clone, Copy, Debug)]
struct Gpu {
    vendor: GpuVendor,
    vendor_id: u16,
    device_id: u16,
}

impl Gpu {
    fn label(self) -> String {
        let name = match self.vendor {
            GpuVendor::Intel => "Intel",
            GpuVendor::Amd => "AMD",
            GpuVendor::Nvidia => "NVIDIA",
            GpuVendor::Other => "Other",
        };
        format!("{name} · {:04x}:{:04x}", self.vendor_id, self.device_id)
    }
}

/// Kernel, graphics driver and optional repository package choices shared by
/// Debian and Fedora. This type is intentionally independent from either
/// distro's privileged installation backend.
pub struct Selection {
    debian: bool,
    pub(crate) laptop: crate::laptop::Plan,
    kernel: Kernel,
    driver_mode: DriverMode,
    gpus: Vec<Gpu>,
    drivers: BTreeSet<String>,
    software: BTreeSet<String>,
    catalog: Vec<String>,
    query: String,
    loading: Option<Receiver<(Vec<String>, bool)>>,
    repository_available: bool,
}

impl Selection {
    pub fn new(debian: bool, live: bool, preview: bool, ctx: &Context) -> Self {
        let os = if debian {
            crate::laptop::Os::Debian
        } else {
            crate::laptop::Os::Fedora
        };
        let mut laptop = crate::laptop::Plan::new(os, preview);
        if live {
            laptop.fresh_install(os);
        }
        let gpus = if preview {
            vec![Gpu {
                vendor: GpuVendor::Amd,
                vendor_id: 0x1002,
                device_id: 0x1681,
            }]
        } else {
            detect_gpus()
        };
        let drivers = automatic_drivers(debian, &gpus);
        let (tx, rx) = mpsc::channel();
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            let mut packages = if preview {
                recommended(debian)
                    .iter()
                    .map(|name| name.to_string())
                    .collect()
            } else {
                query_repository(debian)
            };
            let available = !packages.is_empty();
            if !available {
                packages = recommended(debian)
                    .iter()
                    .filter(|name| valid_package_name(name))
                    .map(|name| (*name).to_owned())
                    .collect();
            }
            packages.sort();
            packages.dedup();
            let _ = tx.send((packages, available));
            repaint.request_repaint();
        });
        Self {
            debian,
            laptop,
            kernel: Kernel::Current,
            driver_mode: DriverMode::Automatic,
            gpus,
            drivers,
            software: BTreeSet::new(),
            catalog: Vec::new(),
            query: String::new(),
            loading: Some(rx),
            repository_available: true,
        }
    }

    pub fn kernel(&mut self, ui: &mut Ui) {
        self.kernel_choice(
            ui,
            Kernel::Current,
            "Keep current kernel",
            "No kernel package is added.",
        );
        if self.debian {
            self.kernel_choice(
                ui,
                Kernel::DebianAmd64,
                "Debian standard kernel",
                "linux-image-amd64 · recommended for everyday use",
            );
            self.kernel_choice(
                ui,
                Kernel::DebianRtAmd64,
                "Debian real-time kernel",
                "linux-image-rt-amd64 · for latency-sensitive workloads",
            );
        } else {
            self.kernel_choice(
                ui,
                Kernel::Fedora,
                "Fedora standard kernel",
                "kernel · recommended for everyday use",
            );
            self.kernel_choice(
                ui,
                Kernel::FedoraDebug,
                "Fedora debug kernel",
                "kernel-debug · diagnostics only, not for daily use",
            );
        }
        ui.small(RichText::new(tr(
            "The base kernel is kept as a reserve so the system can still boot if the selected kernel has a problem.",
        )));
    }

    fn kernel_choice(&mut self, ui: &mut Ui, value: Kernel, title: &str, detail: &str) {
        super::card(ui, |ui| {
            ui.radio_value(&mut self.kernel, value, RichText::new(tr(title)).strong());
            ui.horizontal_wrapped(|ui| {
                ui.add_space(18.);
                ui.label(RichText::new(tr(detail)).size(14.).weak());
            });
        });
    }

    pub fn drivers(&mut self, ui: &mut Ui) {
        self.poll_repository();
        ui.label(tr(
            "Automatic mode uses PCI hardware detection. Manual mode lets you correct the selection.",
        ));
        ui.horizontal(|ui| {
            ui.selectable_value(
                &mut self.driver_mode,
                DriverMode::Automatic,
                tr("Automatic"),
            );
            ui.selectable_value(&mut self.driver_mode, DriverMode::Manual, tr("Manual"));
        });
        ui.add_space(4.);
        if self.gpus.is_empty() {
            ui.label(tr(
                "No graphics controller was detected. Automatic mode adds no GPU package, so offline installation remains possible.",
            ));
        } else {
            ui.label(tr("Detected PCI graphics hardware:"));
            for gpu in &self.gpus {
                ui.label(format!("  • {}", gpu.label()));
            }
        }
        if self.driver_mode == DriverMode::Automatic {
            self.drivers = automatic_drivers(self.debian, &self.gpus);
            let selected = self.drivers.iter().cloned().collect::<Vec<_>>().join(", ");
            ui.label(format!(
                "{}: {}",
                tr("Selected driver packages"),
                if self.drivers.is_empty() {
                    tr("None").to_owned()
                } else {
                    selected
                }
            ));
        } else {
            ui.label(tr("Correct the automatically detected packages:"));
            let options = if self.debian {
                DEBIAN_DRIVERS
            } else {
                FEDORA_DRIVERS
            };
            ScrollArea::vertical()
                .id_salt("selection-driver-list")
                .max_height(ROW_HEIGHT * 8. + 8.)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    for name in options {
                        let mut selected = self.drivers.contains(*name);
                        if ui.checkbox(&mut selected, *name).changed() {
                            if selected {
                                self.drivers.insert((*name).to_owned());
                            } else {
                                self.drivers.remove(*name);
                            }
                        }
                    }
                });
        }
        ui.small(RichText::new(tr(
            "The installer uses Mesa and firmware packages from the distribution repositories.",
        )));
        self.laptop.show(ui, &mut self.software);
    }

    pub fn software(&mut self, ui: &mut Ui) {
        self.poll_repository();
        ui.label(tr(
            "Choose optional packages from the current Debian or Fedora repository.",
        ));
        let search = ui.add_sized(
            [ui.available_width(), 31.],
            TextEdit::singleline(&mut self.query)
                .hint_text(tr("Search packages"))
                .char_limit(MAX_NAME),
        );
        if search.changed() {
            ui.ctx().request_repaint();
        }
        if self.loading.is_some() {
            ui.spinner();
            ui.label(tr("Loading repository packages…"));
            return;
        }
        if !self.repository_available {
            ui.colored_label(
                Color32::from_rgb(165, 94, 24),
                tr("Repository index unavailable; showing safe recommended packages."),
            );
        }
        let query = self.query.trim().to_ascii_lowercase();
        let mut rows = self
            .catalog
            .iter()
            .filter(|name| query.is_empty() || name.to_ascii_lowercase().contains(&query))
            .filter(|name| !self.drivers.contains(*name))
            .filter(|name| !is_kernel_name(name) && !is_fingerprint_package(name))
            .take(256)
            .cloned()
            .collect::<Vec<_>>();
        if query.is_empty() {
            let mut top: Vec<_> = recommended(self.debian)
                .iter()
                .chain(
                    [
                        "gimp",
                        "git",
                        "htop",
                        "vlc",
                        "inkscape",
                        "blender",
                        "neovim",
                        "kdenlive",
                        "libreoffice",
                    ]
                    .iter(),
                )
                .filter_map(|name| {
                    self.catalog
                        .binary_search_by(|pkg| pkg.as_str().cmp(name))
                        .ok()
                        .map(|i| self.catalog[i].clone())
                })
                .collect();
            rows.retain(|n| !top.contains(n));
            top.extend(rows);
            rows = top;
        } else {
            rows.sort_by_key(|n| {
                let name = n.to_ascii_lowercase();
                (name != query, !name.starts_with(&query))
            });
        }
        if rows.is_empty() {
            ui.label(tr("No matching packages"));
            return;
        }
        ScrollArea::vertical()
            .id_salt("selection-software-list")
            .max_height(ROW_HEIGHT * 8. + 8.)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                for name in rows {
                    let mut selected = self.software.contains(&name);
                    let enabled = selected || self.software.len() < MAX_EXTRA;
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(enabled, Checkbox::new(&mut selected, &name))
                            .changed()
                        {
                            if selected {
                                self.software.insert(name.clone());
                            } else {
                                self.software.remove(&name);
                            }
                        }
                        if self.software.len() >= MAX_EXTRA && !selected {
                            ui.small(RichText::new(tr("Limit reached")).weak());
                        }
                    });
                }
            });
        ui.small(format!(
            "{}: {}/{}",
            tr("Selected optional packages"),
            self.software.len(),
            MAX_EXTRA
        ));
    }

    pub(crate) fn debian_plan(&self) -> (&'static str, Vec<String>, Vec<String>) {
        let kernel = match self.kernel {
            Kernel::DebianRtAmd64 => "linux-image-rt-amd64",
            _ => "linux-image-amd64",
        };
        (
            kernel,
            self.drivers.iter().cloned().collect(),
            self.software
                .iter()
                .filter(|name| !self.drivers.contains(*name) && !name.starts_with("linux-image-"))
                .cloned()
                .collect(),
        )
    }

    pub fn packages(&self) -> Vec<String> {
        let mut packages = Vec::new();
        match self.kernel {
            Kernel::Current => {}
            Kernel::DebianAmd64 => packages.push("linux-image-amd64".to_owned()),
            Kernel::DebianRtAmd64 => packages.push("linux-image-rt-amd64".to_owned()),
            Kernel::Fedora => packages.push("kernel".to_owned()),
            Kernel::FedoraDebug => packages.push("kernel-debug".to_owned()),
        }
        packages.extend(self.drivers.iter().cloned());
        packages.extend(self.software.iter().take(MAX_EXTRA).cloned());
        packages
            .into_iter()
            .filter(|name| valid_package_name(name) && !is_fingerprint_package(name))
            .collect()
    }

    pub fn summary(&self, ui: &mut Ui) {
        ui.strong(tr("Selection summary"));
        ui.label(format!("{}: {}", tr("Kernel"), tr(self.kernel_title())));
        let packages = self.packages();
        ui.label(format!(
            "{}: {}",
            tr("Packages to install"),
            if packages.is_empty() {
                tr("None").to_owned()
            } else {
                packages.join(", ")
            }
        ));
        if self.kernel == Kernel::FedoraDebug {
            ui.colored_label(
                Color32::from_rgb(166, 88, 25),
                tr("The debug kernel is intended for diagnostics, not everyday use."),
            );
        }
        if packages.is_empty() {
            ui.small(RichText::new(tr(
                "No kernel or GPU package was selected; this plan remains offline-friendly.",
            )));
        }
    }

    fn kernel_title(&self) -> &'static str {
        match self.kernel {
            Kernel::Current => "Keep current kernel",
            Kernel::DebianAmd64 => "Debian standard kernel",
            Kernel::DebianRtAmd64 => "Debian real-time kernel",
            Kernel::Fedora => "Fedora standard kernel",
            Kernel::FedoraDebug => "Fedora debug kernel",
        }
    }

    fn poll_repository(&mut self) {
        let Some(rx) = &self.loading else {
            return;
        };
        match rx.try_recv() {
            Ok((packages, available)) => {
                self.repository_available = available;
                self.catalog = packages;
                self.loading = None;
            }
            Err(TryRecvError::Disconnected) => {
                self.repository_available = false;
                self.catalog = recommended(self.debian)
                    .iter()
                    .map(|name| (*name).to_owned())
                    .collect();
                self.catalog.sort();
                self.loading = None;
            }
            Err(TryRecvError::Empty) => {}
        }
        if self.loading.is_none() {
            self.laptop.seed(
                |name| {
                    self.repository_available
                        && self
                            .catalog
                            .binary_search_by(|p| p.as_str().cmp(name))
                            .is_ok()
                },
                &mut self.software,
            );
        }
    }
}

fn recommended(debian: bool) -> &'static [&'static str] {
    if debian {
        DEBIAN_RECOMMENDED
    } else {
        FEDORA_RECOMMENDED
    }
}

fn query_repository(debian: bool) -> Vec<String> {
    let output = if debian {
        Command::new("/usr/bin/apt-cache").arg("pkgnames").output()
    } else {
        let Some(dnf) = crate::packages::dnf_program() else {
            return Vec::new();
        };
        Command::new(dnf)
            .args([
                "-q",
                "repoquery",
                "--available",
                "--queryformat",
                "%{name}\\n",
            ])
            .output()
    };
    let Ok(output) = output else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    String::from_utf8_lossy(&output.stdout)
        .split("\\n")
        .flat_map(str::lines)
        .map(str::trim)
        .filter(|name| valid_package_name(name))
        .map(str::to_owned)
        .collect()
}

fn valid_package_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_NAME
        && !name.ends_with(['-', '+'])
        && !name.ends_with(".rpm")
        && !name.ends_with(".deb")
        && name.as_bytes()[0].is_ascii_alphanumeric()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_+.-".contains(&byte))
}

fn is_kernel_name(name: &str) -> bool {
    matches!(
        name,
        "linux-image-amd64" | "linux-image-rt-amd64" | "kernel" | "kernel-debug"
    ) || name.starts_with("linux-image-")
}

fn is_fingerprint_package(name: &str) -> bool {
    matches!(name, "fprintd" | "libpam-fprintd" | "fprintd-pam")
}

fn detect_gpus() -> Vec<Gpu> {
    let Ok(entries) = fs::read_dir("/sys/bus/pci/devices") else {
        return Vec::new();
    };
    let mut gpus = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let path = entry.path();
            let class = fs::read_to_string(path.join("class")).ok()?;
            let class = class.trim().strip_prefix("0x")?;
            if !class.starts_with("03") {
                return None;
            }
            let vendor = parse_hex_u16(&fs::read_to_string(path.join("vendor")).ok()?)?;
            let device = parse_hex_u16(&fs::read_to_string(path.join("device")).ok()?)?;
            Some(Gpu {
                vendor: match vendor {
                    0x8086 => GpuVendor::Intel,
                    0x1002 => GpuVendor::Amd,
                    0x10de => GpuVendor::Nvidia,
                    _ => GpuVendor::Other,
                },
                vendor_id: vendor,
                device_id: device,
            })
        })
        .collect::<Vec<_>>();
    gpus.sort_by_key(|gpu| (gpu.vendor_id, gpu.device_id));
    gpus.dedup_by_key(|gpu| (gpu.vendor_id, gpu.device_id));
    gpus
}

fn parse_hex_u16(value: &str) -> Option<u16> {
    u16::from_str_radix(value.trim().trim_start_matches("0x"), 16).ok()
}

fn automatic_drivers(debian: bool, gpus: &[Gpu]) -> BTreeSet<String> {
    if gpus.is_empty() {
        return BTreeSet::new();
    }
    let mut packages = BTreeSet::new();
    let options = if debian {
        DEBIAN_DRIVERS
    } else {
        FEDORA_DRIVERS
    };
    packages.insert(options[0].to_owned());
    packages.insert(options[1].to_owned());
    for gpu in gpus {
        let package = match (debian, gpu.vendor) {
            (true, GpuVendor::Amd) => "firmware-amd-graphics",
            (true, GpuVendor::Intel) => "firmware-intel-graphics",
            (true, GpuVendor::Nvidia) => "firmware-nvidia-graphics",
            (false, GpuVendor::Amd) => "amd-gpu-firmware",
            (false, GpuVendor::Intel) => "intel-gpu-firmware",
            (false, GpuVendor::Nvidia) => "nvidia-gpu-firmware",
            _ => continue,
        };
        if valid_package_name(package) {
            packages.insert(package.to_owned());
        }
    }
    packages
}
