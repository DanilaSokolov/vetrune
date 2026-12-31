//! Explicit, local-only profile synchronization.
//!
//! Only the three typed documents below can enter a profile repository. Git
//! is invoked with argument arrays and a disabled hooks path. No remote,
//! credential helper, shell, or arbitrary path is ever used by this module.

use super::{AppScheme, Config};
use crate::{i18n::tr, keyboard::Keyboard};
use eframe::egui::{self, Frame, RichText, ScrollArea, TextEdit, Ui};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

const PROFILE_DIR: &str = ".vetrune-profile";
const THEME_FILE: &str = "theme.json";
const KEYBOARD_FILE: &str = "keyboard.json";
const TERMINAL_FILE: &str = "terminal.json";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct ThemeDocument {
    version: u8,
    theme: String,
    app_scheme: String,
    accent: Option<String>,
    window_buttons: Option<[[u8; 3]; 3]>,
    mac_icons: Option<bool>,
    local_fonts: Option<bool>,
    theme_epoch: u64,
    classic: bool,
    magnify: bool,
    wallpaper: usize,
    clock24: bool,
    seconds: bool,
}

impl ThemeDocument {
    fn from_config(config: &Config) -> Self {
        let app_scheme = match config.app_scheme {
            AppScheme::Theme => "auto",
            AppScheme::Light => "light",
            AppScheme::Dark => "dark",
        };
        Self {
            version: 1,
            theme: config.theme.clone(),
            app_scheme: app_scheme.into(),
            accent: config
                .accent
                .map(|c| format!("#{:02X}{:02X}{:02X}", c.r(), c.g(), c.b())),
            window_buttons: config.window_buttons,
            mac_icons: config.mac_icons,
            local_fonts: config.local_fonts,
            theme_epoch: config.theme_epoch,
            classic: config.classic,
            magnify: config.magnify,
            wallpaper: config.wallpaper.min(crate::wallpapers::LAST),
            clock24: config.clock24,
            seconds: config.seconds,
        }
    }

    fn validate(&self) -> Result<(), String> {
        if self.version != 1 || !crate::theme::valid_name(&self.theme) {
            return Err(tr("profile.invalid").into());
        }
        if !matches!(self.app_scheme.as_str(), "auto" | "light" | "dark") {
            return Err(tr("profile.invalid").into());
        }
        if self.wallpaper > crate::wallpapers::LAST {
            return Err(tr("profile.invalid").into());
        }
        if let Some(accent) = &self.accent {
            if crate::theme::parse_color(accent).is_none() {
                return Err(tr("profile.invalid").into());
            }
        }
        Ok(())
    }

    fn apply(&self, config: &mut Config) -> Result<(), String> {
        self.validate()?;
        config.theme = self.theme.clone();
        config.app_scheme = match self.app_scheme.as_str() {
            "light" => AppScheme::Light,
            "dark" => AppScheme::Dark,
            _ => AppScheme::Theme,
        };
        config.accent = self.accent.as_deref().and_then(crate::theme::parse_color);
        config.window_buttons = self.window_buttons;
        config.mac_icons = self.mac_icons;
        config.local_fonts = self.local_fonts;
        config.theme_epoch = self.theme_epoch;
        config.classic = self.classic;
        config.magnify = self.magnify;
        config.wallpaper = self.wallpaper;
        config.clock24 = self.clock24;
        config.seconds = self.seconds;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Operation {
    Snapshot,
    Apply,
    Preview,
    Rollback,
}

struct WorkerResult {
    config: Option<Config>,
    status: String,
    preview: Option<String>,
}

#[derive(Default)]
pub(crate) struct ProfilePanel {
    repository: String,
    sync_theme: bool,
    sync_keyboard: bool,
    sync_terminal: bool,
    status: String,
    preview: String,
    pending: Option<std::sync::mpsc::Receiver<Result<WorkerResult, String>>>,
    repository_loaded: bool,
    repository_pending: Option<std::sync::mpsc::Receiver<Option<String>>>,
}

impl ProfilePanel {
    pub(crate) fn show(&mut self, ui: &mut Ui, config: &mut Config, card: Frame, scale: f32) {
        if !self.repository_loaded && self.repository_pending.is_none() {
            let (sender, receiver) = std::sync::mpsc::channel();
            self.repository_pending = Some(receiver);
            std::thread::spawn(move || {
                let value = fs::read_to_string(crate::preferences::path("profile-repository"))
                    .ok()
                    .map(|value| value.trim().to_owned())
                    .filter(|value| !value.is_empty());
                let _ = sender.send(value);
            });
        }
        if let Some(receiver) = &self.repository_pending
            && let Ok(value) = receiver.try_recv()
        {
            self.repository_pending = None;
            self.repository_loaded = true;
            if self.repository.trim().is_empty() {
                self.repository = value.unwrap_or_default();
            }
        }
        if let Some(receiver) = &self.pending
            && let Ok(result) = receiver.try_recv()
        {
            self.pending = None;
            match result {
                Ok(result) => {
                    if let Some(next) = result.config {
                        *config = next;
                    }
                    self.status = result.status;
                    if let Some(preview) = result.preview {
                        self.preview = preview;
                    }
                }
                Err(error) => self.status = error,
            }
        }
        if self.pending.is_some() || self.repository_pending.is_some() {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(100));
        }
        ScrollArea::vertical()
            .id_salt("profile-settings")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                card.show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.strong(tr("profile.title"));
                    ui.add_space(4. * scale);
                    ui.label(tr("profile.description"));
                    ui.add_space(8. * scale);
                    ui.label(tr("profile.repository"));
                    ui.add(
                        TextEdit::singleline(&mut self.repository)
                            .hint_text("/home/user/Vetrune-profile")
                            .desired_width(ui.available_width()),
                    );
                    ui.small(tr("profile.localOnly"));
                    ui.add_space(8. * scale);
                    ui.label(tr("profile.select"));
                    ui.checkbox(&mut self.sync_theme, tr("profile.theme"));
                    ui.checkbox(&mut self.sync_keyboard, tr("profile.keyboard"));
                    ui.checkbox(&mut self.sync_terminal, tr("profile.terminal"));
                    ui.add_space(8. * scale);
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .add(crate::theme::palette().primary_action(tr("profile.snapshot")))
                            .clicked()
                        {
                            self.run(Operation::Snapshot, config);
                        }
                        if ui.add(vetrune_ui::action(tr("profile.preview"))).clicked() {
                            self.run(Operation::Preview, config);
                        }
                        if ui.add(vetrune_ui::action(tr("profile.apply"))).clicked() {
                            self.run(Operation::Apply, config);
                        }
                        if ui.add(vetrune_ui::action(tr("profile.rollback"))).clicked() {
                            self.run(Operation::Rollback, config);
                        }
                    });
                    if !self.status.is_empty() {
                        ui.add_space(6.);
                        ui.label(RichText::new(&self.status).small().weak());
                    }
                    if !self.preview.is_empty() {
                        ui.add_space(6.);
                        ui.label(tr("profile.previewTitle"));
                        ui.add(
                            TextEdit::multiline(&mut self.preview)
                                .desired_rows(5)
                                .font(egui::TextStyle::Monospace)
                                .interactive(false),
                        );
                    }
                    ui.add_space(6.);
                    ui.small(tr("profile.safety"));
                });
            });
    }

    fn run(&mut self, operation: Operation, config: &Config) {
        if self.pending.is_some() || self.repository_pending.is_some() {
            return;
        }
        self.status = tr("profile.working").into();
        let repository_value = self.repository.clone();
        let selected = (self.sync_theme, self.sync_keyboard, self.sync_terminal);
        let config = config.clone();
        let (sender, receiver) = std::sync::mpsc::channel();
        self.pending = Some(receiver);
        std::thread::spawn(move || {
            let result = execute(operation, repository_value, config, selected);
            let _ = sender.send(result);
        });
    }
}

fn execute(
    operation: Operation,
    repository_value: String,
    mut config: Config,
    selected: (bool, bool, bool),
) -> Result<WorkerResult, String> {
    if operation == Operation::Rollback {
        restore_latest(selected.0, selected.1, selected.2, &mut config)?;
        return Ok(WorkerResult {
            config: Some(config),
            status: tr("profile.rollbackDone").into(),
            preview: None,
        });
    }
    if !selected.0 && !selected.1 && !selected.2 {
        return Err(tr("profile.selectOne").into());
    }
    let repo = repository(&repository_value)?;
    if operation != Operation::Preview {
        ensure_repo(&repo)?;
        persist_repository(&repo)?;
    }
    let (theme, keyboard, terminal) = selected;
    match operation {
        Operation::Snapshot => {
            ensure_clean_selected(&repo, theme, keyboard, terminal)?;
            write_documents(&repo, &config, theme, keyboard, terminal)?;
            git_add_commit(&repo, theme, keyboard, terminal)?;
            Ok(WorkerResult {
                config: None,
                status: tr("profile.snapshotDone").into(),
                preview: None,
            })
        }
        Operation::Apply => {
            apply_documents(&repo, &mut config, theme, keyboard, terminal)?;
            Ok(WorkerResult {
                config: Some(config),
                status: tr("profile.applyDone").into(),
                preview: None,
            })
        }
        Operation::Preview => Ok(WorkerResult {
            config: None,
            status: String::new(),
            preview: Some(preview_repository(&repo, theme, keyboard, terminal)),
        }),
        Operation::Rollback => unreachable!(),
    }
}

fn preview_repository(repo: &Path, theme: bool, keyboard: bool, terminal: bool) -> String {
    if !theme && !keyboard && !terminal {
        return tr("profile.selectOne").into();
    }
    let files = [
        (theme, THEME_FILE),
        (keyboard, KEYBOARD_FILE),
        (terminal, TERMINAL_FILE),
    ];
    let mut output = Vec::new();
    for (selected, file) in files {
        if !selected {
            continue;
        }
        let current = match file {
            THEME_FILE => encoded(&ThemeDocument::from_config(&Config::load())),
            KEYBOARD_FILE => Keyboard::load()
                .ok()
                .and_then(|value| encoded(&value).ok())
                .ok_or_else(|| tr("profile.invalid").to_owned()),
            TERMINAL_FILE => terminal_document(),
            _ => unreachable!(),
        };
        let head_value = head(repo, file);
        match (current, head_value) {
            (Ok(current), Ok(head)) if current == head => {}
            (Ok(_), Ok(_)) => output.push(format!("{file}: {}", tr("profile.changed"))),
            (_, Err(_)) => output.push(format!("{file}: {}", tr("profile.missing"))),
            (Err(error), _) => output.push(format!("{file}: {error}")),
        }
    }
    if output.is_empty() {
        tr("profile.noChanges").into()
    } else {
        output.join("\n")
    }
}

fn repository(value: &str) -> Result<PathBuf, String> {
    let path = PathBuf::from(value.trim());
    if !path.is_absolute()
        || path == Path::new("/")
        || path
            .components()
            .any(|c| c == std::path::Component::ParentDir)
    {
        return Err(tr("profile.repositoryInvalid").into());
    }
    if path.exists() {
        let metadata = fs::symlink_metadata(&path).map_err(|error| error.to_string())?;
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err(tr("profile.repositoryInvalid").into());
        }
    } else {
        let Some(parent) = path.parent() else {
            return Err(tr("profile.repositoryInvalid").into());
        };
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        let parent_meta = fs::symlink_metadata(parent).map_err(|error| error.to_string())?;
        if parent_meta.file_type().is_symlink() {
            return Err(tr("profile.repositoryUnsafe").into());
        }
        fs::create_dir(&path).map_err(|error| error.to_string())?;
    }
    let canonical = path.canonicalize().map_err(|error| error.to_string())?;
    let metadata = fs::metadata(&canonical).map_err(|error| error.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.uid() != unsafe { libc::geteuid() } || metadata.mode() & 0o022 != 0 {
            return Err(tr("profile.repositoryUnsafe").into());
        }
    }
    Ok(canonical)
}

fn ensure_repo(repo: &Path) -> Result<(), String> {
    let marker = repo.join(".git");
    if fs::symlink_metadata(&marker)
        .ok()
        .is_some_and(|meta| meta.file_type().is_symlink())
    {
        return Err(tr("profile.repositoryUnsafe").into());
    }
    if !marker.exists() {
        git(repo, ["init", "--quiet"])?;
    }
    if fs::symlink_metadata(repo.join(PROFILE_DIR))
        .ok()
        .is_some_and(|meta| meta.file_type().is_symlink())
    {
        return Err(tr("profile.repositoryUnsafe").into());
    }
    fs::create_dir_all(repo.join(PROFILE_DIR)).map_err(|error| error.to_string())
}

fn persist_repository(repo: &Path) -> Result<(), String> {
    crate::preferences::write(
        "profile-repository",
        format!("{}\n", repo.display()).as_bytes(),
    )
    .map_err(|error| error.to_string())
}

fn git<const N: usize>(repo: &Path, args: [&str; N]) -> Result<String, String> {
    let output = Command::new("git")
        .current_dir(repo)
        .args(["-c", "core.hooksPath=/dev/null"])
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .map_err(|error| format!("{}: {error}", tr("profile.gitMissing")))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        let error = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        Err(if error.is_empty() {
            tr("profile.gitFailed").into()
        } else {
            error
        })
    }
}

fn write_atomic(path: &Path, data: &[u8]) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| tr("profile.repositoryInvalid").to_owned())?;
    if fs::symlink_metadata(path)
        .ok()
        .is_some_and(|metadata| metadata.file_type().is_symlink())
    {
        return Err(tr("profile.repositoryUnsafe").into());
    }
    fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    crate::preferences::replace_file(path, data).map_err(|error| error.to_string())
}

fn preference_path(name: &str) -> Result<PathBuf, String> {
    let path = crate::preferences::path(name);
    if fs::symlink_metadata(&path)
        .ok()
        .is_some_and(|metadata| metadata.file_type().is_symlink())
    {
        return Err(tr("profile.repositoryUnsafe").into());
    }
    Ok(path)
}

fn encoded<T: Serialize>(value: &T) -> Result<Vec<u8>, String> {
    let mut data = serde_json::to_vec_pretty(value).map_err(|error| error.to_string())?;
    data.push(b'\n');
    Ok(data)
}

fn terminal_document() -> Result<Vec<u8>, String> {
    let bytes = match fs::read(preference_path(TERMINAL_FILE)?) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => b"{}".to_vec(),
        Err(e) => return Err(e.to_string()),
    };
    crate::terminal::validated_profile_json(&bytes).map_err(|e| e.to_string())
}

fn write_documents(
    repo: &Path,
    config: &Config,
    theme: bool,
    keyboard: bool,
    terminal: bool,
) -> Result<(), String> {
    if !theme && !keyboard && !terminal {
        return Err(tr("profile.selectOne").into());
    }
    // Validate all selected documents before writing any of them. A broken
    // terminal config must not leave a partial snapshot in the working tree.
    let mut docs = Vec::new();
    if theme {
        docs.push((THEME_FILE, encoded(&ThemeDocument::from_config(config))?));
    }
    if keyboard {
        let value = Keyboard::load().map_err(|error| tr(error.as_str()).to_owned())?;
        value
            .validate()
            .map_err(|error| tr(error.as_str()).to_owned())?;
        docs.push((KEYBOARD_FILE, encoded(&value)?));
    }
    if terminal {
        docs.push((TERMINAL_FILE, terminal_document()?));
    }
    for (file, bytes) in docs {
        write_atomic(&repo.join(PROFILE_DIR).join(file), &bytes)?;
    }
    Ok(())
}

fn ensure_clean_selected(
    repo: &Path,
    theme: bool,
    keyboard: bool,
    terminal: bool,
) -> Result<(), String> {
    for (selected, file) in [
        (theme, THEME_FILE),
        (keyboard, KEYBOARD_FILE),
        (terminal, TERMINAL_FILE),
    ] {
        if selected {
            let path = format!("{PROFILE_DIR}/{file}");
            if !git(repo, ["status", "--porcelain", "--", path.as_str()])?
                .trim()
                .is_empty()
            {
                return Err(tr("profile.snapshotConflict").into());
            }
            if repo.join(&path).exists() && head(repo, file).is_err() {
                return Err(tr("profile.snapshotConflict").into());
            }
        }
    }
    Ok(())
}

fn git_add_commit(repo: &Path, theme: bool, keyboard: bool, terminal: bool) -> Result<(), String> {
    let files = [
        (theme, THEME_FILE),
        (keyboard, KEYBOARD_FILE),
        (terminal, TERMINAL_FILE),
    ];
    let mut selected = Vec::new();
    for (enabled, file) in files {
        if enabled {
            let path = format!("{PROFILE_DIR}/{file}");
            git(repo, ["add", "-f", "--", &path])?;
            selected.push(path);
        }
    }
    if selected.is_empty() {
        return Err(tr("profile.selectOne").into());
    }
    let changed = selected
        .iter()
        .any(|path| git(repo, ["diff", "--cached", "--quiet", "--", path.as_str()]).is_err());
    if !changed {
        return Ok(());
    }
    let output = Command::new("git")
        .current_dir(repo)
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "commit",
            "--only",
            "--quiet",
            "-m",
            "Vetrune profile snapshot",
            "--",
        ])
        .args(selected.iter().map(String::as_str))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Vetrune")
        .env("GIT_AUTHOR_EMAIL", "vetrune@localhost")
        .env("GIT_COMMITTER_NAME", "Vetrune")
        .env("GIT_COMMITTER_EMAIL", "vetrune@localhost")
        .output()
        .map_err(|error| error.to_string())?;
    if output.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
    }
}

fn head(repo: &Path, file: &str) -> Result<Vec<u8>, String> {
    let spec = format!("HEAD:{PROFILE_DIR}/{file}");
    let output = Command::new("git")
        .current_dir(repo)
        .args(["-c", "core.hooksPath=/dev/null", "show", &spec])
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .map_err(|error| error.to_string())?;
    if output.status.success() {
        Ok(output.stdout)
    } else {
        Err(tr("profile.noSnapshot").into())
    }
}

fn backup_current(theme: bool, keyboard: bool, terminal: bool) -> Result<PathBuf, String> {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let directory =
        crate::preferences::path("profile-backup").join(format!("{stamp}-{}", std::process::id()));
    fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
    let files = [
        (theme, "settings", "settings"),
        (keyboard, KEYBOARD_FILE, KEYBOARD_FILE),
        (terminal, TERMINAL_FILE, TERMINAL_FILE),
    ];
    for (selected, source, target) in files {
        if selected {
            let source = preference_path(source)?;
            if let Ok(bytes) = fs::read(source) {
                write_atomic(&directory.join(target), &bytes)?;
            }
        }
    }
    Ok(directory)
}

fn latest_backup() -> Result<PathBuf, String> {
    let root = crate::preferences::path("profile-backup");
    let mut candidates = fs::read_dir(root)
        .map_err(|error| error.to_string())?
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().ok().is_some_and(|kind| kind.is_dir()))
        .collect::<Vec<_>>();
    candidates.sort_by_key(|entry| entry.file_name());
    candidates
        .pop()
        .map(|entry| entry.path())
        .ok_or_else(|| tr("profile.noBackup").into())
}

fn restore_latest(
    theme: bool,
    keyboard: bool,
    terminal: bool,
    config: &mut Config,
) -> Result<(), String> {
    if !theme && !keyboard && !terminal {
        return Err(tr("profile.selectOne").into());
    }
    let directory = latest_backup()?;
    restore_directory(&directory, theme, keyboard, terminal, config)
}

fn restore_directory(
    directory: &Path,
    theme: bool,
    keyboard: bool,
    terminal: bool,
    config: &mut Config,
) -> Result<(), String> {
    if theme {
        restore_preference_file(directory, "settings")?;
        *config = Config::load();
    }
    if keyboard {
        let path = preference_path(KEYBOARD_FILE)?;
        match fs::read(directory.join(KEYBOARD_FILE)) {
            Ok(bytes) => {
                let value: Keyboard =
                    serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
                value
                    .validate()
                    .map_err(|error| tr(error.as_str()).to_owned())?;
                crate::preferences::replace_file(&path, &bytes)
                    .map_err(|error| error.to_string())?;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                remove_preference(&path)?;
            }
            Err(error) => return Err(error.to_string()),
        }
    }
    if terminal {
        let path = preference_path(TERMINAL_FILE)?;
        match fs::read(directory.join(TERMINAL_FILE)) {
            Ok(bytes) => {
                let bytes = crate::terminal::validated_profile_json(&bytes)
                    .map_err(|error| error.to_string())?;
                crate::preferences::replace_file(&path, &bytes)
                    .map_err(|error| error.to_string())?;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                remove_preference(&path)?;
            }
            Err(error) => return Err(error.to_string()),
        }
    }
    Ok(())
}

fn restore_preference_file(directory: &Path, name: &str) -> Result<(), String> {
    let path = preference_path(name)?;
    match fs::read(directory.join(name)) {
        Ok(bytes) => {
            crate::preferences::replace_file(&path, &bytes).map_err(|error| error.to_string())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => remove_preference(&path),
        Err(error) => Err(error.to_string()),
    }
}

fn remove_preference(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            Err(tr("profile.repositoryUnsafe").into())
        }
        Ok(_) => fs::remove_file(path).map_err(|error| error.to_string()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}

fn apply_documents(
    repo: &Path,
    config: &mut Config,
    theme: bool,
    keyboard: bool,
    terminal: bool,
) -> Result<(), String> {
    if !theme && !keyboard && !terminal {
        return Err(tr("profile.selectOne").into());
    }
    if theme {
        let _ = preference_path("settings")?;
    }
    if keyboard {
        let _ = preference_path(KEYBOARD_FILE)?;
    }
    if terminal {
        let _ = preference_path(TERMINAL_FILE)?;
    }
    for (selected, file) in [
        (theme, THEME_FILE),
        (keyboard, KEYBOARD_FILE),
        (terminal, TERMINAL_FILE),
    ] {
        if selected {
            let path = format!("{PROFILE_DIR}/{file}");
            if !git(repo, ["status", "--porcelain", "--", path.as_str()])?
                .trim()
                .is_empty()
            {
                return Err(tr("profile.conflict").into());
            }
        }
    }
    let theme_doc = if theme {
        let doc: ThemeDocument =
            serde_json::from_slice(&head(repo, THEME_FILE)?).map_err(|error| error.to_string())?;
        doc.validate()?;
        Some(doc)
    } else {
        None
    };
    let keyboard_doc = if keyboard {
        let doc: Keyboard = serde_json::from_slice(&head(repo, KEYBOARD_FILE)?)
            .map_err(|error| error.to_string())?;
        doc.validate()
            .map_err(|error| tr(error.as_str()).to_owned())?;
        Some(doc)
    } else {
        None
    };
    let terminal_doc = if terminal {
        let data = crate::terminal::validated_profile_json(&head(repo, TERMINAL_FILE)?)
            .map_err(|error| error.to_string())?;
        Some(data)
    } else {
        None
    };
    let backup = backup_current(theme, keyboard, terminal)?;
    let result = (|| {
        if let Some(doc) = theme_doc {
            doc.apply(config)?;
            config.try_save().map_err(|e| e.to_string())?;
        }
        if let Some(doc) = keyboard_doc {
            doc.save().map_err(|error| tr(error.as_str()).to_owned())?;
        }
        if let Some(data) = terminal_doc {
            crate::preferences::write(TERMINAL_FILE, &data).map_err(|error| error.to_string())?;
        }
        Ok(())
    })();
    if let Err(error) = result {
        let _ = restore_directory(&backup, theme, keyboard, terminal, config);
        return Err(error);
    }
    Ok(())
}
