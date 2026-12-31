mod panel;
use crate::{
    foldericons,
    i18n::{self, tr},
};
use eframe::egui::*;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone)]
enum LaunchTarget {
    #[cfg(target_os = "linux")]
    Share,
    #[cfg(target_os = "linux")]
    Teleport,
    Gallery,
    Tour,
    Command(&'static str),
    DesktopFile(PathBuf),
}

#[derive(Clone)]
struct AppEntry {
    startup_class: Option<String>,
    category: Category,
    name: String,
    detail: String,
    icon: String,
    search: String,
    target: LaunchTarget,
}

#[derive(Clone)]
struct FileHit {
    path: PathBuf,
    directory: bool,
}

#[derive(Clone, Copy)]
enum ResultItem {
    App(usize),
    Window(usize),
    File(usize),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
enum Category {
    #[default]
    All,
    Productivity,
    Utilities,
    Creativity,
    Social,
    Entertainment,
    Development,
    Education,
    Games,
    Other,
}
impl Category {
    const ORDER: [Self; 10] = [
        Self::All,
        Self::Productivity,
        Self::Utilities,
        Self::Creativity,
        Self::Social,
        Self::Entertainment,
        Self::Development,
        Self::Education,
        Self::Games,
        Self::Other,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Productivity => "Productivity & Finance",
            Self::Utilities => "Utilities",
            Self::Creativity => "Creativity",
            Self::Social => "Social",
            Self::Entertainment => "Entertainment",
            Self::Development => "Development",
            Self::Education => "Education",
            Self::Games => "Games",
            Self::Other => "Other apps",
        }
    }

    fn from_xdg(categories: &str) -> Self {
        let has = |names: &[&str]| categories.split(';').any(|name| names.contains(&name));
        if has(&["Game"]) {
            Self::Games
        } else if has(&["Development", "IDE", "Debugger"]) {
            Self::Development
        } else if has(&[
            "Graphics",
            "Photography",
            "AudioVideoEditing",
            "Publishing",
            "3DGraphics",
        ]) {
            Self::Creativity
        } else if has(&["Education", "Science"]) {
            Self::Education
        } else if has(&[
            "Email",
            "Chat",
            "InstantMessaging",
            "Telephony",
            "VideoConference",
            "Network",
        ]) {
            Self::Social
        } else if has(&[
            "Office",
            "Finance",
            "Calendar",
            "TextEditor",
            "WordProcessor",
            "Spreadsheet",
        ]) {
            Self::Productivity
        } else if has(&["AudioVideo", "Audio", "Video", "Player"]) {
            Self::Entertainment
        } else if has(&[
            "System",
            "Utility",
            "Settings",
            "FileManager",
            "TerminalEmulator",
        ]) {
            Self::Utilities
        } else {
            Self::Other
        }
    }
}

impl AppEntry {
    fn id(&self) -> String {
        match &self.target {
            LaunchTarget::Command(cmd) => cmd.to_string(),
            LaunchTarget::Gallery => crate::gallery::ID.into(),
            #[cfg(target_os = "linux")]
            LaunchTarget::Share => crate::share::ID.into(),
            #[cfg(target_os = "linux")]
            LaunchTarget::Teleport => crate::teleport::ID.into(),
            LaunchTarget::Tour => "vetrune-tour".into(),
            LaunchTarget::DesktopFile(path) => format!(
                "xdg:{}",
                path.file_name().unwrap_or_default().to_string_lossy()
            ),
        }
    }
}

fn catalog() -> Vec<AppEntry> {
    let mut apps = builtin_apps();
    #[cfg(target_os="linux")]
    apps.push(AppEntry {
        startup_class: Some(crate::share::ID.into()),
        name: crate::share::TITLE.into(),
        detail: tr("share.title").into(),
        icon: "teleport".into(),
        category: Category::Education,
        search: "vetrune share projector class presentation screen проектор урок трансляция экрана показать классу".into(),
        target: LaunchTarget::Share,
    });
    #[cfg(target_os = "linux")]
    apps.push(AppEntry {
        startup_class: Some(crate::teleport::ID.into()),
        name: crate::teleport::TITLE.into(),
        detail: tr("teleport.share").into(),
        icon: "teleport".into(),
        category: Category::Utilities,
        search: "vetrune teleport share window present receive показать окно телепорт трансляция"
            .into(),
        target: LaunchTarget::Teleport,
    });
    apps.push(AppEntry {
        startup_class: None,
        name: tr("Desktop Tour").into(),
        detail: tr("Help").into(),
        icon: "tour".into(),
        category: Category::Utilities,
        search: "vetrune tour welcome desktop tour знакомство с vetrune тур справка".into(),
        target: LaunchTarget::Tour,
    });
    apps.push(AppEntry {
        startup_class: Some(crate::gallery::ID.into()),
        name: crate::gallery::TITLE.into(),
        detail: tr("Component library").into(),
        icon: "ui-gallery".into(),
        category: Category::Development,
        search: "vetrune ui gallery egui rust components галерея интерфейс компоненты библиотека"
            .into(),
        target: LaunchTarget::Gallery,
    });
    apps.extend(discover_desktop_apps());
    apps.sort_by_cached_key(|app| app.name.to_lowercase());
    apps
}

// Only resolve IDs against the current catalog. A shortcut never supplies an executable.
pub(crate) fn shortcuts(ids: &[String]) -> Vec<crate::pins::Shortcut> {
    if ids.is_empty() {
        return Vec::new();
    }
    let entries = catalog();
    ids.iter()
        .filter_map(|id| {
            let app = entries.iter().find(|app| app.id() == *id)?;
            Some(crate::pins::Shortcut {
                id: id.clone(),
                name: app.name.clone(),
                icon: app.icon.clone(),
                window_class: app.startup_class.clone().unwrap_or_else(|| {
                    id.strip_prefix("xdg:")
                        .unwrap_or(id)
                        .trim_end_matches(".desktop")
                        .to_owned()
                }),
            })
        })
        .collect()
}
pub(crate) fn open_shortcut(id: &str) -> Result<(), String> {
    let app = catalog()
        .into_iter()
        .find(|app| app.id() == id)
        .ok_or_else(|| tr("Unable to open").to_string())?;
    launch_target(&app.target)
}

pub(crate) fn draw_icon(p: &Painter, rect: Rect, icon: &str, name: &str) {
    if let Some(key) = icon.strip_prefix("xdg:") {
        if crate::appicons::installed(p, rect, key) {
            return;
        }
        let fallback = desktop_icon(Some(key));
        if fallback.is_empty() {
            let plate = rect.shrink(rect.width() * 0.09);
            p.rect_filled(plate, plate.width() * 0.24, crate::theme::accent());
            p.text(
                rect.center(),
                Align2::CENTER_CENTER,
                name.chars()
                    .next()
                    .unwrap_or('?')
                    .to_uppercase()
                    .to_string(),
                FontId::proportional(rect.width() * 0.44),
                Color32::WHITE,
            );
        } else {
            crate::appicons::draw(p, rect, fallback);
        }
    } else {
        crate::appicons::draw(p, rect, icon);
    }
}

#[derive(Default)]
struct Launcher {
    query: String,
    error: String,
    selected: usize,
    apps: Vec<AppEntry>,
    windows: Vec<crate::windows::WindowInfo>,
    files: Vec<FileHit>,
    feed: crate::windows::Feed,
    watch: crate::watch::Watch,
    last_query: String,
    general: bool,
    category: Category,
    list: bool,
    recent: Vec<String>,
    keyboard: bool,
    focused: bool,
    focus_lost: Option<std::time::Instant>,
    reset_scroll: bool,
    drag: Option<String>,
    filter_offset: usize,
}

const RECENT: &str = "launcher-recent.json";
const VIEW: &str = "launcher-view";

impl Launcher {
    fn new(general: bool) -> Self {
        let mut recent: Vec<String> = fs::read(crate::preferences::path(RECENT))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        recent.truncate(12);
        Self {
            general,
            recent,
            list: fs::read(crate::preferences::path(VIEW)).is_ok_and(|b| b == b"list"),
            ..Default::default()
        }
    }

    fn reset(&mut self) {
        self.selected = 0;
        self.keyboard = false;
        self.reset_scroll = true;
        self.error.clear();
    }
    fn set_scope(&mut self, general: bool, category: Category) {
        self.general = general;
        self.category = category;
        if category == Category::All {
            self.filter_offset = 0;
        }
        self.last_query.clear();
        self.files.clear();
        self.reset();
    }
    fn update_file_results(&mut self) {
        let query = self.query.trim();
        if query == self.last_query {
            return;
        }
        self.last_query = query.into();
        self.files = if self.general && self.category == Category::All && !query.is_empty() {
            find_user_files(query)
        } else {
            vec![]
        };
        self.reset();
    }

    fn groups(&self, cols: usize) -> Vec<panel::Group> {
        let query = self.query.trim().to_lowercase();
        let mut groups = vec![];
        let mut apps: Vec<_> = self
            .apps
            .iter()
            .enumerate()
            .filter(|(_, a)| {
                (self.category == Category::All || self.category == a.category)
                    && (query.is_empty()
                        || query
                            .split_whitespace()
                            .all(|part| matches_query(&a.search, part)))
            })
            .map(|(i, _)| i)
            .collect();
        if !query.is_empty() {
            apps.sort_by_key(|&i| {
                let name = self.apps[i].name.to_lowercase();
                if name == query {
                    0
                } else if name.starts_with(&query) {
                    1
                } else if name.contains(&query) {
                    2
                } else {
                    3
                }
            });
        }
        let browse = self.category == Category::All && query.is_empty();
        if browse && self.apps.len() > cols.max(5) {
            let mut picks = vec![];
            let defaults = [
                "vetrune-files",
                "vetrune-store",
                "vetrune-mail",
                "vetrune-calendar",
                "vetrune-notes",
                "vetrune-terminal",
                "vetrune-settings",
            ];
            for id in self.recent.iter().map(String::as_str).chain(defaults) {
                if let Some(index) = self.apps.iter().position(|a| a.id() == id)
                    && !picks.contains(&index)
                {
                    picks.push(index);
                }
                if picks.len() == if self.list { 3 } else { cols } {
                    break;
                }
            }
            if !picks.is_empty() {
                groups.push(panel::Group::new(
                    "Suggested",
                    picks.into_iter().map(ResultItem::App),
                ));
            }
        }
        if !apps.is_empty() {
            let title = if browse {
                "All Applications"
            } else if self.category != Category::All {
                self.category.label()
            } else {
                "Applications"
            };
            groups.push(panel::Group::new(
                title,
                apps.into_iter().map(ResultItem::App),
            ));
        }
        if self.general && !query.is_empty() && self.category == Category::All {
            let matches = self
                .windows
                .iter()
                .enumerate()
                .filter(|(_, w)| {
                    matches_query(
                        &format!("{} {} {}", w.class, w.title, w.display_title()),
                        &query,
                    )
                })
                .map(|(i, _)| ResultItem::Window(i));
            groups.push(panel::Group::new("Open windows", matches));
            groups.push(panel::Group::new(
                "Files",
                (0..self.files.len()).map(ResultItem::File),
            ));
        }
        groups.retain(|g| !g.items.is_empty());
        groups
    }

    fn activate(&mut self, item: ResultItem, ctx: &Context) {
        let outcome = match item {
            ResultItem::App(index) => {
                let app = &self.apps[index];
                let result = launch_target(&app.target);
                if result.is_ok() {
                    let id = app.id();
                    self.recent.retain(|s| s != &id);
                    self.recent.insert(0, id);
                    self.recent.truncate(12);
                    if let Ok(bytes) = serde_json::to_vec(&self.recent) {
                        let _ = crate::preferences::write(RECENT, &bytes);
                    }
                }
                result
            }
            ResultItem::Window(index) => {
                crate::windows::activate(&self.windows[index].id);
                Ok(())
            }
            ResultItem::File(index) => launch_file(&self.files[index]),
        };
        match outcome {
            Ok(()) => ctx.send_viewport_cmd(ViewportCommand::Close),
            Err(error) => self.error = error,
        }
    }
}

pub fn run(general: bool) -> eframe::Result {
    let viewport = ViewportBuilder::default()
        .with_app_id("vetrune-apps")
        .with_title(tr("Applications"))
        .with_transparent(true)
        .with_decorations(false)
        .with_inner_size(crate::display::window([760., 540.]))
        .with_min_inner_size(crate::display::minimum([540., 370.]));
    eframe::run_native(
        "vetrune-apps",
        eframe::NativeOptions {
            viewport,
            ..Default::default()
        },
        Box::new(move |cc| {
            crate::theme::init(&cc.egui_ctx);
            Ok(Box::new(Launcher::new(general)))
        }),
    )
}

fn builtin_apps() -> Vec<AppEntry> {
    [
        ("Files", "File manager", "files", "vetrune-files"),
        ("App Store", "Software catalog", "store", "vetrune-store"),
        (
            "System Monitor",
            "Performance",
            "monitor",
            "vetrune-monitor",
        ),
        (
            "System Settings",
            "Preferences",
            "settings",
            "vetrune-settings",
        ),
        ("Terminal", "Shell", "terminal", "vetrune-terminal"),
        ("Text Editor", "Documents", "editor", "vetrune-editor"),
        ("Calendar", "Day planner", "calendar", "vetrune-calendar"),
        ("Notes", "Quick notes", "notes", "vetrune-notes"),
        ("print.title", "print.detail", "print", "vetrune-print"),
        ("Mail", "Email", "mail", "vetrune-mail"),
        ("Thunar", "File manager", "files", "thunar"),
        ("Foot", "Wayland terminal", "terminal", "foot"),
    ]
    .into_iter()
    .filter(|(_, _, _, command)| command_available(command) && allowed_command(command))
    .map(|(name, detail, icon, command)| AppEntry {
        startup_class: None,
        category: match icon {
            "calendar" | "notes" | "editor" | "print" => Category::Productivity,
            "mail" => Category::Social,
            _ => Category::Utilities,
        },
        name: tr(name).into(),
        detail: tr(detail).into(),
        icon: icon.into(),
        search: format!(
            "{name} {detail} {command} {} {} {} {}",
            i18n::for_language(name, false),
            i18n::for_language(detail, false),
            i18n::russian(name),
            i18n::russian(detail)
        ),
        target: LaunchTarget::Command(command),
    })
    .collect()
}

fn discover_desktop_apps() -> Vec<AppEntry> {
    if !command_available("gio") {
        return Vec::new();
    }
    let mut entries = Vec::new();
    let mut seen_ids = HashSet::new();
    let mut seen_names = builtin_apps()
        .into_iter()
        .map(|a| a.name.to_lowercase())
        .collect::<HashSet<_>>();
    for directory in desktop_directories() {
        let Ok(items) = fs::read_dir(directory) else {
            continue;
        };
        for item in items.flatten() {
            let path = item.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("desktop") {
                continue;
            }
            let id = path
                .file_name()
                .map(|name| name.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            if matches!(
                id.as_str(),
                "foot.desktop"
                    | "thunar.desktop"
                    | "org.xfce.mousepad.desktop"
                    | "vetrune-editor.desktop"
                    | "vetrune-calendar.desktop"
                    | "vetrune-notes.desktop"
                    | "vetrune-print.desktop"
                    | "vetrune-mail.desktop"
            ) || is_blocked_service(&id, &None)
                || !seen_ids.insert(id.clone())
            {
                continue;
            }
            let Some(meta) = parse_desktop_file(&path) else {
                continue;
            };
            let name_key = meta.name.to_lowercase();
            if !seen_names.insert(name_key) || is_blocked_service(&meta.name, &meta.try_exec) {
                continue;
            }
            if let Some(try_exec) = meta.try_exec.as_deref() {
                if !command_available(try_exec) {
                    continue;
                }
            }
            let icon = meta
                .icon
                .map(|name| format!("xdg:{name}"))
                .unwrap_or_else(|| format!("xdg:{}", id.trim_end_matches(".desktop")));
            entries.push(AppEntry {
                startup_class: meta.startup_class,
                category: meta.category,
                search: format!(
                    "{} {} {} {}",
                    meta.name,
                    meta.keywords,
                    meta.try_exec.as_deref().unwrap_or(""),
                    path.display()
                ),
                name: meta.name,
                detail: tr(meta.category.label()).into(),
                icon,
                target: LaunchTarget::DesktopFile(path),
            });
        }
    }
    entries.sort_by_key(|entry| entry.name.to_ascii_lowercase());
    entries
}

pub(crate) fn desktop_directories() -> Vec<PathBuf> {
    let mut result = Vec::new();
    if let Some(data) = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")))
    {
        result.push(data.join("applications"));
    }
    let data_dirs = std::env::var_os("XDG_DATA_DIRS")
        .map(|value| std::env::split_paths(&value).collect::<Vec<_>>())
        .filter(|dirs| !dirs.is_empty())
        .unwrap_or_else(|| {
            vec![
                PathBuf::from("/usr/local/share"),
                PathBuf::from("/usr/share"),
            ]
        });
    result.extend(
        data_dirs
            .into_iter()
            .filter(|dir| dir.is_absolute())
            .map(|dir| dir.join("applications")),
    );
    result
}

struct DesktopMeta {
    name: String,
    try_exec: Option<String>,
    icon: Option<String>,
    startup_class: Option<String>,
    category: Category,
    keywords: String,
}

fn parse_desktop_file(path: &Path) -> Option<DesktopMeta> {
    let metadata = fs::symlink_metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > 256 * 1024 {
        return None;
    }
    parse_desktop_text(&fs::read_to_string(path).ok()?)
}

fn parse_desktop_text(text: &str) -> Option<DesktopMeta> {
    let mut section = false;
    let mut entry_type = String::new();
    let mut name = None;
    let mut translated_name = None;
    let mut has_exec = false;
    let mut try_exec = None;
    let mut icon = None;
    let mut hidden = false;
    let mut no_display = false;
    let mut category = Category::Other;
    let mut keywords = String::new();
    let mut startup_class = None;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            section = line == "[Desktop Entry]";
            continue;
        }
        if !section || line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "Type" => entry_type = value.to_owned(),
            "Name" => name = Some(value.to_owned()),
            "Categories" => category = Category::from_xdg(value),
            "StartupWMClass" if !value.is_empty() => startup_class = Some(value.to_owned()),
            "Keywords" | "Keywords[ru]" | "GenericName" | "GenericName[ru]" => {
                keywords.push(' ');
                keywords.push_str(value);
            }
            "Name[ru]" | "Name[ru_RU]" => translated_name = Some(value.to_owned()),
            "Exec" if !value.is_empty() => {
                // Older Docker images and user directories may still have installer shortcuts.
                let mut args = value.split_ascii_whitespace().map(|s| s.trim_matches('"'));
                if args
                    .next()
                    .is_some_and(|bin| Path::new(bin).ends_with("desktop"))
                {
                    match args.next() {
                        Some("--arch-install-preview") if !crate::distro::is_arch() => return None,
                        Some("--arch-install") if !crate::arch_install::live_available() => {
                            return None;
                        }
                        _ => {}
                    }
                }
                has_exec = true;
            }
            "TryExec" => {
                if !value.is_empty() {
                    try_exec = Some(value.to_owned());
                }
            }
            "Icon" => {
                if !value.is_empty() {
                    icon = Some(value.to_owned());
                }
            }
            "Hidden" => hidden = parse_bool(value),
            "NoDisplay" => no_display = parse_bool(value),
            _ => {}
        }
    }
    if entry_type != "Application"
        || hidden
        || no_display
        || !has_exec
        || name.as_deref().unwrap_or_default().is_empty()
    {
        return None;
    }
    let name = name?;
    keywords.push_str(&format!(
        " {name} {}",
        translated_name.as_deref().unwrap_or("")
    ));
    Some(DesktopMeta {
        name: translated_name
            .filter(|v| i18n::ru() && !v.is_empty())
            .unwrap_or(name),
        category,
        keywords,
        startup_class,
        try_exec,
        icon,
    })
}

fn parse_bool(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "true" | "1" | "yes"
    )
}

fn desktop_icon(icon: Option<&str>) -> &'static str {
    let icon = icon.unwrap_or_default().to_ascii_lowercase();
    if icon.contains("vetrune-print") {
        "print"
    } else if icon.contains("vetrune-store") {
        "store"
    } else if icon.contains("monitor") || icon.contains("resources") {
        "monitor"
    } else if icon.contains("terminal") || icon.contains("foot") || icon.contains("console") {
        "terminal"
    } else if icon.contains("settings") || icon.contains("preferences") {
        "settings"
    } else if icon.contains("text") || icon.contains("edit") || icon.contains("vetrune-editor") {
        "editor"
    } else if icon.contains("mail") || icon.contains("email") {
        "mail"
    } else if icon.contains("folder") || icon.contains("thunar") {
        "files"
    } else {
        ""
    }
}

fn is_blocked_service(name: &str, try_exec: &Option<String>) -> bool {
    let mut values = name.to_ascii_lowercase();
    if let Some(command) = try_exec {
        values.push(' ');
        values.push_str(&command.to_ascii_lowercase());
    }
    const BLOCKED: &[&str] = &[
        "x11vnc",
        "openbox",
        "foot-server",
        "footclient",
        "debian-uxterm",
        "debian-xterm",
        "pcmanfm-desktop-pref",
        "thunar-bulk-rename",
        "thunar-settings",
        "org.xfce.mousepad-settings",
    ];
    if BLOCKED.iter().any(|item| values.contains(item)) {
        return true;
    }
    if std::env::var_os("VETRUNE_SOCKET").is_some_and(|path| !path.is_empty()) {
        ["pcmanfm", "xterm", "x11vnc"]
            .iter()
            .any(|item| values.contains(item))
    } else {
        false
    }
}

fn allowed_command(command: &str) -> bool {
    !is_blocked_service(command, &Some(command.to_owned()))
}

fn command_available(command: &str) -> bool {
    let path = Path::new(command);
    if path.is_absolute() {
        return path.is_file();
    }
    std::env::var_os("PATH")
        .map(|paths| {
            std::env::split_paths(&paths).any(|dir| {
                let candidate = dir.join(command);
                candidate.is_file()
            })
        })
        .unwrap_or(false)
}

fn find_user_files(query: &str) -> Vec<FileHit> {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return Vec::new();
    };
    let mut result = Vec::new();
    let mut budget = 3000usize;
    for folder in [
        "Desktop",
        "Documents",
        "Downloads",
        "Pictures",
        "Music",
        "Movies",
        "Videos",
        "Public",
        "Applications",
    ] {
        let root = home.join(folder);
        if root.is_dir() && !root.is_symlink() {
            search_directory(&root, query, 2, &mut budget, &mut result);
        }
        if result.len() >= 80 {
            break;
        }
    }
    result.truncate(80);
    result
}

fn search_directory(
    directory: &Path,
    query: &str,
    depth: usize,
    budget: &mut usize,
    result: &mut Vec<FileHit>,
) {
    if *budget == 0 {
        return;
    }
    let Ok(items) = fs::read_dir(directory) else {
        return;
    };
    for item in items.flatten() {
        if result.len() >= 80 || *budget == 0 {
            return;
        }
        *budget -= 1;
        if item.file_name().as_encoded_bytes().starts_with(b".") {
            continue;
        }
        let path = item.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.is_file() && !meta.is_dir() {
            continue;
        }
        let directory = meta.is_dir();
        if path
            .file_name()
            .map(|name| matches_query(&name.to_string_lossy(), query))
            .unwrap_or(false)
        {
            result.push(FileHit {
                path: path.clone(),
                directory,
            });
        }
        if directory && depth > 0 {
            search_directory(&path, query, depth - 1, budget, result);
        }
    }
}

fn launch_target(target: &LaunchTarget) -> Result<(), String> {
    match target {
        LaunchTarget::Command(command) => crate::session_proxy::command(command)
            .spawn()
            .map(|_| ())
            .map_err(|error| format!("{} {command} — {error}", tr("Unable to open"))),
        LaunchTarget::Gallery => crate::gallery::launch().map_err(|e| e.to_string()),
        #[cfg(target_os = "linux")]
        LaunchTarget::Share => crate::share::launch().map_err(|e| e.to_string()),
        #[cfg(target_os = "linux")]
        LaunchTarget::Teleport => crate::teleport::launch().map_err(|e| e.to_string()),
        LaunchTarget::Tour => crate::tour::launch(false).map_err(|e| e.to_string()),
        LaunchTarget::DesktopFile(path) => {
            if parse_desktop_file(path).is_none() {
                return Err(tr("Unable to open").into());
            }
            gio("launch", path)
        }
    }
}

fn isolatable_command(target: &LaunchTarget) -> Option<String> {
    match target {
        // Desktop files are intentionally excluded because their Exec line is
        // not retained as a validated argv vector by the catalog parser.
        LaunchTarget::Command(command)
            if [
                "vetrune-files",
                "vetrune-store",
                "vetrune-settings",
                "vetrune-monitor",
                "vetrune-terminal",
                "vetrune-editor",
                "vetrune-calendar",
                "vetrune-notes",
                "vetrune-mail",
                "vetrune-print",
            ]
            .contains(command)
                && resolve_command(command).is_some() =>
        {
            resolve_command(command).map(|path| path.display().to_string())
        }
        _ => None,
    }
}

fn resolve_command(command: &str) -> Option<PathBuf> {
    let path = Path::new(command);
    if path.is_absolute() {
        return path.is_file().then(|| path.to_owned());
    }
    std::env::var_os("PATH")
        .into_iter()
        .flat_map(|paths| std::env::split_paths(&paths).collect::<Vec<_>>())
        .map(|directory| directory.join(command))
        .find(|candidate| candidate.is_file())
}

pub(crate) fn bubblewrap_path() -> Option<PathBuf> {
    #[cfg(target_os = "linux")]
    {
        ["/usr/bin/bwrap", "/bin/bwrap"]
            .into_iter()
            .map(PathBuf::from)
            .find(|path| path.is_file())
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

/// Launch a fixed catalog command in a disposable bubblewrap namespace.
/// Only the current Wayland socket is passed through. The session bus, X11,
/// host home and network are intentionally absent. A failed setup aborts the
/// launch instead of falling back to the normal host process.
pub(crate) fn launch_isolated(command: &str) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::{FileTypeExt, MetadataExt};
        let bwrap = bubblewrap_path().ok_or_else(|| tr("launcher.bwrap_missing").to_owned())?;
        let runtime = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .ok_or_else(|| tr("launcher.wayland_missing").to_owned())?;
        let display = std::env::var_os("WAYLAND_DISPLAY")
            .map(PathBuf::from)
            .filter(|display| display.is_relative() && display.components().count() == 1)
            .ok_or_else(|| tr("launcher.wayland_missing").to_owned())?;
        let socket = runtime.join(display);
        let runtime_meta = fs::symlink_metadata(&runtime).ok();
        let socket_meta = fs::symlink_metadata(&socket).ok();
        if runtime_meta
            .as_ref()
            .is_none_or(|meta| meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0)
            || socket_meta.as_ref().is_none_or(|meta| {
                meta.uid() != unsafe { libc::geteuid() } || !meta.file_type().is_socket()
            })
        {
            return Err(tr("launcher.wayland_missing").to_owned());
        }
        let uid = unsafe { libc::geteuid() };
        let sandbox_runtime = format!("/run/user/{uid}");
        let sandbox_socket = format!("{sandbox_runtime}/wayland-0");
        let mut child = std::process::Command::new(bwrap);
        child.args([
            "--new-session",
            "--unshare-net",
            "--unshare-pid",
            "--clearenv",
            "--ro-bind",
            "/usr",
            "/usr",
            "--ro-bind",
            "/bin",
            "/bin",
            "--ro-bind",
            "/lib",
            "/lib",
            "--dir",
            "/etc",
            "--proc",
            "/proc",
            "--dev",
            "/dev",
            "--tmpfs",
            "/tmp",
            "--tmpfs",
            "/home",
            "--dir",
            "/home/vetrune",
            "--dir",
            "/run",
            "--dir",
            "/run/user",
            "--dir",
            &sandbox_runtime,
            "--chmod",
            "0700",
            &sandbox_runtime,
        ]);
        for path in [
            "/etc/ld.so.cache",
            "/etc/passwd",
            "/etc/group",
            "/etc/localtime",
            "/etc/fonts",
        ] {
            if Path::new(path).exists() {
                child.args(["--ro-bind", path, path]);
            }
        }
        if Path::new("/lib64").exists() {
            child.args(["--ro-bind", "/lib64", "/lib64"]);
        }
        child.arg("--bind").arg(&socket).arg(&sandbox_socket);
        child.args([
            "--setenv",
            "HOME",
            "/home/vetrune",
            "--setenv",
            "USER",
            "vetrune",
            "--setenv",
            "XDG_RUNTIME_DIR",
            &sandbox_runtime,
            "--setenv",
            "WAYLAND_DISPLAY",
            "wayland-0",
            "--setenv",
            "GDK_BACKEND",
            "wayland",
            "--setenv",
            "QT_QPA_PLATFORM",
            "wayland",
            "--setenv",
            "ELECTRON_OZONE_PLATFORM_HINT",
            "wayland",
            "--setenv",
            "VETRUNE_ISOLATED",
            "1",
            "--setenv",
            "VETRUNE_NETWORK_POLICY",
            "offline",
            "--setenv",
            "VETRUNE_ISOLATED_LABEL",
            tr("launcher.open_isolated"),
            "--setenv",
            "PATH",
            "/usr/local/bin:/usr/bin:/bin",
            "--",
            command,
        ]);
        let mut process = child
            .spawn()
            .map_err(|error| format!("{} — {error}", tr("launcher.isolated_failed")))?;
        std::thread::spawn(move || {
            if let Ok(status) = process.wait()
                && !status.success()
            {
                eprintln!("Vetrune isolated application exited with status {status}");
            }
        });
        Ok(())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = command;
        Err(tr("launcher.isolated_linux_only").to_owned())
    }
}

fn gio(verb: &str, path: &Path) -> Result<(), String> {
    let status = crate::session_proxy::command("gio")
        .arg(verb)
        .arg(path)
        .status()
        .map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{} — {}", tr("Unable to open"), path.display()))
    }
}

fn launch_file(file: &FileHit) -> Result<(), String> {
    let path = &file.path;
    let kind = fs::symlink_metadata(path)
        .map_err(|e| e.to_string())?
        .file_type();
    if kind.is_dir() && file.directory {
        crate::session_proxy::command("vetrune-files")
            .arg(path)
            .spawn()
            .map(|_| ())
            .map_err(|e| e.to_string())
    } else if kind.is_file() && !file.directory {
        if crate::files::is_text_file(path) {
            crate::session_proxy::command("vetrune-editor")
                .arg(path)
                .spawn()
                .map(|_| ())
                .map_err(|e| e.to_string())
        } else {
            gio("open", path)
        }
    } else {
        Err(tr("Unable to open").to_owned())
    }
}

fn matches_query(value: &str, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    query.is_empty() || value.to_lowercase().contains(&query)
}

#[cfg(test)]
mod tests {
    use super::{matches_query, parse_desktop_text};

    #[test]
    fn filters_hidden_and_nodisplay_desktop_entries() {
        assert!(
            parse_desktop_text(
                "[Desktop Entry]\nType=Application\nName=Visible\nExec=foot\nTryExec=foot\n"
            )
            .is_some()
        );
        assert!(
            parse_desktop_text(
                "[Desktop Entry]\nType=Application\nName=Hidden\nExec=foot\nHidden=true\n"
            )
            .is_none()
        );
        assert!(
            parse_desktop_text(
                "[Desktop Entry]\nType=Application\nName=Internal\nExec=foot\nNoDisplay=true\n"
            )
            .is_none()
        );
    }

    #[test]
    fn search_is_case_insensitive_and_trimmed() {
        assert!(matches_query("System Settings", "  SETtings "));
        assert!(!matches_query("Terminal", "photo"));
        assert!(matches_query("Терминал", "ТЕРМ"));
    }
}
