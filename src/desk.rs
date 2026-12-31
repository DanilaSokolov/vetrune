use crate::pins::{Location, Shortcut};
use crate::{fileops, files, foldericons, glyph, i18n::tr};
use eframe::egui::{
    self, Align2, Color32, FontId, Id, Key, Order, Pos2, Rect, Sense, Stroke, Ui, Vec2, Window,
};
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Default)]
pub struct Desktop {
    path: PathBuf,
    entries: Vec<files::Entry>,
    shortcuts: Vec<Shortcut>,
    selected: Option<PathBuf>,
    selected_shortcut: Option<String>,
    error: String,
    dialog: Option<Dialog>,
    name: String,
}

#[derive(Clone, Copy)]
enum Dialog {
    NewFolder,
    Rename,
}

impl Desktop {
    /// Paint the real user's Desktop area. The caller supplies an area that
    /// excludes the menu bar and Dock, leaving this widget independent of the
    /// shell layout and safe to place below translucent chrome.
    pub fn show(&mut self, ui: &mut Ui, area: Rect, refresh: bool) {
        if self.path.as_os_str().is_empty() {
            self.path = desktop_path();
            self.reload();
        } else if refresh {
            self.reload();
        }

        let background = ui.interact(area, Id::new("desktop-background"), Sense::click());
        if background.clicked() && self.dialog.is_none() {
            self.selected = None;
            self.selected_shortcut = None;
        }
        background.context_menu(|menu| {
            if menu.button(tr("New Folder")).clicked() {
                self.begin_dialog(Dialog::NewFolder, "");
                menu.close();
            }
            if menu.button(tr("Open Desktop in Files")).clicked() {
                self.open_in_files();
                menu.close();
            }
            if menu.button(tr("Terminal Here")).clicked() {
                self.open_terminal_here();
                menu.close();
            }
            menu.separator();
            if menu.button(tr("Settings")).clicked() {
                self.launch("vetrune-settings", std::iter::empty::<OsString>());
                menu.close();
            }
            if menu.button(tr("Refresh")).clicked() {
                self.reload();
                menu.close();
            }
        });

        let shortcut_count = self.shortcuts.len();
        let total = shortcut_count + self.entries.len();
        let tile_size = Vec2::new(112.0, 106.0);
        let gap = 3.0;
        let columns = ((area.width() / (tile_size.x + gap)).floor() as usize).clamp(1, 4);
        let rows = ((area.height() - 20.0) / (tile_size.y + gap))
            .floor()
            .max(1.0) as usize;
        let capacity = rows * columns;
        let visible_count = if total > capacity {
            capacity.saturating_sub(1)
        } else {
            total
        };
        let right = area.right() - 14.0;
        let top = area.top() + 16.0;
        let painter = ui.painter().clone();

        for index in 0..visible_count.min(total) {
            // Finder-style desktop order: fill the rightmost column from top
            // to bottom, then continue in the next column to the left.
            let column = index / rows;
            let row = index % rows;
            let x = right - tile_size.x - column as f32 * (tile_size.x + gap);
            let y = top + row as f32 * (tile_size.y + gap);
            let tile = Rect::from_min_size(Pos2::new(x, y), tile_size);
            let id = Id::new(("desktop-item", index));
            let response = ui.interact(tile, id, Sense::click());
            let shortcut = self.shortcuts.get(index).cloned();
            let entry = shortcut
                .is_none()
                .then(|| self.entries[index.saturating_sub(shortcut_count)].clone());
            let selected = shortcut
                .as_ref()
                .is_some_and(|item| self.selected_shortcut.as_deref() == Some(item.id.as_str()))
                || entry
                    .as_ref()
                    .is_some_and(|item| self.selected.as_ref() == Some(&item.path));
            if selected || response.hovered() {
                painter.rect_filled(
                    tile,
                    11.0,
                    Color32::from_white_alpha(if selected { 42 } else { 22 }),
                );
                if selected {
                    painter.rect_stroke(
                        tile,
                        11.0,
                        Stroke::new(1.0_f32, Color32::from_white_alpha(80)),
                        egui::StrokeKind::Inside,
                    );
                }
            }

            let icon_center = Pos2::new(tile.center().x, tile.top() + 38.0);
            if let Some(item) = shortcut.as_ref() {
                crate::launcher::draw_icon(
                    &painter,
                    Rect::from_center_size(icon_center, Vec2::splat(49.0)),
                    &item.icon,
                    &item.name,
                );
            } else if entry.as_ref().is_some_and(|item| item.dir) {
                let entry = entry
                    .as_ref()
                    .expect("entry exists when shortcut is absent");
                foldericons::draw(
                    ui.ctx(),
                    &painter,
                    icon_center,
                    49.0,
                    Some(&entry.path),
                    Color32::WHITE,
                );
            } else {
                glyph::draw(&painter, icon_center, 49.0, "file", Color32::WHITE);
            }
            let name = shortcut
                .as_ref()
                .map(|item| item.name.as_str())
                .or_else(|| entry.as_ref().map(|item| item.name.as_str()))
                .unwrap_or_default();
            draw_name(&painter, tile, name, selected);

            if response.clicked() {
                if let Some(item) = shortcut.as_ref() {
                    self.selected = None;
                    self.selected_shortcut = Some(item.id.clone());
                } else if let Some(entry) = entry.as_ref() {
                    self.selected = Some(entry.path.clone());
                    self.selected_shortcut = None;
                }
            }
            if response.double_clicked() {
                if let Some(item) = shortcut.as_ref() {
                    if let Err(error) = crate::launcher::open_shortcut(&item.id) {
                        self.error = error;
                    }
                } else if let Some(entry) = entry.as_ref() {
                    self.open_entry(entry);
                }
            }
            let shortcut_for_menu = shortcut;
            let entry_for_menu = entry;
            response.context_menu(|menu| {
                if menu.button(tr("Open")).clicked() {
                    if let Some(item) = shortcut_for_menu.as_ref() {
                        if let Err(error) = crate::launcher::open_shortcut(&item.id) {
                            self.error = error;
                        }
                    } else if let Some(entry) = entry_for_menu.as_ref() {
                        self.open_entry(entry);
                    }
                    menu.close();
                }
                if let Some(item) = shortcut_for_menu.as_ref() {
                    if menu.button(tr("Remove from Desktop")).clicked() {
                        match Location::Desktop.set(&item.id, false) {
                            Ok(()) => {
                                self.selected_shortcut = None;
                            }
                            Err(error) => self.error = error.to_string(),
                        }
                        menu.close();
                    }
                } else if let Some(entry) = entry_for_menu.as_ref() {
                    if menu.button(tr("Rename")).clicked() {
                        self.selected = Some(entry.path.clone());
                        self.begin_dialog(Dialog::Rename, &entry.name);
                        menu.close();
                    }
                    menu.separator();
                    if menu.button(tr("Move to Trash")).clicked() {
                        self.move_to_trash(&entry.path);
                        menu.close();
                    }
                }
            });
        }

        if total > visible_count {
            let index = visible_count;
            let column = index / rows;
            let row = index % rows;
            let tile = Rect::from_min_size(
                Pos2::new(
                    right - tile_size.x - column as f32 * (tile_size.x + gap),
                    top + row as f32 * (tile_size.y + gap),
                ),
                tile_size,
            );
            let response = ui.interact(tile, Id::new("desktop-more-items"), Sense::click());
            if response.hovered() {
                painter.rect_filled(tile, 11.0, Color32::from_white_alpha(22));
            }
            foldericons::draw(
                ui.ctx(),
                &painter,
                Pos2::new(tile.center().x, tile.top() + 38.0),
                49.0,
                Some(&self.path),
                Color32::WHITE,
            );
            draw_name(
                &painter,
                tile,
                &tr("items.more").replace("{count}", &(total - visible_count).to_string()),
                false,
            );
            if response.clicked() || response.double_clicked() {
                self.open_in_files();
            }
            response.context_menu(|menu| {
                if menu.button(tr("Open Desktop in Files")).clicked() {
                    self.open_in_files();
                    menu.close();
                }
            });
        }

        if !self.error.is_empty() {
            let error_rect = Rect::from_min_size(
                Pos2::new(area.left() + 18.0, area.bottom() - 42.0),
                Vec2::new((area.width() - 36.0).min(560.0), 28.0),
            );
            painter.rect_filled(error_rect, 10.0, Color32::from_black_alpha(130));
            painter.text(
                error_rect.left_center() + Vec2::new(11.0, 0.0),
                Align2::LEFT_CENTER,
                &self.error,
                FontId::proportional(12.0),
                Color32::from_rgb(255, 220, 220),
            );
        }

        self.show_dialog(ui.ctx());
    }

    fn reload(&mut self) {
        self.reload_shortcuts();
        match files::list(&self.path, false) {
            Ok(entries) => {
                self.entries = entries;
                if self
                    .selected
                    .as_ref()
                    .is_some_and(|path| !self.entries.iter().any(|entry| &entry.path == path))
                {
                    self.selected = None;
                }
                self.error.clear();
            }
            Err(error) => {
                self.entries.clear();
                self.error = format!("{}: {error}", tr("Desktop"));
            }
        }
    }

    fn reload_shortcuts(&mut self) {
        self.shortcuts = Location::Desktop.load();
        if self
            .selected_shortcut
            .as_ref()
            .is_some_and(|id| !self.shortcuts.iter().any(|shortcut| &shortcut.id == id))
        {
            self.selected_shortcut = None;
        }
    }

    fn begin_dialog(&mut self, dialog: Dialog, value: &str) {
        self.dialog = Some(dialog);
        self.name.clear();
        self.name.push_str(value);
        self.error.clear();
    }

    fn show_dialog(&mut self, ctx: &egui::Context) {
        let Some(dialog) = self.dialog else { return };
        Window::new(match dialog {
            Dialog::NewFolder => tr("New Folder"),
            Dialog::Rename => tr("Rename"),
        })
        .id(Id::new("desktop-name-dialog"))
        .order(Order::Foreground)
        .collapsible(false)
        .resizable(false)
        .show(ctx, |ui| {
            ui.add_space(4.0);
            let input = ui.add(
                egui::TextEdit::singleline(&mut self.name)
                    .desired_width(260.0)
                    .hint_text(tr("Name")),
            );
            input.request_focus();
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.add(vetrune_ui::action(tr("Cancel"))).clicked()
                    || ui.input(|i| i.key_pressed(Key::Escape))
                {
                    self.dialog = None;
                }
                if ui
                    .add(crate::theme::palette().primary_action(tr("Save")))
                    .clicked()
                    || ui.input(|i| i.key_pressed(Key::Enter))
                {
                    let result = match dialog {
                        Dialog::NewFolder => files::mkdir(&self.path, &self.name),
                        Dialog::Rename => self
                            .selected
                            .as_ref()
                            .ok_or_else(|| std::io::Error::other(tr("Nothing selected")))
                            .and_then(|path| files::rename(path, &self.name)),
                    };
                    match result {
                        Ok(()) => {
                            self.dialog = None;
                            self.reload();
                        }
                        Err(error) => self.error = error.to_string(),
                    }
                }
            });
            if !self.error.is_empty() {
                ui.colored_label(Color32::from_rgb(185, 46, 52), &self.error);
            }
        });
    }

    fn open_entry(&mut self, entry: &files::Entry) {
        if entry.dir {
            self.launch("vetrune-files", [entry.path.as_os_str().to_owned()]);
        } else if files::is_text_file(&entry.path) {
            self.launch("vetrune-editor", [entry.path.as_os_str().to_owned()]);
        } else {
            // Never execute a desktop file or send arbitrary binary data to
            // the editor. Let the system handler choose a suitable viewer.
            self.launch(
                "gio",
                [OsString::from("open"), entry.path.as_os_str().to_owned()],
            );
        }
    }

    fn open_in_files(&mut self) {
        self.launch("vetrune-files", [self.path.as_os_str().to_owned()]);
    }

    fn open_terminal_here(&mut self) {
        let mut command = crate::session_proxy::command("vetrune-terminal");
        command.current_dir(&self.path);
        if let Err(error) = spawn_and_wait(&mut command) {
            self.error = error.to_string();
        }
    }

    fn move_to_trash(&mut self, path: &Path) {
        match fileops::trash(path) {
            Ok(_) => self.reload(),
            Err(error) => self.error = error.to_string(),
        }
    }

    fn launch<I>(&mut self, program: &str, args: I)
    where
        I: IntoIterator<Item = OsString>,
    {
        let mut command = crate::session_proxy::command(program);
        for arg in args {
            command.arg(arg);
        }
        if let Err(error) = spawn_and_wait(&mut command) {
            self.error = error.to_string();
        }
    }
}

fn spawn_and_wait(command: &mut Command) -> std::io::Result<()> {
    let mut child = command.spawn()?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

pub fn desktop_path() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default()
        .join("Desktop")
}

fn draw_name(p: &egui::Painter, tile: Rect, name: &str, selected: bool) {
    let mut lines = Vec::new();
    let mut current = String::new();
    for word in name.split_whitespace() {
        if current.is_empty() {
            current.push_str(word);
        } else if current.chars().count() + word.chars().count() < 18 {
            current.push(' ');
            current.push_str(word);
        } else {
            lines.push(current);
            current = word.to_owned();
        }
        if lines.len() == 2 {
            break;
        }
    }
    if !current.is_empty() && lines.len() < 2 {
        lines.push(current);
    }
    if lines.is_empty() {
        lines.push(name.to_owned());
    }
    if lines.len() == 2 && lines[1].chars().count() > 17 {
        lines[1] = lines[1].chars().take(16).collect::<String>() + "…";
    }
    if lines.len() == 1 && lines[0].chars().count() > 17 {
        lines[0] = lines[0].chars().take(16).collect::<String>() + "…";
    }
    let color = if selected {
        Color32::WHITE
    } else {
        Color32::from_white_alpha(235)
    };
    let y = tile.top() + 66.0;
    for (index, line) in lines.iter().enumerate() {
        p.text(
            Pos2::new(tile.center().x, y + index as f32 * 16.0),
            Align2::CENTER_TOP,
            line,
            FontId::proportional(13.0),
            color,
        );
    }
}
