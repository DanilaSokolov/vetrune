//! Client-side decorations for windows created without native decorations.
use crate::window_style as style;
pub use crate::window_style::{ButtonColors, DEFAULT_BUTTONS};
use egui::*;

/// Space to reserve at each edge when using [`resize_handles`].
pub const RESIZE_EDGE: f32 = 9.0;
const RESIZE_CORNER: f32 = 14.0;
// Keep a narrow grip above the draggable toolbar, including at HiDPI scales.
const RESIZE_TOP: f32 = 5.0;
const HEADER_HEIGHT: f32 = 46.0;

fn toggle_maximized(ctx: &Context) -> ViewportCommand {
    ViewportCommand::Maximized(!ctx.input(|i| i.viewport().maximized.unwrap_or(false)))
}

/// Attach window movement to an existing title or label response.
/// Use `Sense::click_and_drag()` to enable double-click maximization too.
pub fn title_bar(response: &Response) {
    if response.drag_started_by(PointerButton::Primary) {
        response.ctx.send_viewport_cmd(ViewportCommand::StartDrag);
    }
    if response.double_clicked() {
        response
            .ctx
            .send_viewport_cmd(toggle_maximized(&response.ctx));
    }
}

/// Register a drag-only area in a custom title bar. Keep buttons outside the area.
pub fn drag_area(ui: &Ui, rect: Rect, id: Id) {
    title_bar(&ui.interact(rect, id, Sense::drag()));
}

/// Draw close, minimize and maximize buttons, starting at the given center.
pub fn controls(ui: &mut Ui, first: Pos2) {
    controls_with_labels(ui, first, ["Close", "Minimize", "Maximize", "Restore"]);
}

/// Supply translated labels for close, minimize, maximize and restore, in that order.
pub fn controls_with_labels(ui: &mut Ui, first: Pos2, labels: [&str; 4]) {
    controls_with_colors(ui, first, labels, DEFAULT_BUTTONS);
}

/// Apply the active theme's independent close, minimize and maximize colors.
pub fn controls_with_colors(ui: &mut Ui, first: Pos2, labels: [&str; 4], colors: ButtonColors) {
    let maximized = ui.ctx().input(|i| i.viewport().maximized.unwrap_or(false));
    let focused = ui.ctx().input(|i| i.focused);
    for (i, color) in colors.into_iter().enumerate() {
        let c = first + vec2(i as f32 * 20., 0.);
        let hit = ui.interact(
            Rect::from_center_size(c, Vec2::splat(18.)),
            ui.id().with(("window-control", i)),
            Sense::click(),
        );
        let label = labels[if i == 2 && maximized { 3 } else { i }];
        hit.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), label));
        let p = ui.painter();
        let (fill, ink) = style::colors(color, focused, hit.hovered() || hit.has_focus());
        let color = |[r, g, b]: [u8; 3]| Color32::from_rgb(r, g, b);
        let rect = Rect::from_center_size(c, Vec2::splat(style::SIDE));
        if hit.has_focus() {
            p.rect_stroke(
                rect.expand(1.5),
                6,
                Stroke::new(1.5_f32, ui.visuals().hyperlink_color),
                StrokeKind::Outside,
            );
        }
        let fill = color(fill);
        p.rect_filled(
            rect,
            style::RADIUS,
            if hit.is_pointer_button_down_on() {
                fill.lerp_to_gamma(Color32::BLACK, 0.15)
            } else {
                fill
            },
        );
        p.rect_stroke(
            rect,
            style::RADIUS,
            Stroke::new(0.7_f32, Color32::from_black_alpha(28)),
            StrokeKind::Inside,
        );
        paint_symbol(p, c, i, maximized, color(ink));
        if hit.clicked() {
            ui.ctx().send_viewport_cmd(match i {
                0 => ViewportCommand::Close,
                1 => ViewportCommand::Minimized(true),
                _ => toggle_maximized(ui.ctx()),
            });
        }
    }
}

fn paint_symbol(p: &Painter, c: Pos2, index: usize, maximized: bool, ink: Color32) {
    for &(a, b) in style::glyph(index, maximized) {
        p.line_segment(
            [c + Vec2::from(a), c + Vec2::from(b)],
            Stroke::new(style::STROKE, ink),
        );
    }
}

/// Edit each button with the same symbol and contrast as the title bar.
pub fn edit_button_colors(ui: &mut Ui, colors: &mut ButtonColors, labels: [&str; 3]) -> bool {
    let mut changed = false;
    for (i, (color, label)) in colors.iter_mut().zip(labels).enumerate() {
        ui.push_id(("window-color", i), |ui| {
            ui.spacing_mut().interact_size = vec2(36., 24.);
            let response = ui.color_edit_button_srgb(color);
            let (_, [r, g, b]) = style::colors(*color, true, false);
            paint_symbol(
                ui.painter(),
                response.rect.center(),
                i,
                false,
                Color32::from_rgb(r, g, b),
            );
            response
                .widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), label));
            changed |= response.on_hover_text(label).changed();
        });
    }
    changed
}

/// Resize an undecorated root window and let unused toolbar space move it.
/// Returns whether the pointer is over a resize handle.
pub fn resizable_frame(ui: &Ui) -> bool {
    let ctx = ui.ctx();
    let fixed = ctx.input(|i| {
        let v = i.viewport();
        v.maximized == Some(true) || v.fullscreen == Some(true)
    });
    if fixed || ctx.memory(|m| m.top_modal_layer().is_some()) {
        return false;
    }

    let outer = ctx.screen_rect();
    let resizing = resize_handles(ui, outer, false);
    // egui hit-tests the previous frame before layout. Keep controls, text
    // fields and existing title widgets in charge of their own presses.
    if !resizing
        && ctx.input(|i| i.pointer.primary_pressed() && i.pointer.primary_down())
        && !ctx.is_using_pointer()
    {
        let header = Rect::from_min_max(
            outer.min + vec2(RESIZE_CORNER, RESIZE_TOP),
            outer.right_top() + vec2(-RESIZE_CORNER, HEADER_HEIGHT),
        );
        if ui.rect_contains_pointer(header) {
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        }
    }
    resizing
}

/// Install eight resize regions and report whether the pointer is over one.
/// Disable these while maximized or while a modal dialog owns the input.
pub fn resize_handles(ui: &egui::Ui, outer: Rect, disabled: bool) -> bool {
    if disabled {
        return false;
    }

    let left = outer.left();
    let right = outer.right();
    let top = outer.top();
    let bottom = outer.bottom();
    let c = RESIZE_CORNER;
    let e = RESIZE_EDGE;
    let zones = [
        (
            Rect::from_min_max(pos2(left, top), pos2(left + c, top + c)),
            ResizeDirection::NorthWest,
            "nw",
            egui::CursorIcon::ResizeNorthWest,
        ),
        (
            Rect::from_min_max(pos2(right - c, top), pos2(right, top + c)),
            ResizeDirection::NorthEast,
            "ne",
            egui::CursorIcon::ResizeNorthEast,
        ),
        (
            Rect::from_min_max(pos2(left, bottom - c), pos2(left + c, bottom)),
            ResizeDirection::SouthWest,
            "sw",
            egui::CursorIcon::ResizeSouthWest,
        ),
        (
            Rect::from_min_max(pos2(right - c, bottom - c), pos2(right, bottom)),
            ResizeDirection::SouthEast,
            "se",
            egui::CursorIcon::ResizeSouthEast,
        ),
        (
            Rect::from_min_max(pos2(left + c, top), pos2(right - c, top + RESIZE_TOP)),
            ResizeDirection::North,
            "n",
            egui::CursorIcon::ResizeNorth,
        ),
        (
            Rect::from_min_max(pos2(left + c, bottom - e), pos2(right - c, bottom)),
            ResizeDirection::South,
            "s",
            egui::CursorIcon::ResizeSouth,
        ),
        (
            Rect::from_min_max(pos2(left, top + c), pos2(left + e, bottom - c)),
            ResizeDirection::West,
            "w",
            egui::CursorIcon::ResizeWest,
        ),
        (
            Rect::from_min_max(pos2(right - e, top + c), pos2(right, bottom - c)),
            ResizeDirection::East,
            "e",
            egui::CursorIcon::ResizeEast,
        ),
    ];

    let mut hovered = false;
    for (rect, direction, name, cursor) in zones {
        let hit = ui.interact(
            rect,
            ui.id().with(("vetrune-resize", name)),
            Sense::click_and_drag(),
        );
        if hit.hovered() {
            hovered = true;
            ui.ctx().set_cursor_icon(cursor);
        }
        // Wayland requires the serial from the original button press.
        if hit.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_pressed()) {
            ui.ctx()
                .send_viewport_cmd(ViewportCommand::BeginResize(direction));
        }
    }
    hovered
}
