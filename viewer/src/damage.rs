//! Damage applies to our persistent RGBA scene only. A newly acquired swapchain
//! image always gets the complete scene, including the independent cursor.
use super::{Frame, Op};
use crate::wire::{Layer, PANEL};
use std::collections::HashSet;

pub(super) type Rect = [u32; 4];
const GLASS_LIMIT: u64 = 16 * 1024 * 1024;

fn clip([x, y, r, b]: [i64; 4], frame: &Frame) -> Option<Rect> {
    let x = x.max(0);
    let y = y.max(0);
    let r = r.min(frame.width.into());
    let b = b.min(frame.height.into());
    (x < r && y < b).then_some([x as u32, y as u32, (r - x) as u32, (b - y) as u32])
}

fn union(a: Option<Rect>, b: Option<Rect>) -> Option<Rect> {
    let (Some([x, y, w, h]), Some([i, j, u, v])) = (a, b) else {
        return a.or(b);
    };
    let (left, top) = (x.min(i), y.min(j));
    Some([
        left,
        top,
        (x + w).max(i + u) - left,
        (y + h).max(j + v) - top,
    ])
}

pub(super) fn intersect([x, y, w, h]: Rect, [i, j, u, v]: Rect) -> Option<Rect> {
    let (left, top) = (x.max(i), y.max(j));
    let (right, bottom) = ((x + w).min(i + u), (y + h).min(j + v));
    if left >= right || top >= bottom {
        return None;
    }
    Some([left, top, right - left, bottom - top])
}

pub(super) fn lens(frame: &Frame, [x, y, w, h]: [f32; 4], pad: i64) -> Option<Rect> {
    clip(
        [
            x.floor() as i64 - pad,
            y.floor() as i64 - pad,
            (x + w).ceil() as i64 + pad,
            (y + h).ceil() as i64 + pad,
        ],
        frame,
    )
}

#[derive(PartialEq, Clone)]
struct State {
    id: u64,
    revision: u64,
    x: i32,
    y: i32,
    dest: [u32; 2],
    size: [u32; 2],
    kind: u8,
    fullscreen: bool,
    hidden: bool,
    culled: bool,
}
impl State {
    fn area(&self, frame: &Frame) -> Option<Rect> {
        let (x, y) = (i64::from(self.x), i64::from(self.y));
        let pad = if self.fullscreen || matches!(self.kind, 1 | PANEL) {
            0
        } else {
            62
        };
        clip(
            [
                x - pad,
                y - pad,
                x + i64::from(self.dest[0]) + pad,
                y + i64::from(self.dest[1]) + pad,
            ],
            frame,
        )
    }

    fn patch(&self, layer: &Layer, base: u64, frame: &Frame) -> Option<Rect> {
        let Some((_, [x, y, w, h])) = layer.damage.filter(|(rev, _)| *rev == base) else {
            return self.area(frame);
        };
        if w == 0 || h == 0 {
            return None;
        }
        // Expand in source space for linear filtering, then round outwards.
        let axis = |origin: i32, p: u32, n: u32, src: u32, dst: u32| {
            let scale = f64::from(dst) / f64::from(src.max(1));
            (
                i64::from(origin) + ((f64::from(p) - 1.) * scale).floor() as i64 - 1,
                i64::from(origin) + ((f64::from(p) + f64::from(n) + 1.) * scale).ceil() as i64 + 1,
            )
        };
        let (l, r) = axis(self.x, x, w, self.size[0], self.dest[0]);
        let (t, b) = axis(self.y, y, h, self.size[1], self.dest[1]);
        clip([l, t, r, b], frame)
    }
}

#[derive(PartialEq)]
struct Stack {
    scale: u32,
    shadows: bool,
    layers: Vec<State>,
}
impl Stack {
    fn changes(&self, old: &Self, frame: &Frame) -> Option<Rect> {
        let full = Some([0, 0, frame.width, frame.height]);
        if self.scale != old.scale
            || self.shadows != old.shadows
            || self.layers.len() != old.layers.len()
        {
            return full;
        }
        let mut dirty = None;
        for ((new, prev), l) in self.layers.iter().zip(&old.layers).zip(&frame.layers) {
            if new.id != prev.id
                || new.kind != prev.kind
                || new.fullscreen != prev.fullscreen
                || new.hidden != prev.hidden
                || new.culled != prev.culled
            {
                return full;
            }
            if new.hidden || new.culled {
                continue;
            }
            if (new.x, new.y, new.dest, new.size) != (prev.x, prev.y, prev.dest, prev.size) {
                dirty = union(dirty, union(prev.area(frame), new.area(frame)));
            } else if new.revision != prev.revision {
                dirty = union(dirty, new.patch(l, prev.revision, frame));
            }
        }
        dirty
    }
}

#[derive(Default)]
pub(super) struct History {
    previous: Option<Stack>,
    pub glass: Option<wgpu::Texture>,
    lens_id: Option<u64>,
}
pub(super) struct Plan {
    pub dirty: Option<Rect>,
    pub cache: Option<(usize, Rect)>,
    pub hit: bool,
}

impl History {
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn prepare(
        &mut self,
        frame: &Frame,
        ops: &[Op],
        culled: &HashSet<u64>,
        stable: bool,
    ) -> Plan {
        let full = Some([0, 0, frame.width, frame.height]);
        if !stable {
            self.clear();
            return Plan {
                dirty: full,
                cache: None,
                hit: false,
            };
        }
        let stack = Stack {
            scale: frame.scale_milli,
            shadows: frame.fps_limit != 30,
            layers: frame
                .layers
                .iter()
                .map(|l| State {
                    id: l.id,
                    revision: l.revision,
                    x: l.x,
                    y: l.y,
                    dest: l.destination.unwrap_or([l.width, l.height]),
                    size: [l.width, l.height],
                    kind: l.kind,
                    fullscreen: l.fullscreen,
                    hidden: l.hidden,
                    culled: culled.contains(&l.id),
                })
                .collect(),
        };
        let old = self.previous.replace(stack);
        let current = self.previous.as_ref().unwrap();
        let mut dirty = old.as_ref().map_or(full, |old| current.changes(old, frame));
        // Cache the largest eligible lens after its shadow and refraction,
        // before drawing its text. A single bounded texture per output.
        let budget = match frame.fps_limit {
            30 | 60 => 0,
            90 => GLASS_LIMIT / 2,
            _ => GLASS_LIMIT,
        };
        let candidate = ops
            .iter()
            .enumerate()
            .filter_map(|(i, op)| {
                let Op::Glass(id, rect) = *op else {
                    return None;
                };
                let rect = lens(frame, rect, 0)?;
                let bytes = u64::from(rect[2]) * u64::from(rect[3]) * 4;
                (bytes <= budget).then_some((bytes, i, id, rect))
            })
            .max_by_key(|item| item.0);
        let hit = candidate.is_some_and(|(_, _, id, bounds)| {
            if self.lens_id != Some(id) {
                return false;
            }
            let Some(old) = old.as_ref() else {
                return false;
            };
            let Some(texture) = self.glass.as_ref() else {
                return false;
            };
            if texture.width() != bounds[2]
                || texture.height() != bounds[3]
                || old.scale != current.scale
                || old.shadows != current.shadows
                || old.layers.len() != current.layers.len()
            {
                return false;
            }
            // Active-window shadow intensity also depends on upper layers.
            for (prev, new) in old.layers.iter().zip(&current.layers) {
                if (
                    prev.id,
                    prev.hidden,
                    prev.kind,
                    prev.fullscreen,
                    prev.culled,
                ) != (new.id, new.hidden, new.kind, new.fullscreen, new.culled)
                {
                    return false;
                }
            }
            let Some(idx) = current.layers.iter().position(|l| l.id == id) else {
                return false;
            };
            let mut layer = current.layers[idx].clone();
            layer.revision = old.layers[idx].revision;
            old.layers[..idx] == current.layers[..idx] && layer == old.layers[idx]
        });
        if !hit {
            self.lens_id = None;
            // Keep the allocation for a new backdrop of the same size.
            if !candidate.is_some_and(|(_, _, _, rect)| {
                self.glass
                    .as_ref()
                    .is_some_and(|t| t.width() == rect[2] && t.height() == rect[3])
            }) {
                self.glass = None;
            }
        }
        let cache = candidate.map(|(_, i, _, bounds)| (i, bounds));
        if let Some(area) = dirty {
            // Backdrop sampling reaches beyond the repaint rectangle. Rebuild
            // the full lower scene if any uncached lens could see the damage.
            for (i, op) in ops.iter().enumerate() {
                if let Op::Glass(_, rect) = *op {
                    if hit && cache.is_some_and(|(index, _)| index == i) {
                        continue;
                    }
                    if lens(frame, rect, 48)
                        .and_then(|halo| intersect(halo, area))
                        .is_some()
                    {
                        dirty = full;
                        break;
                    }
                }
            }
        }
        if dirty == full {
            // The full-scene path saves the composited lens before drawing text.
            self.lens_id = candidate.map(|(_, _, id, _)| id);
        }
        Plan { dirty, cache, hit }
    }

    // Copy the post-glass pixels, including antialiased edges, without
    // recomputing the lens or accumulating opacity on subsequent frames.
    pub fn copy(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        scene: &wgpu::Texture,
        bounds: Rect,
        area: Rect,
        restore: bool,
    ) -> u64 {
        let texture = self.glass.get_or_insert_with(|| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some("Vetrune glass cache"),
                size: wgpu::Extent3d {
                    width: bounds[2],
                    height: bounds[3],
                    depth_or_array_layers: 1,
                },
                dimension: wgpu::TextureDimension::D2,
                mip_level_count: 1,
                sample_count: 1,
                format: scene.format(),
                usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            })
        });
        let [x, y, width, height] = area;
        let a = wgpu::TexelCopyTextureInfo {
            origin: wgpu::Origin3d { x, y, z: 0 },
            ..scene.as_image_copy()
        };
        let b = wgpu::TexelCopyTextureInfo {
            origin: wgpu::Origin3d {
                x: x - bounds[0],
                y: y - bounds[1],
                z: 0,
            },
            ..texture.as_image_copy()
        };
        let (src, dst) = if restore { (b, a) } else { (a, b) };
        encoder.copy_texture_to_texture(
            src,
            dst,
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        u64::from(width) * u64::from(height) * 4
    }
}
