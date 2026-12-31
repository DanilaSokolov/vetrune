//! Graphics-driver choices for the Arch installation wizard.
//!
//! Detection is deliberately based on the kernel's PCI view rather than on
//! `lspci` or a vendor utility.  That keeps the live image small and makes the
//! automatic choice useful on hybrid Intel/AMD/NVIDIA machines alike.

use crate::{i18n::tr, theme};
use eframe::egui::*;
use std::{
    fs,
    path::{Path, PathBuf},
};

const INTEL: u16 = 0x8086;
const AMD: u16 = 0x1002;
const NVIDIA: u16 = 0x10de;
const VIRTUALBOX: u16 = 0x80ee;
const QEMU: u16 = 0x1234;
const VIRTIO: u16 = 0x1af4;
const QXL: u16 = 0x1b36;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Vendor {
    Intel,
    Amd,
    Nvidia,
    VirtualBox,
    Qemu,
    Other,
}

impl Vendor {
    fn from_id(id: u16) -> Self {
        match id {
            INTEL => Self::Intel,
            AMD => Self::Amd,
            NVIDIA => Self::Nvidia,
            VIRTUALBOX => Self::VirtualBox,
            QEMU | VIRTIO | QXL => Self::Qemu,
            _ => Self::Other,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Intel => "Intel graphics",
            Self::Amd => "AMD graphics",
            Self::Nvidia => "NVIDIA graphics",
            Self::VirtualBox => "VirtualBox display adapter",
            Self::Qemu => "QEMU display adapter",
            Self::Other => "Other display adapter",
        }
    }
}

#[derive(Clone, Debug)]
struct Gpu {
    address: String,
    vendor: Vendor,
    vendor_id: u16,
    device_id: u16,
    model: Option<String>,
}

impl Gpu {
    fn label(&self) -> String {
        format!(
            "{}  ·  {}  ·  {:04x}:{:04x}",
            self.model
                .as_deref()
                .unwrap_or_else(|| tr(self.vendor.label())),
            tr("PCI device"),
            self.vendor_id,
            self.device_id
        )
    }

    fn supports_open_modules(&self) -> bool {
        // hwdata uses chip names such as AD107M. Old and new GPUs can
        // have adjacent PCI IDs, so avoid numeric ranges.
        self.model.as_deref().is_some_and(|model| {
            model.split_whitespace().any(|word| {
                ["TU", "GA", "AD", "GB"].iter().any(|prefix| {
                    word.strip_prefix(prefix).is_some_and(|tail| {
                        tail.as_bytes()
                            .get(..3)
                            .is_some_and(|die| die.iter().all(u8::is_ascii_digit))
                    })
                })
            })
        })
    }

    fn is_virtual(&self) -> bool {
        matches!(self.vendor, Vendor::VirtualBox | Vendor::Qemu)
    }
}

/// The backend supplies linux-firmware, mesa and vulkan-swrast.
pub(super) struct Drivers {
    preview: bool,
    auto: bool,
    detected: Vec<Gpu>,
    manual_intel: bool,
    manual_amd: bool,
    manual_nvidia: bool,
    open_package: Option<&'static str>,
    prefer_open: bool,
}

impl Drivers {
    pub(super) fn new(preview: bool) -> Self {
        let detected = if preview {
            preview_gpus()
        } else {
            detect_gpus(Path::new("/sys"))
        };
        Self::with_gpus(preview, detected)
    }

    fn with_gpus(preview: bool, detected: Vec<Gpu>) -> Self {
        let automatic = automatic_packages(&detected);
        Self {
            preview,
            auto: true,
            detected,
            manual_intel: automatic[0],
            manual_amd: automatic[1],
            manual_nvidia: automatic[2],
            open_package: None,
            prefer_open: true,
        }
    }

    pub(super) fn update_kernel(&mut self, software: &super::software::Selection) {
        self.select_module(software.kernel, |p| software.has(p));
    }

    fn select_module(&mut self, kernel: &str, available: impl Fn(&str) -> bool) {
        let package = match kernel {
            "linux" => Some("nvidia-open"),
            "linux-lts" => Some("nvidia-open-lts"),
            _ => None,
        };
        let mut cards = self
            .detected
            .iter()
            .filter(|g| g.vendor == Vendor::Nvidia)
            .peekable();
        self.open_package = package.filter(|name| {
            cards.peek().is_some()
                && cards.all(Gpu::supports_open_modules)
                && available(name)
                && available("nvidia-utils")
        });
    }

    fn nvidia_package(&self) -> &'static str {
        self.open_package
            .filter(|_| self.prefer_open)
            .unwrap_or("vulkan-nouveau")
    }

    pub(super) fn show(&mut self, ui: &mut Ui) {
        vetrune_ui::frames::card()
            .inner_margin(Margin::symmetric(16, 13))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.heading(tr("Graphics drivers"));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if self.preview {
                            ui.label(
                                RichText::new(tr("Preview: hardware detection is simulated."))
                                    .small()
                                    .weak(),
                            );
                        }
                    });
                });
                ui.add_space(3.);
                ui.label(tr(
                    "Choose Vulkan drivers for this computer.",
                ));
                ui.add_space(9.);
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.auto, true, tr("Automatic"));
                    ui.selectable_value(&mut self.auto, false, tr("Manual"));
                    ui.label(
                        RichText::new(if self.auto {
                            tr("Automatic mode selects drivers for all detected GPUs.")
                        } else {
                            tr("Manual mode")
                        })
                        .small()
                        .weak(),
                    );
                });
                ui.add_space(9.);
                self.hardware_card(ui);
                if let Some(pkg) = self.open_package {
                    ui.checkbox(&mut self.prefer_open, format!("{} ({pkg})", tr("Use NVIDIA open kernel modules")));
                    ui.small(tr("Includes proprietary NVIDIA user-space libraries. Uncheck to use Nouveau."));
                } else if self.detected.iter().any(|g| g.vendor == Vendor::Nvidia) {
                    ui.small(tr("No verified NVIDIA module for this GPU and kernel in the catalog. Using Nouveau."));
                }
                ui.add_space(9.);
                if self.auto {
                    self.automatic_card(ui);
                } else {
                    self.manual_card(ui);
                }
                ui.add_space(8.);
                ui.label(
                    RichText::new(tr(
                        "The base packages linux-firmware, mesa and vulkan-swrast are always installed.",
                    ))
                    .small()
                    .weak(),
                );

            });
    }

    fn hardware_card(&self, ui: &mut Ui) {
        vetrune_ui::frames::card().fill(theme::palette().background())
            .inner_margin(Margin::symmetric(12, 9))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.colored_label(theme::accent(), RichText::new("▦").size(19.));
                    ui.strong(tr("Detected graphics hardware"));
                });
                ui.add_space(5.);
                if self.detected.is_empty() {
                    ui.label(tr("No supported PCI graphics controller was detected."));
                } else {
                    for gpu in &self.detected {
                        ui.horizontal(|ui| {
                            ui.colored_label(theme::accent(), "●");
                            ui.label(gpu.label());
                        });
                    }
                }
                if self.detected.iter().any(Gpu::is_virtual) {
                    ui.add_space(4.);
                    ui.colored_label(
                        theme::rgb(0xb47720),
                        tr("Software Vulkan fallback"),
                    );
                    ui.label(
                        RichText::new(tr(
                            "Mesa software rasterizer (vulkan-swrast) is a base package and remains enabled.",
                        ))
                        .small()
                        .weak(),
                    );
                }
            });
    }

    fn automatic_card(&self, ui: &mut Ui) {
        let selected = self.selected();
        vetrune_ui::frames::card()
            .inner_margin(Margin::symmetric(12, 9))
            .show(ui, |ui| {
                ui.strong(tr("Automatic"));
                ui.add_space(4.);
                for (enabled, package, description) in [
                    (selected[0], "vulkan-intel", "Intel Vulkan ICD (vulkan-intel)"),
                    (selected[1], "vulkan-radeon", "AMD Vulkan ICD (vulkan-radeon)"),
                    (
                        selected[2],
                        self.nvidia_package(),
                        "NVIDIA graphics",
                    ),
                ] {
                    package_row(ui, enabled, package, description);
                }
                if !selected.into_iter().any(|enabled| enabled) {
                    ui.label(tr(
                        "No extra graphics package selected; the base Mesa software path remains available.",
                    ));
                }
                if !has_supported_gpu(&self.detected) {
                    ui.add_space(4.);
                    ui.label(
                        RichText::new(tr(
                            "No supported GPU was detected. Automatic mode keeps all three Mesa Vulkan ICDs available.",
                        ))
                        .small()
                        .weak(),
                    );
                } else if supported_gpu_count(&self.detected) > 1 {
                    ui.add_space(4.);
                    ui.label(
                        RichText::new(tr(
                            "Hybrid graphics detected: all supported adapters will be kept available.",
                        ))
                        .small()
                        .weak(),
                    );
                }
            });
    }

    fn manual_card(&mut self, ui: &mut Ui) {
        vetrune_ui::frames::card()
            .inner_margin(Margin::symmetric(12, 9))
            .show(ui, |ui| {
                ui.strong(tr("Choose Vulkan drivers to install"));
                ui.add_space(4.);
                ui.checkbox(
                    &mut self.manual_intel,
                    tr("Intel Vulkan ICD (vulkan-intel)"),
                );
                ui.checkbox(&mut self.manual_amd, tr("AMD Vulkan ICD (vulkan-radeon)"));
                let package = self.nvidia_package();
                ui.checkbox(&mut self.manual_nvidia, format!("NVIDIA ({package})"));
            });
    }

    fn selected(&self) -> [bool; 3] {
        if self.auto {
            automatic_packages(&self.detected)
        } else {
            [self.manual_intel, self.manual_amd, self.manual_nvidia]
        }
    }

    /// Return optional packages only.  The installer backend supplies the
    /// base `linux-firmware`, `mesa` and `vulkan-swrast` packages separately.
    pub(super) fn packages(&self) -> Vec<&'static str> {
        let selected = self.selected();
        [
            (selected[0], "vulkan-intel"),
            (selected[1], "vulkan-radeon"),
            (selected[2], self.nvidia_package()),
        ]
        .into_iter()
        .filter_map(|(enabled, package)| enabled.then_some(package))
        .collect()
    }

    pub(super) fn automatic(&self) -> bool {
        self.auto
    }
}

fn package_row(ui: &mut Ui, enabled: bool, package: &'static str, description: &'static str) {
    ui.horizontal(|ui| {
        ui.colored_label(
            if enabled {
                theme::rgb(0x21a66f)
            } else {
                Color32::from_gray(170)
            },
            if enabled { "✓" } else { "–" },
        );
        ui.label(RichText::new(package).monospace());
        ui.label(RichText::new(tr(description)).small().weak());
    });
}

fn automatic_packages(gpus: &[Gpu]) -> [bool; 3] {
    if !has_supported_gpu(gpus) {
        return [true, true, true];
    }
    [
        gpus.iter().any(|gpu| gpu.vendor == Vendor::Intel),
        gpus.iter().any(|gpu| gpu.vendor == Vendor::Amd),
        gpus.iter().any(|gpu| gpu.vendor == Vendor::Nvidia),
    ]
}

fn has_supported_gpu(gpus: &[Gpu]) -> bool {
    gpus.iter()
        .any(|gpu| matches!(gpu.vendor, Vendor::Intel | Vendor::Amd | Vendor::Nvidia))
}

fn supported_gpu_count(gpus: &[Gpu]) -> usize {
    [
        gpus.iter().any(|gpu| gpu.vendor == Vendor::Intel),
        gpus.iter().any(|gpu| gpu.vendor == Vendor::Amd),
        gpus.iter().any(|gpu| gpu.vendor == Vendor::Nvidia),
    ]
    .into_iter()
    .filter(|present| *present)
    .count()
}

/// Diagnostic suggestions before checking the Live image's repository snapshot.
pub(crate) fn graphics_candidates(root: &Path) -> serde_json::Value {
    let mut drivers = Drivers::with_gpus(false, detect_gpus(root));
    let mut choices = std::collections::BTreeMap::new();
    for kernel in [
        "linux",
        "linux-lts",
        "linux-zen",
        "linux-hardened",
        "linux-rt",
        "linux-rt-lts",
    ] {
        drivers.select_module(kernel, |_| true);
        choices.insert(kernel, drivers.packages());
    }
    serde_json::json!(choices)
}

fn detect_gpus(root: &Path) -> Vec<Gpu> {
    let root = root.join("bus/pci/devices");
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut gpus = entries
        .flatten()
        .filter_map(|entry| read_gpu(entry.path()))
        .collect::<Vec<_>>();
    gpus.sort_by(|left, right| left.address.cmp(&right.address));
    gpus
}

fn read_gpu(path: PathBuf) -> Option<Gpu> {
    let class = read_hex(&path.join("class"))?;
    // PCI class 0x03 is a display controller; this includes VGA, 3D and
    // display-only controllers while excluding audio/network devices.
    if class & 0xff00_00 != 0x0300_00 {
        return None;
    }
    let vendor_id = u16::try_from(read_hex(&path.join("vendor"))?).ok()?;
    let device_id = u16::try_from(read_hex(&path.join("device"))?).ok()?;
    let address = path.file_name()?.to_string_lossy().into_owned();
    Some(Gpu {
        address,
        vendor: Vendor::from_id(vendor_id),
        vendor_id,
        device_id,
        model: (vendor_id == NVIDIA)
            .then(|| crate::graphics::pci_name("10de", &format!("{device_id:04x}"))),
    })
}

fn read_hex(path: &Path) -> Option<u32> {
    let value = fs::read_to_string(path).ok()?;
    let value = value.trim().strip_prefix("0x").unwrap_or(value.trim());
    u32::from_str_radix(value, 16).ok()
}

fn preview_gpus() -> Vec<Gpu> {
    vec![
        Gpu {
            address: "0000:00:02.0".into(),
            vendor: Vendor::Intel,
            vendor_id: INTEL,
            device_id: 0x9a49,
            model: None,
        },
        Gpu {
            address: "0000:01:00.0".into(),
            vendor: Vendor::Amd,
            vendor_id: AMD,
            device_id: 0x73bf,
            model: None,
        },
    ]
}
