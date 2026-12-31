//! Conservative culling for fully covered compositor layers.
//!
//! The module is intentionally independent from the draw pass. A caller may
//! compute IDs once per stable frame and skip both texture uploads and draw
//! operations for those IDs. Only alpha-proven, rectangular pixels are used as
//! occluders. Glass and animation must be dealt with by the caller because
//! their backdrop and intermediate state are not represented by a layer alone.

use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

use crate::wire::{Frame, Layer};

#[derive(Default)]
pub(crate) struct OpaqueCache {
    entries: HashMap<u64, Entry>,
}

struct Entry {
    revision: u64,
    opaque: bool,
    checked: Instant,
}

impl OpaqueCache {
    /// Computes IDs hidden by later layers in one top-to-bottom pass.
    ///
    /// The caller should use this only for a stable scene without an overlay,
    /// tooltip, or animation. Hidden layers are included because their texture
    /// upload is unnecessary while they remain hidden. Cache entries disappear
    /// when their layer ID leaves the frame.
    pub(crate) fn culled_ids(&mut self, frame: &Frame) -> HashSet<u64> {
        let seen: HashSet<_> = frame.layers.iter().map(|layer| layer.id).collect();
        self.entries.retain(|id, _| seen.contains(id));

        let viewport = Rect {
            x: 0,
            y: 0,
            width: i64::from(frame.width),
            height: i64::from(frame.height),
        };
        let mut covers: Vec<Rect> = Vec::new();
        let mut culled = HashSet::new();

        // Frame layers are submitted from back to front. Reversing them gives
        // us the topmost pixels first and lets each solid region cover lower
        // layers without a second occluder-collection pass.
        for (index, layer) in frame.layers.iter().enumerate().rev() {
            if layer.hidden {
                culled.insert(layer.id);
                continue;
            }

            // Shadows count for visibility. Clip them to the output before
            // checking containment so an off-screen shadow cannot prevent a
            // safe cull and an in-viewport shadow cannot be lost.
            let bounds = clipped(render_bounds(layer), viewport);
            if bounds.is_some_and(|bounds| covers.iter().any(|cover| cover.contains(bounds))) {
                culled.insert(layer.id);
                continue;
            }

            // Glass samples the composited scene. If it remains visible, no
            // lower cover is valid. A glass layer already covered above was
            // returned by the branch above and can be dropped safely.
            if is_glass(layer) {
                covers.clear();
                continue;
            }

            let Some(cover) = clipped(opaque_rect(layer, frame), viewport) else {
                continue;
            };
            // Avoid reading a single alpha byte if there is no potential
            // saving, e.g. one small editor over a full-size wallpaper.
            let useful = frame.layers[..index].iter().any(|lower| {
                !lower.hidden
                    && clipped(render_bounds(lower), viewport)
                        .is_some_and(|bounds| cover.contains(bounds))
            });
            if useful && self.opaque(layer) {
                covers.push(cover);
            }
        }
        culled
    }

    fn opaque(&mut self, layer: &Layer) -> bool {
        if layer.hidden || is_glass(layer) || matches!(layer.kind, 1 | crate::wire::PANEL) {
            return false;
        }
        let now = Instant::now();
        if let Some(entry) = self.entries.get_mut(&layer.id) {
            if entry.revision == layer.revision {
                return entry.opaque;
            }
            // Video surfaces often advance their revision every frame. Avoid
            // rescanning a full 4K/5K alpha plane at refresh rate. Treat a
            // rapidly changing revision as non-occluding until its bounded
            // recheck, preserving correctness if it becomes transparent.
            if now.duration_since(entry.checked) < Duration::from_millis(250) {
                entry.checked = now;
                return false;
            }
        }
        let expected = layer
            .width
            .checked_mul(layer.height)
            .and_then(|pixels| pixels.checked_mul(4))
            .map(|bytes| bytes as usize);
        // Imported DMA-BUF layers have no CPU pixel vector and take this safe
        // path. A malformed or very large buffer must not stall the compositor.
        let value = expected.is_some_and(|bytes| bytes == layer.pixels.len())
            && layer.pixels.len() <= 128 * 1024 * 1024
            && layer.pixels.chunks_exact(4).all(|pixel| pixel[3] == 255);
        self.entries.insert(
            layer.id,
            Entry {
                revision: layer.revision,
                opaque: value,
                checked: now,
            },
        );
        value
    }
}

#[derive(Clone, Copy, Debug)]
struct Rect {
    x: i64,
    y: i64,
    width: i64,
    height: i64,
}

impl Rect {
    fn is_empty(self) -> bool {
        self.width <= 0 || self.height <= 0
    }

    fn contains(self, inner: Self) -> bool {
        !self.is_empty()
            && !inner.is_empty()
            && inner.x >= self.x
            && inner.y >= self.y
            && inner.x + inner.width <= self.x + self.width
            && inner.y + inner.height <= self.y + self.height
    }
}

fn rect(layer: &Layer) -> Rect {
    let [width, height] = layer.destination.unwrap_or([layer.width, layer.height]);
    Rect {
        x: i64::from(layer.x),
        y: i64::from(layer.y),
        width: i64::from(width),
        height: i64::from(height),
    }
}

fn clipped(rect: Rect, viewport: Rect) -> Option<Rect> {
    let x = rect.x.max(viewport.x);
    let y = rect.y.max(viewport.y);
    let right = (rect.x + rect.width).min(viewport.x + viewport.width);
    let bottom = (rect.y + rect.height).min(viewport.y + viewport.height);
    let clipped = Rect {
        x,
        y,
        width: right - x,
        height: bottom - y,
    };
    (!clipped.is_empty()).then_some(clipped)
}

fn is_glass(layer: &Layer) -> bool {
    matches!(layer.kind, 4 | 5)
}

fn render_bounds(layer: &Layer) -> Rect {
    let mut bounds = rect(layer);
    let padding = if layer.fullscreen || matches!(layer.kind, 1 | crate::wire::PANEL) {
        0
    } else {
        62
    };
    bounds.x -= padding;
    bounds.y -= padding;
    bounds.width += padding * 2;
    bounds.height += padding * 2;
    bounds
}

fn opaque_rect(layer: &Layer, frame: &Frame) -> Rect {
    let mut rect = rect(layer);
    if !layer.fullscreen {
        let scale = if frame.scale_milli == 0 {
            crate::display::automatic(frame.width, frame.height)
        } else {
            frame.scale_milli as f32 / 1000.
        };
        let radius = if layer.kind == 0 {
            18.0
        } else {
            crate::display::WINDOW_RADIUS * scale
        };
        // Account for the rounded shader edge and one extra interpolated
        // pixel. This keeps the culler conservative at fractional scales.
        let inset = (radius + 2.0).ceil() as i64;
        rect.x += inset;
        rect.y += inset;
        rect.width -= inset * 2;
        rect.height -= inset * 2;
    }
    rect
}
