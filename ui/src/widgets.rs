use crate::{Palette, glyph, rgb};
use egui::*;

/// A text action. Keep icon buttons, menu entries and segmented controls compact.
#[must_use = "Add the action with ui.add or ui.add_enabled"]
pub struct ActionButton {
    text: RichText,
    fill: Option<Color32>,
    minimum: Vec2,
}

/// A secondary action using the current egui interaction colors.
pub fn action(text: impl Into<RichText>) -> ActionButton {
    ActionButton {
        text: text.into(),
        fill: None,
        minimum: Vec2::ZERO,
    }
}

impl ActionButton {
    /// Minimum footprint in logical points before any local font enlargement.
    pub const MIN_SIZE: Vec2 = vec2(86., 32.);

    /// Relative enlargement for controls sharing a row with action buttons.
    /// The display scale is already included in egui's logical points.
    pub fn scale(ui: &Ui) -> f32 {
        (TextStyle::Button.resolve(ui.style()).size
            / TextStyle::Button.resolve(&ui.ctx().style()).size)
            .max(1.)
    }

    /// Reserve more space for a call to action or a fixed-width column.
    pub fn min_size(mut self, size: Vec2) -> Self {
        self.minimum = size;
        self
    }

    fn filled(mut self, color: Color32) -> Self {
        self.fill = Some(color);
        self
    }
}

impl Widget for ActionButton {
    fn ui(self, ui: &mut Ui) -> Response {
        let scale = Self::scale(ui);
        let minimum = self.minimum.max(Self::MIN_SIZE * scale);
        let padding = vec2(12., 7.) * scale;
        // Measure once before allocating the row so a wrapped toolbar moves
        // the complete button to the next line. Reuse the galley for painting.
        // Only elide labels wider than an entire row (e.g. notification
        // actions supplied by external programs), not the remaining space.
        let row_width = ui.max_rect().width().max(minimum.x);
        let text = WidgetText::from(self.text).into_galley(
            ui,
            Some(TextWrapMode::Truncate),
            row_width - 2. * padding.x,
            TextStyle::Button,
        );
        let full_label = text.elided.then(|| text.text().to_owned());
        let size = minimum.max(text.size() + 2. * padding);
        let mut button = Button::new(WidgetText::Galley(text))
            .wrap_mode(TextWrapMode::Extend)
            .corner_radius(12. * scale);
        if let Some(fill) = self.fill {
            button = button.fill(fill).stroke(Stroke::NONE);
        }
        // add_sized centers both axes even in left-aligned or right-to-left
        // layouts, retaining egui's native focus, access and disabled behavior.
        let response = ui.add_sized(size, button);
        if let Some(label) = full_label {
            response.on_hover_text(label)
        } else {
            response
        }
    }
}

impl Palette {
    fn primary_text(self, text: impl Into<RichText>) -> RichText {
        let ink = if self.accent.intensity() > 0.66 {
            rgb(0x152238)
        } else {
            Color32::WHITE
        };
        text.into().color(ink)
    }

    pub fn primary_action(self, text: impl Into<RichText>) -> ActionButton {
        action(self.primary_text(text)).filled(self.accent)
    }

    pub fn destructive_action(self, text: impl Into<RichText>) -> ActionButton {
        action(text.into().color(Color32::WHITE)).filled(rgb(0xbf3433))
    }

    /// A native egui button that can be sized and enabled by its caller.
    pub fn primary(self, text: impl Into<RichText>) -> Button<'static> {
        Button::new(self.primary_text(text))
            .fill(self.accent)
            .stroke(Stroke::NONE)
            .corner_radius(12)
    }

    /// Secondary actions follow the host's light or dark interaction colors.
    pub fn secondary(self, text: impl Into<RichText>) -> Button<'static> {
        Button::new(text.into()).corner_radius(12)
    }

    /// Reserved for an explicitly confirmed destructive action.
    pub fn destructive(self, text: impl Into<RichText>) -> Button<'static> {
        Button::new(text.into().color(Color32::WHITE))
            .fill(rgb(0xbf3433))
            .stroke(Stroke::NONE)
            .corner_radius(12)
    }

    /// A full-width settings row. Clicking anywhere toggles its value.
    /// The scale is relative to egui logical points.
    pub fn toggle(self, ui: &mut Ui, scale: f32, label: &str, value: &mut bool) -> Response {
        let (r, mut h) =
            ui.allocate_exact_size(vec2(ui.available_width(), 35. * scale), Sense::click());
        if h.clicked() {
            *value = !*value;
            h.mark_changed();
        }
        h.widget_info(|| {
            WidgetInfo::selected(WidgetType::Checkbox, ui.is_enabled(), *value, label)
        });
        let p = ui.painter();
        p.with_clip_rect(Rect::from_min_max(r.min, r.max - vec2(45. * scale, 0.)))
            .text(
                r.left_center(),
                Align2::LEFT_CENTER,
                label,
                FontId::proportional(14. * scale),
                ui.visuals().text_color(),
            );
        let c = r.right_center() - vec2(19., 0.) * scale;
        p.rect_filled(
            Rect::from_center_size(c, vec2(37., 22.) * scale),
            11. * scale,
            if *value {
                self.accent
            } else {
                Color32::from_gray(188)
            },
        );
        p.circle_filled(
            c + vec2(if *value { 7.5 } else { -7.5 }, 0.) * scale,
            9. * scale,
            Color32::WHITE,
        );
        if h.has_focus() {
            p.rect_stroke(r, 6, Stroke::new(1.0_f32, self.accent), StrokeKind::Inside);
        }
        h
    }

    /// Allocate a button in a horizontal toolbar.
    pub fn icon_button(self, ui: &mut Ui, key: &str, label: &str, selected: bool) -> Response {
        let (rect, hit) = ui.allocate_exact_size(vec2(31., 30.), Sense::click());
        self.paint_icon(ui, rect, hit, key, label, selected)
    }

    /// Place a button at a fixed center using an application-supplied identifier.
    pub fn icon_button_at(
        self,
        ui: &mut Ui,
        id: Id,
        center: Pos2,
        key: &str,
        label: &str,
        selected: bool,
    ) -> Response {
        let rect = Rect::from_center_size(center, Vec2::splat(31.));
        let hit = ui.interact(rect, id, Sense::click());
        self.paint_icon(ui, rect, hit, key, label, selected)
    }

    fn paint_icon(
        self,
        ui: &Ui,
        rect: Rect,
        hit: Response,
        key: &str,
        label: &str,
        selected: bool,
    ) -> Response {
        hit.widget_info(|| {
            WidgetInfo::selected(WidgetType::Button, ui.is_enabled(), selected, label)
        });
        if selected || hit.hovered() || hit.has_focus() {
            ui.painter().rect_filled(
                rect,
                15,
                Color32::from_black_alpha(if selected { 20 } else { 10 }),
            );
        }
        glyph::draw(
            ui.painter(),
            rect.center(),
            17.,
            key,
            if selected { self.accent } else { rgb(0x25272e) },
        );
        hit.on_hover_text(label)
    }
}
