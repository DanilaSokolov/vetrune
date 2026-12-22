//! Disk layout card for the Arch installer wizard.
use crate::{i18n::tr, theme};
use eframe::egui::{self, *};
use serde_json::{Value, json};

const MIB: u64 = 1024 * 1024;
const MIN_ROOT: u64 = 24 * 1024;
const MIN_HOME: u64 = 4 * 1024;
const GPT_RESERVE: u64 = 4;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Filesystem {
    Ext4,
    Btrfs,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct LayoutPlan {
    manual: bool,
    filesystem: Filesystem,
    efi_mib: u64,
    root_mib: u64,
    home_mib: u64,
    swap_mib: u64,
}

impl Default for LayoutPlan {
    fn default() -> Self {
        Self {
            manual: false,
            filesystem: Filesystem::Ext4,
            efi_mib: 1024,
            root_mib: 0,
            home_mib: 0,
            swap_mib: 0,
        }
    }
}

impl LayoutPlan {
    pub(super) fn show(&mut self, ui: &mut egui::Ui, bytes: u64) {
        let card = Frame::new()
            .fill(Color32::from_white_alpha(242))
            .stroke(Stroke::new(1_f32, Color32::from_black_alpha(20)))
            .corner_radius(14)
            .inner_margin(Margin::symmetric(14, 11));
        card.show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().slider_width=78.;
            ui.horizontal(|ui| {
                ui.strong(tr("Disk layout"));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.selectable_value(&mut self.filesystem, Filesystem::Btrfs, "Btrfs");
                    ui.selectable_value(&mut self.filesystem, Filesystem::Ext4, "ext4");
                    ui.label(tr("File system"));
                });
            });
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.manual, false, tr("Automatic"));
                ui.selectable_value(&mut self.manual, true, tr("Manual"));
                ui.small(if self.manual {
                    tr("Choose partition sizes")
                } else {
                    tr("Recommended for most users")
                });
            });
            ui.add_space(7.);
            self.graph(ui, bytes);
            if self.manual {
                ui.add_space(7.);
                Grid::new(ui.id().with("sizes"))
                    .num_columns(4)
                    .spacing([8., 3.])
                    .show(ui, |ui| {
                        ui.label(tr("EFI"));
                        ui.add(
                            Slider::new(&mut self.efi_mib, 512..=4096)
                                .suffix(" MiB")
                                .clamping(egui::SliderClamping::Always),
                        );
                        ui.label(tr("Root"));
                        let mut root_gib = self.root_mib / 1024;
                        ui.add(
                            Slider::new(&mut root_gib, 0..=(self.root_limit(bytes) / 1024))
                                .suffix(" GiB"),
                        );
                        self.root_mib = root_gib.saturating_mul(1024);
                        ui.end_row();
                        ui.label("/home");
                        let mut home_gib = self.home_mib / 1024;
                        ui.add(
                            Slider::new(&mut home_gib, 0..=(self.home_limit(bytes) / 1024))
                                .suffix(" GiB"),
                        );
                        self.home_mib = home_gib.saturating_mul(1024);
                        ui.label(tr("Swap"));
                        let mut swap_gib = self.swap_mib / 1024;
                        ui.add(Slider::new(&mut swap_gib, 0..=32).suffix(" GiB"));
                        self.swap_mib = swap_gib.saturating_mul(1024);
                        ui.end_row();
                    });
            }
            if self.manual { ui.small(tr("Set root to 0 to use remaining space. Other zero values disable the partition.")); }
            let summary = self.summary(bytes);
            ui.add_space(5.);
            ui.label(
                RichText::new(summary)
                    .size(12.)
                    .color(if self.valid(bytes) {
                        Color32::from_gray(80)
                    } else {
                        Color32::DARK_RED
                    }),
            );
        });
    }

    fn root_limit(&self, bytes: u64) -> u64 {
        bytes
            .saturating_div(MIB)
            .saturating_sub(GPT_RESERVE)
            .min(u64::from(u32::MAX))
    }
    fn home_limit(&self, bytes: u64) -> u64 {
        self.root_limit(bytes)
            .saturating_sub(self.efi_mib)
            .min(u64::from(u32::MAX))
    }

    fn graph(&self, ui: &mut Ui, bytes: u64) {
        let total = bytes / MIB;
        let usable = total.saturating_sub(GPT_RESERVE);
        let efi = if self.manual {
            self.efi_mib
        } else {
            1024.min(usable)
        };
        let swap = if self.manual { self.swap_mib } else { 0 };
        let home = if self.manual { self.home_mib } else { 0 };
        let reserved = efi.saturating_add(swap).saturating_add(home).min(usable);
        let root = if self.manual && self.root_mib > 0 {
            self.root_mib.min(usable.saturating_sub(reserved))
        } else {
            usable.saturating_sub(reserved)
        };
        let free = usable.saturating_sub(reserved).saturating_sub(root);
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 31.), Sense::hover());
        let mut x = r.left();
        for (name, amount, color) in [
            ("EFI", efi, theme::rgb(0x8e9bea)),
            ("swap", swap, theme::rgb(0xd79b58)),
            ("/home", home, theme::rgb(0x5cb7a5)),
            ("/", root, theme::accent()),
            ("free", free, Color32::from_gray(210)),
        ] {
            if amount == 0 {
                continue;
            }
            let w = r.width() * (amount as f32 / usable.max(1) as f32);
            let seg =
                Rect::from_min_max(pos2(x, r.top()), pos2((x + w).min(r.right()), r.bottom()));
            ui.painter().rect_filled(seg, 5., color);
            if w > 96. {
                ui.painter().text(
                    seg.center(),
                    Align2::CENTER_CENTER,
                    format!("{}  {}", tr(name), Self::size_label(amount)),
                    FontId::proportional(11.),
                    Color32::WHITE,
                );
            }
            x += w;
        }
        ui.horizontal_wrapped(|ui| {
            for (name, color) in [
                ("EFI", theme::rgb(0x8e9bea)),
                ("swap", theme::rgb(0xd79b58)),
                ("/home", theme::rgb(0x5cb7a5)),
                ("/", theme::accent()),
                ("free", Color32::from_gray(170)),
            ] {
                ui.colored_label(color, format!("● {}", tr(name)));
            }
        });
    }

    fn size_label(mib: u64) -> String {
        if mib >= 1024 {
            format!("{:.0} GiB", mib as f64 / 1024.)
        } else {
            format!("{mib} MiB")
        }
    }

    pub(crate) fn valid(&self, bytes: u64) -> bool {
        let total = bytes / MIB;
        if total < 32 * 1024 {
            return false;
        }
        if !self.manual {
            return true;
        }
        let usable = total.saturating_sub(GPT_RESERVE);
        let efi = self.efi_mib;
        if self.manual && !(512..=4096).contains(&efi) {
            return false;
        }
        if self.manual && self.swap_mib > 32768 {
            return false;
        }
        if self.manual && self.home_mib != 0 && self.home_mib < MIN_HOME {
            return false;
        }
        if self.manual && self.root_mib != 0 && self.root_mib < MIN_ROOT {
            return false;
        }
        let fixed = efi
            .saturating_add(self.home_mib)
            .saturating_add(self.swap_mib);
        if fixed > usable {
            return false;
        }
        let root = if self.root_mib == 0 {
            usable - fixed
        } else {
            self.root_mib
        };
        root >= MIN_ROOT && fixed.saturating_add(root) <= usable
    }

    pub(crate) fn request(&self) -> Value {
        json!({ "mode": if self.manual { "manual" } else { "auto" }, "fs": if self.filesystem == Filesystem::Btrfs { "btrfs" } else { "ext4" }, "efi_mib": if self.manual { self.efi_mib } else { 1024 }, "root_mib": if self.manual { self.root_mib } else { 0 }, "home_mib": if self.manual { self.home_mib } else { 0 }, "swap_mib": if self.manual { self.swap_mib } else { 0 } })
    }

    pub(super) fn summary(&self, bytes: u64) -> String {
        if !self.valid(bytes) {
            return tr("Choose a valid layout").into();
        }
        let total = bytes / MIB;
        let usable = total - GPT_RESERVE;
        let (efi, swap, home, root) = if self.manual {
            (self.efi_mib, self.swap_mib, self.home_mib, self.root_mib)
        } else {
            (1024, 0, 0, 0)
        };
        let root = if root == 0 {
            usable - efi - swap - home
        } else {
            root
        };
        let mut text = format!(
            "{}  ·  EFI {}  ·  / {}",
            if self.filesystem == Filesystem::Btrfs {
                "Btrfs"
            } else {
                "ext4"
            },
            Self::size_label(efi),
            Self::size_label(root)
        );
        if home > 0 {
            text.push_str(&format!("  ·  /home {}", Self::size_label(home)));
        }
        if swap > 0 {
            text.push_str(&format!("  ·  swap {}", Self::size_label(swap)));
        }
        text
    }
}
