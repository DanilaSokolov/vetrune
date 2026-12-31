//! Physical pixels per Vetrune point. Keep the same mapping for both renderers.
pub const TERMINAL_HEADER: f32 = 46.;
pub const WINDOW_RADIUS: f32 = 24.;

pub fn automatic(w: u32, h: u32) -> f32 {
    let (w, h) = (w.max(h), w.min(h));
    if w >= 5120 && h >= 2880 {
        2.5
    } else if w >= 3840 && h >= 2160 {
        2.0
    } else if (w, h) == (2240, 1400) || (w >= 2560 && h >= 1440) {
        1.25
    } else {
        1.0
    }
}
