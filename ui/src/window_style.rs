//! Geometry and opaque sRGB colors shared with the server-side title bar.
//! Keep this module independent of egui so the compositor can draw it too.
pub type ButtonColors = [[u8; 3]; 3];

/// Close, minimize and maximize, in title-bar order.
pub const DEFAULT_BUTTONS: ButtonColors = [[119, 82, 205], [46, 110, 188], [12, 130, 125]];
pub const SIDE: f32 = 15.0;
pub const RADIUS: f32 = 5.0;
pub const STROKE: f32 = 1.45;

pub fn colors(fill: [u8; 3], active: bool, hover: bool) -> ([u8; 3], [u8; 3]) {
    let fill = if hover {
        fill.map(|c| (u16::from(c) * 9 / 10) as u8)
    } else if active {
        fill
    } else {
        [214, 220, 231]
    };
    // Pick the more legible foreground even for arbitrary user-selected colors.
    let [r, g, b] = fill.map(|c| {
        let c = f32::from(c) / 255.;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    });
    let ink = if 0.2126 * r + 0.7152 * g + 0.0722 * b > 0.2 {
        [15, 23, 42]
    } else {
        [255; 3]
    };
    (fill, ink)
}

type Segment = ([f32; 2], [f32; 2]);

/// Small line icons in points relative to the center of a control.
pub fn glyph(index: usize, maximized: bool) -> &'static [Segment] {
    match index {
        0 => &[([-2.8, -2.8], [2.8, 2.8]), ([-2.8, 2.8], [2.8, -2.8])],
        1 => &[([-3.2, 0.], [3.2, 0.])],
        _ if maximized => &[
            ([-3.5, -1.5], [1.5, -1.5]),
            ([1.5, -1.5], [1.5, 3.5]),
            ([1.5, 3.5], [-3.5, 3.5]),
            ([-3.5, 3.5], [-3.5, -1.5]),
            ([-1.5, -3.5], [3.5, -3.5]),
            ([3.5, -3.5], [3.5, 1.5]),
        ],
        _ => &[
            ([-3., -3.], [3., -3.]),
            ([3., -3.], [3., 3.]),
            ([3., 3.], [-3., 3.]),
            ([-3., 3.], [-3., -3.]),
        ],
    }
}
