mod remote;
use crate::files::{self, Entry};
use crate::i18n::tr;
use crate::places;
use eframe::egui::*;
use std::{fs, path::PathBuf, rc::Rc};
use vetrune_ui::frames::{dialog, menu as menu_frame, pill};

fn saved_view(home: &PathBuf) -> usize {
    let current = fs::read_to_string(crate::preferences::path("files-view"));
    let old = home
        .is_absolute()
        .then(|| fs::read_to_string(home.join(".files-view")))
        .unwrap_or_else(|| Err(std::io::Error::from(std::io::ErrorKind::NotFound)));
    current
        .or(old)
        .ok()
        .and_then(|value| value.trim().parse::<usize>().ok())
        .unwrap_or(0)
        .min(3)
}

pub fn run() -> eframe::Result {
    let opts = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_app_id("vetrune-files")
            .with_title(tr("Files"))
            .with_inner_size(crate::display::window([1040., 620.]))
            .with_min_inner_size(crate::display::minimum([820., 430.]))
            .with_transparent(true)
            .with_decorations(false),
        ..Default::default()
    };
    eframe::run_native(
        "vetrune-files",
        opts,
        Box::new(|cc| {
            crate::theme::init(&cc.egui_ctx);
            let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
            let mut b = Browser {
                home: home.clone(),
                side: true,
                remote: remote::Remote::new(&cc.egui_ctx),
                view: saved_view(&home),
                ..Default::default()
            };
            let mut args = std::env::args_os().skip(1);
            let target = args.find(|s| s != "--files");
            #[cfg(target_os = "linux")]
            if target.as_deref() == Some(std::ffi::OsStr::new("--place")) {
                let id = args.next().unwrap_or_default();
                match b.places.open_saved(&id.to_string_lossy()) {
                    Ok(path) => b.open(path.unwrap_or(home)),
                    Err(error) => {
                        b.open(home);
                        b.error = error.to_string();
                    }
                }
                return Ok(Box::new(b));
            }
            if target.as_deref() == Some(std::ffi::OsStr::new("--empty-trash")) {
                b.confirm_empty_trash();
            } else if target.as_deref() == Some(std::ffi::OsStr::new("--trash")) {
                b.open(home.join(".local/share/Trash/files"));
            } else {
                let path = target
                    .map(PathBuf::from)
                    .filter(|p| p.is_absolute() && (b.places.is_remote(p) || p.is_dir()));
                b.open(path.unwrap_or(home));
            }
            Ok(Box::new(b))
        }),
    )
}
#[derive(Clone)]
enum Edit {
    NewFolder(PathBuf),
    NewFile(PathBuf),
    Rename(PathBuf),
}

impl Edit {
    fn title(&self) -> &'static str {
        match self {
            Self::NewFolder(_) => "New Folder",
            Self::NewFile(_) => "New File",
            Self::Rename(_) => "Rename",
        }
    }

    fn apply(&self, name: &str) -> std::io::Result<PathBuf> {
        match self {
            Self::NewFolder(parent) => {
                files::mkdir(parent, name)?;
                Ok(parent.join(name))
            }
            Self::NewFile(parent) => {
                files::create_file(parent, name)?;
                Ok(parent.join(name))
            }
            Self::Rename(path) => {
                files::rename(path, name)?;
                Ok(path.with_file_name(name))
            }
        }
    }
}

struct Thumbnail {
    texture: TextureHandle,
    bounds: [u32; 2],
    last_frame: u64,
}

#[derive(Clone)]
struct StorageConfirm {
    id: String,
    label: String,
    partitions: Vec<crate::storage::Volume>,
}

#[derive(Default)]
struct Browser {
    home: PathBuf,
    path: PathBuf,
    rows: Rc<Vec<Entry>>,
    past: Vec<PathBuf>,
    future: Vec<PathBuf>,
    hidden: bool,
    confirm: Option<Vec<PathBuf>>,
    title_trash: bool,
    watch: crate::watch::Watch,
    query: String,
    selected: Option<PathBuf>,
    edit: Option<Edit>,
    name: String,
    error: String,
    side: bool,
    view: usize,
    tabs: Vec<PathBuf>,
    tab: usize,
    sort: usize,
    reverse: bool,
    clip: Option<(PathBuf, bool)>,
    preview: Option<crate::preview::Preview>,
    prefs: bool,
    thumbs: std::collections::HashMap<PathBuf, Thumbnail>,
    #[cfg(target_os = "linux")]
    nearby: crate::nearby::Nearby,
    places: places::Places,
    places_watch: crate::watch::Watch,
    remote: remote::Remote,
    storage: Option<crate::storage::Devices>,
    storage_mounts: Vec<PathBuf>,
    storage_confirm: Option<StorageConfirm>,
}
impl Browser {
    fn load(&mut self, p: PathBuf) -> bool {
        if self.places.is_remote(&p) {
            return self.read_remote(p);
        }
        self.remote.cancel_read();
        match files::list(
            &p,
            self.hidden || p == self.home.join(".local/share/Trash/files"),
        ) {
            Ok(rows) => {
                self.rows = Rc::new(rows);
                self.path = p;
                self.selected = None;
                self.query.clear();
                self.error.clear();
                true
            }
            Err(e) => {
                self.error = e.to_string();
                false
            }
        }
    }
    fn open(&mut self, p: PathBuf) {
        let old = self.path.clone();
        if self.load(p) && !old.as_os_str().is_empty() && old != self.path {
            self.past.push(old);
            self.future.clear();
        }
    }
    fn forget_mounts(&mut self, removed: &[PathBuf]) {
        if removed.is_empty() {
            return;
        }
        let gone = |path: &PathBuf| removed.iter().any(|root| path.starts_with(root));
        if gone(&self.path) {
            self.open(self.home.clone());
            self.preview = None;
        }
        if let Some(Edit::NewFile(path) | Edit::NewFolder(path) | Edit::Rename(path)) = &self.edit
            && gone(path)
        {
            self.edit = None;
            self.name.clear();
        }
        if self
            .confirm
            .as_ref()
            .is_some_and(|paths| paths.iter().any(gone))
        {
            self.confirm = None;
        }
        self.past.retain(|path| !gone(path));
        self.future.retain(|path| !gone(path));
        for tab in &mut self.tabs {
            if gone(tab) {
                *tab = self.home.clone();
            }
        }
        self.selected = self.selected.take().filter(|path| !gone(path));
        self.clip = self.clip.take().filter(|(path, _)| !gone(path));
    }
    fn confirm_empty_trash(&mut self) {
        let trash = self.home.join(".local/share/Trash/files");
        self.open(trash.clone());
        if self.path == trash && self.error.is_empty() && !self.rows.is_empty() {
            self.confirm = Some(self.rows.iter().map(|e| e.path.clone()).collect());
        }
    }
    fn history(&mut self, back: bool) {
        let old = self.path.clone();
        let stack = if back { &self.past } else { &self.future };
        if let Some(p) = stack.last().cloned()
            && self.load(p)
        {
            if back {
                self.past.pop();
                self.future.push(old)
            } else {
                self.future.pop();
                self.past.push(old)
            }
        }
    }
    fn launch(&mut self, p: PathBuf) {
        if p.is_dir() {
            self.open(p);
            return;
        }
        if !p.is_file() {
            self.error = tr("Cannot open this file").into();
            return;
        }
        if !files::is_text_file(&p) {
            match crate::session_proxy::command("gio")
                .arg("open")
                .arg(&p)
                .spawn()
            {
                Ok(mut child) => {
                    std::thread::spawn(move || child.wait());
                }
                Err(e) => self.error = e.to_string(),
            }
            return;
        }
        match crate::session_proxy::command("vetrune-editor")
            .arg(&p)
            .spawn()
        {
            Ok(mut child) => {
                std::thread::spawn(move || child.wait());
            }
            Err(e) => self.error = e.to_string(),
        }
    }

    fn storage_open_or_mount(&mut self, id: &str) {
        let Some(storage) = self.storage.as_mut() else {
            return;
        };
        if storage.busy {
            return;
        }
        let Some(volume) = storage.volumes.iter().find(|volume| volume.id == id) else {
            return;
        };
        if let Some(path) = volume.mount.clone() {
            self.open(path);
        } else {
            self.error.clear();
            storage.mount(id);
        }
    }

    fn confirm_storage_eject(&mut self, id: &str) {
        let Some(storage) = self.storage.as_ref() else {
            return;
        };
        if storage.busy {
            return;
        }
        let Some(volume) = storage.volumes.iter().find(|volume| volume.id == id) else {
            return;
        };
        if volume.mount.is_none() && !volume.can_eject && !volume.can_power_off {
            return;
        }
        let partitions = storage
            .volumes
            .iter()
            .filter(|candidate| {
                candidate.id == volume.id
                    || (!volume.drive.is_empty() && candidate.drive == volume.drive)
            })
            .cloned()
            .collect();
        self.storage_confirm = Some(StorageConfirm {
            id: volume.id.clone(),
            label: Self::storage_label(volume),
            partitions,
        });
    }

    fn storage_refresh(&mut self) {
        if let Some(storage) = self.storage.as_ref()
            && !storage.busy
        {
            storage.refresh();
        }
    }

    fn storage_label(volume: &crate::storage::Volume) -> String {
        if !volume.label.trim().is_empty() {
            return volume.label.clone();
        }
        volume
            .device
            .rsplit('/')
            .next()
            .filter(|name| !name.is_empty())
            .or_else(|| volume.drive.rsplit('/').next())
            .unwrap_or("Removable drive")
            .to_owned()
    }

    fn storage_subtitle(volume: &crate::storage::Volume) -> String {
        let mut parts = Vec::with_capacity(2);
        if let Some(path) = &volume.mount {
            parts.push(path.display().to_string());
        } else if !volume.filesystem.trim().is_empty() {
            parts.push(volume.filesystem.clone());
        }
        if volume.size > 0 {
            parts.push(size(volume.size));
        }
        parts.join(" · ")
    }
}
use crate::{fileops, foldericons, glyph::draw, preview::Preview};
use std::path::Path;
const INK: Color32 = Color32::from_rgb(37, 39, 46);
const DIM: Color32 = Color32::from_rgb(105, 111, 122);
fn photo(p: &Path) -> bool {
    matches!(
        p.extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_lowercase()
            .as_str(),
        "jpg" | "jpeg" | "png"
    )
}
fn name(p: &Path) -> String {
    p.file_name()
        .unwrap_or(p.as_os_str())
        .to_string_lossy()
        .into_owned()
}
fn text(p: &Painter, c: Pos2, align: Align2, s: &str, n: f32, col: Color32) {
    p.text(c, align, s, FontId::proportional(n), col);
}
pub(crate) fn size(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1} MB", n as f64 / 1e6)
    } else if n >= 1000 {
        format!("{:.1} KB", n as f64 / 1e3)
    } else {
        format!("{n} B")
    }
}
fn icon(ui: &mut Ui, key: &str, tip: &str, on: bool) -> Response {
    crate::theme::palette().icon_button(ui, key, tr(tip), on)
}
fn icon_at(ui: &mut Ui, center: Pos2, key: &str, tip: &str, on: bool) -> Response {
    crate::theme::palette().icon_button_at(
        ui,
        Id::new(("files-icon", key)),
        center,
        key,
        tr(tip),
        on,
    )
}

impl Browser {
    fn storage_menu(&mut self, response: &Response, volume: &crate::storage::Volume) {
        Popup::context_menu(response)
            .frame(menu_frame())
            .show(|ui| {
                Self::menu_style(ui);
                let busy = self.storage.as_ref().is_none_or(|storage| storage.busy);
                let mounted = volume.mount.is_some();
                let primary = if mounted { "Open" } else { "Mount" };
                if ui.add_enabled(!busy, Button::new(tr(primary))).clicked() {
                    self.storage_open_or_mount(&volume.id);
                    ui.close();
                }
                if volume.mount.is_some() || volume.can_eject || volume.can_power_off {
                    if ui
                        .add_enabled(!busy, Button::new(RichText::new(tr("Safely Remove…"))))
                        .clicked()
                    {
                        self.confirm_storage_eject(&volume.id);
                        ui.close();
                    }
                }
            });
    }

    fn storage_sidebar(&mut self, ui: &mut Ui, painter: &Painter, sr: Rect, sw: f32, y: &mut f32) {
        let Some(storage) = &self.storage else { return };
        let available = storage.available;
        let busy = storage.busy;
        let volumes = storage.volumes.clone();
        let heading = Rect::from_min_size(pos2(sr.left() + 9., *y), vec2(sw - 18., 30.));
        text(
            painter,
            heading.left_center() + vec2(9., 0.),
            Align2::LEFT_CENTER,
            tr("Removable drives"),
            12.,
            DIM,
        );
        let refresh = ui.put(
            Rect::from_center_size(
                pos2(heading.right() - 15., heading.center().y),
                Vec2::splat(28.),
            ),
            Button::new(RichText::new("↻").size(16.)).frame(false),
        );
        if refresh
            .on_hover_text(tr("Refresh removable drives"))
            .clicked()
            && !busy
        {
            self.storage_refresh();
        }
        *y += 30.;

        if !available {
            text(
                painter,
                pos2(sr.left() + 18., *y + 14.),
                Align2::LEFT_CENTER,
                tr("Removable storage unavailable"),
                11.,
                DIM,
            );
            return;
        } else if volumes.is_empty() {
            text(
                painter,
                pos2(sr.left() + 18., *y + 14.),
                Align2::LEFT_CENTER,
                tr("No removable drives"),
                11.,
                DIM,
            );
            *y += 30.;
        }

        let list_height = (sr.bottom() - *y - 4.).max(1.);
        let list_rect = Rect::from_min_size(pos2(sr.left() + 9., *y), vec2(sw - 18., list_height));
        ui.scope_builder(UiBuilder::new().max_rect(list_rect), |ui| {
            ScrollArea::vertical()
                .id_salt("removable-volumes")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let painter = ui.painter().clone();
                    for volume in volumes.iter() {
                        let (row, _) =
                            ui.allocate_exact_size(vec2(ui.available_width(), 34.), Sense::hover());
                        let hit_row = row.with_max_x(
                            if volume.mount.is_some() || volume.can_eject || volume.can_power_off {
                                row.right() - 31.
                            } else {
                                row.right()
                            },
                        );
                        let h = ui.interact(
                            hit_row,
                            Id::new(("removable-volume", &volume.id)),
                            Sense::click(),
                        );
                        if h.hovered()
                            || volume
                                .mount
                                .as_ref()
                                .is_some_and(|p| self.path.starts_with(p))
                        {
                            painter.rect_filled(
                                row,
                                10,
                                Color32::from_black_alpha(if h.hovered() { 9 } else { 21 }),
                            );
                        }
                        crate::glyph::draw(
                            &painter,
                            row.left_center() + vec2(13., 0.),
                            17.,
                            "drive",
                            crate::theme::accent(),
                        );
                        let label = Self::storage_label(volume);
                        let subtitle = Self::storage_subtitle(volume);
                        let label_rect = Rect::from_min_max(
                            row.left_top() + vec2(29., 2.),
                            pos2(
                                row.right()
                                    - if volume.mount.is_some()
                                        || volume.can_eject
                                        || volume.can_power_off
                                    {
                                        34.
                                    } else {
                                        7.
                                    },
                                row.top() + 18.,
                            ),
                        );
                        painter.with_clip_rect(label_rect).text(
                            label_rect.left_top(),
                            Align2::LEFT_TOP,
                            label,
                            FontId::proportional(13.),
                            INK,
                        );
                        if !subtitle.is_empty() {
                            let subtitle_rect = Rect::from_min_max(
                                pos2(label_rect.left(), row.top() + 17.),
                                pos2(label_rect.right(), row.bottom() - 1.),
                            );
                            painter.with_clip_rect(subtitle_rect).text(
                                subtitle_rect.left_bottom() + vec2(0., -1.),
                                Align2::LEFT_BOTTOM,
                                subtitle,
                                FontId::proportional(10.),
                                DIM,
                            );
                        }
                        if (volume.mount.is_some() || volume.can_eject || volume.can_power_off)
                            && !busy
                        {
                            let eject = crate::theme::palette().icon_button_at(
                                ui,
                                Id::new(("eject-volume", &volume.id)),
                                row.right_center() - vec2(16., 0.),
                                "eject",
                                tr("Safely Remove…"),
                                false,
                            );
                            if eject.clicked() {
                                self.confirm_storage_eject(&volume.id);
                            }
                        }
                        if h.clicked() {
                            self.storage_open_or_mount(&volume.id);
                        }
                        self.storage_menu(&h, volume);
                        ui.add_space(2.);
                    }
                });
        });
    }
}

impl Browser {
    fn reload(&mut self) {
        let q = self.query.clone();
        self.load(self.path.clone());
        self.query = q;
        self.thumbs.clear();
    }
    fn new_tab(&mut self, p: PathBuf) {
        if self.tabs.is_empty() {
            self.tabs.push(self.path.clone());
        }
        self.tabs.push(p.clone());
        self.tab = self.tabs.len() - 1;
        self.open(p);
    }
    fn close_tab(&mut self, ctx: &Context) {
        if self.tabs.len() < 2 {
            if self.remote.pending() {
                self.error = tr("places.busy").to_owned();
                return;
            }
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return;
        }
        self.tabs.remove(self.tab);
        self.tab = self.tab.min(self.tabs.len() - 1);
        self.open(self.tabs[self.tab].clone());
    }
    fn paste(&mut self, to: PathBuf) {
        if to.starts_with(self.home.join(".local/share/Trash/files")) {
            return;
        }
        if let Some((p, m)) = self.clip.clone() {
            if self.places.is_remote(&p) || self.places.is_remote(&to) {
                if m {
                    self.error = tr("places.copy_only").into();
                } else {
                    self.remote_copy(p, to);
                }
                return;
            }
            let res = if m {
                fileops::move_into(&p, &to)
            } else {
                fileops::copy_into(&p, &to)
            };
            match res {
                Ok(_) => {
                    if m {
                        self.clip = None;
                    }
                    self.reload()
                }
                Err(e) => self.error = e.to_string(),
            }
        }
    }
    fn action(&mut self, ctx: &Context, a: &str, p: PathBuf) {
        if self.places.is_remote(&p) {
            match a {
                "Cut" | "Move to Trash" => {
                    self.error = tr("places.copy_only").into();
                    return;
                }
                "Open" | "Quick Look" => {
                    if a == "Open" && self.rows.iter().any(|e| e.path == p && e.dir) {
                        self.open(p);
                    } else {
                        self.remote_open(p, a == "Quick Look");
                    }
                    return;
                }
                _ => {}
            }
        }
        let trash = self.home.join(".local/share/Trash/files");
        if (p.starts_with(&trash) || self.path.starts_with(&trash))
            && matches!(
                a,
                "New Folder"
                    | "New File"
                    | "Paste"
                    | "Rename"
                    | "Cut"
                    | "Terminal Here"
                    | "Move to Trash"
            )
        {
            return;
        }
        if p.starts_with(&trash) && a == "Open" {
            self.preview = Some(Preview::new(&p, ctx));
            return;
        }
        match a {
            "Open" if p.is_dir() => self.launch(p),
            "Open" if photo(&p) || !files::is_text_file(&p) => {
                self.preview = Some(Preview::new(&p, ctx))
            }
            "Open" => self.launch(p),
            "Quick Look" => self.preview = Some(Preview::new(&p, ctx)),
            "Rename" | "New Folder" | "New File" => {
                self.error.clear();
                self.name.clear();
                self.edit = Some(match a {
                    "Rename" => {
                        self.name = name(&p);
                        Edit::Rename(p)
                    }
                    "New Folder" => Edit::NewFolder(p),
                    _ => Edit::NewFile(p),
                });
            }
            "Terminal Here" => match crate::session_proxy::command("vetrune-terminal")
                .current_dir(p)
                .spawn()
            {
                Ok(mut child) => {
                    std::thread::spawn(move || child.wait());
                }
                Err(e) => self.error = e.to_string(),
            },
            #[cfg(target_os = "linux")]
            "nearby.send" => self.nearby.browse(ctx, Some(p)),
            "print.action" => {
                if let Err(e) = crate::printing::open_file(&p) {
                    self.error = e;
                }
            }
            "Refresh" => {
                self.places.refresh();
                self.reload();
            }
            "Files Settings…" => self.prefs = true,
            "Empty Trash…" => self.confirm_empty_trash(),
            "New Tab" | "Open in New Tab" => self.new_tab(p),
            "Copy" | "Cut" => self.clip = Some((p, a == "Cut")),
            "Paste" => self.paste(p),
            "Copy Path" => ctx.copy_text(p.display().to_string()),
            "Move to Trash" | "Put Back" => {
                let res = if a == "Put Back" {
                    fileops::restore(&p)
                } else {
                    fileops::trash(&p)
                };
                match res {
                    Ok(_) => self.reload(),
                    Err(e) => self.error = e.to_string(),
                }
            }
            _ => {}
        }
    }
    fn menu_button(&mut self, ui: &mut Ui, action: &str, path: &Path) {
        if matches!(action, "Cut" | "Move to Trash") && self.places.is_remote(path) {
            return;
        }
        let enabled = match action {
            "Paste" => self
                .clip
                .as_ref()
                .is_some_and(|(src, _)| !path.starts_with(src) && src.parent() != Some(path)),
            "Empty Trash…" => fileops::trash_count() > 0,
            _ => true,
        };
        let label = if matches!(action, "Move to Trash" | "Empty Trash…") {
            RichText::new(tr(action)).color(Color32::from_rgb(184, 43, 38))
        } else {
            RichText::new(tr(action))
        };
        if ui.add_enabled(enabled, Button::new(label)).clicked() {
            self.action(ui.ctx(), action, path.to_owned());
            ui.close();
        }
    }

    fn menu_style(ui: &mut Ui) {
        ui.set_min_width(212.);
        ui.spacing_mut().button_padding = vec2(9., 5.);
        ui.spacing_mut().item_spacing.y = 2.;
        ui.visuals_mut().widgets.hovered.weak_bg_fill = crate::theme::selection();
        ui.visuals_mut().widgets.inactive.corner_radius = 6.into();
        ui.visuals_mut().widgets.hovered.corner_radius = 6.into();
    }

    fn create_menu(&mut self, ui: &mut Ui, dir: &Path) {
        for action in ["New Folder", "New File", "Paste"] {
            self.menu_button(ui, action, dir);
        }
    }

    fn folder_menu(&mut self, ui: &mut Ui, dir: &Path) {
        Self::menu_style(ui);
        let trash = self.home.join(".local/share/Trash/files");
        if dir == trash {
            self.menu_button(ui, "Empty Trash…", dir);
        } else if !dir.starts_with(&trash) {
            self.create_menu(ui, dir);
            ui.separator();
            self.menu_button(ui, "Terminal Here", dir);
        }
        self.menu_button(ui, "New Tab", dir);
        self.menu_button(ui, "Copy Path", dir);
        ui.separator();
        if !dir.starts_with(&trash)
            && ui
                .checkbox(&mut self.hidden, tr("Show hidden files"))
                .changed()
        {
            self.reload();
            ui.close();
        }
        ui.separator();
        ui.strong(tr("View"));
        for (index, title) in [(0, "Icons"), (1, "List"), (2, "Columns"), (3, "Gallery")] {
            if ui
                .selectable_label(self.view == index, tr(title))
                .on_hover_text(tr(title))
                .clicked()
            {
                self.view = index;
                ui.close();
            }
        }
        self.menu_button(ui, "Refresh", dir);
        if ui.button(tr("places.connect_title")).clicked() {
            self.places.add();
            ui.close();
        }
        self.menu_button(ui, "Files Settings…", dir);
    }

    fn background(&mut self, ui: &mut Ui, rect: Rect, dir: &Path) {
        // Register before the rows so their hits take precedence over the background.
        let hit = ui.interact(
            rect,
            ui.id().with(("folder-background", dir)),
            Sense::click(),
        );
        if (hit.clicked() || hit.secondary_clicked()) && dir == self.path && self.view != 3 {
            self.selected = None;
        }
        Popup::context_menu(&hit)
            .frame(menu_frame())
            .show(|ui| self.folder_menu(ui, dir));
    }

    fn item_menu(&mut self, response: &Response, e: &Entry) {
        Popup::context_menu(response)
            .frame(menu_frame())
            .show(|ui| {
                Self::menu_style(ui);
                let trash = self.home.join(".local/share/Trash/files");
                let trashed = e.path.starts_with(&trash);
                let current = self.path.starts_with(&e.path);
                self.menu_button(ui, "Open", &e.path);
                if e.dir && !trashed {
                    self.menu_button(ui, "Open in New Tab", &e.path);
                }
                self.menu_button(ui, "Quick Look", &e.path);
                #[cfg(target_os = "linux")]
                if !trashed && !e.dir && !self.places.is_remote(&e.path) {
                    self.menu_button(ui, "nearby.send", &e.path);
                }
                if !trashed && !e.dir && crate::printing::supported(&e.path) {
                    self.menu_button(ui, "print.action", &e.path);
                }
                if e.dir && !trashed {
                    ui.separator();
                    self.create_menu(ui, &e.path);
                    self.menu_button(ui, "Terminal Here", &e.path);
                }
                ui.separator();
                if !trashed && !current {
                    self.menu_button(ui, "Rename", &e.path);
                    self.menu_button(ui, "Cut", &e.path);
                }
                self.menu_button(ui, "Copy", &e.path);
                self.menu_button(ui, "Copy Path", &e.path);
                if e.path.parent() == Some(trash.as_path()) {
                    ui.separator();
                    self.menu_button(ui, "Put Back", &e.path);
                } else if !trashed && !current {
                    ui.separator();
                    self.menu_button(ui, "Move to Trash", &e.path);
                }
            });
    }

    fn artwork(&mut self, ui: &Ui, e: &Entry, r: Rect, preview: bool) {
        if !ui.is_rect_visible(r) {
            return;
        }
        if photo(&e.path) && !e.dir && !self.places.is_remote(&e.path) {
            // Grid icons need only the physical pixels they occupy. The large
            // gallery preview is drawn first and can also serve its strip icon.
            let frame = ui.ctx().cumulative_frame_nr();
            let bounds = if preview {
                [640, 420]
            } else {
                let side = (r.width() * ui.ctx().pixels_per_point()).ceil() as u32;
                [side.clamp(1, 640), side.clamp(1, 420)]
            };
            let needs_image = self
                .thumbs
                .get(&e.path)
                .is_none_or(|old| old.bounds != bounds && (preview || old.last_frame != frame));
            if needs_image
                && e.size < 16000000
                && let Ok(reader) = image::ImageReader::open(&e.path)
                && let Ok((w, h)) = reader.into_dimensions()
                && w as u64 * h as u64 <= 16000000
                && let Ok(img) = image::open(&e.path)
            {
                let img = img.thumbnail(bounds[0], bounds[1]).into_rgba8();
                let texture = ui.ctx().load_texture(
                    &e.name,
                    ColorImage::from_rgba_unmultiplied(
                        [img.width() as usize, img.height() as usize],
                        &img,
                    ),
                    TextureOptions::LINEAR,
                );
                self.thumbs.insert(
                    e.path.clone(),
                    Thumbnail {
                        texture,
                        bounds,
                        last_frame: frame,
                    },
                );
            }
            if let Some(thumb) = self.thumbs.get_mut(&e.path) {
                thumb.last_frame = frame;
                let t = &thumb.texture;
                let s = t.size_vec2();
                let f = (r.width() / s.x).min(r.height() / s.y);
                ui.painter().image(
                    t.id(),
                    Rect::from_center_size(r.center(), s * f),
                    Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                    Color32::WHITE,
                );
                return;
            }
        }
        if e.dir {
            foldericons::draw(
                ui.ctx(),
                ui.painter(),
                r.center(),
                r.height().min(r.width()),
                Some(&e.path),
                crate::theme::accent(),
            );
        } else {
            draw(
                ui.painter(),
                r.center(),
                r.height().min(r.width()),
                "file",
                crate::theme::accent(),
            );
        }
    }
    fn item(&mut self, ui: &mut Ui, e: &Entry, r: Rect, grid: bool, odd: bool) {
        let h = ui.interact(r, ui.id().with(&e.path), Sense::click_and_drag());
        let active = self.selected.as_ref() == Some(&e.path);
        let p = ui.painter_at(r);
        if active || h.hovered() || (!grid && odd) {
            p.rect_filled(
                r,
                8,
                if active {
                    if grid {
                        crate::theme::selection()
                    } else {
                        crate::theme::accent()
                    }
                } else if h.hovered() {
                    Color32::from_black_alpha(13)
                } else {
                    Color32::from_gray(247)
                },
            );
        }
        let ink = if active && !grid { Color32::WHITE } else { INK };
        if grid {
            self.artwork(
                ui,
                e,
                Rect::from_center_size(r.center() - vec2(0., 11.), Vec2::splat(72.)),
                false,
            );
            text(
                &p,
                r.center() + vec2(0., 33.),
                Align2::CENTER_CENTER,
                &e.name,
                13.,
                ink,
            );
        } else {
            if e.dir {
                foldericons::draw(
                    ui.ctx(),
                    &p,
                    r.left_center() + vec2(15., 0.),
                    19.,
                    Some(&e.path),
                    crate::theme::accent(),
                );
            } else {
                draw(
                    &p,
                    r.left_center() + vec2(15., 0.),
                    19.,
                    "file",
                    crate::theme::accent(),
                );
            }
            let end = if r.width() > 400. {
                r.right() - 230.
            } else {
                r.right() - 14.
            };
            text(
                &p.with_clip_rect(Rect::from_min_max(r.min, pos2(end, r.bottom()))),
                r.left_center() + vec2(32., 0.),
                Align2::LEFT_CENTER,
                &e.name,
                13.,
                ink,
            );
            if r.width() > 400. {
                text(
                    &p,
                    r.right_center() - vec2(210., 0.),
                    Align2::LEFT_CENTER,
                    if e.dir { tr("Folder") } else { tr("Document") },
                    13.,
                    ink,
                );
                if !e.dir {
                    text(
                        &p,
                        r.right_center() - vec2(14., 0.),
                        Align2::RIGHT_CENTER,
                        &size(e.size),
                        13.,
                        ink,
                    );
                }
            } else if e.dir {
                text(
                    &p,
                    r.right_center() - vec2(6., 0.),
                    Align2::RIGHT_CENTER,
                    "›",
                    17.,
                    ink,
                );
            }
        }
        if h.clicked() || h.secondary_clicked() {
            self.selected = Some(e.path.clone());
        }
        if h.double_clicked() {
            self.action(ui.ctx(), "Open", e.path.clone());
        }
        h.dnd_set_drag_payload(e.path.clone());
        if e.dir
            && !e
                .path
                .starts_with(self.home.join(".local/share/Trash/files"))
            && let Some(src) = h.dnd_release_payload::<PathBuf>()
            && *src != e.path
        {
            if self.places.is_remote(&src) || self.places.is_remote(&e.path) {
                self.remote_copy((*src).clone(), e.path.clone());
                return;
            }
            match fileops::move_into(&src, &e.path) {
                Ok(_) => self.reload(),
                Err(err) => self.error = err.to_string(),
            }
        }
        self.item_menu(&h, e);
    }
}
impl eframe::App for Browser {
    fn clear_color(&self, _: &Visuals) -> [f32; 4] {
        [0.; 4]
    }
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        self.poll_remote();
        if self.remote.pending() && ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.error = tr("places.busy").to_owned();
        }
        let mut paths = vec![];
        self.places.watch(&mut paths);
        let places_changed = self.places_watch.update(ctx, &paths);
        let (open, removed) = self.places.poll(places_changed, &mut self.error);
        self.forget_mounts(&removed);
        if let Some(path) = open {
            self.open(path);
        }
        if self.storage.is_none() {
            self.storage = Some(crate::storage::Devices::new(ctx));
        }
        if let Some(storage) = &mut self.storage
            && storage.poll()
        {
            let current: Vec<_> = storage
                .volumes
                .iter()
                .filter_map(|v| v.mount.clone())
                .collect();
            let mut removed = std::mem::replace(&mut self.storage_mounts, current);
            removed.retain(|path| !self.storage_mounts.contains(path));
            let open = storage.take_open();
            self.forget_mounts(&removed);
            if let Some(path) = open {
                if path.is_dir() {
                    self.open(path);
                } else {
                    self.error = tr("Mounted drive is no longer available").into();
                }
            }
        }
        // Keep the previous frame for scrolling and discard off-screen textures
        // without flushing the visible set in large or maximized windows.
        let frame = ctx.cumulative_frame_nr();
        self.thumbs
            .retain(|_, t| frame.saturating_sub(t.last_frame) <= 1);
        let trash = self.path == self.home.join(".local/share/Trash/files");
        let network_dir = self.places.is_remote(&self.path);
        let watched = if network_dir {
            vec![]
        } else {
            vec![self.path.clone()]
        };
        let changed = crate::i18n::changed(&mut self.watch, ctx, watched);
        if (changed && crate::i18n::refresh()) || trash != self.title_trash {
            self.title_trash = trash;
            ctx.send_viewport_cmd(ViewportCommand::Title(
                if trash { "Trash" } else { tr("Files") }.into(),
            ));
        }
        if changed && !network_dir {
            if let Ok(rows) = files::list(&self.path, self.hidden || trash)
                && rows != *self.rows
            {
                self.rows = Rc::new(rows);
                self.selected = self
                    .selected
                    .take()
                    .filter(|p| self.rows.iter().any(|e| e.path == *p));
            }
        }

        #[cfg(target_os = "linux")]
        let nearby_modal = {
            let available = self.confirm.is_none()
                && !self.places.modal()
                && self.storage_confirm.is_none()
                && self.preview.is_none()
                && self.edit.is_none()
                && !self.prefs
                && !self.remote.pending()
                && !Popup::is_any_open(ctx);
            self.nearby.poll(ctx, &self.home, &self.places, available);
            self.nearby.modal()
        };
        #[cfg(not(target_os = "linux"))]
        let nearby_modal = false;

        let views = ["grid", "list", "columns", "gallery"];
        let titles = ["Icons", "List", "Columns", "Gallery"];
        let keys = [Key::Num1, Key::Num2, Key::Num3, Key::Num4];
        if !nearby_modal
            && self.confirm.is_none()
            && !self.places.modal()
            && self.storage_confirm.is_none()
            && self.preview.is_none()
            && self.edit.is_none()
            && !Popup::is_any_open(ctx)
            && !ctx.wants_keyboard_input()
        {
            let key = |k| ctx.input(|i| i.key_pressed(k));
            if ctx.input(|i| i.modifiers.command || i.modifiers.mac_cmd) {
                for i in 0..4 {
                    if key(keys[i]) {
                        self.view = i;
                    }
                }
                if key(Key::K) {
                    self.places.add();
                }
                if key(Key::T) {
                    self.new_tab(self.path.clone())
                }
                if key(Key::W) {
                    self.close_tab(ctx)
                }
                if key(Key::N) {
                    self.action(ctx, "New Folder", self.path.clone())
                } else if key(Key::F) && ctx.input(|i| i.modifiers.shift) {
                    self.action(ctx, "New File", self.path.clone())
                }
                if key(Key::V)
                    || ctx.input(|i| i.events.iter().any(|e| matches!(e, Event::Paste(_))))
                {
                    self.paste(self.path.clone());
                }
                if key(Key::ArrowUp)
                    && let Some(p) = self.path.parent()
                    && (!network_dir || self.places.display_path(p).is_some())
                {
                    self.open(p.to_owned())
                }
                if key(Key::Period) {
                    self.hidden = !self.hidden;
                    self.reload();
                }
            }
            if let Some(p) = self.selected.clone() {
                if !trash
                    && (key(Key::Delete)
                        || (key(Key::Backspace) && ctx.input(|i| i.modifiers.command)))
                {
                    self.action(ctx, "Move to Trash", p.clone());
                }
                if !trash
                    && key(Key::P)
                    && ctx.input(|i| i.modifiers.command)
                    && self.rows.iter().any(|e| !e.dir && e.path == p)
                {
                    self.action(ctx, "print.action", p.clone());
                }
                if key(Key::Space) {
                    self.action(ctx, "Quick Look", p.clone());
                }
                if key(Key::Enter) {
                    self.action(ctx, "Rename", p.clone());
                }
                if ctx.input(|i| i.events.contains(&Event::Copy)) {
                    self.clip = Some((p.clone(), false));
                }
                if ctx.input(|i| i.events.contains(&Event::Cut)) {
                    self.action(ctx, "Cut", p);
                }
            }
        }
        let q = self.query.to_lowercase();
        // An action can replace the directory during this pass. Keep the old
        // entries alive without cloning every path and name on each scroll.
        let directory = self.rows.clone();
        let mut items: Vec<_> = directory
            .iter()
            .filter(|e| q.is_empty() || e.name.to_lowercase().contains(&q))
            .collect();
        if self.sort == 1 {
            items.sort_by_key(|e| e.size);
        }
        if self.sort == 2 {
            items.sort_by_key(|e| e.path.extension());
        }
        if self.reverse {
            items.reverse();
        }
        if self.view == 3 && self.selected.is_none() {
            self.selected = items.first().map(|e| e.path.clone());
        }
        let frame = Frame::NONE
            .fill(Color32::TRANSPARENT)
            .corner_radius(24)
            .inner_margin(7);
        CentralPanel::default().frame(frame).show(ctx, |ui| {
            vetrune_ui::window::resizable_frame(ui);
            let bounds = ui.max_rect();
            if !self.side {
                ui.painter()
                    .rect_filled(bounds.expand(7.), 24, Color32::WHITE);
            }
            let sw = if self.side { 204. } else { 0. };
            let mut body = bounds;
            body.min.x += sw + 11.;
            body.max.x -= 10.;
            if self.side {
                let sr = Rect::from_min_size(bounds.min, vec2(sw, bounds.height()));
                crate::theme::palette().sheet(ui, sr, Color32::WHITE, crate::theme::classic());
                if icon_at(
                    ui,
                    pos2(sr.right() - 20., sr.top() + 24.),
                    "sidebar",
                    "Sidebar",
                    false,
                )
                .clicked()
                {
                    self.side = false;
                }
                let list = sr.with_min_y(sr.top() + 50.);
                ui.scope_builder(UiBuilder::new().max_rect(list), |ui| {
                    ui.set_clip_rect(list);
                    ScrollArea::vertical()
                        .id_salt("files-sidebar")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            let row_height = ((sr.height() - 165.) / 12.).clamp(24., 33.);
                            let volume_count = self.storage.as_ref().map_or(0, |s| s.volumes.len());
                            #[cfg(target_os = "linux")]
                            let nearby_height = self.nearby.height();
                            #[cfg(not(target_os = "linux"))]
                            let nearby_height = 0.;
                            let height = row_height * 12.
                                + nearby_height
                                + self.places.height()
                                + 36.
                                + 36. * volume_count.max(1) as f32;
                            let sr = Rect::from_min_size(ui.cursor().min, vec2(sw, height));
                            ui.set_min_height(height);
                            let p = ui.painter().clone();
                            let mut y = sr.top();
                            for (title, key, dir) in [
                                ("Favorites", "", ""),
                                ("Home", "home", ""),
                                ("Applications", "grid", "Applications"),
                                ("Desktop", "sidebar", "Desktop"),
                                ("Documents", "documents", "Documents"),
                                ("Downloads", "downloads", "Downloads"),
                                ("Pictures", "pictures", "Pictures"),
                                ("Music", "gallery", "Music"),
                                ("Movies", "columns", "Movies"),
                                ("Locations", "", ""),
                                ("Linux", "drive", "/"),
                                ("Trash", "trash", ".local/share/Trash/files"),
                            ] {
                                let r = Rect::from_min_size(
                                    pos2(sr.left() + 9., y),
                                    vec2(sw - 18., row_height - 2.),
                                );
                                if key.is_empty() {
                                    text(
                                        &p,
                                        r.left_center() + vec2(9., 0.),
                                        Align2::LEFT_CENTER,
                                        tr(title),
                                        12.,
                                        DIM,
                                    );
                                    y += row_height - 4.;
                                    continue;
                                }
                                let dest = if dir.is_empty() {
                                    self.home.clone()
                                } else {
                                    self.home.join(dir)
                                };
                                let h = ui.interact(r, Id::new(title), Sense::click());
                                if self.path == dest || h.hovered() {
                                    p.rect_filled(
                                        r,
                                        11,
                                        Color32::from_black_alpha(if self.path == dest {
                                            21
                                        } else {
                                            9
                                        }),
                                    );
                                }
                                foldericons::draw_sidebar(
                                    ctx,
                                    &p,
                                    r.left_center() + vec2(19., 0.),
                                    17.,
                                    title,
                                    key,
                                    crate::theme::accent(),
                                );
                                text(
                                    &p,
                                    r.left_center() + vec2(37., 0.),
                                    Align2::LEFT_CENTER,
                                    tr(title),
                                    14.,
                                    INK,
                                );
                                if h.clicked() {
                                    self.open(dest.clone());
                                }
                                if key == "trash" {
                                    Popup::context_menu(&h).frame(menu_frame()).show(|ui| {
                                        Self::menu_style(ui);
                                        if ui.button(tr("Open")).clicked() {
                                            self.open(dest.clone());
                                            ui.close();
                                        }
                                        ui.separator();
                                        self.menu_button(ui, "Empty Trash…", &dest);
                                    });
                                }
                                if let Some(src) = h.dnd_release_payload::<PathBuf>() {
                                    if self.places.is_remote(&src) {
                                        if key == "trash" {
                                            self.error = tr("places.copy_only").into();
                                        } else {
                                            self.remote_copy((*src).clone(), dest);
                                        }
                                        y += row_height;
                                        continue;
                                    }
                                    let res = if key == "trash" {
                                        fileops::trash(&src)
                                    } else {
                                        fileops::move_into(&src, &dest)
                                    };
                                    match res {
                                        Ok(_) => self.reload(),
                                        Err(e) => self.error = e.to_string(),
                                    }
                                }
                                y += row_height;
                            }
                            let places_rect = Rect::from_min_size(
                                pos2(sr.left() + 9., y),
                                vec2(sw - 18., self.places.height()),
                            );
                            ui.scope_builder(UiBuilder::new().max_rect(places_rect), |ui| {
                                ui.spacing_mut().item_spacing.y = 4.;
                                if let Some(path) =
                                    self.places.sidebar(ui, &self.path, self.remote.pending())
                                {
                                    self.open(path);
                                }
                            });
                            y += self.places.height() + 4.;
                            #[cfg(target_os = "linux")]
                            {
                                let rect = Rect::from_min_size(
                                    pos2(sr.left() + 9., y),
                                    vec2(sw - 18., nearby_height),
                                );
                                self.nearby.sidebar(ui, rect, &self.home, &self.places);
                                y += nearby_height;
                            }
                            self.storage_sidebar(ui, &p, sr, sw, &mut y);
                        });
                });
            }
            crate::accessibility::window_controls(ui, bounds.min + vec2(20., 24.));
            let bar = Rect::from_min_size(
                pos2(
                    if self.side {
                        body.left()
                    } else {
                        bounds.left() + 84.
                    },
                    bounds.top() + 5.,
                ),
                vec2(body.width() - if self.side { 0. } else { 84. }, 40.),
            );
            ui.scope_builder(
                UiBuilder::new()
                    .max_rect(bar)
                    .layout(Layout::left_to_right(Align::Center)),
                |ui| {
                    ui.spacing_mut().item_spacing.x = 3.;
                    let narrow = body.width() < 680.;
                    if !self.side && icon(ui, "sidebar", "Sidebar", false).clicked() {
                        self.side = !self.side;
                    }
                    pill().show(ui, |ui| {
                        if icon(ui, "back", "Back", false).clicked() {
                            self.history(true)
                        }
                        if icon(ui, "forward", "Forward", false).clicked() {
                            self.history(false)
                        }
                    });
                    let title = if let Some(title) = self.places.display_path(&self.path) {
                        title
                    } else if self.path == self.home.join(".local/share/Trash/files") {
                        tr("Trash").into()
                    } else {
                        name(&self.path)
                    };
                    let title_reserve = if narrow { 225. } else { 409. };
                    let (title_rect, drag) = ui.allocate_exact_size(
                        vec2((ui.available_width() - title_reserve).max(42.), 35.),
                        Sense::drag(),
                    );
                    let clipped = title_rect.shrink2(vec2(9., 0.));
                    ui.painter().with_clip_rect(clipped).text(
                        clipped.left_center(),
                        Align2::LEFT_CENTER,
                        &title,
                        FontId::proportional(17.),
                        INK,
                    );
                    let drag = drag.on_hover_text(&title);
                    vetrune_ui::window::title_bar(&drag);
                    if !narrow {
                        pill().show(ui, |ui| {
                            for i in 0..4 {
                                if icon(ui, views[i], titles[i], self.view == i).clicked() {
                                    self.view = i;
                                }
                            }
                        });
                    }
                    pill().show(ui, |ui| {
                        if trash {
                            if icon(ui, "trash", "Empty Trash…", false).clicked()
                                && !self.rows.is_empty()
                            {
                                self.confirm_empty_trash();
                            }
                        } else if icon(ui, "plus", "New folder", false).clicked() {
                            self.action(ctx, "New Folder", self.path.clone());
                        }
                        if icon(ui, "eye", "Quick Look", false).clicked()
                            && let Some(p) = self.selected.clone()
                        {
                            self.action(ctx, "Quick Look", p);
                        }
                        let more = icon(ui, "more", "More", false);
                        Popup::menu(&more).frame(menu_frame()).show(|ui| {
                            self.folder_menu(ui, &self.path.clone());
                        });
                    });
                    pill().show(ui, |ui| {
                        let search = icon(ui, "search", "Search this folder", false);
                        let edit = ui.add(
                            TextEdit::singleline(&mut self.query)
                                .frame(false)
                                .id(Id::new("files-search"))
                                .desired_width(ui.available_width().min(104.).max(48.))
                                .hint_text(tr("Search")),
                        );
                        if search.clicked() {
                            edit.request_focus();
                        }
                    });
                },
            );
            body.min.y += 58.;
            if trash {
                ui.scope_builder(
                    UiBuilder::new()
                        .max_rect(Rect::from_min_size(body.min, vec2(body.width(), 32.)))
                        .layout(Layout::right_to_left(Align::Center)),
                    |ui| {
                        if ui
                            .add_enabled(
                                !self.rows.is_empty(),
                                vetrune_ui::action(tr("Empty Trash…")),
                            )
                            .clicked()
                        {
                            self.confirm_empty_trash();
                        }
                        if ui
                            .add_enabled(
                                self.selected.is_some(),
                                vetrune_ui::action(tr("Put Back")),
                            )
                            .clicked()
                            && let Some(p) = self.selected.clone()
                        {
                            self.action(ctx, "Put Back", p);
                        }
                    },
                );
                body.min.y += 38.;
            }
            if self.tabs.len() > 1 {
                self.tabs[self.tab] = self.path.clone();
                ui.scope_builder(
                    UiBuilder::new()
                        .max_rect(Rect::from_min_size(body.min, vec2(body.width(), 31.))),
                    |ui| {
                        ui.horizontal(|ui| {
                            for (i, p) in self.tabs.clone().iter().enumerate() {
                                if ui
                                    .selectable_label(
                                        i == self.tab,
                                        self.places.display_path(p).unwrap_or_else(|| name(p)),
                                    )
                                    .clicked()
                                {
                                    self.tab = i;
                                    self.open(p.clone());
                                }
                            }
                            if ui.button("+").clicked() {
                                self.new_tab(self.path.clone());
                            }
                            if ui.button("×").clicked() {
                                self.close_tab(ctx);
                            }
                        });
                    },
                );
                body.min.y += 34.;
            }
            let status = body.left_bottom() - vec2(0., 14.);
            let message = self
                .storage
                .as_ref()
                .and_then(|storage| storage.message(ctx));
            let (msg, color) = if self.edit.is_none() && !self.error.is_empty() {
                (self.error.clone(), Color32::DARK_RED)
            } else if self.places.busy() {
                (tr("places.working").to_owned(), crate::theme::accent())
            } else if let Some(status) = self.remote.status() {
                (tr(status).to_owned(), crate::theme::accent())
            } else if let Some((message, color)) = message {
                (message.to_owned(), color)
            } else {
                (
                    format!(
                        "{}    ·    {}",
                        crate::i18n::item_count(items.len()),
                        self.places
                            .display_path(&self.path)
                            .unwrap_or_else(|| self.path.display().to_string())
                    ),
                    DIM,
                )
            };
            text(
                &ui.painter_at(body),
                status,
                Align2::LEFT_CENTER,
                &msg,
                12.,
                color,
            );
            body.max.y -= 34.;
            ui.scope_builder(UiBuilder::new().max_rect(body), |ui| {
                ui.set_clip_rect(body);
                let network_dir = self.places.is_remote(&self.path);
                if self.view != 2 || network_dir || items.is_empty() {
                    self.background(ui, body, &self.path.clone());
                }
                if items.is_empty() {
                    text(
                        ui.painter(),
                        body.center(),
                        Align2::CENTER_CENTER,
                        if self.remote.loading() {
                            tr("places.loading")
                        } else if q.is_empty() {
                            if trash {
                                tr("Trash is empty")
                            } else {
                                tr("This folder is empty")
                            }
                        } else {
                            tr("No matches")
                        },
                        17.,
                        DIM,
                    );
                    return;
                }
                if self.view == 2 && !network_dir {
                    ui.columns(3, |cols| {
                        let current = self.path.clone();
                        let parent = current.parent().unwrap_or(&current);
                        let siblings = if trash {
                            vec![]
                        } else {
                            files::list(parent, self.hidden).unwrap_or_default()
                        };
                        let selected = self.selected.clone().filter(|p| !trash && p.is_dir());
                        let child = selected
                            .as_ref()
                            .and_then(|p| files::list(p, self.hidden).ok())
                            .unwrap_or_default();
                        let dirs = [
                            if trash { &current } else { parent },
                            &current,
                            selected.as_deref().unwrap_or(&current),
                        ];
                        let columns = [
                            siblings.iter().collect::<Vec<_>>(),
                            items,
                            child.iter().collect(),
                        ];
                        for (j, rows) in columns.into_iter().enumerate() {
                            let rect = cols[j].max_rect();
                            self.background(&mut cols[j], rect, dirs[j]);
                            ScrollArea::vertical().id_salt(j).show(&mut cols[j], |ui| {
                                for e in rows {
                                    let (r, _) = ui.allocate_exact_size(
                                        vec2(ui.available_width(), 26.),
                                        Sense::hover(),
                                    );
                                    let h = ui.interact(r, ui.id().with(&e.path), Sense::click());
                                    if (j == 0 && self.path == e.path)
                                        || self.selected.as_ref() == Some(&e.path)
                                        || h.hovered()
                                        || h.context_menu_opened()
                                    {
                                        ui.painter().rect_filled(r, 7, crate::theme::selection());
                                    }
                                    if e.dir {
                                        foldericons::draw(
                                            ui.ctx(),
                                            ui.painter(),
                                            r.left_center() + vec2(13., 0.),
                                            18.,
                                            Some(&e.path),
                                            crate::theme::accent(),
                                        );
                                    } else {
                                        draw(
                                            ui.painter(),
                                            r.left_center() + vec2(13., 0.),
                                            18.,
                                            "file",
                                            crate::theme::accent(),
                                        );
                                    }
                                    text(
                                        &ui.painter_at(r),
                                        r.left_center() + vec2(28., 0.),
                                        Align2::LEFT_CENTER,
                                        &e.name,
                                        13.,
                                        INK,
                                    );
                                    if h.double_clicked() || (h.clicked() && j != 1) {
                                        self.action(ctx, "Open", e.path.clone());
                                    } else if h.clicked() || (h.secondary_clicked() && j == 1) {
                                        self.selected = Some(e.path.clone());
                                    }
                                    self.item_menu(&h, e);
                                }
                            });
                        }
                    });
                    return;
                }
                if self.view == 3 {
                    let (r, _) = ui.allocate_exact_size(
                        vec2(body.width(), body.height() - 126.),
                        Sense::hover(),
                    );
                    if let Some(&e) = items
                        .iter()
                        .find(|e| Some(&e.path) == self.selected.as_ref())
                    {
                        let hit = ui.interact(
                            r.shrink(35.),
                            ui.id().with(("gallery-preview", &e.path)),
                            Sense::click(),
                        );
                        self.artwork(ui, e, r.shrink(35.), true);
                        self.item_menu(&hit, e);
                        text(
                            ui.painter(),
                            r.center_bottom() - vec2(0., 14.),
                            Align2::CENTER_CENTER,
                            &e.name,
                            16.,
                            INK,
                        );
                    }
                    ScrollArea::horizontal().show(ui, |ui| {
                        ui.horizontal(|ui| {
                            for &e in &items {
                                let (r, _) =
                                    ui.allocate_exact_size(vec2(114., 104.), Sense::hover());
                                self.item(ui, e, r, true, false);
                            }
                        });
                    });
                    return;
                }
                if self.view == 1 || (network_dir && self.view == 2) {
                    ui.horizontal(|ui| {
                        for (i, t, w) in [
                            (0, "Name", body.width() - 241.),
                            (2, "Kind", 120.),
                            (1, "Size", 76.),
                        ] {
                            if ui
                                .add_sized([w, 22.], Button::new(tr(t)).frame(false))
                                .clicked()
                            {
                                self.reverse = self.sort == i && !self.reverse;
                                self.sort = i;
                            }
                        }
                    });
                    ui.separator();
                    ScrollArea::vertical().show_rows(ui, 26., items.len(), |ui, range| {
                        for i in range {
                            let (r, _) = ui.allocate_exact_size(
                                vec2(ui.available_width(), 26.),
                                Sense::hover(),
                            );
                            self.item(ui, items[i], r, false, i % 2 == 1);
                        }
                    });
                    return;
                }
                let n = ((body.width() - 12.) / 118.).floor().max(1.) as usize;
                let w = (body.width() - 12.) / n as f32;
                ScrollArea::vertical().show_rows(ui, 118., items.len().div_ceil(n), |ui, range| {
                    for row in range {
                        let (r, _) =
                            ui.allocate_exact_size(vec2(body.width() - 12., 118.), Sense::hover());
                        for col in 0..n {
                            if let Some(&e) = items.get(row * n + col) {
                                let cell = Rect::from_min_size(
                                    r.min + vec2(w * col as f32, 0.),
                                    vec2(w, 114.),
                                )
                                .shrink(3.);
                                self.item(ui, e, cell, true, false);
                            }
                        }
                    }
                });
            });
        });
        #[cfg(target_os = "linux")]
        if let Some(path) = self.nearby.show(ctx)
            && let Some(folder) = path.parent()
        {
            self.open(folder.to_owned());
            self.selected = Some(path);
        }
        self.places.show(ctx);
        if let Some(p) = self.preview.as_mut()
            && !p.show(ctx)
        {
            self.preview = None;
        }
        if self.prefs {
            let mut prefs = true;
            Window::new(tr("Files Settings"))
                .frame(dialog())
                .open(&mut prefs)
                .resizable(false)
                .show(ctx, |ui| {
                    ui.label(tr("Default view"));
                    for i in 0..4 {
                        if ui.radio_value(&mut self.view, i, tr(titles[i])).clicked() {
                            if let Err(error) =
                                crate::preferences::write("files-view", i.to_string().as_bytes())
                            {
                                eprintln!("Saving Files view failed: {error}");
                            }
                        }
                    }
                    ui.checkbox(&mut self.side, tr("Show sidebar"));
                    if ui
                        .checkbox(&mut self.hidden, tr("Show hidden files"))
                        .changed()
                    {
                        self.reload();
                    }
                });
            self.prefs = prefs;
        }
        if let Some(paths) = self.confirm.clone() {
            Modal::new(Id::new("empty-trash"))
                .frame(dialog())
                .show(ctx, |ui| {
                    ui.heading(tr("Empty Trash?"));
                    ui.label(format!(
                        "{} {}? {}",
                        tr("Permanently delete"),
                        crate::i18n::item_count(paths.len()),
                        tr("This cannot be undone.")
                    ));
                    ui.horizontal(|ui| {
                        if ui.add(vetrune_ui::action(tr("Cancel"))).clicked()
                            || ctx.input(|i| i.key_pressed(Key::Escape))
                        {
                            self.confirm = None;
                        }
                        if ui
                            .add(crate::theme::palette().destructive_action(tr("Empty Trash")))
                            .clicked()
                        {
                            self.confirm = None;
                            let result = fileops::empty(&paths);
                            self.reload();
                            if let Err(e) = result {
                                self.error = e.to_string();
                            }
                        }
                    });
                });
        }
        if let Some(confirm) = self.storage_confirm.clone() {
            Modal::new(Id::new("remove-storage"))
                .frame(dialog())
                .show(ctx, |ui| {
                    ui.set_max_width(360.);
                    ui.heading(tr("Safely remove drive?"));
                    ui.label(format!("{}: {}", tr("Drive"), confirm.label));
                    ui.label(tr("storage.confirm"));
                    ScrollArea::vertical().max_height(145.).show(ui, |ui| {
                        for partition in &confirm.partitions {
                            let label = Self::storage_label(partition);
                            let device = if partition.device.is_empty() {
                                String::new()
                            } else {
                                format!(" ({})", partition.device)
                            };
                            ui.label(format!("• {label}{device}"));
                        }
                    });
                    ui.add_space(5.);
                    let busy = self.storage.as_ref().is_none_or(|storage| storage.busy);
                    if busy {
                        ui.colored_label(Color32::DARK_RED, tr("Storage operation in progress"));
                    }
                    ui.horizontal(|ui| {
                        if ui.add(vetrune_ui::action(tr("Cancel"))).clicked()
                            || ctx.input(|i| i.key_pressed(Key::Escape))
                        {
                            self.storage_confirm = None;
                        }
                        if ui
                            .add_enabled(
                                !busy,
                                crate::theme::palette().primary_action(tr("Safely Remove")),
                            )
                            .clicked()
                        {
                            if let Some(storage) = &mut self.storage {
                                self.error.clear();
                                storage.eject(&confirm.id, &confirm.partitions);
                            }
                            self.storage_confirm = None;
                        }
                    });
                });
        }
        if let Some(target) = self.edit.clone() {
            Modal::new(Id::new("edit")).frame(dialog()).show(ctx, |ui| {
                ui.set_width(340.);
                ui.heading(tr(target.title()));
                let parent = match &target {
                    Edit::NewFolder(dir) | Edit::NewFile(dir) => dir.as_path(),
                    Edit::Rename(path) => path.parent().unwrap_or(&self.path),
                };
                let remote_target = self.places.is_remote(parent);
                ui.add(Label::new(RichText::new(parent.display().to_string()).weak()).truncate())
                    .on_hover_text(parent.display().to_string());
                ui.add_space(6.);
                let input = ui.add(
                    TextEdit::singleline(&mut self.name)
                        .desired_width(f32::INFINITY)
                        .hint_text(tr("Name")),
                );
                if input.changed() {
                    self.error.clear();
                }
                let enter = input.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                input.request_focus();
                ui.add_space(8.);
                let submit = if matches!(target, Edit::Rename(_)) {
                    "Rename"
                } else {
                    "Create"
                };
                let ready = !self.name.trim().is_empty();
                ui.allocate_ui_with_layout(
                    vec2(ui.available_width(), 36.),
                    Layout::right_to_left(Align::Center),
                    |ui| {
                        let save = ui
                            .add_enabled(ready, crate::theme::palette().primary_action(tr(submit)))
                            .clicked();
                        if ui.add(vetrune_ui::action(tr("Cancel"))).clicked()
                            || ui.input(|i| i.key_pressed(Key::Escape))
                        {
                            self.edit = None;
                            self.error.clear();
                        } else if ready && (save || enter) {
                            if remote_target {
                                self.remote_edit(target.clone());
                                return;
                            }
                            match target.apply(&self.name) {
                                Ok(path) => {
                                    self.edit = None;
                                    if self.name.starts_with('.') {
                                        self.hidden = true;
                                    }
                                    if let Some(dir) = path.parent() {
                                        self.open(dir.to_owned());
                                    }
                                    self.selected = Some(path);
                                }
                                Err(e) => {
                                    self.error = match e.kind() {
                                        std::io::ErrorKind::AlreadyExists => {
                                            tr("A file or folder with this name already exists.")
                                                .into()
                                        }
                                        std::io::ErrorKind::InvalidInput => {
                                            tr("Enter a single name without /").into()
                                        }
                                        std::io::ErrorKind::PermissionDenied => {
                                            tr("Permission denied").into()
                                        }
                                        _ => e.to_string(),
                                    }
                                }
                            }
                        }
                    },
                );
                if !self.error.is_empty() {
                    ui.colored_label(Color32::DARK_RED, &self.error);
                }
            });
        }
    }
}
