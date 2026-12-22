//! Client-side decorations for windows created without native decorations.
use egui::*;

/// Space to reserve at each edge when using [`resize_handles`].
pub const RESIZE_EDGE: f32 = 9.0;
const RESIZE_CORNER: f32 = 14.0;

fn toggle_maximized(ctx: &Context) -> ViewportCommand {
    ViewportCommand::Maximized(!ctx.input(|i| i.viewport().maximized.unwrap_or(false)))
}

/// Attach window movement to an existing title or label response.
/// Use `Sense::click_and_drag()` to enable double-click maximization too.
pub fn title_bar(response: &Response) {
    if response.drag_started() {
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
    let maximized = ui.ctx().input(|i| i.viewport().maximized.unwrap_or(false));
    let area = Rect::from_center_size(first + vec2(20., 0.), vec2(60., 22.));
    let hover = ui.rect_contains_pointer(area);
    let focused = ui.ctx().input(|i| i.focused);
    for (i, color) in [0xff5f57, 0xffbd2e, 0x28c840].into_iter().enumerate() {
        let c = first + vec2(i as f32 * 20., 0.);
        let hit = ui.interact(
            Rect::from_center_size(c, Vec2::splat(18.)),
            ui.id().with(("traffic", i)),
            Sense::click(),
        );
        let label = labels[if i == 2 && maximized { 3 } else { i }];
        hit.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), label));
        let p = ui.painter();
        if hit.has_focus() {
            p.circle_stroke(c, 8.5, Stroke::new(1.5_f32, ui.visuals().hyperlink_color));
        }
        let color = if focused || hover {
            crate::rgb(color)
        } else {
            Color32::from_black_alpha(44)
        };
        p.circle_filled(
            c,
            6.6,
            if hit.is_pointer_button_down_on() {
                color.gamma_multiply(0.75)
            } else {
                color
            },
        );
        p.circle_stroke(c, 6.35, Stroke::new(0.7_f32, Color32::from_black_alpha(38)));
        if hover || hit.has_focus() {
            let ink = Color32::from_black_alpha(142);
            let line = Stroke::new(1.2_f32, ink);
            if i == 0 {
                for d in [-1., 1.] {
                    let v = vec2(2.6, 2.6 * d);
                    p.line_segment([c - v, c + v], line);
                }
            } else if i == 1 {
                p.line_segment([c - vec2(3.5, 0.), c + vec2(3.5, 0.)], line);
            } else {
                for f in [-1., 1.] {
                    p.add(Shape::convex_polygon(
                        vec![
                            c + vec2(3., 3.) * f,
                            c + vec2(-1.5, 3.) * f,
                            c + vec2(3., -1.5) * f,
                        ],
                        ink,
                        Stroke::NONE,
                    ));
                }
            }
        }
        if hit.clicked() {
            ui.ctx().send_viewport_cmd(match i {
                0 => ViewportCommand::Close,
                1 => ViewportCommand::Minimized(true),
                _ => toggle_maximized(ui.ctx()),
            });
        }
    }
}

/// Install eight resize regions and report whether the pointer is over one.
/// Disable these while maximized or while a modal dialog owns the input.
pub fn resize_handles(ui: &mut egui::Ui, outer: Rect, disabled: bool) -> bool {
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
            Rect::from_min_max(pos2(left + c, top), pos2(right - c, top + e)),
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
