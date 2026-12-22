//! Read the unprivileged, local Arch repository snapshot once. The root
//! helper resolves the requested names again against freshly synced mirrors.
use crate::{
    i18n::tr,
    packages::{Package, parse_pacman_search},
    theme,
};
use eframe::egui::*;
use std::{
    collections::BTreeSet,
    sync::mpsc::{self, Receiver},
};

const KERNELS: [(&str, &str); 6] = [
    ("linux", "Standard Arch kernel for everyday use."),
    ("linux-lts", "Long-term support with fewer major updates."),
    ("linux-zen", "Tuned for an interactive desktop."),
    (
        "linux-hardened",
        "Additional security restrictions may affect compatibility.",
    ),
    (
        "linux-rt",
        "Real-time scheduling for latency-sensitive work.",
    ),
    (
        "linux-rt-lts",
        "Real-time scheduling on a long-term support kernel.",
    ),
];
const POPULAR: &[&str] = &[
    "firefox",
    "chromium",
    "vlc",
    "gimp",
    "inkscape",
    "libreoffice-fresh",
    "thunderbird",
    "telegram-desktop",
    "blender",
    "kdenlive",
    "git",
    "neovim",
    "htop",
    "btop",
    "obs-studio",
    "krita",
];
const LIMIT: usize = 64;

pub(super) struct Selection {
    pub kernel: &'static str,
    pub selected: BTreeSet<String>,
    loading: Option<Receiver<Vec<Package>>>,
    catalog: Vec<Package>,
    query: String,
    filter: usize,
    rows: Vec<usize>,
    dirty: bool,
}

impl Selection {
    pub fn new(preview: bool, ctx: &Context) -> Self {
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let mut list = if preview {
                POPULAR
                    .iter()
                    .map(|name| Package {
                        name: name.to_string(),
                        version: String::new(),
                        source: "extra".into(),
                        summary: tr("Preview").to_owned(),
                        installed: false,
                    })
                    .collect()
            } else {
                let bytes =
                    std::fs::read("/usr/local/share/vetrune-live/catalog.txt").unwrap_or_default();
                parse_pacman_search(&bytes)
            };
            list.retain(|p| matches!(p.source.as_str(), "core" | "extra"));
            list.sort_by(|a, b| a.name.cmp(&b.name));
            list.dedup_by(|a, b| a.name == b.name);
            let _ = tx.send(list);
            ctx.request_repaint();
        });
        Self {
            kernel: "linux",
            selected: Default::default(),
            loading: Some(rx),
            catalog: vec![],
            query: String::new(),
            filter: 0,
            rows: vec![],
            dirty: true,
        }
    }
    pub fn poll(&mut self) {
        if let Some(rx) = &self.loading {
            match rx.try_recv() {
                Err(mpsc::TryRecvError::Empty) => return,
                result => {
                    self.catalog = result.unwrap_or_default();
                    self.dirty = true;
                    self.loading = None;
                }
            }
        }
    }
    pub fn kernels(&mut self, ui: &mut Ui) {
        ui.label(tr(
            "Choose one kernel for the installed system. You can change it later.",
        ));
        ui.add_space(4.);
        for (name, description) in KERNELS {
            let active = self.kernel == name;
            let (r, hit) = ui.allocate_exact_size(vec2(ui.available_width(), 55.), Sense::click());
            if hit.clicked() {
                self.kernel = name;
            }
            let p = ui.painter();
            let blue = theme::accent();
            let dot = r.left_center() + vec2(23., 0.);
            p.rect_filled(
                r,
                13,
                if active {
                    theme::rgb(0xe7f0ff)
                } else {
                    Color32::WHITE
                },
            );
            p.rect_stroke(
                r,
                13,
                Stroke::new(
                    1_f32,
                    if active || hit.hovered() {
                        blue
                    } else {
                        Color32::from_black_alpha(20)
                    },
                ),
                StrokeKind::Inside,
            );
            p.circle_stroke(
                dot,
                8.,
                Stroke::new(1.5_f32, if active { blue } else { Color32::GRAY }),
            );
            if active {
                p.circle_filled(dot, 4.5, blue);
            }
            let left = r.left_top() + vec2(44., 7.);
            p.text(
                left,
                Align2::LEFT_TOP,
                name,
                FontId::proportional(16.),
                theme::rgb(0x192e50),
            );
            p.text(
                left + vec2(0., 22.),
                Align2::LEFT_TOP,
                tr(description),
                FontId::proportional(13.),
                theme::rgb(0x51637c),
            );
            if let Ok(i) = self.catalog.binary_search_by(|p| p.name.as_str().cmp(name)) {
                let pkg = &self.catalog[i];
                p.text(
                    r.right_top() - vec2(15., -9.),
                    Align2::RIGHT_TOP,
                    format!("{}  ·  {}", pkg.source, pkg.version),
                    FontId::proportional(12.),
                    blue,
                );
            }
        }
        ui.small(tr(
            "Versions shown are from the ISO. Installation uses the current repository versions.",
        ));
    }
    fn update_rows(&mut self) {
        if !self.dirty {
            return;
        }
        let term = self.query.trim().to_lowercase();
        let mut rows = Vec::new();
        for (i, p) in self.catalog.iter().enumerate() {
            if KERNELS
                .iter()
                .any(|(name, _)| p.name == *name || p.name.strip_suffix("-headers") == Some(*name))
                || matches!(
                    p.name.as_str(),
                    "vulkan-intel"
                        | "vulkan-radeon"
                        | "vulkan-nouveau"
                        | "vulkan-swrast"
                        | "base"
                        | "linux-firmware"
                )
            {
                continue;
            }
            let visible = match self.filter {
                0 if term.is_empty() => POPULAR.contains(&p.name.as_str()),
                2 => p.source == "core",
                3 => p.source == "extra",
                4 => self.selected.contains(&p.name),
                _ => true,
            };
            if visible
                && (term.is_empty()
                    || p.name.contains(&term)
                    || p.summary.to_lowercase().contains(&term))
            {
                rows.push(i);
            }
        }
        if self.filter == 0 && term.is_empty() {
            rows.sort_by_key(|i| POPULAR.iter().position(|n| *n == self.catalog[*i].name));
        } else if !term.is_empty() {
            rows.sort_by_key(|i| {
                let name = &self.catalog[*i].name;
                (
                    name != &term,
                    !name.starts_with(&term),
                    !name.contains(&term),
                )
            });
        }
        self.rows = rows;
        self.dirty = false;
    }
    pub fn packages(&mut self, ui: &mut Ui) {
        ui.label(tr(
            "Vetrune and system components are included. Additional packages are optional.",
        ));
        if self.loading.is_some() {
            ui.spinner();
            return;
        }
        if self.catalog.is_empty() {
            ui.colored_label(
                Color32::DARK_RED,
                tr("Repository list unavailable. You can continue with the base system."),
            );
            return;
        }
        let search = ui.add_sized(
            [ui.available_width(), 31.],
            TextEdit::singleline(&mut self.query)
                .hint_text(tr("Search by package name or description"))
                .char_limit(100),
        );
        let mut reset = search.changed();
        if reset && self.filter == 0 && !self.query.is_empty() {
            self.filter = 1;
        }
        ui.horizontal_wrapped(|ui| {
            for (i, key) in ["Popular", "All", "core", "extra", "Selected"]
                .iter()
                .enumerate()
            {
                let label = if i == 4 {
                    format!("{} · {}", tr(key), self.selected.len())
                } else {
                    tr(key).to_owned()
                };
                if ui.selectable_label(self.filter == i, label).clicked() {
                    self.filter = i;
                    if i == 0 || i == 4 {
                        self.query.clear();
                    }
                    reset = true;
                }
            }
        });
        self.dirty |= reset;
        self.update_rows();
        if self.selected.len() >= LIMIT {
            ui.small(tr("64 packages selected. Remove one to add another."));
        }
        if self.rows.is_empty() {
            ui.add_space(16.);
            ui.label(tr("No packages to show."));
            return;
        }
        let height = (ui.available_height() - 12.).clamp(180., 345.);
        let mut scroll = ScrollArea::vertical()
            .id_salt("arch-packages")
            .max_height(height)
            .auto_shrink([false, true]);
        if reset {
            scroll = scroll.vertical_scroll_offset(0.);
        }
        scroll.show_rows(ui, 48., self.rows.len(), |ui, range| {
            for i in range {
                let pkg = &self.catalog[self.rows[i]];
                let checked = self.selected.contains(&pkg.name);
                let enabled = checked || self.selected.len() < LIMIT;
                let (r, response) =
                    ui.allocate_exact_size(vec2(ui.available_width() - 6., 48.), Sense::click());
                if enabled && response.clicked() {
                    if checked {
                        self.selected.remove(&pkg.name);
                    } else {
                        self.selected.insert(pkg.name.clone());
                    }
                    self.dirty = true;
                    ui.ctx().request_repaint();
                }
                let p = ui.painter();
                p.rect_filled(
                    r,
                    11,
                    if checked {
                        theme::rgb(0xe6efff)
                    } else {
                        Color32::WHITE
                    },
                );
                let check = Rect::from_center_size(r.left_center() + vec2(21., 0.), vec2(17., 17.));
                if checked {
                    p.rect_filled(check, 5, theme::accent());
                    let c = check.center();
                    p.add(Shape::line(
                        vec![c + vec2(-4., 0.), c + vec2(-1., 3.), c + vec2(5., -4.)],
                        Stroke::new(1.9_f32, Color32::WHITE),
                    ));
                } else {
                    p.rect_stroke(
                        check,
                        5,
                        Stroke::new(
                            1.2_f32,
                            if response.hovered() && enabled {
                                theme::accent()
                            } else {
                                Color32::LIGHT_GRAY
                            },
                        ),
                        StrokeKind::Inside,
                    );
                }
                let left = r.left_top() + vec2(42., 6.);
                let meta = format!("{}   {}", pkg.source, pkg.version);
                let edge = r.right() - 14.;
                let right = p.text(
                    pos2(edge, left.y),
                    Align2::RIGHT_TOP,
                    meta,
                    FontId::proportional(12.),
                    theme::rgb(0x657694),
                );
                p.with_clip_rect(Rect::from_min_max(
                    left,
                    pos2(right.left() - 6., r.bottom()),
                ))
                .text(
                    left,
                    Align2::LEFT_TOP,
                    &pkg.name,
                    FontId::proportional(15.),
                    theme::rgb(0x1c365a),
                );
                p.with_clip_rect(r.shrink(4.)).text(
                    left + vec2(0., 20.),
                    Align2::LEFT_TOP,
                    &pkg.summary,
                    FontId::proportional(12.),
                    theme::rgb(0x53637a),
                );
                response.on_hover_text(format!("{} / {}\n{}", pkg.source, pkg.name, pkg.summary));
            }
        });
    }
    pub fn summary(&self, ui: &mut Ui) {
        ui.label(format!("{}  ·  {}", tr("Kernel"), self.kernel));
        if !self.selected.is_empty() {
            ui.label(format!(
                "{} ({})  ·  {}",
                tr("Extra packages"),
                self.selected.len(),
                self.selected.iter().cloned().collect::<Vec<_>>().join(", ")
            ));
        }
    }
}
