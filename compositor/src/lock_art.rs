//! Software-rendered Vetrune lock screen artwork.
//!
//! This is deliberately independent of the Wayland renderer.  The greeter can
//! use it while the compositor is starting, and the returned buffer is already
//! opaque RGBA with a stable dark edge colour.

use ab_glyph::{Font, FontArc, PxScale, ScaleFont, point};
use std::{env, fs, path::PathBuf, sync::OnceLock};

const EDGE: [f32; 3] = [16.0 / 255.0, 27.0 / 255.0, 48.0 / 255.0];
const SAMPLE: [f32; 4] = [0.125, 0.375, 0.625, 0.875];

type Pixel = [f32; 4];

static UI_FONT: OnceLock<Option<FontArc>> = OnceLock::new();

/// Render a complete lock-card buffer.
///
/// Dimensions are clamped to the supported physical range of 320..=760 by
/// 240..=520.  The returned pixels are opaque, row-major RGBA.  The outer
/// pixels remain exactly `#101b30`, leaving the caller free to place this card
/// over a larger solid privacy background.
pub fn draw(
    width: u32,
    height: u32,
    user: &str,
    time: &str,
    status: &str,
    dots: usize,
    russian: bool,
    fingerprint: bool,
) -> Vec<u8> {
    let width = width.clamp(320, 760) as usize;
    let height = height.clamp(240, 520) as usize;
    let mut canvas = Canvas::new(width, height);
    let scale = (width as f32 / 760.0).min(height as f32 / 520.0);
    let card_w = (width as f32 * 0.82).clamp(260.0, 620.0);
    let card_h = (height as f32 * 0.80).clamp(184.0, 420.0);
    let card = Rect {
        x: (width as f32 - card_w) * 0.5,
        y: (height as f32 - card_h) * 0.5,
        w: card_w,
        h: card_h,
    };
    let radius = (28.0 * scale).clamp(16.0, 28.0);

    // The glow is clipped to the card rectangle so the border pixels keep the
    // exact privacy background colour requested by the caller.
    canvas.radial_glow(
        card,
        Pos {
            x: card.x + card.w * 0.50,
            y: card.y + card.h * 0.16,
        },
        card.w * 0.56,
        [65.0 / 255.0, 111.0 / 255.0, 208.0 / 255.0],
        0.22,
    );
    canvas.rounded(
        card,
        radius,
        [30.0 / 255.0, 46.0 / 255.0, 73.0 / 255.0],
        0.98,
    );
    canvas.stroke_rounded(
        card,
        radius,
        1.0,
        [160.0 / 255.0, 188.0 / 255.0, 235.0 / 255.0],
        0.28,
    );

    let title_scale = (44.0 * scale).clamp(26.0, 48.0);
    canvas.text_center(
        card.x + card.w * 0.5,
        card.y + card.h * 0.15,
        time,
        title_scale,
        [238.0 / 255.0, 244.0 / 255.0, 255.0 / 255.0],
        1.0,
        16,
    );
    canvas.text_center(
        card.x + card.w * 0.5,
        card.y + card.h * 0.28,
        user,
        (18.0 * scale).clamp(14.0, 20.0),
        [191.0 / 255.0, 207.0 / 255.0, 234.0 / 255.0],
        1.0,
        48,
    );

    let icon_center = Pos {
        x: card.x + card.w * 0.5,
        y: card.y + card.h * 0.48,
    };
    if fingerprint {
        canvas.fingerprint(icon_center, (44.0 * scale).clamp(28.0, 45.0));
    } else {
        canvas.lock(icon_center, (35.0 * scale).clamp(24.0, 36.0));
    }

    let field_w = (card.w * 0.56).clamp(190.0, 350.0);
    let field_h = (36.0 * scale).clamp(30.0, 42.0);
    let field = Rect {
        x: card.x + (card.w - field_w) * 0.5,
        y: card.y + card.h * 0.66,
        w: field_w,
        h: field_h,
    };
    canvas.rounded(
        field,
        field_h * 0.5,
        [12.0 / 255.0, 23.0 / 255.0, 42.0 / 255.0],
        0.82,
    );
    canvas.stroke_rounded(
        field,
        field_h * 0.5,
        1.0,
        [134.0 / 255.0, 164.0 / 255.0, 213.0 / 255.0],
        0.30,
    );
    if dots > 0 {
        let dot_radius = (2.3 * scale).clamp(1.6, 2.7);
        let gap = dot_radius * 3.15;
        let shown = dots.min(24);
        let start = field.x + field.w * 0.5 - (shown as f32 - 1.0) * gap * 0.5;
        for index in 0..shown {
            canvas.circle(
                Pos {
                    x: start + index as f32 * gap,
                    y: field.y + field.h * 0.5,
                },
                dot_radius,
                [220.0 / 255.0, 231.0 / 255.0, 250.0 / 255.0],
                0.96,
            );
        }
    } else {
        canvas.text_center(
            field.x + field.w * 0.5,
            field.y + field.h * 0.5,
            if russian { "Пароль" } else { "Password" },
            (13.0 * scale).clamp(11.0, 15.0),
            [144.0 / 255.0, 165.0 / 255.0, 202.0 / 255.0],
            1.0,
            20,
        );
    }

    let safe_status: String = status
        .chars()
        .filter(|character| !character.is_control())
        .take(42)
        .collect();
    if !safe_status.trim().is_empty() {
        canvas.text_center(
            card.x + card.w * 0.5,
            field.y - (20.0 * scale).clamp(14.0, 20.0),
            &safe_status,
            (12.0 * scale).clamp(10.0, 13.0),
            [218.0 / 255.0, 166.0 / 255.0, 171.0 / 255.0],
            1.0,
            42,
        );
    }

    let hint = if fingerprint {
        if russian {
            "Enter — пароль · F9 — отпечаток"
        } else {
            "Enter — password · F9 — fingerprint"
        }
    } else if russian {
        "Enter — пароль"
    } else {
        "Enter — password"
    };
    canvas.text_center(
        card.x + card.w * 0.5,
        card.y + card.h * 0.91,
        hint,
        (11.0 * scale).clamp(10.0, 12.0),
        [152.0 / 255.0, 176.0 / 255.0, 214.0 / 255.0],
        1.0,
        48,
    );

    canvas.into_rgba()
}

#[derive(Clone, Copy)]
struct Pos {
    x: f32,
    y: f32,
}

#[derive(Clone, Copy)]
struct Rect {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

struct Canvas {
    width: usize,
    height: usize,
    pixels: Vec<Pixel>,
}

impl Canvas {
    fn new(width: usize, height: usize) -> Self {
        Self {
            width,
            height,
            pixels: vec![[EDGE[0], EDGE[1], EDGE[2], 1.0]; width * height],
        }
    }

    fn into_rgba(self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(self.pixels.len() * 4);
        for pixel in self.pixels {
            bytes.extend_from_slice(&[byte(pixel[0]), byte(pixel[1]), byte(pixel[2]), 255]);
        }
        bytes
    }

    fn over(&mut self, x: i32, y: i32, colour: [f32; 3], alpha: f32) {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
            return;
        }
        let pixel = &mut self.pixels[y as usize * self.width + x as usize];
        let a = alpha.clamp(0.0, 1.0);
        let inv = 1.0 - a;
        pixel[0] = colour[0] * a + pixel[0] * inv;
        pixel[1] = colour[1] * a + pixel[1] * inv;
        pixel[2] = colour[2] * a + pixel[2] * inv;
        pixel[3] = 1.0;
    }

    fn circle(&mut self, center: Pos, radius: f32, colour: [f32; 3], alpha: f32) {
        let min_x = (center.x - radius - 1.0).floor() as i32;
        let max_x = (center.x + radius + 1.0).ceil() as i32;
        let min_y = (center.y - radius - 1.0).floor() as i32;
        let max_y = (center.y + radius + 1.0).ceil() as i32;
        for y in min_y..=max_y {
            for x in min_x..=max_x {
                let coverage = coverage(x, y, |sx, sy| {
                    let dx = sx - center.x;
                    let dy = sy - center.y;
                    dx * dx + dy * dy <= radius * radius
                });
                self.over(x, y, colour, alpha * coverage);
            }
        }
    }

    fn rounded(&mut self, rect: Rect, radius: f32, colour: [f32; 3], alpha: f32) {
        let min_x = rect.x.floor() as i32;
        let max_x = (rect.x + rect.w).ceil() as i32;
        let min_y = rect.y.floor() as i32;
        let max_y = (rect.y + rect.h).ceil() as i32;
        for y in min_y..=max_y {
            for x in min_x..=max_x {
                let coverage = coverage(x, y, |sx, sy| rounded_contains(rect, radius, sx, sy));
                self.over(x, y, colour, alpha * coverage);
            }
        }
    }

    fn stroke_rounded(
        &mut self,
        rect: Rect,
        radius: f32,
        width: f32,
        colour: [f32; 3],
        alpha: f32,
    ) {
        let outer = Rect {
            x: rect.x - width,
            y: rect.y - width,
            w: rect.w + width * 2.0,
            h: rect.h + width * 2.0,
        };
        let outer_radius = radius + width;
        let min_x = outer.x.floor() as i32;
        let max_x = (outer.x + outer.w).ceil() as i32;
        let min_y = outer.y.floor() as i32;
        let max_y = (outer.y + outer.h).ceil() as i32;
        for y in min_y..=max_y {
            for x in min_x..=max_x {
                let outer_coverage =
                    coverage(x, y, |sx, sy| rounded_contains(outer, outer_radius, sx, sy));
                let inner_coverage =
                    coverage(x, y, |sx, sy| rounded_contains(rect, radius, sx, sy));
                self.over(
                    x,
                    y,
                    colour,
                    alpha * (outer_coverage - inner_coverage).max(0.0),
                );
            }
        }
    }

    fn radial_glow(&mut self, clip: Rect, center: Pos, radius: f32, colour: [f32; 3], alpha: f32) {
        let min_x = clip.x.floor() as i32;
        let max_x = (clip.x + clip.w).ceil() as i32;
        let min_y = clip.y.floor() as i32;
        let max_y = (clip.y + clip.h).ceil() as i32;
        for y in min_y..=max_y {
            for x in min_x..=max_x {
                let dx = x as f32 + 0.5 - center.x;
                let dy = y as f32 + 0.5 - center.y;
                let falloff = (1.0 - (dx * dx + dy * dy).sqrt() / radius).max(0.0).powi(2);
                self.over(x, y, colour, alpha * falloff);
            }
        }
    }

    fn line(&mut self, a: Pos, b: Pos, width: f32, colour: [f32; 3], alpha: f32) {
        let length = ((b.x - a.x).powi(2) + (b.y - a.y).powi(2)).sqrt();
        let steps = (length * 1.6).ceil().max(1.0) as usize;
        for index in 0..=steps {
            let t = index as f32 / steps as f32;
            self.circle(
                Pos {
                    x: a.x + (b.x - a.x) * t,
                    y: a.y + (b.y - a.y) * t,
                },
                width * 0.5,
                colour,
                alpha,
            );
        }
    }

    fn fingerprint(&mut self, center: Pos, radius: f32) {
        let ink = [152.0 / 255.0, 194.0 / 255.0, 255.0 / 255.0];
        for ring in 0..5 {
            let r = radius * (0.17 + ring as f32 * 0.165);
            let start = -std::f32::consts::PI;
            let end = 0.;
            let mut previous = None;
            for step in 0..=28 {
                let t = start + (end - start) * step as f32 / 28.0;
                let point = Pos {
                    x: center.x + t.cos() * r,
                    y: center.y + t.sin() * r * 1.08 - 0.08 * radius,
                };
                if let Some(last) = previous {
                    if !(ring == 3 && (8..=10).contains(&step)) {
                        self.line(last, point, radius * 0.058, ink, 0.95);
                    }
                }
                previous = Some(point);
            }
            for side in [-1.0_f32, 1.0] {
                let mut last = Pos {
                    x: center.x + side * r,
                    y: center.y - radius * 0.08,
                };
                let length = 1.02 - (ring as f32 * 0.16) + side * 0.09;
                for i in 1..=22 {
                    let t = i as f32 / 22. * length;
                    let point = Pos {
                        x: center.x + side * r - radius * (0.27 * t * t - 0.04 * t),
                        y: center.y + radius * (t - 0.08),
                    };
                    if !(side > 0. && ring == 1 && (10..=13).contains(&i)) {
                        self.line(last, point, radius * 0.058, ink, 0.94);
                    }
                    last = point;
                }
            }
        }
        self.line(
            Pos {
                x: center.x,
                y: center.y - radius * 0.06,
            },
            Pos {
                x: center.x - radius * 0.07,
                y: center.y + radius * 0.49,
            },
            radius * 0.065,
            ink,
            1.,
        );
        self.line(
            Pos {
                x: center.x - radius * 0.07,
                y: center.y + radius * 0.49,
            },
            Pos {
                x: center.x - radius * 0.25,
                y: center.y + radius * 0.99,
            },
            radius * 0.065,
            ink,
            1.,
        );
    }

    fn lock(&mut self, center: Pos, radius: f32) {
        let ink = [177.0 / 255.0, 205.0 / 255.0, 250.0 / 255.0];
        let body = Rect {
            x: center.x - radius * 0.58,
            y: center.y - radius * 0.05,
            w: radius * 1.16,
            h: radius * 0.80,
        };
        self.rounded(body, radius * 0.12, ink, 0.94);
        let top = center.y - radius * 0.06;
        let mut previous = None;
        for step in 0..=24 {
            let t = std::f32::consts::PI * (1.0 + step as f32 / 24.0);
            let point = Pos {
                x: center.x + t.cos() * radius * 0.36,
                y: top + t.sin() * radius * 0.44,
            };
            if let Some(last) = previous {
                self.line(last, point, radius * 0.12, ink, 0.94);
            }
            previous = Some(point);
        }
        self.circle(
            Pos {
                x: center.x,
                y: center.y + radius * 0.28,
            },
            radius * 0.10,
            EDGE,
            1.0,
        );
        self.line(
            Pos {
                x: center.x,
                y: center.y + radius * 0.28,
            },
            Pos {
                x: center.x,
                y: center.y + radius * 0.48,
            },
            radius * 0.07,
            EDGE,
            1.0,
        );
    }

    fn text_center(
        &mut self,
        center_x: f32,
        center_y: f32,
        text: &str,
        size: f32,
        colour: [f32; 3],
        alpha: f32,
        limit: usize,
    ) {
        let Some(font) = ui_font() else {
            return;
        };
        let scale = PxScale::from(size);
        let scaled = font.as_scaled(scale);
        let chars: Vec<char> = text
            .chars()
            .take(limit)
            .map(|ch| if ch.is_control() { ' ' } else { ch })
            .collect();
        let width = measure(&scaled, &chars);
        let mut pen_x = center_x - width * 0.5;
        let baseline = center_y + (scaled.ascent() + scaled.descent()) * 0.5;
        let mut previous = None;
        for ch in chars {
            let id = scaled.glyph_id(ch);
            if let Some(last) = previous {
                pen_x += scaled.kern(last, id);
            }
            let glyph = id.with_scale_and_position(scale, point(pen_x, baseline));
            if let Some(outline) = font.outline_glyph(glyph) {
                let bounds = outline.px_bounds();
                let min_x = bounds.min.x.floor() as i32;
                let min_y = bounds.min.y.floor() as i32;
                outline.draw(|x, y, coverage| {
                    self.over(min_x + x as i32, min_y + y as i32, colour, alpha * coverage)
                });
            }
            pen_x += scaled.h_advance(id);
            previous = Some(id);
        }
    }
}

fn measure<F: Font>(font: &impl ScaleFont<F>, chars: &[char]) -> f32 {
    let mut width = 0.0;
    let mut previous = None;
    for &ch in chars {
        let id = font.glyph_id(ch);
        if let Some(last) = previous {
            width += font.kern(last, id);
        }
        width += font.h_advance(id);
        previous = Some(id);
    }
    width
}

fn ui_font() -> Option<&'static FontArc> {
    UI_FONT
        .get_or_init(|| {
            let mut paths = Vec::new();
            if let Ok(dir) = env::var("VETRUNE_FONT_DIR") {
                paths.push(PathBuf::from(dir).join("UI.ttf"));
            }
            paths.push(PathBuf::from("/usr/local/share/fonts/custom/UI.ttf"));
            paths.push(PathBuf::from("/etc/vetrune-ui-font"));
            paths.push(PathBuf::from(
                "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            ));
            paths.push(PathBuf::from("/usr/share/fonts/dejavu/DejaVuSans.ttf"));
            paths.push(PathBuf::from("/usr/share/fonts/TTF/DejaVuSans.ttf"));
            paths.push(PathBuf::from(
                "/usr/share/fonts/dejavu-sans-fonts/DejaVuSans.ttf",
            ));
            paths.push(PathBuf::from(
                "/usr/share/fonts/google-noto/NotoSans-Regular.ttf",
            ));
            paths
                .into_iter()
                .find_map(|path| FontArc::try_from_vec(fs::read(path).ok()?).ok())
        })
        .as_ref()
}

fn rounded_contains(rect: Rect, radius: f32, x: f32, y: f32) -> bool {
    if x < rect.x || x > rect.x + rect.w || y < rect.y || y > rect.y + rect.h {
        return false;
    }
    let r = radius.min(rect.w * 0.5).min(rect.h * 0.5);
    let cx = if x < rect.x + r {
        rect.x + r
    } else if x > rect.x + rect.w - r {
        rect.x + rect.w - r
    } else {
        x
    };
    let cy = if y < rect.y + r {
        rect.y + r
    } else if y > rect.y + rect.h - r {
        rect.y + rect.h - r
    } else {
        y
    };
    (x == cx || y == cy) || (x - cx).powi(2) + (y - cy).powi(2) <= r * r
}

fn coverage<F: Fn(f32, f32) -> bool>(x: i32, y: i32, contains: F) -> f32 {
    let mut covered = 0.0;
    for sy in SAMPLE {
        for sx in SAMPLE {
            if contains(x as f32 + sx, y as f32 + sy) {
                covered += 1.0;
            }
        }
    }
    covered / 16.0
}

fn byte(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}
