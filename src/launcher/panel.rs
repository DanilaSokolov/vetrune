use super::*;
use crate::{
    glyph,
    pins::Location,
    theme::{self, rgb},
};

pub(super) struct Group {
    title: &'static str,
    pub items: Vec<ResultItem>,
}
impl Group {
    pub fn new(title: &'static str, items: impl Iterator<Item = ResultItem>) -> Self {
        Self {
            title,
            items: items.collect(),
        }
    }
}

enum Action {
    Launch(ResultItem),
    Isolated(String),
    Dock(String, bool),
    Desktop(String, bool),
}

fn move_selection(
    rows: &[std::ops::Range<usize>],
    selected: usize,
    key: Key,
    backward: bool,
) -> usize {
    let Some(n) = rows.iter().position(|r| r.contains(&selected)) else {
        return 0;
    };
    let count = rows.last().unwrap().end;
    let col = selected - rows[n].start;
    match key {
        Key::ArrowDown | Key::ArrowUp => {
            let row = if key == Key::ArrowDown {
                (n + 1) % rows.len()
            } else {
                (n + rows.len() - 1) % rows.len()
            };
            (rows[row].start + col).min(rows[row].end - 1)
        }
        Key::ArrowLeft => (selected + count - 1) % count,
        Key::Tab if backward => (selected + count - 1) % count,
        _ => (selected + 1) % count,
    }
}

impl eframe::App for Launcher {
    fn clear_color(&self, _: &Visuals) -> [f32; 4] {
        [0.; 4]
    }

    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        let focused = ctx.input(|i| i.focused);
        let popup = Popup::is_any_open(ctx);
        // Give a Dock press time to toggle this same window before focus dismissal.
        if self.focused && !focused {
            let elapsed = self
                .focus_lost
                .get_or_insert_with(std::time::Instant::now)
                .elapsed();
            let delay = std::time::Duration::from_millis(100);
            if elapsed >= delay {
                ctx.send_viewport_cmd(ViewportCommand::Close);
                return;
            }
            ctx.request_repaint_after(delay - elapsed);
        } else {
            self.focus_lost = None;
        }
        if !popup && ctx.input(|i| i.key_pressed(Key::Escape)) {
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return;
        }
        self.focused |= focused;
        if i18n::changed(&mut self.watch, ctx, desktop_directories()) {
            i18n::refresh();
            self.apps = catalog();
            if !self.apps.iter().any(|a| a.category == self.category) {
                self.category = Category::All;
            }
            self.reset();
            self.filter_offset = 0;
        }
        if let Some((_, windows, _)) = self.feed.take(ctx) {
            self.windows = windows
                .into_iter()
                .filter(|w| !crate::class_matches(&w.class, "vetrune-apps"))
                .collect();
        }
        let mut nav = None;
        let mut enter = false;
        if !popup {
            ctx.input_mut(|i| {
                if i.consume_key(Modifiers::MAC_CMD, Key::Num1)
                    || i.consume_key(Modifiers::CTRL, Key::Num1)
                {
                    self.set_scope(false, Category::All);
                }
                if self.query.is_empty()
                    && (i.consume_key(Modifiers::NONE, Key::Backspace)
                        || i.consume_key(Modifiers::NONE, Key::Delete))
                {
                    if self.category != Category::All {
                        self.set_scope(false, Category::All);
                    } else {
                        self.set_scope(true, Category::All);
                    }
                }
                let shift = i.modifiers.shift;
                for key in [
                    Key::ArrowDown,
                    Key::ArrowUp,
                    Key::ArrowRight,
                    Key::ArrowLeft,
                    Key::Tab,
                ] {
                    if matches!(key, Key::ArrowLeft | Key::ArrowRight)
                        && !self.keyboard
                        && !self.query.is_empty()
                    {
                        continue;
                    }
                    let mods = if shift && key == Key::Tab {
                        Modifiers::SHIFT
                    } else {
                        Modifiers::NONE
                    };
                    if i.consume_key(mods, key) {
                        nav = Some((key, shift));
                        break;
                    }
                }
                enter = i.consume_key(Modifiers::NONE, Key::Enter);
            });
        }
        let mut action = None;
        let fill = theme::inspect(|t| t.surface).unwrap_or(rgb(0xf6f9ff));
        let glass = crate::windows::wayland() && !theme::classic();
        CentralPanel::default()
            .frame(
                theme::palette()
                    .window()
                    .fill(fill.gamma_multiply(if glass { 0.28 } else { 0.94 }))
                    .corner_radius(26)
                    .stroke(Stroke::new(1_f32, Color32::from_white_alpha(210)))
                    .inner_margin(Margin::symmetric(21, 13)),
            )
            .show(ctx, |ui| {
                self.header(ui);
                self.categories(ui);
                self.update_file_results();
                if !self.error.is_empty() {
                    ui.colored_label(Color32::DARK_RED, &self.error);
                }
                let cols = if self.list {
                    1
                } else {
                    (ui.available_width() / 111.).floor().clamp(4., 12.) as usize
                };
                let groups = self.groups(cols);
                let mut rows = vec![];
                let mut items = Vec::new();
                for group in &groups {
                    for chunk in group.items.chunks(cols) {
                        rows.push(items.len()..items.len() + chunk.len());
                        items.extend_from_slice(chunk);
                    }
                }
                self.selected = self.selected.min(items.len().saturating_sub(1));
                if let Some((key, shift)) = nav {
                    if self.query.is_empty()
                        && !self.keyboard
                        && !shift
                        && !matches!(key, Key::ArrowLeft | Key::ArrowUp)
                    {
                        self.selected = 0;
                    } else {
                        self.selected = move_selection(&rows, self.selected, key, shift);
                    }
                    self.keyboard = true;
                }
                if enter {
                    action = items.get(self.selected).copied().map(Action::Launch);
                }
                if items.is_empty() {
                    ui.centered_and_justified(|ui| {
                        ui.label(
                            RichText::new(tr(if self.query.is_empty() {
                                "No applications available"
                            } else {
                                "No matches"
                            }))
                            .size(18.)
                            .color(rgb(0x565f70)),
                        )
                    });
                    return;
                }
                let mut scroll = ScrollArea::vertical()
                    .id_salt("apps-scroll")
                    .scroll_source(eframe::egui::scroll_area::ScrollSource {
                        drag: false,
                        ..Default::default()
                    })
                    .auto_shrink([false, false]);
                if std::mem::take(&mut self.reset_scroll) {
                    scroll = scroll.vertical_scroll_offset(0.);
                }
                scroll.show(ui, |ui| {
                    let mut index = 0;
                    let w = ui.available_width();
                    let mut y = ui.next_widget_position().y;
                    let x = ui.next_widget_position().x;
                    let top = y;
                    let step = if self.list { 50. } else { 113. };
                    for (num, g) in groups.iter().enumerate() {
                        if num > 0 {
                            y += 6.;
                            ui.painter().hline(
                                x + 5. ..=x + w - 5.,
                                y,
                                Stroke::new(1_f32, Color32::from_black_alpha(24)),
                            );
                            y += 9.;
                        }
                        ui.painter().text(
                            pos2(x + 6., y + 14.),
                            Align2::LEFT_CENTER,
                            tr(g.title),
                            FontId::proportional(14.),
                            rgb(0x424859),
                        );
                        y += 30.;
                        for row in g.items.chunks(cols) {
                            for (col, &item) in row.iter().enumerate() {
                                let cell = w / cols as f32;
                                let rect = Rect::from_min_size(
                                    pos2(x + col as f32 * cell, y),
                                    vec2(cell, step),
                                )
                                .shrink2(vec2(2., 2.));
                                let hit = ui.interact(
                                    rect,
                                    ui.id().with(("app", index)),
                                    Sense::click_and_drag(),
                                );
                                if self.selected == index && nav.is_some() {
                                    ui.scroll_to_rect(rect, None);
                                }
                                if ui.is_rect_visible(rect)
                                    || hit.context_menu_opened()
                                    || hit.dragged()
                                {
                                    let selected = self.selected == index
                                        && (self.keyboard || !self.query.trim().is_empty());
                                    if let Some(a) = self.item(ui, item, hit, selected) {
                                        action = Some(a);
                                    }
                                }
                                index += 1;
                            }
                            y += step;
                        }
                    }
                    ui.allocate_space(vec2(w, y - top + 4.));
                });
            });

        if let Some(id) = self.drag.clone() {
            if ctx.input(|i| i.pointer.primary_released()) {
                self.drag = None;
                if let Some(target) = crate::windows::app_drop_target() {
                    action = Some(if target == "dock" {
                        Action::Dock(id, true)
                    } else {
                        Action::Desktop(id, true)
                    });
                }
            } else if !ctx.input(|i| i.pointer.primary_down()) {
                self.drag = None;
            } else {
                ctx.set_cursor_icon(CursorIcon::Grabbing);
                if let Some(pos) = ctx.pointer_interact_pos()
                    && let Some(app) = self.apps.iter().find(|a| a.id() == id)
                {
                    draw_icon(
                        &ctx.layer_painter(LayerId::new(Order::Tooltip, Id::new("dragged-app"))),
                        Rect::from_center_size(pos, Vec2::splat(52.)),
                        &app.icon,
                        &app.name,
                    );
                }
            }
        }
        if let Some(action) = action {
            let outcome = match action {
                Action::Launch(item) => {
                    self.activate(item, ctx);
                    return;
                }
                Action::Isolated(command) => super::launch_isolated(&command),
                Action::Desktop(id, add) => {
                    Location::Desktop.set(&id, add).map_err(|e| e.to_string())
                }
                Action::Dock(id, pin) => Location::Dock.set(&id, pin).map_err(|e| e.to_string()),
            };
            match outcome {
                Ok(()) => ctx.send_viewport_cmd(ViewportCommand::Close),
                Err(e) => self.error = format!("{} — {e}", tr("Save failed")),
            }
        }
    }
}

impl Launcher {
    fn header(&mut self, ui: &mut Ui) {
        let w = ui.available_width();
        let (bar, _) = ui.allocate_exact_size(vec2(w, 51.), Sense::hover());
        let center = bar.center();
        let left = pos2(bar.left() + 21., center.y);
        let right = pos2(bar.right() - 20., center.y);
        let p = ui.painter().clone();
        let scope = ui.interact(
            Rect::from_center_size(left, Vec2::splat(38.)),
            Id::new("search-scope"),
            Sense::click(),
        );
        if self.general {
            glyph::draw(&p, left, 29., "search", rgb(0x4e586c));
        } else {
            p.rect_filled(
                Rect::from_center_size(left, Vec2::splat(33.)),
                10,
                theme::accent(),
            );
            glyph::draw(&p, left, 25., "grid", Color32::WHITE);
        }
        if scope
            .on_hover_text(tr(if self.general {
                "Applications"
            } else {
                "Search apps, windows and files"
            }))
            .clicked()
        {
            self.set_scope(!self.general, Category::All);
        }
        let mut end = right.x - 30.;
        if !self.query.is_empty() {
            let c = pos2(end - 10., center.y);
            let hit = ui.interact(
                Rect::from_center_size(c, Vec2::splat(28.)),
                Id::new("clear-search"),
                Sense::click(),
            );
            p.circle_filled(
                c,
                9.,
                Color32::from_black_alpha(if hit.hovered() { 120 } else { 84 }),
            );
            for s in [-1., 1.] {
                let v = vec2(3., s * 3.);
                p.line_segment([c - v, c + v], Stroke::new(1.5_f32, Color32::WHITE));
            }
            if hit.on_hover_text(tr("Clear search")).clicked() {
                self.query.clear();
            }
            end -= 32.;
        }
        let search = Rect::from_min_max(
            pos2(left.x + 29., center.y - 19.),
            pos2(end, center.y + 19.),
        );
        let field = ui.put(
            search,
            TextEdit::singleline(&mut self.query)
                .id(Id::new("apps-query"))
                .font(FontId::proportional(23.))
                .text_color(rgb(0x202636))
                .hint_text(
                    RichText::new(tr(if self.general {
                        "Search applications, windows and files"
                    } else {
                        "Search applications"
                    }))
                    .color(rgb(0x727987)),
                )
                .frame(false)
                .vertical_align(Align::Center)
                .desired_width(search.width())
                .margin(0),
        );
        if !Popup::is_any_open(ui.ctx()) {
            field.request_focus();
        }
        let more = ui.interact(
            Rect::from_center_size(right, Vec2::splat(36.)),
            Id::new("apps-options"),
            Sense::click(),
        );
        p.circle_filled(
            right,
            16.,
            Color32::from_white_alpha(if more.hovered() { 225 } else { 133 }),
        );
        p.circle_stroke(
            right,
            16.,
            Stroke::new(1_f32, Color32::from_black_alpha(22)),
        );
        glyph::draw(&p, right, 24., "more", rgb(0x344052));
        let more = more.on_hover_text(tr("View options"));
        Popup::menu(&more)
            .width(235.)
            .frame(vetrune_ui::frames::menu().inner_margin(9))
            .show(|ui| {
                ui.set_width(235.);
                ui.weak(tr("View content as"));
                for (list, icon, title) in [(false, "grid", "Grid"), (true, "list", "List")] {
                    let (r, response) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 30.), Sense::click());
                    if response.hovered() {
                        ui.painter().rect_filled(r, 8, theme::selection());
                    }
                    let c = if self.list == list {
                        theme::accent()
                    } else {
                        rgb(0x262c39)
                    };
                    glyph::draw(ui.painter(), r.left_center() + vec2(16., 0.), 18., icon, c);
                    ui.painter().text(
                        r.left_center() + vec2(34., 0.),
                        Align2::LEFT_CENTER,
                        tr(title),
                        FontId::proportional(14.),
                        c,
                    );
                    if self.list == list {
                        ui.painter().text(
                            r.right_center() - vec2(10., 0.),
                            Align2::RIGHT_CENTER,
                            "✓",
                            FontId::proportional(15.),
                            c,
                        );
                    }
                    if response.clicked() {
                        self.list = list;
                        self.reset();
                        if crate::preferences::write(VIEW, if list { b"list" } else { b"grid" })
                            .is_err()
                        {
                            self.error = tr("Save failed").into();
                        }
                        ui.close();
                    }
                }
                ui.separator();
                if ui
                    .button(tr(if self.general {
                        "Applications"
                    } else {
                        "Search apps, windows and files"
                    }))
                    .clicked()
                {
                    self.set_scope(!self.general, Category::All);
                    ui.close();
                }
            });
        p.hline(
            bar.x_range(),
            bar.bottom() + 3.,
            Stroke::new(1_f32, Color32::from_black_alpha(30)),
        );
        ui.add_space(7.);
    }

    fn categories(&mut self, ui: &mut Ui) {
        let available: Vec<_> = Category::ORDER
            .into_iter()
            .filter(|&cat| cat == Category::All || self.apps.iter().any(|app| app.category == cat))
            .collect();
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 37.), Sense::hover());
        let mut x = r.left();
        let p = ui.painter().clone();
        let offset = self.filter_offset.min(available.len().saturating_sub(2));
        let mut next = offset;
        let mut overflow = false;
        for (i, &cat) in available.iter().enumerate() {
            if i > 0 && i <= offset {
                continue;
            }
            if i == offset + 1 && offset > 0 {
                let rect = Rect::from_center_size(pos2(x + 11., r.center().y), vec2(22., 30.));
                glyph::draw(&p, rect.center(), 19., "back", rgb(0x374255));
                if ui
                    .interact(rect, Id::new("prev-cat"), Sense::click())
                    .clicked()
                {
                    next -= 1;
                }
                x += 26.;
            }
            let label = tr(cat.label());
            let font = FontId::proportional(13.5);
            let width = p
                .layout_no_wrap(label.into(), font.clone(), Color32::WHITE)
                .size()
                .x
                + 24.;
            let rect = Rect::from_center_size(pos2(x + width / 2., r.center().y), vec2(width, 29.));
            if rect.right() > r.right() - if i + 1 < available.len() { 27. } else { 0. } {
                let arrow =
                    Rect::from_center_size(r.right_center() - vec2(12., 0.), vec2(24., 30.));
                glyph::draw(&p, arrow.center(), 19., "forward", rgb(0x374255));
                if ui
                    .interact(arrow, Id::new("next-cat"), Sense::click())
                    .clicked()
                {
                    next += 1;
                }
                overflow = true;
                break;
            }
            let response = ui.interact(rect, Id::new(("category", cat)), Sense::click());
            let selected = self.category == cat;
            response.widget_info(|| {
                WidgetInfo::selected(
                    WidgetType::SelectableLabel,
                    ui.is_enabled(),
                    selected,
                    label,
                )
            });
            if selected || response.hovered() || response.has_focus() {
                p.rect_filled(
                    rect,
                    15,
                    Color32::from_white_alpha(if selected { 228 } else { 110 }),
                );
                if selected {
                    p.rect_stroke(
                        rect,
                        15,
                        Stroke::new(1_f32, Color32::from_black_alpha(15)),
                        StrokeKind::Inside,
                    );
                }
            }
            p.text(
                rect.center(),
                Align2::CENTER_CENTER,
                label,
                font,
                if selected {
                    rgb(0x121b2a)
                } else {
                    rgb(0x414b5f)
                },
            );
            if response.clicked() {
                self.set_scope(self.general, cat);
                if cat == Category::All {
                    next = 0;
                }
            }
            x += width + 3.;
        }
        if ui.rect_contains_pointer(r) {
            let d = ui.input(|i| i.raw_scroll_delta.x + i.raw_scroll_delta.y);
            if d < -1. && overflow {
                next = offset + 1;
            }
            if d > 1. {
                next = offset.saturating_sub(1);
            }
        }
        if self.filter_offset != next {
            self.filter_offset = next;
            ui.ctx().request_repaint();
        }
        ui.add_space(4.);
    }

    fn item(
        &mut self,
        ui: &mut Ui,
        item: ResultItem,
        hit: Response,
        selected: bool,
    ) -> Option<Action> {
        let mut action = None;
        let rect = hit.rect;
        let p = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
        let hover = hit.hovered();
        let mut folder = None;
        let (name, detail, icon) = match item {
            ResultItem::App(i) => {
                let app = &self.apps[i];
                if hit.drag_started_by(PointerButton::Primary) {
                    self.drag = Some(app.id());
                }
                hit.context_menu(|ui| {
                    let id = app.id();
                    ui.set_min_width(185.);
                    if ui.button(tr("Open")).clicked() {
                        action = Some(Action::Launch(item));
                        ui.close();
                    }
                    if let Some(command) = super::isolatable_command(&app.target) {
                        if super::bubblewrap_path().is_some() {
                            ui.separator();
                            ui.weak(tr("launcher.offline_explanation"));
                            if ui.button(tr("launcher.open_isolated")).clicked() {
                                action = Some(Action::Isolated(command));
                                ui.close();
                            }
                        }
                    }
                    if !crate::dock::fixed(&id) {
                        let pinned = Location::Dock.contains(&id);
                        if ui
                            .button(tr(if pinned {
                                "Remove from Dock"
                            } else {
                                "Add to Dock"
                            }))
                            .clicked()
                        {
                            action = Some(Action::Dock(id.clone(), !pinned));
                            ui.close();
                        }
                    }
                    let on_desktop = Location::Desktop.contains(&id);
                    if ui
                        .button(tr(if on_desktop {
                            "Remove from Desktop"
                        } else {
                            "Add to Desktop"
                        }))
                        .clicked()
                    {
                        action = Some(Action::Desktop(id, !on_desktop));
                        ui.close();
                    }
                });
                (app.name.clone(), app.detail.clone(), app.icon.clone())
            }
            ResultItem::Window(i) => {
                let win = &self.windows[i];
                let icon = self
                    .apps
                    .iter()
                    .find(|a| match &a.target {
                        LaunchTarget::Gallery => {
                            crate::class_matches(&win.class, crate::gallery::ID)
                        }
                        LaunchTarget::Command(cmd) => crate::class_matches(&win.class, cmd),
                        _ => a.name.eq_ignore_ascii_case(&win.class),
                    })
                    .map(|a| a.icon.clone())
                    .unwrap_or_else(|| format!("xdg:{}", win.class.to_lowercase()));
                (win.display_title().to_string(), win.class.clone(), icon)
            }
            ResultItem::File(i) => {
                let file = &self.files[i];
                if file.directory {
                    folder = Some(file.path.as_path());
                }
                (
                    file.path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned(),
                    file.path
                        .parent()
                        .unwrap_or(Path::new(""))
                        .display()
                        .to_string(),
                    "editor".to_string(),
                )
            }
        };
        hit.widget_info(|| {
            WidgetInfo::selected(
                WidgetType::SelectableLabel,
                ui.is_enabled(),
                selected,
                &name,
            )
        });
        let press = hit.is_pointer_button_down_on();
        let hover_t = ui
            .ctx()
            .animate_bool_with_time(hit.id.with("hover"), hover, 0.105);
        if selected || hover_t > 0.0 {
            p.rect_filled(
                rect,
                if self.list { 12 } else { 17 },
                if selected {
                    theme::accent().gamma_multiply(0.15)
                } else {
                    Color32::from_white_alpha((137. * hover_t) as u8)
                },
            );
            if selected {
                p.rect_stroke(
                    rect,
                    if self.list { 12 } else { 17 },
                    Stroke::new(1_f32, theme::accent().gamma_multiply(0.72)),
                    StrokeKind::Inside,
                );
            }
        }
        let (center, side) = if self.list {
            (rect.left_center() + vec2(27., 0.), 42.)
        } else {
            (rect.center_top() + vec2(0., 39.), 72. + hover_t * 3.)
        };
        let icon_rect =
            Rect::from_center_size(center, Vec2::splat(if press { side * 0.92 } else { side }));
        if let Some(path) = folder {
            foldericons::draw(ui.ctx(), &p, center, side, Some(path), theme::accent());
        } else {
            draw_icon(&p, icon_rect, &icon, &name);
        }
        let title = if self.list {
            Rect::from_min_max(
                rect.min + vec2(58., 0.),
                rect.right_center() + vec2(-8., 2.),
            )
        } else {
            Rect::from_center_size(
                rect.center_bottom() - vec2(0., 17.),
                vec2(rect.width() - 4., 32.),
            )
        };
        let ink = rgb(0x202836);
        let mut job = text::LayoutJob::simple(
            name.clone(),
            FontId::proportional(if self.list { 15. } else { 12.8 }),
            ink,
            title.width(),
        );
        job.wrap.max_rows = if self.list { 1 } else { 2 };
        job.halign = if self.list {
            Align::LEFT
        } else {
            Align::Center
        };
        let galley = ui.fonts(|fonts| fonts.layout_job(job));
        let origin = if self.list {
            title.left_center() - vec2(0., galley.size().y * 0.5)
        } else {
            title.center_top()
        };
        p.galley(origin, galley, ink);
        if self.list {
            let color = rgb(0x5b6676);
            let mut sub = text::LayoutJob::simple(
                detail.clone(),
                FontId::proportional(12.),
                color,
                title.width(),
            );
            sub.wrap.max_rows = 1;
            let line = ui.fonts(|fonts| fonts.layout_job(sub));
            p.galley(title.left_bottom(), line, color);
        }
        if hit.clicked() {
            action = Some(Action::Launch(item));
        }
        if !hit.dragged() {
            hit.on_hover_text(format!("{name}\n{detail}"));
        }
        action
    }
}
