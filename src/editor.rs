//! The standalone Vetrune text editor.
//!
//! The editor deliberately keeps its file format and persistence code here.  In
//! particular, saving through a temporary file must not replace a symlink: the
//! link is resolved first and only its target is atomically replaced.

use crate::i18n::{self, tr};
use eframe::egui::{self, *};
use std::os::unix::fs::OpenOptionsExt;
use std::{
    collections::hash_map::DefaultHasher,
    fs::{self, OpenOptions},
    hash::{Hash, Hasher},
    io::{self, Write},
    path::{Path, PathBuf},
    time::SystemTime,
};
use vetrune_ui::frames::{card, dialog as dialog_frame};

const EDITOR_FONT_SIZE: f32 = 15.0;
const LINE_NUMBER_FONT_SIZE: f32 = 13.0;
const MIN_LINE_DIGITS: usize = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NewlineStyle {
    Lf,
    Crlf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct DiskState {
    len: u64,
    hash: u64,
    modified: Option<SystemTime>,
}

impl DiskState {
    fn from_bytes(bytes: &[u8], metadata: Option<&fs::Metadata>) -> Self {
        Self {
            len: bytes.len() as u64,
            hash: hash_bytes(bytes),
            modified: metadata.and_then(|m| m.modified().ok()),
        }
    }

    fn same(&self, other: &Self) -> bool {
        // The hash catches edits made while preserving mtime and size.  The
        // metadata fields make a normal external replacement cheap to spot.
        self.len == other.len && self.hash == other.hash && self.modified == other.modified
    }
}

fn hash_bytes(bytes: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);
    hasher.finish()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FileDialogMode {
    Open,
    SaveAs,
}

struct FileDialog {
    mode: FileDialogMode,
    directory: PathBuf,
    path_text: String,
    file_name: String,
    entries: Vec<DirEntry>,
    selected: Option<usize>,
    error: String,
}

struct DirEntry {
    name: String,
    path: PathBuf,
    directory: bool,
}

impl FileDialog {
    fn new(mode: FileDialogMode, initial: Option<&Path>) -> Self {
        let fallback = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let initial = initial.filter(|p| !p.as_os_str().is_empty());
        let directory = initial
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .filter(|p| p.is_dir())
            .or_else(|| initial.and_then(|p| p.parent().map(Path::to_path_buf)))
            .unwrap_or(fallback);
        let file_name = initial
            .and_then(|p| p.file_name())
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut dialog = Self {
            mode,
            path_text: if mode == FileDialogMode::SaveAs {
                directory.display().to_string()
            } else {
                initial
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| directory.display().to_string())
            },
            directory,
            file_name,
            entries: Vec::new(),
            selected: None,
            error: String::new(),
        };
        dialog.refresh();
        dialog
    }

    fn refresh(&mut self) {
        self.entries.clear();
        self.selected = None;
        match fs::read_dir(&self.directory) {
            Ok(items) => {
                let mut entries: Vec<_> = items
                    .filter_map(Result::ok)
                    .filter_map(|entry| {
                        let path = entry.path();
                        let directory = entry.file_type().ok()?.is_dir();
                        let name = entry.file_name().to_string_lossy().into_owned();
                        Some(DirEntry {
                            name,
                            path,
                            directory,
                        })
                    })
                    .collect();
                entries.sort_by_key(|entry| (!entry.directory, entry.name.to_lowercase()));
                self.entries = entries;
                self.error.clear();
            }
            Err(error) => {
                self.error = if let Err(place_error) = crate::places::check_path(&self.directory) {
                    format!("{}: {place_error}", tr("The network folder is unavailable"))
                } else {
                    format!("{}: {error}", tr("Cannot read folder"))
                };
            }
        }
    }

    fn selected_path(&self) -> PathBuf {
        let text = self.path_text.trim();
        if self.mode == FileDialogMode::SaveAs {
            let path = if text.is_empty() {
                self.directory.clone()
            } else {
                PathBuf::from(text)
            };
            let directory = if path == self.directory || text == self.directory.to_string_lossy() {
                self.directory.clone()
            } else if path.is_dir() {
                path
            } else {
                path.parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| self.directory.clone())
            };
            let name = self.file_name.trim();
            return if name.is_empty() {
                directory
            } else {
                directory.join(name)
            };
        }
        if !text.is_empty()
            && (Path::new(text).is_absolute() || text.contains(std::path::MAIN_SEPARATOR))
        {
            let path = PathBuf::from(text);
            return path;
        }
        let name = text;
        if name.is_empty() {
            self.directory.clone()
        } else {
            self.directory.join(name)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AfterSave {
    Close,
    New,
    Open,
}

struct PendingOverwrite {
    path: PathBuf,
    after: Option<AfterSave>,
    disk_changed: bool,
    expected: Option<DiskState>,
}

enum DiscardAction {
    New,
    Open,
}

enum SaveFailure {
    Error(String),
    Confirm {
        path: PathBuf,
        disk_changed: bool,
        expected: Option<DiskState>,
    },
}

enum DialogAction {
    Open(PathBuf),
    Save(PathBuf),
    Cancel,
}

pub fn run(path: Option<PathBuf>) -> eframe::Result {
    let viewport = ViewportBuilder::default()
        .with_app_id("vetrune-editor")
        .with_title(tr("Text Editor"))
        .with_transparent(true)
        .with_decorations(false)
        .with_inner_size(crate::display::window([980., 720.]))
        .with_min_inner_size(crate::display::minimum([780., 470.]));
    eframe::run_native(
        "vetrune-editor",
        eframe::NativeOptions {
            viewport,
            ..Default::default()
        },
        Box::new(move |cc| {
            crate::theme::init(&cc.egui_ctx);
            Ok(Box::new(EditorApp::new(path)))
        }),
    )
}

struct EditorApp {
    path: Option<PathBuf>,
    text: String,
    saved_text: String,
    window_title: String,
    newline: NewlineStyle,
    disk: Option<DiskState>,
    error: String,
    watch: crate::watch::Watch,
    file_dialog: Option<FileDialog>,
    discard: Option<DiscardAction>,
    overwrite: Option<PendingOverwrite>,
    after_save: Option<AfterSave>,
    close_prompt: bool,
    allow_close: bool,
    close_after_save: bool,
    search: String,
    search_focus: bool,
    search_index: usize,
    jump: Option<(usize, usize)>,
    line_input: Option<String>,
    reset_view: bool,
    cursor_line: usize,
    cursor_column: usize,
    line_digits: usize,
    language: &'static str,
    manual_language: Option<&'static str>,
}

impl EditorApp {
    fn new(path: Option<PathBuf>) -> Self {
        let mut app = Self {
            path: None,
            text: String::new(),
            saved_text: String::new(),
            window_title: String::new(),
            newline: NewlineStyle::Lf,
            disk: None,
            error: String::new(),
            watch: crate::watch::Watch::default(),
            file_dialog: None,
            discard: None,
            overwrite: None,
            after_save: None,
            close_prompt: false,
            allow_close: false,
            close_after_save: false,
            search: String::new(),
            search_focus: false,
            search_index: 0,
            jump: None,
            line_input: None,
            reset_view: true,
            cursor_line: 0,
            cursor_column: 0,
            line_digits: MIN_LINE_DIGITS,
            language: crate::syntax::detect(None, ""),
            manual_language: None,
        };
        if let Some(path) = path {
            if let Err(error) = app.load_document(path) {
                app.error = error;
            }
        }
        app
    }

    fn dirty(&self) -> bool {
        self.text != self.saved_text
    }

    fn title(&self) -> String {
        let name = self
            .path
            .as_deref()
            .and_then(Path::file_name)
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| tr("Untitled").to_owned());
        if self.dirty() {
            format!("● {name} — {}", tr("Text Editor"))
        } else {
            format!("{name} — {}", tr("Text Editor"))
        }
    }

    fn load_document(&mut self, path: PathBuf) -> Result<(), String> {
        crate::places::check_path(&path)
            .map_err(|error| format!("{}: {error}", tr("The network folder is unavailable")))?;
        if !crate::files::is_text_file(&path) {
            return Err(tr("Cannot open as UTF-8 text").to_owned());
        }
        if fs::metadata(&path).is_ok_and(|m| m.len() > 4 * 1024 * 1024) {
            return Err(tr("File exceeds 4 MiB").to_owned());
        }
        let bytes =
            fs::read(&path).map_err(|error| format!("{}: {error}", tr("Cannot open file")))?;
        let text = String::from_utf8(bytes.clone())
            .map_err(|_| tr("The file is not valid UTF-8").to_owned())?;
        let newline = if bytes.windows(2).any(|pair| pair == b"\r\n") {
            NewlineStyle::Crlf
        } else {
            NewlineStyle::Lf
        };
        let text = normalize_newlines(&text);
        let metadata = fs::metadata(&path).ok();
        self.path = Some(path.clone());
        self.text = text.clone();
        self.saved_text = text.clone();
        self.newline = newline;
        self.disk = Some(DiskState::from_bytes(&bytes, metadata.as_ref()));
        self.error.clear();
        self.reset_view = true;
        self.search_index = 0;
        self.manual_language = None;
        self.language = crate::syntax::detect(self.path.as_deref(), &self.text);
        Ok(())
    }

    fn reset_new(&mut self) {
        self.path = None;
        self.text.clear();
        self.saved_text.clear();
        self.disk = None;
        self.newline = NewlineStyle::Lf;
        self.error.clear();
        self.reset_view = true;
        self.search_index = 0;
        self.manual_language = None;
        self.language = crate::syntax::detect(None, "");
        self.cursor_line = 0;
        self.cursor_column = 0;
    }

    fn request_new(&mut self) {
        if self.dirty() {
            self.discard = Some(DiscardAction::New);
        } else {
            self.reset_new();
        }
    }

    fn request_open(&mut self) {
        if self.dirty() {
            self.discard = Some(DiscardAction::Open);
        } else {
            self.open_dialog();
        }
    }

    fn open_dialog(&mut self) {
        self.file_dialog = Some(FileDialog::new(FileDialogMode::Open, None));
        self.error.clear();
    }

    fn save_as_dialog(&mut self) {
        self.file_dialog = Some(FileDialog::new(
            FileDialogMode::SaveAs,
            self.path.as_deref(),
        ));
        self.error.clear();
    }

    fn request_save(&mut self) {
        if let Some(path) = self.path.clone() {
            self.request_save_to(path, None);
        } else {
            self.save_as_dialog();
        }
    }

    fn request_save_to(&mut self, path: PathBuf, after: Option<AfterSave>) {
        match self.save_to(path, false, None) {
            Ok(()) => self.finish_after_save(after),
            Err(SaveFailure::Confirm {
                path,
                disk_changed,
                expected,
            }) => {
                self.overwrite = Some(PendingOverwrite {
                    path,
                    after,
                    disk_changed,
                    expected,
                });
            }
            Err(SaveFailure::Error(error)) => {
                self.after_save = None;
                self.error = error;
            }
        }
    }

    fn save_current_then(&mut self, after: Option<AfterSave>) {
        if let Some(path) = self.path.clone() {
            self.request_save_to(path, after);
        } else {
            self.after_save = after;
            self.save_as_dialog();
        }
    }

    fn finish_after_save(&mut self, after: Option<AfterSave>) {
        self.after_save = None;
        match after {
            Some(AfterSave::Close) => {
                self.allow_close = true;
                self.close_after_save = true;
                self.close_prompt = false;
                self.overwrite = None;
                self.file_dialog = None;
                // The save completed before the close request is emitted.
                // This keeps a symlink and its target intact on disk.
                // The flag lets the platform accept this close immediately.
                // The command itself is sent by the caller's next frame.
            }
            Some(AfterSave::New) => self.reset_new(),
            Some(AfterSave::Open) => self.open_dialog(),
            None => {}
        }
    }

    fn save_to(
        &mut self,
        path: PathBuf,
        force: bool,
        expected: Option<DiskState>,
    ) -> Result<(), SaveFailure> {
        if path.as_os_str().is_empty() {
            return Err(SaveFailure::Error(tr("A file path is required").to_owned()));
        }
        crate::places::check_path(&path).map_err(|error| {
            SaveFailure::Error(format!(
                "{}: {error}",
                tr("The network folder is unavailable")
            ))
        })?;
        let target = write_target(&path).map_err(|error| {
            SaveFailure::Error(format!("{}: {error}", tr("Cannot resolve file path")))
        })?;
        crate::places::check_path(&target).map_err(|error| {
            SaveFailure::Error(format!(
                "{}: {error}",
                tr("The network folder is unavailable")
            ))
        })?;
        if let Ok(meta) = fs::metadata(&path) {
            if !meta.is_file() {
                return Err(SaveFailure::Error(tr("A file path is required").to_owned()));
            }
            if meta.len() > 4 * 1024 * 1024 {
                return Err(SaveFailure::Error(tr("File exceeds 4 MiB").to_owned()));
            }
        }
        let existing = match fs::read(&path) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => {
                return Err(SaveFailure::Error(format!(
                    "{}: {error}",
                    tr("Cannot read existing file")
                )));
            }
        };
        let same_path = self.path.as_deref() == Some(path.as_path());
        if force {
            let current = existing
                .as_deref()
                .map(|bytes| DiskState::from_bytes(bytes, fs::metadata(&path).ok().as_ref()));
            let expected_matches = match expected.as_ref() {
                Some(expected) => current
                    .as_ref()
                    .is_some_and(|current| expected.same(current)),
                None => current.is_none(),
            };
            if !expected_matches {
                return Err(SaveFailure::Confirm {
                    path,
                    disk_changed: true,
                    expected: current,
                });
            }
        }
        if existing.is_some() && !force {
            let current_state = DiskState::from_bytes(
                existing.as_deref().unwrap_or_default(),
                fs::metadata(&path).ok().as_ref(),
            );
            let changed = same_path
                && self
                    .disk
                    .as_ref()
                    .is_some_and(|saved| !saved.same(&current_state));
            if !same_path || changed {
                return Err(SaveFailure::Confirm {
                    path,
                    disk_changed: changed,
                    expected: Some(current_state),
                });
            }
        }
        if existing.is_none() && same_path && self.disk.is_some() && !force {
            return Err(SaveFailure::Confirm {
                path,
                disk_changed: true,
                expected: None,
            });
        }
        let bytes = encode_newlines(&self.text, self.newline);
        let write_expected = if force {
            expected
        } else if same_path {
            self.disk.clone()
        } else {
            None
        };
        if let Err(error) = atomic_write(&target, &bytes, write_expected.as_ref()) {
            if error.kind() == io::ErrorKind::WouldBlock {
                let current = fs::read(&path)
                    .ok()
                    .map(|bytes| DiskState::from_bytes(&bytes, fs::metadata(&path).ok().as_ref()));
                return Err(SaveFailure::Confirm {
                    path,
                    disk_changed: true,
                    expected: current,
                });
            }
            return Err(SaveFailure::Error(format!(
                "{}: {error}",
                tr("Could not save file")
            )));
        }
        let metadata = fs::metadata(&path).ok();
        self.path = Some(path);
        if self.manual_language.is_none() {
            self.language = crate::syntax::detect(self.path.as_deref(), &self.text);
        }
        self.saved_text = self.text.clone();
        self.disk = Some(DiskState::from_bytes(&bytes, metadata.as_ref()));
        self.error.clear();
        Ok(())
    }

    fn has_dialog(&self) -> bool {
        self.line_input.is_some()
            || self.file_dialog.is_some()
            || self.discard.is_some()
            || self.close_prompt
            || self.overwrite.is_some()
    }

    fn controls(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        ui.spacing_mut().button_padding = vec2(10., 6.);
        {
            let style = &mut ui.visuals_mut().widgets.inactive;
            style.bg_fill = Color32::WHITE;
            style.weak_bg_fill = Color32::WHITE;
            style.corner_radius = 14.into();
            style.bg_stroke = Stroke::new(1_f32, Color32::from_black_alpha(18));
        }
        ui.visuals_mut().widgets.hovered.corner_radius = 14.into();
        ui.visuals_mut().widgets.active.corner_radius = 14.into();
        ui.horizontal(|ui| {
            let (lights, _) = ui.allocate_exact_size(vec2(76., 36.), Sense::hover());
            crate::accessibility::window_controls(ui, lights.left_center() + vec2(12., 0.));
            let w = (ui.available_width() - 400.).clamp(80., 420.);
            let name = self
                .path
                .as_deref()
                .and_then(Path::file_name)
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|| tr("Untitled").to_owned());
            let name = if self.dirty() {
                format!("●  {name}")
            } else {
                name
            };
            let drag = ui.add_sized(
                [w, 34.],
                Label::new(
                    RichText::new(name)
                        .strong()
                        .size(16.)
                        .color(Color32::from_gray(37)),
                )
                .truncate()
                .sense(Sense::drag()),
            );
            vetrune_ui::window::title_bar(&drag);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add(crate::theme::palette().primary_action(RichText::new(tr("Save")).strong()))
                    .on_hover_text("Ctrl+S")
                    .clicked()
                {
                    self.request_save();
                }
                if ui
                    .add(vetrune_ui::action(tr("Save As")))
                    .on_hover_text("Ctrl+Shift+S")
                    .clicked()
                {
                    self.save_as_dialog();
                }
                if ui
                    .add(vetrune_ui::action(tr("Open")))
                    .on_hover_text("Ctrl+O")
                    .clicked()
                {
                    self.request_open();
                }
                if ui
                    .add(vetrune_ui::action(tr("New")))
                    .on_hover_text("Ctrl+N")
                    .clicked()
                {
                    self.request_new();
                }
            });
        });
        ui.add_space(4.);
        ui.horizontal_wrapped(|ui| {
            if crate::theme::palette()
                .icon_button(ui, "printer", tr("print.action"), false)
                .on_hover_text("Ctrl+P")
                .clicked()
            {
                self.print_text();
            }
            for (label, key, dir) in [("Undo", Key::Z, 1.), ("Redo", Key::Y, -1.)] {
                let icon = if dir > 0. { "back" } else { "forward" };
                let hit = crate::theme::palette().icon_button(ui, icon, tr(label), false);
                if hit.clicked() {
                    // Read the same undo history as the editor's native shortcuts.
                    // The toolbar owns the click, so a synthetic key could be lost.
                    let id = Id::new("document-body");
                    if let Some(mut state) = TextEdit::load_state(&ctx, id) {
                        let mut history = state.undoer();
                        let current = (
                            state.cursor.char_range().unwrap_or_default(),
                            self.text.clone(),
                        );
                        let change = if key == Key::Z {
                            history.undo(&current)
                        } else {
                            history.redo(&current)
                        };
                        if let Some((selection, text)) = change {
                            self.text.clone_from(text);
                            state.cursor.set_char_range(Some(*selection));
                            self.search_index = 0;
                            if self.manual_language.is_none() {
                                self.language =
                                    crate::syntax::detect(self.path.as_deref(), &self.text);
                            }
                        }
                        state.set_undoer(history);
                        TextEdit::store_state(&ctx, id, state);
                        ctx.memory_mut(|m| m.request_focus(id));
                    }
                }
            }
            let input = ui.add(
                TextEdit::singleline(&mut self.search)
                    .id_salt("find")
                    .desired_width((ui.available_width() - 240.).clamp(100., 260.))
                    .hint_text(tr("Find"))
                    .margin(vec2(10., 6.)),
            );
            if self.search_focus {
                input.request_focus();
                self.search_focus = false;
            }
            let enter = input.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            let count = if self.search.is_empty() {
                0
            } else {
                self.text.matches(&self.search).count()
            };
            if input.changed() {
                self.search_index = 0;
            }
            if !self.search.is_empty() {
                ui.label(format!("{}/{}", self.search_index.min(count), count));
            }
            let prev = ui
                .add_enabled(count > 0, Button::new("↑"))
                .on_hover_text("Shift+F3")
                .clicked();
            let next = ui
                .add_enabled(count > 0, Button::new("↓"))
                .on_hover_text("F3")
                .clicked();
            let shortcut = ui.input(|i| i.key_pressed(Key::F3));
            if count > 0 && (prev || next || enter || shortcut) {
                let backwards = prev || ((shortcut || enter) && ui.input(|i| i.modifiers.shift));
                self.search_index = if backwards {
                    if self.search_index <= 1 {
                        count
                    } else {
                        self.search_index - 1
                    }
                } else {
                    self.search_index % count + 1
                };
                if let Some((start, _)) = self
                    .text
                    .match_indices(&self.search)
                    .nth(self.search_index - 1)
                {
                    let start = self.text[..start].chars().count();
                    self.jump = Some((start, start + self.search.chars().count()));
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ComboBox::from_id_salt("editor-language")
                    .width(134.)
                    .selected_text(tr(self.language))
                    .show_ui(ui, |ui| {
                        if ui
                            .selectable_label(self.manual_language.is_none(), tr("Auto detect"))
                            .clicked()
                        {
                            self.manual_language = None;
                            self.language = crate::syntax::detect(self.path.as_deref(), &self.text);
                        }
                        ui.separator();
                        for &language in crate::syntax::LANGUAGES {
                            if ui
                                .selectable_label(
                                    self.manual_language == Some(language),
                                    tr(language),
                                )
                                .clicked()
                            {
                                self.language = language;
                                self.manual_language = Some(language);
                            }
                        }
                    });
                ui.label(RichText::new(tr("Syntax")).weak());
            });
        });
    }

    fn document(&mut self, ui: &mut Ui, mut jump: Option<(usize, usize)>) {
        use egui::text::{CCursor, CCursorRange};
        let id = Id::new("document-body");

        if self.reset_view {
            self.reset_view = false;
            TextEdit::store_state(ui.ctx(), id, Default::default());
            jump = Some((0, 0));
        }
        if let Some((a, b)) = jump {
            let mut state = TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
            state
                .cursor
                .set_char_range(Some(CCursorRange::two(CCursor::new(a), CCursor::new(b))));
            TextEdit::store_state(ui.ctx(), id, state);
            ui.memory_mut(|m| m.request_focus(id));
        }
        let font = FontId::monospace(EDITOR_FONT_SIZE);
        let r = ui.max_rect();
        let number_font = FontId::monospace(LINE_NUMBER_FONT_SIZE);
        let digit_width = ui.fonts(|fonts| fonts.glyph_width(&number_font, '0'));
        let width = (self.line_digits as f32 * digit_width).ceil() + 20.;
        let gutter = Rect::from_min_max(r.min, pos2(r.left() + width, r.bottom()));
        ui.painter()
            .rect_filled(gutter, 0, Color32::from_rgb(248, 249, 251));
        ui.painter().vline(
            gutter.right(),
            gutter.y_range(),
            Stroke::new(1_f32, Color32::from_black_alpha(18)),
        );
        let number_painter = ui.painter().with_clip_rect(gutter);
        ui.scope_builder(
            UiBuilder::new().max_rect(Rect::from_min_max(r.min + vec2(width + 5., 0.), r.max)),
            |ui| {
                let size = ui.available_size();
                ScrollArea::both()
                    .id_salt("editor-scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let mut layouter = |ui: &Ui, text: &dyn egui::TextBuffer, _: f32| {
                            crate::syntax::layout(ui, text.as_str(), self.language, font.clone())
                        };
                        let output = TextEdit::multiline(&mut self.text)
                            .id(id)
                            .font(font.clone())
                            .layouter(&mut layouter)
                            .frame(false)
                            .margin(vec2(4., 9.))
                            .desired_width(size.x - 20.)
                            .min_size(size - vec2(14., 12.))
                            .lock_focus(true)
                            .show(ui);
                        if output.response.changed() {
                            self.search_index = 0;
                            if self.manual_language.is_none() {
                                self.language =
                                    crate::syntax::detect(self.path.as_deref(), &self.text);
                            }
                        }
                        if let Some(range) = output
                            .cursor_range
                            .or_else(|| output.state.cursor.char_range())
                        {
                            let cursor = output.galley.layout_from_cursor(range.primary);
                            self.cursor_line = cursor.row;
                            self.cursor_column = cursor.column;
                        }
                        if let Some((start, _)) = jump {
                            let caret = output
                                .galley
                                .pos_from_cursor(CCursor::new(start))
                                .translate(output.galley_pos.to_vec2());
                            ui.scroll_to_rect(caret.expand(3.), Some(Align::Center));
                        }
                        let digits = (output.galley.rows.len().max(1).ilog10() as usize + 1)
                            .max(MIN_LINE_DIGITS);
                        if digits != self.line_digits {
                            self.line_digits = digits;
                            ui.ctx()
                                .request_discard("editor line-number gutter width changed");
                        }
                        // Use the actual glyph row baselines, including the final empty line.
                        // Keep the gutter fixed when the code scrolls horizontally.
                        let rows = &output.galley.rows;
                        let top = output.galley_pos.y;
                        let first = rows.partition_point(|row| row.rect().bottom() + top < r.top());
                        for (line, row) in rows.iter().enumerate().skip(first) {
                            let rect = row.rect();
                            if top + rect.top() > r.bottom() {
                                break;
                            }
                            let y = top + rect.center().y;
                            let color = if line == self.cursor_line {
                                let marker = Rect::from_center_size(
                                    pos2(gutter.center().x, y),
                                    vec2(gutter.width() - 10., (rect.height() - 2.).max(1.)),
                                );
                                number_painter.rect_filled(
                                    marker,
                                    4,
                                    crate::theme::selection().gamma_multiply(0.45),
                                );
                                crate::theme::accent()
                            } else {
                                Color32::from_rgb(125, 133, 145)
                            };
                            number_painter.text(
                                pos2(gutter.right() - 10., y),
                                Align2::RIGHT_CENTER,
                                (line + 1).to_string(),
                                number_font.clone(),
                                color,
                            );
                        }
                    });
            },
        );
    }

    fn print_text(&mut self) {
        if let Err(e) = crate::printing::open_text(&self.text) {
            self.error = e;
        }
    }

    fn handle_shortcuts(&mut self, ctx: &Context) {
        let pressed = |m, k| ctx.input_mut(|i| i.consume_key(m, k));
        if pressed(Modifiers::COMMAND | Modifiers::SHIFT, Key::S) {
            self.save_as_dialog();
        } else if pressed(Modifiers::COMMAND, Key::S) {
            self.request_save();
        } else if pressed(Modifiers::COMMAND, Key::N) {
            self.request_new();
        } else if pressed(Modifiers::COMMAND, Key::P) {
            self.print_text();
        } else if pressed(Modifiers::COMMAND, Key::O) {
            self.request_open();
        } else if pressed(Modifiers::COMMAND, Key::G) {
            self.line_input = Some(String::new());
        } else if pressed(Modifiers::COMMAND, Key::F) {
            self.search_focus = true;
        } else if pressed(Modifiers::COMMAND, Key::Q) || pressed(Modifiers::COMMAND, Key::W) {
            if self.dirty() {
                self.close_prompt = true;
            } else {
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
        }
    }

    fn show_file_dialog(&mut self, ctx: &Context) {
        let Some(mut dialog) = self.file_dialog.take() else {
            return;
        };
        let mut action = None;
        let title = if dialog.mode == FileDialogMode::Open {
            tr("Open File")
        } else {
            tr("Save File As")
        };
        Window::new(title)
            .frame(dialog_frame())
            .collapsible(false)
            .resizable(true)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .default_size([625., 388.])
            .show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(tr("Path"));
                    let actions =
                        2. * (vetrune_ui::ActionButton::MIN_SIZE.x + ui.spacing().item_spacing.x);
                    let response = ui.add_sized(
                        [
                            (ui.available_size_before_wrap().x - actions - 4.).max(96.),
                            28.,
                        ],
                        TextEdit::singleline(&mut dialog.path_text),
                    );
                    if response.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter)) {
                        let typed = PathBuf::from(dialog.path_text.trim());
                        if typed.is_dir() {
                            dialog.directory = typed;
                            dialog.refresh();
                        } else if dialog.mode == FileDialogMode::Open {
                            action = Some(DialogAction::Open(dialog.selected_path()));
                        }
                    }
                    if ui.add(vetrune_ui::action(tr("Up"))).clicked() {
                        if let Some(parent) = dialog.directory.parent().map(Path::to_path_buf) {
                            dialog.directory = parent;
                            dialog.path_text = dialog.directory.display().to_string();
                            dialog.refresh();
                        }
                    }
                    if ui.add(vetrune_ui::action(tr("Refresh"))).clicked() {
                        dialog.refresh();
                    }
                });
                if dialog.mode == FileDialogMode::SaveAs {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(tr("File name"));
                        let field = ui.add_sized(
                            [(ui.available_width() - 80.).max(96.), 28.],
                            TextEdit::singleline(&mut dialog.file_name),
                        );
                        if field.lost_focus()
                            && ui.input(|i| i.key_pressed(Key::Enter))
                            && !dialog.file_name.trim().is_empty()
                        {
                            action = Some(DialogAction::Save(dialog.selected_path()));
                        }
                    });
                }
                ui.separator();
                ScrollArea::vertical()
                    .max_height((ctx.screen_rect().height() - 225.).clamp(120., 320.))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for (index, entry) in dialog.entries.iter().enumerate() {
                            let label = if entry.directory {
                                format!("▸ {}/", entry.name)
                            } else {
                                entry.name.clone()
                            };
                            let selected = dialog.selected == Some(index);
                            let response = ui.selectable_label(selected, label);
                            if response.clicked() {
                                dialog.selected = Some(index);
                                dialog.path_text = entry.path.display().to_string();
                                if dialog.mode == FileDialogMode::SaveAs && !entry.directory {
                                    dialog.file_name = entry.name.clone();
                                }
                            }
                            if response.double_clicked() {
                                if entry.directory {
                                    dialog.directory = entry.path.clone();
                                    dialog.path_text = dialog.directory.display().to_string();
                                    dialog.refresh();
                                    break;
                                } else {
                                    action = Some(match dialog.mode {
                                        FileDialogMode::Open => {
                                            DialogAction::Open(entry.path.clone())
                                        }
                                        FileDialogMode::SaveAs => {
                                            DialogAction::Save(entry.path.clone())
                                        }
                                    });
                                }
                            }
                        }
                    });
                if !dialog.error.is_empty() {
                    ui.colored_label(Color32::DARK_RED, &dialog.error);
                }
                ui.horizontal(|ui| {
                    if ui.add(vetrune_ui::action(tr("Cancel"))).clicked() {
                        action = Some(DialogAction::Cancel);
                    }
                    let label = if dialog.mode == FileDialogMode::Open {
                        tr("Open")
                    } else {
                        tr("Save")
                    };
                    if ui
                        .add(crate::theme::palette().primary_action(label))
                        .clicked()
                    {
                        let path = dialog.selected_path();
                        if path.is_dir() {
                            dialog.directory = path;
                            dialog.path_text = dialog.directory.display().to_string();
                            dialog.refresh();
                        } else {
                            action = Some(match dialog.mode {
                                FileDialogMode::Open => DialogAction::Open(path),
                                FileDialogMode::SaveAs => DialogAction::Save(path),
                            });
                        }
                    }
                });
            });
        match action {
            Some(DialogAction::Open(path)) => match self.load_document(path) {
                Ok(()) => {}
                Err(error) => self.error = error,
            },
            Some(DialogAction::Save(path)) => {
                let after = self.after_save.take();
                self.request_save_to(path, after);
            }
            Some(DialogAction::Cancel) => self.after_save = None,
            None => self.file_dialog = Some(dialog),
        }
    }

    fn show_discard_dialog(&mut self, ctx: &Context) {
        if self.discard.is_none() {
            return;
        }
        let mut choice = None;
        Window::new(tr("Unsaved Changes"))
            .frame(dialog_frame())
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.label(tr("Your changes have not been saved."));
                ui.label(tr("Do you want to save them before continuing?"));
                ui.horizontal_wrapped(|ui| {
                    if ui.add(vetrune_ui::action(tr("Cancel"))).clicked() {
                        choice = Some(0_u8);
                    }
                    if ui
                        .add(crate::theme::palette().destructive_action(tr("Discard Changes")))
                        .clicked()
                    {
                        choice = Some(1);
                    }
                    if ui
                        .add(crate::theme::palette().primary_action(tr("Save")))
                        .clicked()
                    {
                        choice = Some(2);
                    }
                });
            });
        match choice {
            Some(0) => self.discard = None,
            Some(1) => {
                let action = self.discard.take();
                match action {
                    Some(DiscardAction::New) => self.reset_new(),
                    Some(DiscardAction::Open) => self.open_dialog(),
                    None => {}
                }
            }
            Some(2) => {
                let action = self.discard.take();
                self.save_current_then(match action {
                    Some(DiscardAction::New) => Some(AfterSave::New),
                    Some(DiscardAction::Open) => Some(AfterSave::Open),
                    None => None,
                });
            }
            _ => {}
        }
    }

    fn show_overwrite_dialog(&mut self, ctx: &Context) {
        let Some(pending) = self.overwrite.as_ref() else {
            return;
        };
        let path = pending.path.display().to_string();
        let disk_changed = pending.disk_changed;
        let mut choice = None;
        Window::new(tr("Confirm Replacement"))
            .frame(dialog_frame())
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                if disk_changed {
                    ui.label(tr("This file changed on disk."));
                } else {
                    ui.label(tr("A file with this name already exists."));
                }
                ui.label(path);
                ui.label(tr("Replace it?"));
                ui.horizontal_wrapped(|ui| {
                    if ui.add(vetrune_ui::action(tr("Cancel"))).clicked() {
                        choice = Some(false);
                    }
                    if ui
                        .add(crate::theme::palette().destructive_action(tr("Replace")))
                        .clicked()
                    {
                        choice = Some(true);
                    }
                });
            });
        if let Some(replace) = choice {
            let Some(pending) = self.overwrite.take() else {
                return;
            };
            if replace {
                let after = pending.after;
                match self.save_to(pending.path.clone(), true, pending.expected) {
                    Ok(()) => self.finish_after_save(after),
                    Err(SaveFailure::Error(error)) => self.error = error,
                    Err(SaveFailure::Confirm {
                        path,
                        disk_changed,
                        expected,
                    }) => {
                        self.overwrite = Some(PendingOverwrite {
                            path,
                            after,
                            disk_changed,
                            expected,
                        });
                    }
                }
            }
        }
    }

    fn show_close_prompt(&mut self, ctx: &Context) {
        if !self.close_prompt {
            return;
        }
        let mut choice = None;
        Window::new(tr("Unsaved Changes"))
            .frame(dialog_frame())
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.label(tr("Your changes have not been saved."));
                ui.horizontal_wrapped(|ui| {
                    if ui.add(vetrune_ui::action(tr("Cancel"))).clicked() {
                        choice = Some(0_u8);
                    }
                    if ui
                        .add(crate::theme::palette().destructive_action(tr("Discard Changes")))
                        .clicked()
                    {
                        choice = Some(1);
                    }
                    if ui
                        .add(crate::theme::palette().primary_action(tr("Save")))
                        .clicked()
                    {
                        choice = Some(2);
                    }
                });
            });
        match choice {
            Some(0) => self.close_prompt = false,
            Some(1) => {
                self.close_prompt = false;
                self.allow_close = true;
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            Some(2) => {
                self.close_prompt = false;
                self.save_current_then(Some(AfterSave::Close));
            }
            _ => {}
        }
    }
}

impl eframe::App for EditorApp {
    fn clear_color(&self, _: &Visuals) -> [f32; 4] {
        [0.; 4]
    }

    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        let watched: Vec<PathBuf> = self.path.clone().into_iter().collect();
        if i18n::changed(&mut self.watch, ctx, watched) {
            i18n::refresh();
        }
        if !self.has_dialog() {
            self.handle_shortcuts(ctx);
        } else if ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.line_input = None;
            self.file_dialog = None;
            self.discard = None;
            self.close_prompt = false;
            self.overwrite = None;
            self.after_save = None;
        }

        if ctx.input(|input| input.viewport().close_requested()) && !self.allow_close {
            if self.has_dialog() {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            } else if self.dirty() {
                self.close_prompt = true;
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            } else {
                self.allow_close = true;
            }
        }
        let title = self.title();
        if self.window_title != title {
            ctx.send_viewport_cmd(ViewportCommand::Title(title.clone()));
            self.window_title = title;
        }

        CentralPanel::default()
            .frame(crate::theme::palette().window().inner_margin(13))
            .show(ctx, |ui| {
                vetrune_ui::window::resizable_frame(ui);
                if self.has_dialog() {
                    ui.disable();
                }
                // A search field can process text and Enter in one input frame.
                // Transfer focus on the next frame so the same events cannot edit the selection.
                let jump = self.jump.take();
                self.controls(ui);
                if self.jump.is_some() {
                    ctx.request_repaint();
                }
                ui.add_space(6.);
                let h = (ui.available_height() - 34.).max(90.);
                let (body, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
                ui.painter().add(card().paint(body.shrink(15.)));
                ui.scope_builder(UiBuilder::new().max_rect(body.shrink(5.)), |ui| {
                    self.document(ui, jump)
                });
                ui.add_space(5.);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.;
                    let path = self
                        .path
                        .as_deref()
                        .map(|p| p.display().to_string())
                        .unwrap_or_else(|| tr("Untitled").to_owned());
                    let label = if self.error.is_empty() {
                        RichText::new(&path).weak()
                    } else {
                        RichText::new(&self.error).color(Color32::DARK_RED)
                    };
                    ui.add_sized(
                        [(ui.available_width() - 384.).max(80.), 21.],
                        Label::new(label).truncate(),
                    )
                    .on_hover_text(if self.error.is_empty() {
                        &path
                    } else {
                        &self.error
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(format!(
                            "{} {}, {} {}",
                            tr("Line"),
                            self.cursor_line + 1,
                            tr("Column"),
                            self.cursor_column + 1
                        ));
                        ui.separator();
                        ui.weak(match self.newline {
                            NewlineStyle::Lf => "UTF-8   LF",
                            NewlineStyle::Crlf => "UTF-8   CRLF",
                        });
                        ui.separator();
                        ui.label(tr(if self.dirty() { "Modified" } else { "Saved" }));
                    });
                });
            });
        if let Some(line) = &mut self.line_input {
            let mut target = None;
            let modal = Modal::new(Id::new("go-to-line"))
                .frame(dialog_frame())
                .show(ctx, |ui| {
                    ui.set_width((ctx.screen_rect().width() - 48.).clamp(180., 320.));
                    ui.heading(tr("Go to line"));
                    let field = ui.add(
                        TextEdit::singleline(line)
                            .char_limit(8)
                            .desired_width(f32::INFINITY),
                    );
                    let enter = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    if !enter {
                        field.request_focus();
                    }
                    ui.horizontal_wrapped(|ui| {
                        if ui.add(vetrune_ui::action(tr("Cancel"))).clicked() {
                            ui.close();
                        }
                        let number = line.trim().parse::<usize>().ok().filter(|&n| n > 0);
                        if ui
                            .add_enabled(number.is_some(), vetrune_ui::action(tr("Jump to line")))
                            .clicked()
                            || enter
                        {
                            target = number;
                        }
                    });
                });
            if let Some(number) = target {
                let mut offset = 0;
                for (n, part) in self.text.split_inclusive('\n').enumerate() {
                    if n + 1 >= number || !part.ends_with('\n') {
                        break;
                    }
                    offset += part.chars().count();
                }
                ctx.memory_mut(|m| m.request_focus(Id::new("document-body")));
                self.jump = Some((offset, offset));
                self.line_input = None;
                ctx.request_repaint();
            } else if modal.should_close() {
                self.line_input = None;
            }
        }
        self.show_file_dialog(ctx);
        self.show_discard_dialog(ctx);
        self.show_overwrite_dialog(ctx);
        self.show_close_prompt(ctx);
        if self.close_after_save {
            self.close_after_save = false;
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    }
}

fn normalize_newlines(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

fn encode_newlines(text: &str, style: NewlineStyle) -> Vec<u8> {
    match style {
        NewlineStyle::Lf => text.as_bytes().to_vec(),
        NewlineStyle::Crlf => text.replace('\n', "\r\n").into_bytes(),
    }
}

fn write_target(path: &Path) -> io::Result<PathBuf> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(path.to_owned()),
        Err(error) => return Err(error),
    };
    if metadata.file_type().is_symlink() {
        fs::canonicalize(path)
    } else {
        Ok(path.to_owned())
    }
}

fn atomic_write(target: &Path, bytes: &[u8], expected: Option<&DiskState>) -> io::Result<()> {
    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let permissions = fs::metadata(target).ok().map(|meta| meta.permissions());
    let base = target
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("document");
    let mut temp = None;
    for attempt in 0..100_u32 {
        let candidate = parent.join(format!(".{base}.vetrune-{}-{attempt}", std::process::id()));
        match OpenOptions::new()
            .write(true)
            .mode(0o600)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => {
                temp = Some((candidate, file));
                break;
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    let Some((temp, mut file)) = temp else {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "could not allocate a temporary save file",
        ));
    };
    let result = (|| {
        file.write_all(bytes)?;
        file.sync_all()?;
        if let Some(permissions) = permissions {
            file.set_permissions(permissions)?;
        }
        drop(file);
        let current = match fs::read(target) {
            Ok(bytes) => Some(DiskState::from_bytes(
                &bytes,
                fs::metadata(target).ok().as_ref(),
            )),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        let matches = match expected {
            Some(expected) => current
                .as_ref()
                .is_some_and(|current| expected.same(current)),
            None => current.is_none(),
        };
        if !matches {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "file changed while saving",
            ));
        }
        fs::rename(&temp, target)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}
