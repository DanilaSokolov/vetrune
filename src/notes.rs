//! Vetrune Notes. A small local-first note editor with a Finder-like list.
use crate::{
    glyph,
    i18n::{self, tr},
    theme::rgb,
};
use eframe::egui::*;
use serde::{Deserialize, Serialize};
use std::{
    cmp::Reverse,
    io,
    time::{Duration, Instant},
};

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Note {
    id: u64,
    title: String,
    body: String,
    pinned: bool,
    created: i64,
    modified: i64,
}

#[derive(Default, Serialize, Deserialize)]
struct DiskNotes {
    notes: Vec<Note>,
}

pub fn run() -> eframe::Result {
    crate::i18n::refresh();
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_app_id("vetrune-notes")
            .with_title(tr("Notes"))
            .with_inner_size(crate::display::window([900., 620.]))
            .with_min_inner_size(crate::display::window([720., 500.]))
            .with_transparent(true)
            .with_decorations(false),
        ..Default::default()
    };
    eframe::run_native(
        "vetrune-notes",
        options,
        Box::new(|cc| {
            crate::install_fonts(&cc.egui_ctx);
            cc.egui_ctx.set_visuals(Visuals::light());
            Ok(Box::new(NotesApp::load()))
        }),
    )
}

#[derive(Default)]
struct NotesApp {
    store: Option<crate::app_data::Store>,
    disk: DiskNotes,
    selected: Option<usize>,
    search: String,
    dirty: bool,
    save_due: Option<Instant>,
    error: Option<String>,
    confirm_delete: bool,
    focus_title: bool,
    next_id: u64,
    watch: crate::watch::Watch,
}

impl NotesApp {
    fn load() -> Self {
        let loaded = crate::app_data::open("notes").and_then(|(store, data)| {
            let disk = data
                .as_deref()
                .map(serde_json::from_str::<DiskNotes>)
                .transpose()
                .map_err(io::Error::other)?
                .unwrap_or_default();
            Ok((store, disk))
        });
        match loaded {
            Ok((store, disk)) => {
                let mut app = Self {
                    next_id: disk
                        .notes
                        .iter()
                        .map(|n| n.id)
                        .max()
                        .unwrap_or(0)
                        .wrapping_add(1),
                    store: Some(store),
                    disk,
                    ..Default::default()
                };
                app.selected = app.filtered().first().copied();
                app
            }
            Err(error) => Self {
                error: Some(error.to_string()),
                ..Default::default()
            },
        }
    }

    fn save(&mut self) -> bool {
        self.save_due = None;
        if !self.dirty {
            return true;
        }
        let Some(store) = &self.store else {
            return false;
        };
        match serde_json::to_string_pretty(&self.disk)
            .map_err(io::Error::other)
            .and_then(|data| store.save(&data))
        {
            Ok(()) => {
                self.dirty = false;
                self.error = None;
                true
            }
            Err(error) => {
                self.error = Some(error.to_string());
                false
            }
        }
    }

    fn changed(&mut self) {
        self.dirty = true;
        self.save_due = Some(Instant::now() + Duration::from_millis(650));
        if let Some(index) = self.selected {
            self.disk.notes[index].modified = chrono::Utc::now().timestamp();
        }
    }

    fn create(&mut self) {
        if !self.save() {
            return;
        }
        self.search.clear();
        let now = chrono::Utc::now().timestamp();
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        self.selected = Some(self.disk.notes.len());
        self.disk.notes.push(Note {
            id,
            title: String::new(),
            body: String::new(),
            pinned: false,
            created: now,
            modified: now,
        });
        self.focus_title = true;
        self.changed();
    }

    fn delete(&mut self) {
        self.confirm_delete = false;
        let Some(index) = self.selected else { return };
        let removed = self.disk.notes.remove(index);
        self.dirty = true;
        if self.save() {
            self.selected = self.filtered().first().copied();
        } else {
            self.disk.notes.insert(index, removed);
        }
    }

    fn filtered(&self) -> Vec<usize> {
        let q = self.search.trim().to_lowercase();
        let mut indices: Vec<_> = self
            .disk
            .notes
            .iter()
            .enumerate()
            .filter(|(_, note)| {
                q.is_empty()
                    || note.title.to_lowercase().contains(&q)
                    || note.body.to_lowercase().contains(&q)
            })
            .map(|(i, _)| i)
            .collect();
        indices.sort_by_key(|&i| {
            let n = &self.disk.notes[i];
            (!n.pinned, Reverse(n.modified), Reverse(n.id))
        });
        indices
    }

    fn sidebar(&mut self, ui: &mut Ui) {
        let (field, _) = ui.allocate_exact_size(vec2(ui.available_width(), 33.), Sense::hover());
        ui.painter()
            .rect_filled(field, 11., Color32::from_black_alpha(12));
        glyph::draw(
            ui.painter(),
            field.left_center() + vec2(17., 0.),
            16.,
            "search",
            rgb(0x646c77),
        );
        let mut input = field.shrink2(vec2(9., 4.));
        input.min.x += 20.;
        ui.put(
            input,
            TextEdit::singleline(&mut self.search)
                .id_salt("search-notes")
                .hint_text(tr("Search notes"))
                .frame(false)
                .desired_width(f32::INFINITY),
        );
        ui.add_space(9.);
        let filtered = self.filtered();
        if filtered.is_empty() {
            ui.vertical_centered(|ui| {
                ui.add_space(25.);
                ui.weak(tr(if self.disk.notes.is_empty() {
                    "No notes yet"
                } else {
                    "No matching notes"
                }));
            });
        }
        let mut select = None;
        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for i in filtered {
                    let note = &self.disk.notes[i];
                    let (rect, hit) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 63.), Sense::click());
                    let active = self.selected == Some(i);
                    if active || hit.hovered() {
                        ui.painter().rect_filled(
                            rect,
                            12.,
                            if active {
                                rgb(0xffdf86)
                            } else {
                                Color32::from_black_alpha(10)
                            },
                        );
                    }
                    let mut content = rect.shrink2(vec2(13., 9.));
                    if note.pinned {
                        glyph::draw(
                            ui.painter(),
                            content.right_top() + vec2(-7., 10.),
                            15.,
                            "star",
                            rgb(0x93630c),
                        );
                        content.max.x -= 21.;
                    }
                    {
                        let mut ui = ui.new_child(UiBuilder::new().max_rect(content));
                        let title = if note.title.trim().is_empty() {
                            tr("Untitled note")
                        } else {
                            &note.title
                        };
                        let excerpt = note
                            .body
                            .lines()
                            .find(|l| !l.trim().is_empty())
                            .unwrap_or(tr("Empty note"));
                        ui.add(
                            Label::new(
                                RichText::new(title).strong().size(15.).color(rgb(0x252731)),
                            )
                            .truncate()
                            .sense(Sense::hover()),
                        );
                        ui.add(
                            Label::new(RichText::new(excerpt).size(13.).color(rgb(0x63616a)))
                                .truncate()
                                .sense(Sense::hover()),
                        );
                    }
                    if hit.clicked() {
                        select = Some(i);
                    }
                }
            });
        if let Some(i) = select
            && self.save()
        {
            self.selected = Some(i);
        }
    }

    fn document(&mut self, ui: &mut Ui) {
        let Some(i) = self.selected else {
            ui.with_layout(Layout::top_down_justified(Align::Center), |ui| {
                ui.add_space((ui.available_height() * 0.40 - 25.).max(0.));
                ui.vertical_centered(|ui| {
                    let (icon, _) = ui.allocate_exact_size(Vec2::splat(76.), Sense::hover());
                    crate::appicons::draw(ui.painter(), icon, "notes");
                    ui.add_space(9.);
                    if ui
                        .add(
                            Button::new(tr("New note"))
                                .fill(rgb(0xffdf86))
                                .corner_radius(15.)
                                .min_size(vec2(165., 32.)),
                        )
                        .clicked()
                    {
                        self.create();
                    }
                });
            });
            return;
        };
        let n = &mut self.disk.notes[i];
        let title = ui.add(
            TextEdit::singleline(&mut n.title)
                .font(FontId::proportional(25.))
                .hint_text(tr("Note title"))
                .id_salt(("note-title", n.id))
                .text_color(rgb(0x20242a))
                .frame(false)
                .desired_width(f32::INFINITY),
        );
        if std::mem::take(&mut self.focus_title) {
            title.request_focus();
        }
        let body_id = ui.make_persistent_id(("note-body", n.id));
        if title.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter)) {
            ui.memory_mut(|mem| mem.request_focus(body_id));
        }
        ui.add_space(8.);
        let changed = ScrollArea::vertical()
            .id_salt(("note-scroll", n.id))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_sized(
                    ui.available_size(),
                    TextEdit::multiline(&mut n.body)
                        .id(body_id)
                        .font(FontId::proportional(16.))
                        .text_color(rgb(0x333740))
                        .hint_text(tr("Write something…"))
                        .frame(false)
                        .desired_width(f32::INFINITY),
                )
                .changed()
            })
            .inner;
        if title.changed() || changed {
            self.changed();
        }
    }

    fn panel(&mut self, ui: &mut Ui) {
        let r = ui.max_rect();
        let split = r.left() + (r.width() * 0.31).clamp(235., 340.);
        let top = r.top() + 27.;
        let mut rail = r;
        rail.max.x = split;
        ui.painter().rect_filled(
            rail,
            CornerRadius {
                nw: 22,
                sw: 22,
                ..Default::default()
            },
            rgb(0xf0f1f5),
        );
        ui.painter().vline(
            split,
            r.y_range(),
            Stroke::new(1_f32, Color32::from_black_alpha(24)),
        );
        let drag = Rect::from_min_max(r.min + vec2(80., 0.), pos2(r.right() - 115., top + 23.));
        if ui
            .interact(drag, ui.id().with("drag"), Sense::drag())
            .drag_started()
        {
            ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
        }
        crate::material::lights(ui, pos2(r.left() + 23., top));
        ui.painter().text(
            pos2(r.left() + 91., top),
            Align2::LEFT_CENTER,
            tr("Notes"),
            FontId::proportional(16.),
            rgb(0x20252c),
        );
        if self.store.is_none() {
            return;
        }
        if tool(ui, pos2(split - 29., top), "plus", tr("New note"), true)
            || (!self.confirm_delete
                && self.error.is_none()
                && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::N)))
        {
            self.create();
        }
        if let Some(index) = self.selected {
            let pinned = self.disk.notes[index].pinned;
            if tool(
                ui,
                pos2(r.right() - 72., top),
                "star",
                tr(if pinned { "Unpin note" } else { "Pin note" }),
                pinned,
            ) {
                self.disk.notes[index].pinned = !pinned;
                self.changed();
            }
            if tool(
                ui,
                pos2(r.right() - 30., top),
                "trash",
                tr("Delete note"),
                false,
            ) {
                self.confirm_delete = true;
            }
            let status = if self.error.is_some() {
                "Save failed"
            } else if self.dirty {
                "Unsaved changes"
            } else {
                "Saved"
            };
            ui.painter().text(
                pos2(split + 28., top),
                Align2::LEFT_CENTER,
                tr(status),
                FontId::proportional(13.),
                rgb(0x747982),
            );
        }
        ui.scope_builder(
            UiBuilder::new().max_rect(Rect::from_min_max(
                rail.min + vec2(12., 55.),
                rail.max - vec2(12., 14.),
            )),
            |ui| self.sidebar(ui),
        );
        ui.scope_builder(
            UiBuilder::new().max_rect(Rect::from_min_max(
                pos2(split + 24., r.top() + 55.),
                r.max - vec2(24., 18.),
            )),
            |ui| self.document(ui),
        );
    }
}

fn tool(ui: &mut Ui, center: Pos2, key: &str, tip: &str, active: bool) -> bool {
    let hit = ui
        .interact(
            Rect::from_center_size(center, Vec2::splat(33.)),
            ui.id().with(key),
            Sense::click(),
        )
        .on_hover_text(tip);
    ui.painter().circle_filled(
        center,
        16.,
        if active {
            rgb(0xffdc72)
        } else {
            Color32::from_black_alpha(if hit.hovered() { 26 } else { 10 })
        },
    );
    glyph::draw(ui.painter(), center, 17., key, rgb(0x343842));
    hit.clicked()
}

impl eframe::App for NotesApp {
    fn clear_color(&self, _: &Visuals) -> [f32; 4] {
        [0.; 4]
    }
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        if i18n::changed(&mut self.watch, ctx, vec![]) {
            i18n::refresh();
            ctx.send_viewport_cmd(ViewportCommand::Title(tr("Notes").into()));
        }
        if ctx.input(|i| i.viewport().close_requested()) && !self.save() {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
        }
        CentralPanel::default()
            .frame(Frame::new().fill(rgb(0xffffff)).corner_radius(22))
            .show(ctx, |ui| self.panel(ui));
        if self.confirm_delete && self.error.is_none() {
            Modal::new(Id::new("delete-note")).show(ctx, |ui| {
                ui.heading(tr("Delete note?"));
                ui.label(tr("This note will be permanently deleted."));
                ui.add_space(8.);
                ui.horizontal(|ui| {
                    if ui.button(tr("Cancel")).clicked() || ui.input(|i| i.key_pressed(Key::Escape))
                    {
                        self.confirm_delete = false;
                    }
                    if ui
                        .add(
                            Button::new(RichText::new(tr("Delete")).color(Color32::WHITE))
                                .fill(rgb(0xcd3d3a)),
                        )
                        .clicked()
                    {
                        self.delete();
                    }
                });
            });
        }
        if let Some(error) = self.error.clone() {
            Modal::new(Id::new("notes-error")).show(ctx, |ui| {
                ui.set_max_width(380.);
                ui.heading(tr("Notes error"));
                ui.label(error);
                if self.store.is_none() {
                    if ui.button(tr("Close")).clicked() {
                        ctx.send_viewport_cmd(ViewportCommand::Close);
                    }
                } else {
                    ui.horizontal(|ui| {
                        if ui.button(tr("Retry")).clicked() {
                            self.save();
                        }
                        if ui.button(tr("Close")).clicked() {
                            self.error = None;
                        }
                    });
                }
            });
        }
        if let Some(due) = self.save_due {
            if due <= Instant::now() {
                self.save();
                ctx.request_repaint();
            } else {
                ctx.request_repaint_after(due.saturating_duration_since(Instant::now()));
            }
        }
    }
}
