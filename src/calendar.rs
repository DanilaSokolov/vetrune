//! Vetrune Calendar. A local-first month calendar with a small day planner.
//!
//! Dates are stored as ISO strings so the file stays readable and portable
//! between locales. The calendar never replaces an unreadable data file.
use crate::{
    i18n::tr,
    theme::{self, rgb},
};
use chrono::{Datelike, Duration as DateDuration, Local, NaiveDate, NaiveTime};
use eframe::egui::*;
use serde::{Deserialize, Serialize};
use std::io;

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Event {
    id: u64,
    date: String,
    title: String,
    start: String,
    end: String,
    all_day: bool,
    description: String,
}

#[derive(Default, Serialize, Deserialize)]
struct DiskCalendar {
    events: Vec<Event>,
}

pub fn run() -> eframe::Result {
    crate::i18n::refresh();
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_app_id("vetrune-calendar")
            .with_title(tr("Calendar"))
            .with_inner_size(crate::display::window([920., 640.]))
            .with_min_inner_size(crate::display::window([760., 520.]))
            .with_transparent(true)
            .with_decorations(false),
        ..Default::default()
    };
    eframe::run_native(
        "vetrune-calendar",
        options,
        Box::new(|cc| {
            crate::install_fonts(&cc.egui_ctx);
            cc.egui_ctx.set_visuals(Visuals::light());
            let today = Local::now().date_naive();
            let (store, contents) = match crate::app_data::open("calendar") {
                Ok(value) => value,
                Err(error) => return Ok(Box::new(CalendarApp::failed(error.to_string(), today))),
            };
            let events = match contents {
                None => Vec::new(),
                Some(text) => match serde_json::from_str::<DiskCalendar>(&text) {
                    Ok(disk) => disk.events,
                    Err(error) => {
                        return Ok(Box::new(CalendarApp::failed(
                            format!("{}: {error}", tr("Calendar error")),
                            today,
                        )));
                    }
                },
            };
            Ok(Box::new(CalendarApp::new(store, events, today)))
        }),
    )
}

struct CalendarApp {
    store: Option<crate::app_data::Store>,
    events: Vec<Event>,
    selected: NaiveDate,
    month: NaiveDate,
    next_id: u64,
    editor: Option<Editor>,
    delete: Option<u64>,
    error: Option<String>,
    watch: crate::watch::Watch,
    last_minute: Option<i64>,
}

#[derive(Clone)]
struct Editor {
    id: Option<u64>,
    date_text: String,
    title: String,
    start: String,
    end: String,
    all_day: bool,
    description: String,
    error: String,
}

impl CalendarApp {
    fn failed(error: String, today: NaiveDate) -> Self {
        Self {
            store: None,
            events: Vec::new(),
            selected: today,
            month: first_of_month(today),
            next_id: 1,
            editor: None,
            delete: None,
            error: Some(error),
            watch: Default::default(),
            last_minute: None,
        }
    }

    fn new(store: crate::app_data::Store, events: Vec<Event>, today: NaiveDate) -> Self {
        let next_id = events
            .iter()
            .map(|event| event.id)
            .max()
            .unwrap_or(0)
            .wrapping_add(1);
        Self {
            store: Some(store),
            events,
            selected: today,
            month: first_of_month(today),
            next_id,
            editor: None,
            delete: None,
            error: None,
            watch: Default::default(),
            last_minute: None,
        }
    }

    fn commit(&mut self, events: Vec<Event>) -> bool {
        let Some(store) = &self.store else {
            return false;
        };
        let snapshot = DiskCalendar { events };
        match serde_json::to_string_pretty(&snapshot)
            .map_err(io::Error::other)
            .and_then(|data| store.save(&data))
        {
            Ok(()) => {
                self.events = snapshot.events;
                true
            }
            Err(error) => {
                self.error = Some(error.to_string());
                false
            }
        }
    }

    fn month_shift(&mut self, amount: i32) {
        let mut year = self.month.year();
        let mut month = self.month.month() as i32 + amount;
        while month < 1 {
            year -= 1;
            month += 12;
        }
        while month > 12 {
            year += 1;
            month -= 12;
        }
        self.month = NaiveDate::from_ymd_opt(year, month as u32, 1).unwrap_or(self.month);
        let day = self.selected.day().min(days_in_month(self.month));
        self.selected = NaiveDate::from_ymd_opt(self.month.year(), self.month.month(), day)
            .unwrap_or(self.month);
    }

    fn open_editor(&mut self, id: Option<u64>) {
        self.editor = Some(if let Some(id) = id {
            let event = self.events.iter().find(|event| event.id == id).cloned();
            let Some(event) = event else { return };
            Editor {
                id: Some(id),
                date_text: event.date,
                title: event.title,
                start: event.start,
                end: event.end,
                all_day: event.all_day,
                description: event.description,
                error: String::new(),
            }
        } else {
            Editor {
                id: None,
                date_text: self.selected.format("%Y-%m-%d").to_string(),
                title: String::new(),
                start: "09:00".into(),
                end: "10:00".into(),
                all_day: false,
                description: String::new(),
                error: String::new(),
            }
        });
    }

    fn save_editor(&mut self) {
        let Some(editor) = self.editor.as_mut() else {
            return;
        };
        if editor.title.trim().is_empty() {
            editor.error = tr("Enter a title").into();
            return;
        }
        let date = match NaiveDate::parse_from_str(editor.date_text.trim(), "%Y-%m-%d") {
            Ok(date) => date,
            Err(_) => {
                editor.error = tr("Invalid date").into();
                return;
            }
        };
        if !editor.all_day {
            let (Some(start), Some(end)) = (parse_time(&editor.start), parse_time(&editor.end))
            else {
                editor.error = tr("Use HH:MM for time").into();
                return;
            };
            if start >= end {
                editor.error = tr("End time must be after start time").into();
                return;
            }
        }
        editor.error.clear();
        let id = editor.id.unwrap_or(self.next_id);
        let event = Event {
            id,
            date: date.to_string(),
            title: editor.title.trim().into(),
            start: editor.start.trim().into(),
            end: editor.end.trim().into(),
            all_day: editor.all_day,
            description: editor.description.trim().into(),
        };
        let mut events = self.events.clone();
        let new = editor.id.is_none();
        if let Some(existing) = events.iter_mut().find(|item| item.id == id) {
            *existing = event;
        } else {
            events.push(event);
        }
        if self.commit(events) {
            if new {
                self.next_id = self.next_id.wrapping_add(1);
            }
            self.editor = None;
            self.selected = date;
            self.month = first_of_month(date);
        }
    }

    fn remove_event(&mut self, id: u64) {
        let remaining = self.events.iter().filter(|e| e.id != id).cloned().collect();
        if self.commit(remaining) {
            self.delete = None;
        }
    }

    fn day_events(&self) -> Vec<Event> {
        let key = self.selected.format("%Y-%m-%d").to_string();
        let mut events: Vec<_> = self
            .events
            .iter()
            .filter(|event| event.date == key)
            .cloned()
            .collect();
        events.sort_by_key(|event| (!event.all_day, event.start.clone(), event.id));
        events
    }
}

fn parse_time(value: &str) -> Option<NaiveTime> {
    let value = value.trim();
    if value.len() != 5 || value.as_bytes()[2] != b':' {
        return None;
    }
    NaiveTime::parse_from_str(value, "%H:%M").ok()
}

fn first_of_month(date: NaiveDate) -> NaiveDate {
    NaiveDate::from_ymd_opt(date.year(), date.month(), 1).unwrap_or(date)
}

fn month_name(month: u32) -> &'static str {
    [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ][(month.saturating_sub(1) as usize).min(11)]
}

fn days_in_month(month: NaiveDate) -> u32 {
    let next = if month.month() == 12 {
        NaiveDate::from_ymd_opt(month.year() + 1, 1, 1)
    } else {
        NaiveDate::from_ymd_opt(month.year(), month.month() + 1, 1)
    };
    next.map(|date| (date - DateDuration::days(1)).day())
        .unwrap_or(30)
}

impl eframe::App for CalendarApp {
    fn clear_color(&self, _: &Visuals) -> [f32; 4] {
        [0.; 4]
    }

    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        if crate::i18n::changed(&mut self.watch, ctx, vec![]) {
            crate::i18n::refresh();
            ctx.send_viewport_cmd(ViewportCommand::Title(tr("Calendar").into()));
        }
        let now = Local::now();
        let minute = now.timestamp().div_euclid(60);
        if self.last_minute != Some(minute) {
            self.last_minute = Some(minute);
            let day = now.date_naive().to_string();
            let time = now.format("%H:%M").to_string();
            for event in self
                .events
                .iter()
                .filter(|e| !e.all_day && e.date == day && e.start == time)
                .take(10)
            {
                crate::notifications::send("Calendar", "calendar", &event.title, &time);
            }
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(
            (60_000 - now.timestamp_millis().rem_euclid(60_000)) as u64 + 1,
        ));
        CentralPanel::default()
            .frame(Frame::new().fill(Color32::WHITE).corner_radius(22))
            .show(ctx, |ui| {
                let area = ui.max_rect();
                let split = area.right() - (area.width() * 0.34).clamp(265., 390.);
                let mut side = area;
                side.min.x = split;
                ui.painter().rect_filled(
                    side,
                    CornerRadius {
                        ne: 22,
                        se: 22,
                        ..Default::default()
                    },
                    rgb(0xf2f4f8),
                );
                let top = area.top() + 27.;
                crate::material::lights(ui, pos2(area.left() + 23., top));
                let title_rect = Rect::from_min_max(
                    area.min + vec2(80., 0.),
                    pos2(area.right() - 62., top + 23.),
                );
                if ui
                    .interact(title_rect, ui.id().with("drag"), Sense::drag())
                    .drag_started()
                {
                    ctx.send_viewport_cmd(ViewportCommand::StartDrag);
                }
                ui.painter().text(
                    pos2(area.left() + 91., top),
                    Align2::LEFT_CENTER,
                    tr("Calendar"),
                    FontId::proportional(16.),
                    rgb(0x20252c),
                );
                if self.store.is_none() {
                    return;
                }
                let main = Rect::from_min_max(
                    area.min + vec2(20., 57.),
                    pos2(split - 20., area.bottom() - 18.),
                );
                ui.scope_builder(UiBuilder::new().max_rect(main), |ui| {
                    self.calendar_panel(ui)
                });
                ui.scope_builder(
                    UiBuilder::new().max_rect(side.shrink2(vec2(16., 14.))),
                    |ui| self.day_panel(ui),
                );
            });
        if self.editor.is_some() && self.error.is_none() {
            self.editor_window(ctx);
        }
        if let Some(id) = self.delete
            && self.error.is_none()
        {
            self.delete_window(ctx, id);
        }
        if let Some(error) = self.error.clone() {
            Modal::new(Id::new("calendar-error")).show(ctx, |ui| {
                ui.set_max_width(380.);
                ui.heading(tr("Calendar error"));
                ui.label(error);
                if ui.button(tr("Close")).clicked() {
                    if self.store.is_none() {
                        ctx.send_viewport_cmd(ViewportCommand::Close);
                    }
                    self.error = None;
                }
            });
        }
    }
}

const WEEK: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

impl CalendarApp {
    fn calendar_panel(&mut self, ui: &mut Ui) {
        let r = ui.max_rect();
        let top = r.top() + 22.;
        let today = Local::now().date_naive();
        let ink = rgb(0x222630);
        let accent = rgb(0xe53b43);
        let month = tr(month_name(self.month.month()));
        ui.painter().text(
            pos2(r.left() + 5., top),
            Align2::LEFT_CENTER,
            format!("{month} {}", self.month.year()),
            FontId::proportional(25.),
            ink,
        );
        for (offset, dir, icon) in [(137., -1, "back"), (16., 1, "forward")] {
            let point = pos2(r.right() - offset, top);
            let hit = ui.interact(
                Rect::from_center_size(point, Vec2::splat(32.)),
                ui.id().with(icon),
                Sense::click(),
            );
            ui.painter().circle_filled(
                point,
                16.,
                if hit.hovered() {
                    rgb(0xe2e6ed)
                } else {
                    rgb(0xf1f3f6)
                },
            );
            crate::glyph::draw(ui.painter(), point, 17., icon, ink);
            if hit.clicked() {
                self.month_shift(dir);
            }
        }
        if ui
            .put(
                Rect::from_center_size(pos2(r.right() - 76., top), vec2(79., 32.)),
                Button::new(tr("Today"))
                    .fill(rgb(0xf1f3f6))
                    .stroke(Stroke::NONE)
                    .corner_radius(16),
            )
            .clicked()
        {
            self.selected = today;
            self.month = first_of_month(today);
        }
        let width = r.width() / 7.;
        let height = (r.height() - 93.) / 6.;
        for (i, key) in WEEK.iter().enumerate() {
            let pos = pos2(r.left() + (i as f32 + 0.5) * width, r.top() + 72.);
            ui.painter().text(
                pos,
                Align2::CENTER_CENTER,
                tr(key),
                FontId::proportional(13.),
                if i >= 5 { accent } else { rgb(0x626875) },
            );
        }
        let first = self.month;
        let offset = self.month.weekday().num_days_from_monday() as i64;
        let days: std::collections::HashSet<_> =
            self.events.iter().map(|e| e.date.as_str()).collect();
        for i in 0..42 {
            let Some(date) = first.checked_add_signed(DateDuration::days(i - offset)) else {
                continue;
            };
            let origin = pos2(
                r.left() + (i % 7) as f32 * width,
                r.top() + 93. + (i / 7) as f32 * height,
            );
            let cell = Rect::from_min_size(origin, vec2(width, height));
            let center = cell.center() - vec2(0., 4.);
            let hit = ui.interact(cell, ui.id().with(i), Sense::click());
            let selected = date == self.selected;
            let outside = date.month() != self.month.month();
            let color = if selected {
                Color32::WHITE
            } else if outside {
                rgb(0xb8bec8)
            } else if date == today || i % 7 >= 5 {
                accent
            } else {
                ink
            };
            if i % 7 == 0 {
                ui.painter()
                    .hline(r.x_range(), origin.y, Stroke::new(1_f32, rgb(0xebeef2)));
            }
            if selected || hit.hovered() || date == today {
                let fill = if selected {
                    accent
                } else if date == today {
                    rgb(0xffe6e6)
                } else {
                    rgb(0xf1f3f6)
                };
                ui.painter()
                    .circle_filled(center, (height * 0.32).min(22.), fill);
            }
            ui.painter().text(
                center,
                Align2::CENTER_CENTER,
                date.day().to_string(),
                FontId::proportional(17.),
                color,
            );
            if days.contains(date.to_string().as_str()) {
                ui.painter().circle_filled(
                    cell.center_bottom() - vec2(0., height * 0.12),
                    2.8,
                    theme::accent(),
                );
            }
            if hit.clicked() {
                self.selected = date;
                self.month = first_of_month(date);
                if hit.double_clicked() {
                    self.open_editor(None);
                    return;
                }
            }
        }
    }

    fn day_panel(&mut self, ui: &mut Ui) {
        let r = ui.max_rect();
        let top = r.top() + 15.;
        let weekday = tr(WEEK[self.selected.weekday().num_days_from_monday() as usize]);
        let key = format!("clock.month.{}", self.selected.month());
        let caption = format!(
            "{weekday}, {} {} {}",
            self.selected.day(),
            tr(&key),
            self.selected.year()
        );
        ui.painter().text(
            pos2(r.left() + 4., top),
            Align2::LEFT_CENTER,
            caption,
            FontId::proportional(17.),
            rgb(0x262b36),
        );
        let plus = pos2(r.right() - 17., top);
        let hit = ui
            .interact(
                Rect::from_center_size(plus, Vec2::splat(34.)),
                ui.id().with("add-event"),
                Sense::click(),
            )
            .on_hover_text(tr("New event"));
        ui.painter().circle_filled(
            plus,
            16.,
            if hit.hovered() {
                rgb(0xce2830)
            } else {
                rgb(0xe53b43)
            },
        );
        crate::glyph::draw(ui.painter(), plus, 18., "plus", Color32::WHITE);
        if hit.clicked()
            || (self.editor.is_none()
                && self.delete.is_none()
                && self.error.is_none()
                && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::N)))
        {
            self.open_editor(None);
        }
        ui.add_space(52.);
        let events = self.day_events();
        if events.is_empty() {
            ui.vertical_centered(|ui| {
                ui.add_space(40.);
                ui.weak(tr("No events"));
                ui.add_space(8.);
                if ui.button(tr("New event")).clicked() {
                    self.open_editor(None);
                }
            });
        }
        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for event in events {
                    let card = Frame::new()
                        .fill(Color32::WHITE)
                        .corner_radius(14)
                        .inner_margin(14)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            let (line, _) = ui.allocate_exact_size(
                                vec2(ui.available_width(), 22.),
                                Sense::hover(),
                            );
                            let time = if event.all_day {
                                tr("All day").into()
                            } else {
                                format!("{} – {}", event.start, event.end)
                            };
                            let accent = theme::accent();
                            ui.painter().circle_filled(
                                line.left_center() + vec2(4., 0.),
                                4.,
                                accent,
                            );
                            ui.painter().text(
                                line.left_center() + vec2(16., 0.),
                                Align2::LEFT_CENTER,
                                time,
                                FontId::proportional(13.),
                                accent,
                            );
                            let bin = line.right_center() - vec2(9., 0.);
                            let remove = ui
                                .interact(
                                    Rect::from_center_size(bin, Vec2::splat(27.)),
                                    ui.id().with(("remove", event.id)),
                                    Sense::click(),
                                )
                                .on_hover_text(tr("Delete"));
                            crate::glyph::draw(
                                ui.painter(),
                                bin,
                                16.,
                                "trash",
                                if remove.hovered() {
                                    rgb(0xe53b43)
                                } else {
                                    rgb(0x798290)
                                },
                            );
                            if remove.clicked() {
                                self.delete = Some(event.id);
                            }
                            ui.add(
                                Label::new(
                                    RichText::new(event.title)
                                        .size(16.)
                                        .strong()
                                        .color(rgb(0x20242a)),
                                )
                                .wrap()
                                .sense(Sense::hover()),
                            );
                            if !event.description.is_empty() {
                                ui.add(
                                    Label::new(
                                        RichText::new(event.description)
                                            .size(13.)
                                            .color(rgb(0x626b78)),
                                    )
                                    .wrap()
                                    .sense(Sense::hover()),
                                );
                            }
                        });
                    let mut clickable = card.response.rect;
                    clickable.max.x -= 38.;
                    if ui
                        .interact(clickable, ui.id().with(("edit", event.id)), Sense::click())
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .on_hover_text(tr("Edit event"))
                        .clicked()
                    {
                        self.open_editor(Some(event.id));
                    }
                    ui.add_space(8.);
                }
            });
    }

    fn editor_window(&mut self, ctx: &Context) {
        let mut save = false;
        let mut cancel = false;
        Modal::new(Id::new("event-editor")).show(ctx, |ui| {
            ui.set_width(380.);
            ui.heading(if self.editor.as_ref().is_some_and(|e| e.id.is_some()) {
                tr("Edit event")
            } else {
                tr("New event")
            });
            ui.add_space(6.);
            let editor = self.editor.as_mut().unwrap();
            ui.label(tr("Date (YYYY-MM-DD)"));
            ui.add(TextEdit::singleline(&mut editor.date_text).desired_width(f32::INFINITY));
            ui.label(tr("Title"));
            ui.add(TextEdit::singleline(&mut editor.title).desired_width(f32::INFINITY));
            ui.checkbox(&mut editor.all_day, tr("All day"));
            if !editor.all_day {
                ui.horizontal(|ui| {
                    ui.label(tr("From"));
                    ui.add(TextEdit::singleline(&mut editor.start).desired_width(90.));
                    ui.label(tr("To"));
                    ui.add(TextEdit::singleline(&mut editor.end).desired_width(90.));
                });
            }
            ui.label(tr("Description"));
            ScrollArea::vertical().max_height(100.).show(ui, |ui| {
                ui.add(
                    TextEdit::multiline(&mut editor.description)
                        .desired_rows(4)
                        .desired_width(f32::INFINITY),
                );
            });
            if !editor.error.is_empty() {
                ui.colored_label(Color32::from_rgb(190, 56, 55), &editor.error);
            }
            ui.separator();
            ui.horizontal(|ui| {
                if ui.button(tr("Cancel")).clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
                    cancel = true;
                }
                if ui
                    .add(
                        Button::new(RichText::new(tr("Save")).color(Color32::WHITE))
                            .fill(theme::accent()),
                    )
                    .clicked()
                {
                    save = true;
                }
            });
        });
        if cancel {
            self.editor = None;
        } else if save {
            self.save_editor();
        }
    }

    fn delete_window(&mut self, ctx: &Context, id: u64) {
        let mut cancel = false;
        let mut remove = false;
        Modal::new(Id::new("delete-event")).show(ctx, |ui| {
            ui.heading(tr("Delete event?"));
            ui.label(tr("This event will be permanently deleted."));
            ui.horizontal(|ui| {
                if ui.button(tr("Cancel")).clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
                    cancel = true;
                }
                if ui
                    .add(
                        Button::new(RichText::new(tr("Delete")).color(Color32::WHITE))
                            .fill(Color32::from_rgb(205, 61, 58)),
                    )
                    .clicked()
                {
                    remove = true;
                }
            });
        });
        if cancel {
            self.delete = None;
        } else if remove {
            self.remove_event(id);
        }
    }
}
