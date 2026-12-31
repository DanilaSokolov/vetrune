//! Dock layout and interaction. Group running clients by app id, never execute
//! an app id supplied by a client. Only fixed launch targets and resolved catalog entries can spawn a process.
use crate::{
    appicons, class_matches,
    i18n::tr,
    material,
    pins::{Location, Shortcut},
    settings::Config,
    windows::{self, WindowInfo},
};
use eframe::egui::*;
use std::{
    borrow::Cow,
    path::PathBuf,
    time::{Duration, Instant},
};

const PINS: [(&str, &str, &str); 9] = [
    ("files", "Files", "vetrune-files"),
    ("applications", "Applications", "vetrune-apps"),
    ("editor", "Text Editor", "vetrune-editor"),
    ("terminal", "Terminal", "vetrune-terminal"),
    ("calendar", "Calendar", "vetrune-calendar"),
    ("notes", "Notes", "vetrune-notes"),
    ("mail", "Mail", "vetrune-mail"),
    ("store", "App Store", "vetrune-store"),
    ("settings", "System Settings", "vetrune-settings"),
];
pub(crate) fn fixed(id: &str) -> bool {
    PINS.iter().any(|&(_, _, app)| app == id)
}
const MAX_PITCH: f32 = 80.;
const DIVIDER: f32 = 14.;
const TOOLTIP_MAX_WIDTH: f32 = 640.;

pub(crate) fn reserve(cfg: &Config) -> u8 {
    if cfg.panels.auto_hide {
        0
    } else {
        cfg.panels.dock_size + 40
    }
}

#[derive(Default)]
pub struct Dock {
    layer: std::sync::Arc<std::sync::Mutex<Shelf>>,
}

#[derive(Default)]
struct Shelf {
    menu: Option<(String, Pos2)>,
    pending_error: String,
    bounce: Option<(Id, Instant)>,
    pinned: Vec<Shortcut>,
    dock_bounds: Option<(Rect, f32, u8)>,
    visibility: Visibility,
    tooltip_rows: u16,
}

#[derive(Default)]
struct Visibility {
    away_since: Option<Instant>,
    hidden: bool,
}
struct Item<'a> {
    key: Cow<'a, str>,
    label: String,
    app: Option<&'static str>,
    pin: Option<&'a Shortcut>,
    windows: Vec<&'a WindowInfo>,
    divider: bool,
}
fn items<'a>(clients: &'a [WindowInfo], pinned: &'a [Shortcut]) -> Vec<Item<'a>> {
    let mut items: Vec<_> = PINS
        .iter()
        .map(|&(key, label, app)| Item {
            key: Cow::Borrowed(key),
            label: tr(label).into(),
            app: Some(app),
            pin: None,
            windows: vec![],
            divider: false,
        })
        .collect();
    items.extend(pinned.iter().map(|pin| Item {
        key: Cow::Borrowed(&pin.id),
        label: pin.name.clone(),
        app: None,
        pin: Some(pin),
        windows: vec![],
        divider: false,
    }));
    let pinned_end = items.len();
    let mut trash = Item {
        key: Cow::Borrowed("trash"),
        label: tr("Trash").into(),
        app: Some("vetrune-files"),
        pin: None,
        windows: vec![],
        divider: false,
    };
    for w in clients {
        if class_matches(&w.class, "vetrune-files") && w.title == "Trash" {
            trash.windows.push(w);
            continue;
        }
        if let Some(item) = items.iter_mut().find(|it| {
            it.app.is_some_and(|a| class_matches(&w.class, a))
                || it.pin.is_some_and(|pin| {
                    w.class.eq_ignore_ascii_case(&pin.window_class)
                        || class_matches(&w.class, &pin.window_class)
                })
                || (it.app.is_none() && it.pin.is_none() && it.key == w.class)
        }) {
            item.windows.push(w);
            continue;
        }
        if !w.class.is_empty() {
            items.push(Item {
                key: Cow::Borrowed(&w.class),
                label: crate::menubar::application_name(w),
                app: None,
                pin: None,
                windows: vec![w],
                divider: false,
            });
        }
    }
    items[pinned_end..].sort_by_key(|it| it.key.to_string());
    if let Some(first) = items.get_mut(pinned_end) {
        first.divider = true;
    }
    items.push(Item {
        key: Cow::Borrowed("downloads"),
        label: tr("Downloads").into(),
        app: Some("vetrune-files"),
        pin: None,
        windows: vec![],
        divider: true,
    });
    items.push(trash);
    items
}
fn downloads() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("Downloads")
}

impl Item<'_> {
    fn launch(&self) -> std::io::Result<()> {
        if let Some(pin) = self.pin {
            return crate::launcher::open_shortcut(&pin.id).map_err(std::io::Error::other);
        }
        let Some(app) = self.app else { return Ok(()) };
        let mut cmd = crate::session_proxy::command(app);
        match self.key.as_ref() {
            "trash" => {
                cmd.arg("--trash");
            }
            "downloads" => {
                let dir = downloads();
                std::fs::create_dir_all(&dir)?;
                cmd.arg(dir);
            }
            _ => {}
        }
        let mut child = cmd.spawn()?;
        std::thread::spawn(move || child.wait());
        Ok(())
    }
    fn empty_trash(&self) -> std::io::Result<()> {
        let mut child = crate::session_proxy::command("vetrune-files")
            .arg("--empty-trash")
            .spawn()?;
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(())
    }
    fn icon(&self, p: &Painter, r: Rect, full: bool) {
        if let Some(pin) = self.pin {
            crate::launcher::draw_icon(p, r, &pin.icon, &pin.name);
            return;
        }
        if self.app.is_none() {
            let id = self.key.to_ascii_lowercase();
            if appicons::installed(p, r, &id) {
                return;
            }
            if class_matches(&id, crate::gallery::ID) {
                appicons::draw(p, r, "ui-gallery");
            } else if id == "vetrune-install" {
                appicons::draw(p, r, "store");
            } else if id.contains("vetrune-print") {
                appicons::draw(p, r, "print");
            } else if id.contains("monitor") {
                appicons::draw(p, r, "monitor");
            } else if id.contains("foot") || id.contains("term") {
                appicons::draw(p, r, "terminal");
            } else if id.contains("thunar") || id.contains("pcmanfm") {
                appicons::draw(p, r, "files");
            } else {
                let plate = r.shrink(r.width() * 0.1);
                p.rect_filled(plate, plate.width() * 0.24, crate::theme::accent());
                p.rect_stroke(
                    plate,
                    plate.width() * 0.24,
                    Stroke::new(1_f32, Color32::from_white_alpha(126)),
                    StrokeKind::Inside,
                );
                p.text(
                    r.center(),
                    Align2::CENTER_CENTER,
                    self.label
                        .chars()
                        .next()
                        .unwrap_or('?')
                        .to_uppercase()
                        .to_string(),
                    FontId::proportional(r.width() * 0.44),
                    Color32::WHITE,
                );
            }
            return;
        }
        match self.key.as_ref() {
            "trash" => appicons::trash(p, r, full),
            "applications" => appicons::launcher(p, r),
            key => appicons::draw(p, r, key),
        }
    }
    fn menu(&self, ui: &mut Ui, err: &mut String, trash_count: usize) {
        ui.set_min_width(150.);
        if let Some(pin) = self.pin {
            if ui.button(tr("Remove from Dock")).clicked() {
                if let Err(e) = Location::Dock.set(&pin.id, false) {
                    *err = e.to_string();
                }
                ui.close();
            }
            ui.separator();
        }
        if self.app.is_some()
            && !matches!(
                self.key.as_ref(),
                "applications" | "calendar" | "notes" | "mail"
            )
            && ui.button(tr("New window")).clicked()
        {
            if let Err(e) = self.launch() {
                *err = e.to_string();
            }
            ui.close();
        }
        if self.key == "trash" {
            ui.separator();
            if ui
                .add_enabled(
                    trash_count > 0,
                    Button::new(
                        RichText::new(tr("Empty Trash…")).color(Color32::from_rgb(184, 43, 38)),
                    ),
                )
                .clicked()
            {
                if let Err(error) = self.empty_trash() {
                    *err = error.to_string();
                }
                ui.close();
            }
        }
        if self.key != "applications"
            && windows::wayland()
            && let Some(w) = self.windows.iter().find(|w| !w.minimized)
        {
            if ui.button(tr("Minimize")).clicked() {
                windows::minimize(&w.id);
                ui.close();
            }
            if ui.button(tr("Zoom / Restore")).clicked() {
                windows::zoom(&w.id);
                ui.close();
            }
        }
        for w in &self.windows {
            ui.separator();
            ui.horizontal(|ui| {
                if ui.button(w.caption()).clicked() {
                    windows::activate(&w.id);
                    ui.close();
                }
                if ui.button("×").on_hover_text(tr("Close window")).clicked() {
                    windows::close(&w.id);
                    ui.close();
                }
            });
        }
        ui.separator();
        if ui.button(tr("panels.settings")).clicked() {
            match crate::session_proxy::command("vetrune-settings")
                .arg("--dock")
                .spawn()
            {
                Ok(mut child) => {
                    std::thread::spawn(move || child.wait());
                }
                Err(e) => *err = e.to_string(),
            }
            ui.close();
        }
    }
}

impl Dock {
    // A deferred viewport has its own Wayland buffer and repaint schedule.
    // Menus stay on the main shell surface so they can extend over other windows.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        texture: &TextureHandle,
        cfg: &Config,
        clients: &[WindowInfo],
        trash: usize,
        refresh: bool,
        windows_changed: bool,
        err: &mut String,
    ) {
        let ctx = ui.ctx();
        let id = ViewportId::from_hash_of("vetrune-dock");
        let mut shelf = self.layer.lock().unwrap();
        if refresh {
            shelf.refresh();
        }
        if ctx.embed_viewports() || std::env::var_os("VETRUNE_DOCK_SURFACE").is_none() {
            shelf.draw(ui, texture, cfg, clients, trash, err, None);
            return;
        }
        if !shelf.pending_error.is_empty() {
            *err = std::mem::take(&mut shelf.pending_error);
        }
        if let Some((key, position)) = shelf.menu.clone() {
            let mut open = true;
            if let Some(item) = items(clients, &shelf.pinned)
                .iter()
                .find(|item| item.key == key)
            {
                Popup::new(
                    Id::new("shelf-context"),
                    ctx.clone(),
                    position,
                    ui.layer_id(),
                )
                .kind(PopupKind::Menu)
                .align(RectAlign::TOP)
                .layout(Layout::top_down_justified(Align::Min))
                .open_bool(&mut open)
                .show(|ui| item.menu(ui, err, trash));
            } else {
                open = false;
            }
            if !open {
                shelf.menu = None;
                ctx.request_repaint_of(id);
            }
        }
        let screen = ui.max_rect().size();
        let count = items(clients, &shelf.pinned).len();
        let width = (count as f32 * MAX_PITCH + 320.).min(screen.x);
        // Leave space above the largest magnified icon for launch bounce,
        // one line of text, the arrow and the shadow, all in egui points.
        let height = (MAX_PITCH * 1.60 + 104.).ceil();
        drop(shelf);
        let layer = self.layer.clone();
        let (texture, cfg, clients) = (texture.clone(), cfg.clone(), clients.to_vec());
        ctx.show_viewport_deferred(
            id,
            ViewportBuilder::default()
                .with_app_id("vetrune-dock")
                .with_title("Vetrune Dock")
                .with_inner_size([width, height])
                .with_transparent(true)
                .with_decorations(false)
                .with_active(false)
                .with_resizable(false),
            move |ctx, _| {
                CentralPanel::default().frame(Frame::NONE).show(ctx, |ui| {
                    let mut shelf = layer.lock().unwrap();
                    let size = ui.max_rect().size();
                    let origin = vec2((screen.x - size.x) / 2., screen.y - size.y);
                    let mut error = String::new();
                    shelf.draw(
                        ui,
                        &texture,
                        &cfg,
                        &clients,
                        trash,
                        &mut error,
                        Some(origin),
                    );
                    if !error.is_empty() {
                        shelf.pending_error = error;
                        ctx.request_repaint_of(ViewportId::ROOT);
                    }
                });
            },
        );
        if refresh || windows_changed {
            ctx.request_repaint_of(id);
        }
    }
}

impl Visibility {
    // Sleep until the pointer returns or the hide deadline expires. In
    // particular, an invisible shelf must not keep the viewport animating.
    fn update(&mut self, ctx: &Context, cfg: &Config, over: bool, speed: f32) -> f32 {
        let options = &cfg.panels;
        if !options.auto_hide || over || Popup::is_any_open(ctx) {
            self.away_since = None;
            self.hidden = false;
        } else if !self.hidden {
            let elapsed = self.away_since.get_or_insert_with(Instant::now).elapsed();
            let delay = Duration::from_millis(options.hide_delay_ms.into());
            if elapsed >= delay {
                self.hidden = true;
            } else {
                ctx.request_repaint_after(delay - elapsed);
            }
        }
        let duration = if options.animations { 0.20 / speed } else { 0. };
        ctx.animate_bool_with_time_and_easing(
            Id::new("dock-visible"),
            !self.hidden,
            duration,
            emath::easing::quadratic_out,
        )
    }
}

impl Shelf {
    fn set_tooltip_rows(&mut self, rows: u16) {
        if self.tooltip_rows != rows {
            windows::dock_tooltip(rows);
            self.tooltip_rows = rows;
        }
    }

    fn refresh(&mut self) {
        self.pinned = Location::Dock
            .load()
            .into_iter()
            .filter(|pin| !fixed(&pin.id))
            .collect();
    }
    fn draw(
        &mut self,
        ui: &mut Ui,
        texture: &TextureHandle,
        cfg: &Config,
        clients: &[WindowInfo],
        trash: usize,
        err: &mut String,
        origin: Option<Vec2>,
    ) {
        let r = ui.max_rect();

        let pointer = ui.ctx().pointer_hover_pos();
        let items = items(clients, &self.pinned);
        let extra = items.iter().filter(|it| it.divider).count() as f32 * DIVIDER;
        let pitch = f32::from(cfg.panels.dock_size)
            .min((r.width() - extra - 144.) / items.len().max(1) as f32)
            .max(1.);
        let height = pitch.clamp(40., MAX_PITCH) + 14.;
        let mut center = pos2(r.center().x, r.bottom() - height * 0.5 - 10.);
        let base = pitch * items.len() as f32 + extra + 22.;
        let options = &cfg.panels;
        let speed = f32::from(options.animation_speed) / 100.;
        let scale = ui.ctx().pixels_per_point();
        let resting = Rect::from_center_size(center, vec2(base, height));
        let trigger = Rect::from_min_max(
            pos2(resting.left(), r.bottom() - 3.),
            pos2(resting.right(), r.bottom()),
        );
        let active = Rect::from_min_max(
            resting.min - vec2(48., 36.),
            pos2(resting.right() + 48., r.bottom()),
        )
        .intersect(r);
        let touch = if self.visibility.hidden {
            trigger
        } else {
            active
        };
        let over = self.menu.is_some() || pointer.is_some_and(|pt| touch.contains(pt));
        let visible = self.visibility.update(ui.ctx(), cfg, over, speed);
        let hidden = self.visibility.hidden;
        // Keep input stable during the wave. Give the rest of a maximized
        // window its pointer events back as soon as the Dock starts leaving.
        let input = if !options.auto_hide {
            resting
        } else if hidden {
            trigger
        } else {
            active
        };
        let bounds = (
            input.translate(origin.unwrap_or_default()),
            scale,
            reserve(cfg),
        );
        if self.dock_bounds != Some(bounds) {
            self.dock_bounds = Some(bounds);
            windows::dock_bounds(bounds.0, scale, bounds.2);
        }
        let bounce = options.animations && options.bounce;
        if !bounce
            || hidden
            || self
                .bounce
                .is_some_and(|(_, t)| t.elapsed().as_secs_f32() * speed >= 0.66)
        {
            self.bounce = None;
        }
        if visible <= 0. {
            self.set_tooltip_rows(0);
            return;
        }
        center.y += (1. - visible) * (height + 34.);
        let mut ref_x = center.x - base * 0.5 + 11. + pitch * 0.5;
        let mut width = base;
        let mut spans = Vec::with_capacity(items.len());
        for item in &items {
            if item.divider {
                ref_x += DIVIDER;
            }
            let id = Id::new(("dock", item.app, item.key.as_ref()));
            let target = pointer
                .filter(|pt| cfg.magnify && (pt.x - center.x).abs() < base * 0.5 + 23.)
                .map_or(0., |pt| {
                    let d = (pt.x - ref_x) / pitch;
                    (-d * d * 0.83).exp() * ((pt.y - center.y + 88.) / 53.).clamp(0., 1.)
                });
            let wave = if options.animations {
                ui.ctx()
                    .animate_value_with_time(id.with("wave"), target, 0.12 / speed)
            } else {
                target
            };
            let grow = wave * pitch * f32::from(options.magnification) / 100.;
            spans.push((id, pitch + grow, grow));
            width += grow;
            ref_x += pitch;
        }
        let dock = Rect::from_center_size(center, vec2(width, height));
        let p = ui.painter().clone();
        let background = options.dock_background(&p);
        if background.opacity() > 0. {
            material::dock(&background, dock, texture, cfg.classic, pointer);
        }
        let mut left = dock.left() + 11.;
        let mut tooltip = None;
        let mut top = dock.top();
        for (it, (id, span, grow)) in items.iter().zip(spans) {
            if it.divider {
                let x = (left + DIVIDER * 0.5).round() + 0.5;
                for (offset, color) in [
                    (0., Color32::from_black_alpha(80)),
                    (1., Color32::from_white_alpha(72)),
                ] {
                    background.line_segment(
                        [
                            pos2(x + offset, center.y - (height - 30.) * 0.5),
                            pos2(x + offset, center.y + (height - 30.) * 0.5),
                        ],
                        Stroke::new(1_f32, color),
                    );
                }
                left += DIVIDER;
            }
            let x = left + span * 0.5;
            let bounds = Rect::from_min_max(
                pos2(left, dock.top() - grow),
                pos2(left + span, dock.bottom()),
            );
            left += span;
            if hidden {
                it.icon(
                    &p,
                    Rect::from_center_size(
                        pos2(x, center.y - 2. - grow * 0.53),
                        Vec2::splat(span * 1.02),
                    ),
                    trash > 0,
                );
                continue;
            }
            let hit = ui.interact(bounds, id, Sense::click());
            hit.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), &it.label));
            if hit.has_focus() {
                p.rect_stroke(
                    bounds,
                    12,
                    Stroke::new(2_f32, crate::theme::accent()),
                    StrokeKind::Inside,
                );
            }
            // Toggle on press so losing focus cannot close the panel and reopen it on release.
            let clicked = if it.key == "applications" {
                let (pressed, released) =
                    ui.input(|i| (i.pointer.primary_pressed(), i.pointer.primary_released()));
                (hit.is_pointer_button_down_on() && pressed)
                    || (hit.clicked() && (!released || pressed))
            } else {
                hit.clicked()
            };
            if clicked {
                if let Some(w) = it
                    .windows
                    .iter()
                    .find(|w| !w.minimized)
                    .or_else(|| it.windows.first())
                {
                    if it.key == "applications" && !w.minimized {
                        windows::close(&w.id);
                    } else {
                        windows::activate(&w.id);
                    }
                } else {
                    if bounce && it.key != "applications" {
                        self.bounce = Some((id, Instant::now()));
                    }
                    if let Err(e) = it.launch() {
                        *err = e.to_string();
                    }
                }
            }
            let mut lift = 0.;
            if let Some((key, time)) = self.bounce
                && key == id
            {
                let t = time.elapsed().as_secs_f32() * speed;
                lift = (t * 10.).sin().abs() * (-4. * t).exp() * 35.;
                ui.ctx().request_repaint();
            }
            let press = ui.ctx().animate_bool_with_time(
                id.with("press"),
                hit.is_pointer_button_down_on(),
                if options.animations { 0.10 / speed } else { 0. },
            );
            let size = span * (1.02 - press * 0.055);
            let icon = Rect::from_center_size(
                pos2(x, center.y - 2. - grow * 0.53 - lift + press * 1.5),
                Vec2::splat(size),
            );
            top = top.min(icon.top());
            it.icon(&p, icon, trash > 0);
            if hit.is_pointer_button_down_on() {
                p.rect_filled(
                    icon.shrink(size * 0.1),
                    size * 0.19,
                    Color32::from_black_alpha(52),
                );
            }
            if options.indicators
                && !it.windows.is_empty()
                && !matches!(it.key.as_ref(), "applications" | "trash")
            {
                let dot = pos2(x, dock.bottom() - 7.);
                p.circle_filled(dot, 2.6, Color32::from_black_alpha(42));
                p.circle_filled(
                    dot,
                    2.25,
                    if cfg.classic {
                        Color32::from_gray(40)
                    } else {
                        Color32::from_white_alpha(235)
                    },
                );
            }
            if options.tooltips
                && hit.hovered()
                && !hit.context_menu_opened()
                && self.menu.is_none()
            {
                let label = if it.key == "trash" {
                    format!("{} · {trash}", it.label)
                } else {
                    it.label.clone()
                };
                tooltip = Some((label, x));
            }
            if let Some(offset) = origin {
                if hit.secondary_clicked() {
                    self.menu = Some((
                        it.key.to_string(),
                        icon.center_top() + offset - vec2(0., 8.),
                    ));
                    ui.ctx().request_repaint_of(ViewportId::ROOT);
                }
            } else {
                hit.context_menu(|ui| it.menu(ui, err, trash));
            }
        }
        // Leave a transparent gap below the arrow, even during the launch bounce.
        // Only rows above this gap are composited over other windows.
        let mut rows = 0;
        if let Some((label, x)) = tooltip.filter(|_| self.menu.is_none()) {
            let max_width = (r.width() - 2. * 10.).min(TOOLTIP_MAX_WIDTH);
            let mut job = text::LayoutJob::simple_singleline(
                label.replace(['\n', '\r'], " "),
                FontId::proportional(13.),
                Color32::from_gray(28),
            );
            job.wrap = text::TextWrapping::truncate_at_width((max_width - 23.).max(1.));
            let layout = p.layout_job(job);
            let size = layout.size() + vec2(23., 12.);
            let half = (size.x * 0.5 + 10.).min(r.width() * 0.5);
            let x = x.clamp(r.left() + half, r.right() - half);
            let tip_top = (top - size.y - 10.).max(r.top() + 5.);
            let tip = Rect::from_min_size(pos2(x - size.x * 0.5, tip_top), size);
            let fill = Color32::from_rgba_unmultiplied(249, 250, 254, 243);
            p.add(
                Shadow {
                    offset: [0, 4],
                    blur: 15,
                    spread: 0,
                    color: Color32::from_black_alpha(52),
                }
                .as_shape(tip, CornerRadius::same(10)),
            );
            p.rect_filled(tip, 10, fill);
            p.add(Shape::convex_polygon(
                vec![
                    tip.center_bottom() - vec2(6., 0.),
                    tip.center_bottom() + vec2(6., 0.),
                    tip.center_bottom() + vec2(0., 6.),
                ],
                fill,
                Stroke::NONE,
            ));
            p.galley(tip.min + vec2(11.5, 6.), layout, Color32::BLACK);

            rows = ((top - r.top() - 2.) * ui.ctx().pixels_per_point()).round() as u16;
        }
        if origin.is_some() {
            self.set_tooltip_rows(rows);
        }
    }
}
