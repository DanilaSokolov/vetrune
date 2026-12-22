//! A small software renderer for the compositor's light Vetrune title strip.
//!
//! The compositor presents this buffer as `DRM_FORMAT_ABGR8888`.  On the
//! little-endian machines supported by the compositor that format is laid out
//! as RGBA bytes, with the colour channels already premultiplied by alpha.

use ab_glyph::{Font, FontArc, PxScale, ScaleFont, point};
use std::env;
use std::fs;
use std::path::PathBuf;
use std::sync::OnceLock;

const HEIGHT: usize = 40;
const SAMPLE_POS: [f32; 4] = [0.125, 0.375, 0.625, 0.875];

type Pixel = [f32; 4];

static UI_FONT: OnceLock<Option<FontArc>> = OnceLock::new();

/// Paint a 40-pixel-high, light Vetrune title strip.
///
/// The returned bytes are top-to-bottom RGBA premultiplied pixels.  The
/// channel order is the byte order of `Fourcc::Abgr8888` on little-endian
/// Linux, which is the target used by the compositor.
pub fn paint(width: i32, title: &str, active: bool, hover: bool) -> Vec<u8> {
    if width <= 0 {
        return Vec::new();
    }
    let width = width as usize;
    let Some(pixel_count) = width.checked_mul(HEIGHT) else {
        return Vec::new();
    };
    let Some(byte_count) = pixel_count.checked_mul(4) else {
        return Vec::new();
    };

    let width_f = width as f32;
    let radius = 17.5_f32.min(width_f * 0.5);
    let mut pixels = vec![[0.0; 4]; pixel_count];

    paint_background(&mut pixels, width, radius);
    paint_outline(&mut pixels, width, radius);

    let button_colours = [
        [1.0, 95.0 / 255.0, 87.0 / 255.0],
        [1.0, 189.0 / 255.0, 46.0 / 255.0],
        [40.0 / 255.0, 200.0 / 255.0, 64.0 / 255.0],
    ];
    for (index, &cx) in [24.0_f32, 44.0, 64.0].iter().enumerate() {
        let (colour, alpha) = if active || hover {
            (button_colours[index], 1.0)
        } else {
            ([0.0, 0.0, 0.0], 44.0 / 255.0)
        };
        draw_circle(&mut pixels, width, cx, 20.0, 6.5, colour, alpha);
        draw_circle_ring(
            &mut pixels,
            width,
            cx,
            20.0,
            6.5,
            0.7,
            [0.0, 0.0, 0.0],
            38.0 / 255.0,
        );
    }

    if hover {
        paint_hover_icons(&mut pixels, width);
    }
    paint_title(&mut pixels, width, title, active);

    let mut out = Vec::with_capacity(byte_count);
    for pixel in pixels {
        out.push(to_byte(pixel[0]));
        out.push(to_byte(pixel[1]));
        out.push(to_byte(pixel[2]));
        out.push(to_byte(pixel[3]));
    }
    out
}

fn paint_background(pixels: &mut [Pixel], width: usize, radius: f32) {
    for y in 0..HEIGHT {
        for x in 0..width {
            let coverage =
                if y >= radius.ceil() as usize || x.min(width - 1 - x) >= radius.ceil() as usize {
                    1.0
                } else {
                    coverage(x, y, |sx, sy| {
                        top_round_contains(sx, sy, width as f32, radius)
                    })
                };
            if coverage == 0.0 {
                continue;
            }
            let t = (y as f32 / (HEIGHT - 1) as f32).clamp(0.0, 1.0);
            let top = [250.0 / 255.0, 252.0 / 255.0, 255.0 / 255.0];
            let bottom = [228.0 / 255.0, 234.0 / 255.0, 242.0 / 255.0];
            let colour = [
                top[0] + (bottom[0] - top[0]) * t,
                top[1] + (bottom[1] - top[1]) * t,
                top[2] + (bottom[2] - top[2]) * t,
            ];
            over(&mut pixels[y * width + x], colour, coverage);
        }
    }
}

fn paint_outline(pixels: &mut [Pixel], width: usize, radius: f32) {
    for y in 0..HEIGHT {
        for x in 0..width {
            if y >= 2 && x.min(width - 1 - x) >= radius.ceil() as usize {
                continue;
            }
            let outer = coverage(x, y, |sx, sy| {
                top_round_contains(sx, sy, width as f32, radius)
                    && edge_distance(sx, sy, width as f32, radius) < 0.9
            });
            let inner = coverage(x, y, |sx, sy| {
                top_round_contains(sx, sy, width as f32, radius)
                    && edge_distance(sx, sy, width as f32, radius) > 0.35
                    && edge_distance(sx, sy, width as f32, radius) < 1.45
            });
            let pixel = &mut pixels[y * width + x];
            over(pixel, [0.0, 0.0, 0.0], outer * (0.12 / 0.9));
            over(pixel, [1.0, 1.0, 1.0], inner * 0.18);
        }
    }
}

fn paint_hover_icons(pixels: &mut [Pixel], width: usize) {
    let ink = [0.0, 0.0, 0.0];
    let alpha = 142.0 / 255.0;

    for diagonal in [-1.0_f32, 1.0] {
        let v = [2.6, 2.6 * diagonal];
        draw_line(
            pixels,
            width,
            [24.0 - v[0], 20.0 - v[1]],
            [24.0 + v[0], 20.0 + v[1]],
            1.2,
            ink,
            alpha,
        );
    }

    draw_line(pixels, width, [40.5, 20.0], [47.5, 20.0], 1.2, ink, alpha);

    for flip in [-1.0_f32, 1.0] {
        draw_triangle(
            pixels,
            width,
            [64.0 + 3.0 * flip, 20.0 + 3.0 * flip],
            [64.0 - 1.5 * flip, 20.0 + 3.0 * flip],
            [64.0 + 3.0 * flip, 20.0 - 1.5 * flip],
            ink,
            alpha,
        );
    }
}

fn paint_title(pixels: &mut [Pixel], width: usize, title: &str, active: bool) {
    let Some(font) = ui_font() else {
        return;
    };

    let scale = PxScale::from(13.0);
    let scaled = font.as_scaled(scale);
    let mut chars: Vec<char> = title
        .chars()
        .take(257)
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    let was_long = chars.len() > 256;
    if was_long {
        chars.truncate(255);
        chars.push('…');
    }

    // Keep the title centred in the window while leaving the traffic lights
    // a comfortable amount of room at the left edge.
    let max_width = (width as f32 - 166.0).max(0.0);
    if max_width == 0.0 {
        return;
    }
    let mut has_ellipsis = was_long;
    while measure_text(&scaled, &chars) > max_width && chars.len() > 1 {
        if !has_ellipsis {
            chars.pop();
            chars.push('…');
            has_ellipsis = true;
        } else {
            chars.remove(chars.len() - 2);
        }
    }
    if chars.is_empty() {
        return;
    }

    let total_width = measure_text(&scaled, &chars);
    let mut pen_x = width as f32 * 0.5 - total_width * 0.5;
    let baseline = 20.0 + (scaled.ascent() + scaled.descent()) * 0.5;
    let text_colour = if active {
        [34.0 / 255.0, 42.0 / 255.0, 52.0 / 255.0]
    } else {
        [60.0 / 255.0, 67.0 / 255.0, 76.0 / 255.0]
    };
    let text_alpha = if active { 0.78 } else { 0.58 };
    let mut previous = None;

    for ch in chars {
        let id = scaled.glyph_id(ch);
        if let Some(previous_id) = previous {
            pen_x += scaled.kern(previous_id, id);
        }
        let glyph = id.with_scale_and_position(scale, point(pen_x, baseline));
        if let Some(outline) = font.outline_glyph(glyph) {
            let bounds = outline.px_bounds();
            let min_x = bounds.min.x.floor() as i32;
            let min_y = bounds.min.y.floor() as i32;
            outline.draw(|gx, gy, coverage| {
                let x = min_x + gx as i32;
                let y = min_y + gy as i32;
                if x >= 0 && x < width as i32 && y >= 0 && y < HEIGHT as i32 {
                    over(
                        &mut pixels[y as usize * width + x as usize],
                        text_colour,
                        coverage.clamp(0.0, 1.0) * text_alpha,
                    );
                }
            });
        }
        pen_x += scaled.h_advance(id);
        previous = Some(id);
    }
}

fn measure_text<F: Font>(font: &impl ScaleFont<F>, chars: &[char]) -> f32 {
    let mut width = 0.0;
    let mut previous = None;
    for &ch in chars {
        let id = font.glyph_id(ch);
        if let Some(previous_id) = previous {
            width += font.kern(previous_id, id);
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

            paths.into_iter().find_map(|path| {
                let bytes = fs::read(path).ok()?;
                FontArc::try_from_vec(bytes).ok()
            })
        })
        .as_ref()
}

fn coverage<F>(x: usize, y: usize, contains: F) -> f32
where
    F: Fn(f32, f32) -> bool,
{
    let mut covered = 0.0;
    for sy in SAMPLE_POS {
        for sx in SAMPLE_POS {
            if contains(x as f32 + sx, y as f32 + sy) {
                covered += 1.0;
            }
        }
    }
    covered * (1.0 / 16.0)
}

fn top_round_contains(x: f32, y: f32, width: f32, radius: f32) -> bool {
    if x < 0.0 || x > width || y < 0.0 || y > HEIGHT as f32 {
        return false;
    }
    if y >= radius {
        return true;
    }
    if x < radius {
        let dx = x - radius;
        let dy = y - radius;
        return dx * dx + dy * dy <= radius * radius;
    }
    if x > width - radius {
        let dx = x - (width - radius);
        let dy = y - radius;
        return dx * dx + dy * dy <= radius * radius;
    }
    true
}

fn edge_distance(x: f32, y: f32, width: f32, radius: f32) -> f32 {
    if y < radius {
        if x < radius {
            return radius - ((x - radius).powi(2) + (y - radius).powi(2)).sqrt();
        }
        if x > width - radius {
            return radius - ((x - (width - radius)).powi(2) + (y - radius).powi(2)).sqrt();
        }
        return y;
    }
    x.min(width - x)
}

fn draw_circle(
    pixels: &mut [Pixel],
    width: usize,
    cx: f32,
    cy: f32,
    radius: f32,
    colour: [f32; 3],
    alpha: f32,
) {
    let x0 = ((cx - radius - 1.0).floor() as i32).max(0);
    let x1 = ((cx + radius + 1.0).ceil() as i32).min(width as i32 - 1);
    let y0 = ((cy - radius - 1.0).floor() as i32).max(0);
    let y1 = ((cy + radius + 1.0).ceil() as i32).min(HEIGHT as i32 - 1);
    for y in y0..=y1 {
        for x in x0..=x1 {
            let cov = coverage(x as usize, y as usize, |sx, sy| {
                (sx - cx).powi(2) + (sy - cy).powi(2) <= radius * radius
            });
            over(
                &mut pixels[y as usize * width + x as usize],
                colour,
                cov * alpha,
            );
        }
    }
}

fn draw_circle_ring(
    pixels: &mut [Pixel],
    width: usize,
    cx: f32,
    cy: f32,
    radius: f32,
    stroke: f32,
    colour: [f32; 3],
    alpha: f32,
) {
    let x0 = ((cx - radius - 1.0).floor() as i32).max(0);
    let x1 = ((cx + radius + 1.0).ceil() as i32).min(width as i32 - 1);
    let y0 = ((cy - radius - 1.0).floor() as i32).max(0);
    let y1 = ((cy + radius + 1.0).ceil() as i32).min(HEIGHT as i32 - 1);
    let inner = (radius - stroke).max(0.0);
    for y in y0..=y1 {
        for x in x0..=x1 {
            let cov = coverage(x as usize, y as usize, |sx, sy| {
                let distance = ((sx - cx).powi(2) + (sy - cy).powi(2)).sqrt();
                distance <= radius && distance >= inner
            });
            over(
                &mut pixels[y as usize * width + x as usize],
                colour,
                cov * alpha,
            );
        }
    }
}

fn draw_line(
    pixels: &mut [Pixel],
    width: usize,
    a: [f32; 2],
    b: [f32; 2],
    stroke: f32,
    colour: [f32; 3],
    alpha: f32,
) {
    let x0 = ((a[0].min(b[0]) - stroke - 1.0).floor() as i32).max(0);
    let x1 = ((a[0].max(b[0]) + stroke + 1.0).ceil() as i32).min(width as i32 - 1);
    let y0 = ((a[1].min(b[1]) - stroke - 1.0).floor() as i32).max(0);
    let y1 = ((a[1].max(b[1]) + stroke + 1.0).ceil() as i32).min(HEIGHT as i32 - 1);
    for y in y0..=y1 {
        for x in x0..=x1 {
            let cov = coverage(x as usize, y as usize, |sx, sy| {
                distance_to_segment([sx, sy], a, b) <= stroke * 0.5
            });
            over(
                &mut pixels[y as usize * width + x as usize],
                colour,
                cov * alpha,
            );
        }
    }
}

fn draw_triangle(
    pixels: &mut [Pixel],
    width: usize,
    a: [f32; 2],
    b: [f32; 2],
    c: [f32; 2],
    colour: [f32; 3],
    alpha: f32,
) {
    let x0 = (a[0].min(b[0]).min(c[0]) - 1.0).floor().max(0.0) as i32;
    let x1 = (a[0].max(b[0]).max(c[0]) + 1.0)
        .ceil()
        .min(width as f32 - 1.0) as i32;
    let y0 = (a[1].min(b[1]).min(c[1]) - 1.0).floor().max(0.0) as i32;
    let y1 = (a[1].max(b[1]).max(c[1]) + 1.0)
        .ceil()
        .min(HEIGHT as f32 - 1.0) as i32;
    for y in y0..=y1 {
        for x in x0..=x1 {
            let cov = coverage(x as usize, y as usize, |sx, sy| {
                inside_triangle([sx, sy], a, b, c)
            });
            over(
                &mut pixels[y as usize * width + x as usize],
                colour,
                cov * alpha,
            );
        }
    }
}

fn distance_to_segment(p: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    let vx = b[0] - a[0];
    let vy = b[1] - a[1];
    let length_squared = vx * vx + vy * vy;
    let t = if length_squared == 0.0 {
        0.0
    } else {
        (((p[0] - a[0]) * vx + (p[1] - a[1]) * vy) / length_squared).clamp(0.0, 1.0)
    };
    let dx = p[0] - (a[0] + t * vx);
    let dy = p[1] - (a[1] + t * vy);
    (dx * dx + dy * dy).sqrt()
}

fn inside_triangle(p: [f32; 2], a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> bool {
    let ab = cross(sub(b, a), sub(p, a));
    let bc = cross(sub(c, b), sub(p, b));
    let ca = cross(sub(a, c), sub(p, c));
    (ab >= 0.0 && bc >= 0.0 && ca >= 0.0) || (ab <= 0.0 && bc <= 0.0 && ca <= 0.0)
}

fn sub(a: [f32; 2], b: [f32; 2]) -> [f32; 2] {
    [a[0] - b[0], a[1] - b[1]]
}

fn cross(a: [f32; 2], b: [f32; 2]) -> f32 {
    a[0] * b[1] - a[1] * b[0]
}

fn over(pixel: &mut Pixel, colour: [f32; 3], alpha: f32) {
    let alpha = alpha.clamp(0.0, 1.0);
    let inverse = 1.0 - alpha;
    pixel[0] = colour[0] * alpha + pixel[0] * inverse;
    pixel[1] = colour[1] * alpha + pixel[1] * inverse;
    pixel[2] = colour[2] * alpha + pixel[2] * inverse;
    pixel[3] = alpha + pixel[3] * inverse;
}

fn to_byte(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}
