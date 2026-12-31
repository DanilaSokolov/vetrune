//! Vetrune components for egui. Applications own their state, fonts and translations.
//! Use [`Palette::apply`] when the theme changes, then pass translated labels
//! to widgets in the normal egui update loop.

pub use egui;
use egui::{Color32, Context, CornerRadius, FontDefinitions, FontFamily, Stroke, Visuals};

pub mod frames;
pub mod glyph;
pub mod layout;
mod widgets;
pub use widgets::{ActionButton, action};
pub mod window;
mod window_style;

/// Convert a packed `0xRRGGBB` value to an opaque color.
pub fn rgb(n: u32) -> Color32 {
    Color32::from_rgb((n >> 16) as u8, (n >> 8) as u8, n as u8)
}

/// Add a validated fallback after every existing family font.
///
/// Keeping the fallback at the end is important: when a theme font is absent,
/// egui's built-in Latin face must remain the primary face instead of a CJK
/// or symbol font becoming the default for all text. Subsequent Vetrune
/// fallbacks are appended in discovery order.
pub fn append_font_fallback(fonts: &mut FontDefinitions, name: impl Into<String>) {
    let name = name.into();
    for family in [FontFamily::Proportional, FontFamily::Monospace] {
        let list = fonts.families.entry(family).or_default();
        if list.iter().any(|font| font == &name) {
            continue;
        }
        let position = list
            .iter()
            .rposition(|font| font.starts_with("Vetrune-"))
            .map_or(list.len(), |index| index + 1);
        list.insert(position, name.clone());
    }
}

/// Colors shared by window decorations and application widgets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    pub accent: Color32,
    /// When absent each application chooses its own background.
    pub surface: Option<Color32>,
    pub sidebar: Color32,
}

impl Default for Palette {
    fn default() -> Self {
        Self {
            accent: rgb(0x007aff),
            surface: None,
            sidebar: Color32::from_white_alpha(75),
        }
    }
}

impl Palette {
    pub fn selection(self) -> Color32 {
        Color32::WHITE.lerp_to_gamma(self.accent, 0.15)
    }

    /// Apply the same interactions to standard egui widgets and to Vetrune surfaces.
    /// This also works on a local copy of the visuals for a popover or dark overlay.
    pub fn style_visuals(self, v: &mut Visuals) {
        v.window_corner_radius = CornerRadius::same(18);
        v.menu_corner_radius = CornerRadius::same(14);
        for widget in [
            &mut v.widgets.active,
            &mut v.widgets.hovered,
            &mut v.widgets.inactive,
            &mut v.widgets.open,
            &mut v.widgets.noninteractive,
        ] {
            widget.corner_radius = CornerRadius::same(9);
        }
        let dark = v.dark_mode;
        let shade = if dark { rgb(0x252832) } else { Color32::WHITE };
        let tint = |amount| shade.lerp_to_gamma(self.accent, amount);
        v.selection.bg_fill = tint(if dark { 0.50 } else { 0.15 });
        v.selection.stroke = Stroke::new(1.0_f32, self.accent);
        v.hyperlink_color = self.accent;
        v.text_cursor.stroke.color = self.accent;
        if !dark {
            v.panel_fill = self.background();
            v.window_fill = self.surface.unwrap_or(Color32::WHITE);
            v.extreme_bg_color = Color32::WHITE;
            v.widgets.inactive.weak_bg_fill = Color32::from_black_alpha(13);
            v.widgets.inactive.fg_stroke.color = rgb(0x273449);
            v.widgets.noninteractive.fg_stroke.color = rgb(0x303b4d);
        }
        v.widgets.hovered.weak_bg_fill = tint(if dark { 0.32 } else { 0.10 });
        v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, self.accent.gamma_multiply(0.38));
        v.widgets.active.weak_bg_fill = v.selection.bg_fill;
        v.widgets.active.bg_stroke = v.selection.stroke;
        v.widgets.open.weak_bg_fill = v.selection.bg_fill;
    }

    /// Preserve the host's font, geometry and spacing when switching the active palette.
    pub fn apply(self, ctx: &Context) {
        ctx.style_mut(|s| self.style_visuals(&mut s.visuals));
        ctx.request_repaint();
    }
}
