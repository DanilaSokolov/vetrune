//! A small software renderer for the compositor's light Vetrune title strip.
//!
//! The compositor presents this buffer as `DRM_FORMAT_ABGR8888`.  On the
//! little-endian machines supported by the compositor that format is laid out
//! as RGBA bytes, with the colour channels already premultiplied by alpha.

use crate::window_style as style;
use ab_glyph::{point, Font, FontArc, PxScale, ScaleFont};
use std::env;
use std::fs;
use std::path::PathBuf;
use std::sync::OnceLock;

const BASE_HEIGHT: usize = 40;
const SAMPLE_POS: [f32; 4] = [0.125, 0.375, 0.625, 0.875];

type Pixel = [f32; 4];

static UI_FONT: OnceLock<Option<FontArc>> = OnceLock::new();

/// Paint a light Vetrune title strip at its physical pixel height.
///
/// The returned bytes are top-to-bottom RGBA premultiplied pixels. The
/// channel order is the byte order of `Fourcc::Abgr8888` on little-endian
/// Linux, which is the target used by the compositor.
pub fn paint_scaled(
    logical_width: i32,
    display_scale: f64,
    title: &str,
    active: bool,
    hover: Option<usize>,
    maximized: bool,
    colors: style::ButtonColors,
) -> Vec<u8> {
    if logical_width <= 0 || !display_scale.is_finite() || display_scale <= 0. {
        return Vec::new();
    }
    let scale64 = display_scale.clamp(0.25, 8.);
    let width = (logical_width as f64 * scale64).round().max(1.) as usize;
    let height = (BASE_HEIGHT as f64 * scale64).round().max(1.) as usize;
    let scale = scale64 as f32;
    let Some(pixel_count) = width.checked_mul(height) else {
        return Vec::new();
    };
    let Some(byte_count) = pixel_count.checked_mul(4) else {
        return Vec::new();
    };

    let width_f = width as f32;
    let radius = (17.5 * scale).min(width_f * 0.5);
    let mut pixels = vec![[0.0; 4]; pixel_count];

    paint_background(&mut pixels, width, height, radius);
    paint_outline(&mut pixels, width, height, radius);

    for (index, fill) in colors.into_iter().enumerate() {
        let cx = (24. + 20. * index as f32) * scale;
        let cy = 20. * scale;
        let (fill, ink) = style::colors(fill, active, hover == Some(index));
        let rgb = |c: [u8; 3]| c.map(|v| f32::from(v) / 255.);
        paint_button(&mut pixels, width, height, cx, cy, scale, rgb(fill));
        for &([x1, y1], [x2, y2]) in style::glyph(index, maximized) {
            draw_line(
                &mut pixels,
                width,
                height,
                [cx + x1 * scale, cy + y1 * scale],
                [cx + x2 * scale, cy + y2 * scale],
                style::STROKE * scale,
                rgb(ink),
                1.,
            );
        }
    }
    paint_title(&mut pixels, width, height, scale, title, active);

    let mut out = Vec::with_capacity(byte_count);
    for pixel in pixels {
        out.push(to_byte(pixel[0]));
        out.push(to_byte(pixel[1]));
        out.push(to_byte(pixel[2]));
        out.push(to_byte(pixel[3]));
    }
    out
}

fn paint_background(pixels: &mut [Pixel], width: usize, height: usize, radius: f32) {
    for y in 0..height {
        for x in 0..width {
            let coverage =
                if y >= radius.ceil() as usize || x.min(width - 1 - x) >= radius.ceil() as usize {
                    1.0
                } else {
                    coverage(x, y, |sx, sy| {
                        top_round_contains(sx, sy, width as f32, height as f32, radius)
                    })
                };
            if coverage == 0.0 {
                continue;
            }
            let t = (y as f32 / height.saturating_sub(1).max(1) as f32).clamp(0.0, 1.0);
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

fn paint_outline(pixels: &mut [Pixel], width: usize, height: usize, radius: f32) {
    for y in 0..height {
        for x in 0..width {
            if y >= (2. * height as f32 / BASE_HEIGHT as f32).ceil() as usize
                && x.min(width - 1 - x) >= radius.ceil() as usize
            {
                continue;
            }
            let outer = coverage(x, y, |sx, sy| {
                top_round_contains(sx, sy, width as f32, height as f32, radius)
                    && edge_distance(sx, sy, width as f32, radius) < 0.9
            });
            let inner = coverage(x, y, |sx, sy| {
                top_round_contains(sx, sy, width as f32, height as f32, radius)
                    && edge_distance(sx, sy, width as f32, radius) > 0.35
                    && edge_distance(sx, sy, width as f32, radius) < 1.45
            });
            let pixel = &mut pixels[y * width + x];
            over(pixel, [0.0, 0.0, 0.0], outer * (0.12 / 0.9));
            over(pixel, [1.0, 1.0, 1.0], inner * 0.18);
        }
    }
}

fn paint_button(
    pixels: &mut [Pixel],
    width: usize,
    height: usize,
    cx: f32,
    cy: f32,
    scale: f32,
    fill: [f32; 3],
) {
    let half = style::SIDE * 0.5 * scale;
    let inset = half - style::RADIUS * scale;
    let x0 = ((cx - half).floor() as i32).max(0) as usize;
    let x1 = width.min((cx + half).ceil().max(0.) as usize);
    let y0 = ((cy - half).floor() as i32).max(0) as usize;
    let y1 = height.min((cy + half).ceil().max(0.) as usize);
    for y in y0..y1 {
        for x in x0..x1 {
            let inside = |sx: f32, sy: f32, radius: f32| {
                let dx = ((sx - cx).abs() - inset).max(0.);
                let dy = ((sy - cy).abs() - inset).max(0.);
                dx * dx + dy * dy <= radius * radius
            };
            let outer = coverage(x, y, |sx, sy| inside(sx, sy, style::RADIUS * scale));
            let inner = coverage(x, y, |sx, sy| inside(sx, sy, (style::RADIUS - 0.7) * scale));
            let pixel = &mut pixels[y * width + x];
            over(pixel, fill, outer);
            over(pixel, [0.; 3], (outer - inner) * 28. / 255.);
        }
    }
}

fn paint_title(
    pixels: &mut [Pixel],
    width: usize,
    height: usize,
    scale: f32,
    title: &str,
    active: bool,
) {
    let Some(font) = ui_font() else {
        return;
    };

    let text_scale = PxScale::from(13.0 * scale);
    let scaled = font.as_scaled(text_scale);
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

    // Keep the title centred in the window while leaving the window controls
    // a comfortable amount of room at the left edge.
    let max_width = (width as f32 - 166.0 * scale).max(0.0);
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
    let baseline = 20.0 * scale + (scaled.ascent() + scaled.descent()) * 0.5;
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
        let glyph = id.with_scale_and_position(text_scale, point(pen_x, baseline));
        if let Some(outline) = font.outline_glyph(glyph) {
            let bounds = outline.px_bounds();
            let min_x = bounds.min.x.floor() as i32;
            let min_y = bounds.min.y.floor() as i32;
            outline.draw(|gx, gy, coverage| {
                let x = min_x + gx as i32;
                let y = min_y + gy as i32;
                if x >= 0 && x < width as i32 && y >= 0 && y < height as i32 {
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

fn top_round_contains(x: f32, y: f32, width: f32, height: f32, radius: f32) -> bool {
    if x < 0.0 || x > width || y < 0.0 || y > height {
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

fn draw_line(
    pixels: &mut [Pixel],
    width: usize,
    height: usize,
    a: [f32; 2],
    b: [f32; 2],
    stroke: f32,
    colour: [f32; 3],
    alpha: f32,
) {
    let x0 = ((a[0].min(b[0]) - stroke - 1.0).floor() as i32).max(0);
    let x1 = ((a[0].max(b[0]) + stroke + 1.0).ceil() as i32).min(width as i32 - 1);
    let y0 = ((a[1].min(b[1]) - stroke - 1.0).floor() as i32).max(0);
    let y1 = ((a[1].max(b[1]) + stroke + 1.0).ceil() as i32).min(height as i32 - 1);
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
