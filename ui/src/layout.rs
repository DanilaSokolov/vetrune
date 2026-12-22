//! Layout in logical points. The caller owns selection and scrollable data.
use egui::{Rect, ScrollArea, Ui, UiBuilder, vec2};
use std::hash::Hash;

/// Compare against the width of this panel, after zoom and outer margins.
pub fn compact(ui: &Ui, min_width: f32) -> bool {
    ui.available_width() < min_width
}

/// Reserve a left pane only when the remaining content fits. When the pane
/// collapses, offer its actions in a menu or a separate navigation view.
pub fn split_panes(ui: &Ui, sidebar: f32, gap: f32, min_content: f32) -> (Option<Rect>, Rect) {
    let mut body = ui.available_rect_before_wrap();
    if compact(ui, sidebar + gap + min_content) {
        return (None, body);
    }
    let side = Rect::from_min_size(body.min, vec2(sidebar, body.height()));
    body.min.x = side.right() + gap;
    (Some(side), body)
}

/// Render the visible range of a fixed-height vertical list. Include any
/// desired padding in `row_height`. Each row has a stable UI id for its index
/// and is clipped independently, so a long label cannot cover the next row.
/// Use a distinct id for each list or filter whose scroll offset should persist.
pub fn virtual_list(
    ui: &mut Ui,
    id: impl Hash,
    row_height: f32,
    count: usize,
    mut row: impl FnMut(&mut Ui, usize, Rect),
) {
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 0.;
        ScrollArea::vertical()
            .id_salt(id)
            .auto_shrink([false, false])
            .min_scrolled_height(0.)
            .show_rows(ui, row_height, count, |ui, range| {
                for index in range {
                    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), row_height));
                    let mut child = ui.new_child(UiBuilder::new().id_salt(index).max_rect(rect));
                    child.shrink_clip_rect(rect);
                    row(&mut child, index, rect);
                }
            });
    });
}
