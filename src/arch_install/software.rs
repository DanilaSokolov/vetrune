//! Read the unprivileged, local Arch repository snapshot once. The root
//! helper resolves the requested names again against freshly synced mirrors.
use crate::{
    i18n::tr,
    packages::{Distro, Package, parse_pacman_search, popular},
    theme,
};
use eframe::egui::*;
use std::{
    collections::{BTreeSet, HashMap},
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
const LIMIT: usize = 64;

pub(super) struct Selection {
    pub laptop: crate::laptop::Plan,
    pub kernel: &'static str,
    pub selected: BTreeSet<String>,
    loading: Option<Receiver<Vec<Package>>>,
    ranking_loading: Option<Receiver<popular::Ranking>>,
    catalog: Vec<Package>,
    ranking_names: Vec<String>,
    ranking_ranked: bool,
    ranking_ready: bool,
    offline: bool,
    started: bool,
    query: String,
    filter: usize,
    rows: Vec<usize>,
    dirty: bool,
}

impl Selection {
    pub fn new(offline: bool, ctx: &Context) -> Self {
        let (catalog_tx, catalog_rx) = mpsc::channel();
        let catalog_ctx = ctx.clone();
        std::thread::spawn(move || {
            let bytes =
                std::fs::read("/usr/local/share/vetrune-live/catalog.txt").unwrap_or_default();
            let mut list = parse_pacman_search(&bytes);
            list.retain(|p| matches!(p.source.as_str(), "core" | "extra"));
            list.sort_by(|a, b| a.name.cmp(&b.name));
            list.dedup_by(|a, b| a.name == b.name);
            let _ = catalog_tx.send(list);
            catalog_ctx.request_repaint();
        });
        Self {
            laptop: crate::laptop::Plan::new(crate::laptop::Os::Arch, offline),
            kernel: "linux",
            selected: Default::default(),
            loading: Some(catalog_rx),
            ranking_loading: None,
            catalog: vec![],
            ranking_names: vec![],
            ranking_ranked: false,
            ranking_ready: false,
            offline,
            started: false,
            query: String::new(),
            filter: 0,
            rows: vec![],
            dirty: true,
        }
    }
    fn start_loading(&mut self, ctx: &Context) {
        if self.started {
            return;
        }
        self.started = true;

        let (ranking_tx, ranking_rx) = mpsc::channel();
        let online = !self.offline;
        let ranking_ctx = ctx.clone();
        std::thread::spawn(move || {
            let ranking = popular::load(Distro::Arch, false);
            if ranking_tx.send(ranking.clone()).is_err() {
                return;
            }
            ranking_ctx.request_repaint();
            if online {
                let fresh = popular::load(Distro::Arch, true);
                if fresh != ranking {
                    let _ = ranking_tx.send(fresh);
                }
            }
            drop(ranking_tx);
            ranking_ctx.request_repaint();
        });
        self.ranking_loading = Some(ranking_rx);
    }
    pub fn has(&self, name: &str) -> bool {
        self.catalog
            .binary_search_by(|p| p.name.as_str().cmp(name))
            .is_ok()
    }

    pub fn poll(&mut self) {
        if let Some(rx) = &self.loading {
            match rx.try_recv() {
                Err(mpsc::TryRecvError::Empty) => {}
                result => {
                    self.catalog = result.unwrap_or_default();
                    self.laptop.seed(
                        |name| {
                            self.catalog
                                .binary_search_by(|p| p.name.as_str().cmp(name))
                                .is_ok()
                        },
                        &mut self.selected,
                    );
                    self.dirty = true;
                    self.loading = None;
                    if self.offline && self.catalog.is_empty() && self.ranking_ready {
                        self.catalog = preview_catalog(&self.ranking_names);
                    }
                }
            }
        }
        if let Some(rx) = &self.ranking_loading {
            match rx.try_recv() {
                Err(mpsc::TryRecvError::Empty) => {}
                Ok(ranking) => {
                    self.ranking_names = ranking.names;
                    self.ranking_ranked = ranking.ranked;
                    self.ranking_ready = true;
                    if self.offline && self.catalog.is_empty() && self.loading.is_none() {
                        self.catalog = preview_catalog(&self.ranking_names);
                    }
                    self.dirty = true;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.ranking_ready = true;
                    self.ranking_loading = None;
                    self.dirty = true;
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
            hit.widget_info(|| {
                WidgetInfo::selected(WidgetType::RadioButton, ui.is_enabled(), active, name)
            });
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
                    theme::selection()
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
        let ranking_positions: HashMap<_, _> = self
            .ranking_names
            .iter()
            .enumerate()
            .map(|(position, name)| (name.as_str(), position))
            .collect();
        let has_ranking = self.ranking_ready
            && self
                .catalog
                .iter()
                .any(|p| ranking_positions.contains_key(p.name.as_str()));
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
                        | "nvidia-open"
                        | "nvidia-open-lts"
                        | "vulkan-swrast"
                        | "base"
                        | "linux-firmware"
                )
            {
                continue;
            }
            let visible = match self.filter {
                0 if term.is_empty() => {
                    !has_ranking || ranking_positions.contains_key(p.name.as_str())
                }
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
            if has_ranking {
                rows.sort_by_key(|i| {
                    ranking_positions
                        .get(self.catalog[*i].name.as_str())
                        .copied()
                        .unwrap_or(usize::MAX)
                });
            } else {
                rows.sort_by_key(|i| self.catalog[*i].name.as_str());
            }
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
        self.start_loading(ui.ctx());
        self.poll();
        ui.label(tr(
            "Vetrune and system components are included. Additional packages are optional.",
        ));
        if self.loading.is_some() && self.catalog.is_empty() {
            ui.spinner();
            return;
        }
        if self.catalog.is_empty() {
            if self.offline && self.ranking_loading.is_some() {
                ui.spinner();
                return;
            }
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
            for (i, key) in [
                if self.ranking_ranked {
                    "Popular"
                } else {
                    "Featured"
                },
                "All",
                "core",
                "extra",
                "Selected",
            ]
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
                        theme::selection()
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
                response.widget_info(|| {
                    WidgetInfo::selected(WidgetType::Checkbox, enabled, checked, &pkg.name)
                });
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

fn preview_catalog(names: &[String]) -> Vec<Package> {
    names
        .iter()
        .map(|name| Package {
            name: name.clone(),
            version: String::new(),
            source: "extra".into(),
            summary: tr("Preview").to_owned(),
            installed: false,
        })
        .collect()
}
