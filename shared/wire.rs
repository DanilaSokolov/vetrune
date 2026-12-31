//! Frame stream v1. Little-endian integers, premultiplied RGBA8 in top-to-bottom order.
//! Every message carries the entire stacking order. The pixel rectangle is relative to
//! the previous *sent* revision, so producer-side coalescing cannot lose patches.
#![allow(dead_code)]
use std::{
    io::{self, Read, Write},
    sync::Arc,
};
/// Resting positions in logical points, matching the shell's pinned icons,
/// then the divider, Downloads and Trash. Both animation paths use this order.
pub fn dock_offset(kind: u8) -> f32 {
    let index = match kind {
        2 => 0,  // Files
        4 => 1,  // Applications
        8 => 2,  // Editor
        5 => 3,  // Terminal
        9 => 4,  // Calendar
        10 => 5, // Notes
        11 => 6, // Mail
        7 => 7,  // Store
        3 => 8,  // Settings
        6 => 10, // Trash
        _ => return 0.,
    };
    (index as f32 - 5.0) * 68. + if index >= 9 { 7. } else { -7. }
}

/// A third-party layer-shell panel, without window chrome or motion.
pub const PANEL: u8 = 12;
const MAGIC: u32 = u32::from_le_bytes(*b"THL1");
// The first layer's kind occupies only the low byte. Old THL1 readers
// truncate it to u8, so frame hints don't change the stream layout.
const ECO_GLASS: u32 = 1 << 8;
// A fullscreen client must cover the complete output, including its corners.
const FULLSCREEN: u32 = 1 << 9;
// Cursor hints live in currently unused kind bits. Old THL1 readers only
// consume the low byte, so these hints do not alter their layer semantics.
const CURSOR_SHIFT: u32 = 10;
const CURSOR_MASK: u32 = 0b111 << CURSOR_SHIFT;
// Bits 13..14 are free between the cursor and tooltip fields in THL1.
// Zero is the old stream, which only signalled the eco-glass hint.
const RATE_SHIFT: u32 = 13;
// On the first non-tooltip layer use the high halfword for a scale
// in thousandths. The top bit keeps old viewers from mistaking the
// hint for a valid tooltip height. Older producers send no hint.
const SCALE_HINT: u32 = 1 << 15;
// Budget enough room for a 5K desktop and multiple overlapping 5K windows.
const MAX_BYTES: usize = 384 * 1024 * 1024;
// Compositor-owned IDs, outside the Wayland object ID space.
pub const LOCK_BACKDROP: u64 = u64::MAX - 1;
pub const LOCK_CARD: u64 = u64::MAX - 2;

#[repr(u8)]
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub enum CursorIcon {
    #[default]
    Default = 0,
    EwResize = 1,
    NsResize = 2,
    NwseResize = 3,
    NeswResize = 4,
}

impl CursorIcon {
    fn encode(self) -> u32 {
        u32::from(self as u8)
    }

    fn decode(value: u32) -> Self {
        match value {
            0 => Self::Default,
            1 => Self::EwResize,
            2 => Self::NsResize,
            3 => Self::NwseResize,
            4 => Self::NeswResize,
            _ => Self::Default,
        }
    }
}

#[derive(Clone, Default, Debug, PartialEq)]
pub struct Frame {
    pub scale_milli: u32,
    pub width: u32,
    pub height: u32,
    pub overlay: Option<[i32; 4]>,
    pub flat_overlay: bool,
    pub eco_glass: bool,
    pub fps_limit: u32,
    pub cursor: CursorIcon,
    pub layers: Vec<Layer>,
}
#[derive(Clone, Default, Debug, PartialEq)]
pub struct Layer {
    pub id: u64,
    pub revision: u64,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub kind: u8,
    pub fullscreen: bool,
    /// Top strip of the transparent Dock surface to composite above clients.
    /// Encoded in the high 16 bits of kind so old viewers keep drawing normally.
    pub tooltip_rows: u16,
    pub hidden: bool,
    pub pixels: Arc<Vec<u8>>,
    /// Native compositor only. Keep the shared texture's dimensions intact
    /// while projecting its logical bounds onto each scanout. Not serialized.
    pub logical_rect: Option<[i32; 4]>,
    pub destination: Option<[u32; 2]>,
    /// Native/export and decoder hint (base revision and x, y, width, height).
    /// The wire encoder may reuse this rectangle when its baseline matches.
    pub damage: Option<(u64, [u32; 4])>,
}
fn require(ok: bool) -> io::Result<()> {
    if ok {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid Vetrune layer stream",
        ))
    }
}
fn size(w: u32, h: u32) -> io::Result<usize> {
    require((1..=8192).contains(&w) && (1..=8192).contains(&h))?;
    Ok(w as usize * h as usize * 4)
}
fn previous<'a>(frame: &'a Frame, layer: &Layer) -> Option<&'a Layer> {
    frame
        .layers
        .iter()
        .find(|l| l.id == layer.id && l.width == layer.width && l.height == layer.height)
}

fn patch(layer: &Layer, old: Option<&Layer>) -> [u32; 4] {
    let Some(old) = old else {
        return [0, 0, layer.width, layer.height];
    };
    if old.revision == layer.revision {
        return [0; 4];
    }
    // A coalesced viewer frame may skip revisions. Trust native damage
    // only against the exact retained base, otherwise compare snapshots.
    if let Some((base, rect @ [x, y, w, h])) = layer.damage {
        if base == old.revision
            && w > 0
            && h > 0
            && x.checked_add(w).is_some_and(|r| r <= layer.width)
            && y.checked_add(h).is_some_and(|b| b <= layer.height)
            && (w < layer.width || h < layer.height)
        {
            return rect;
        }
    }
    let (w, h) = (layer.width as usize, layer.height as usize);
    let (mut x0, mut x1, mut y0, mut y1) = (w, 0, h, 0);
    // Slice equality uses memcmp. Narrow the changed rows in 64-byte chunks.
    for (y, (a, b)) in layer
        .pixels
        .chunks_exact(w * 4)
        .zip(old.pixels.chunks_exact(w * 4))
        .enumerate()
    {
        if a == b {
            continue;
        }
        y0 = y0.min(y);
        y1 = y + 1;
        if x0 > 0 {
            if let Some(i) = a[..x0 * 4]
                .chunks(64)
                .zip(b[..x0 * 4].chunks(64))
                .position(|(a, b)| a != b)
            {
                x0 = i * 16;
            }
        }
        if x1 < w {
            if let Some(i) = a[x1 * 4..]
                .rchunks(64)
                .zip(b[x1 * 4..].rchunks(64))
                .position(|(a, b)| a != b)
            {
                x1 = w - i * 16;
            }
        }
    }
    if y1 == 0 {
        [0; 4]
    } else {
        [x0 as u32, y0 as u32, (x1 - x0) as u32, (y1 - y0) as u32]
    }
}
impl Frame {
    pub fn same_scene(&self, other: &Self) -> bool {
        self.scale_milli == other.scale_milli
            && self.width == other.width
            && self.height == other.height
            && self.overlay == other.overlay
            && self.flat_overlay == other.flat_overlay
            && self.eco_glass == other.eco_glass
            && self.fps_limit == other.fps_limit
            && self.cursor == other.cursor
            && self.layers.len() == other.layers.len()
            && self.layers.iter().zip(&other.layers).all(|(a, b)| {
                (
                    a.logical_rect,
                    a.destination,
                    a.id,
                    a.revision,
                    a.x,
                    a.y,
                    a.width,
                    a.height,
                    a.kind,
                    a.fullscreen,
                    a.tooltip_rows,
                    a.hidden,
                ) == (
                    b.logical_rect,
                    b.destination,
                    b.id,
                    b.revision,
                    b.x,
                    b.y,
                    b.width,
                    b.height,
                    b.kind,
                    b.fullscreen,
                    b.tooltip_rows,
                    b.hidden,
                )
            })
    }
    pub fn write(&self, old: &Frame, out: &mut impl Write) -> io::Result<()> {
        size(self.width, self.height)?;
        require(self.layers.len() <= 256)?;
        // A negative height marks a shadowless notification. This preserves
        // the THL1 frame size and older readers ignore the optional overlay.
        let mut overlay = self.overlay.unwrap_or_default();
        if self.flat_overlay && overlay[3] > 0 {
            overlay[3] = -overlay[3];
        }
        let overlay = overlay.map(|v| v as u32);
        let mut remaining = MAX_BYTES;
        for n in [MAGIC, self.width, self.height, self.layers.len() as u32]
            .into_iter()
            .chain(overlay)
        {
            out.write_all(&n.to_le_bytes())?;
        }
        let mut send_scale = (750..=3000).contains(&self.scale_milli);
        for (index, l) in self.layers.iter().enumerate() {
            let hint = if index == 0 && self.eco_glass {
                ECO_GLASS
            } else {
                0
            };
            let cursor = if index == 0 {
                self.cursor.encode() << CURSOR_SHIFT
            } else {
                0
            };
            let rate = if index == 0 {
                match self.fps_limit {
                    30 => 1,
                    60 => 2,
                    90 => 3,
                    _ => 0,
                }
            } else {
                0
            };
            let len = size(l.width, l.height)?;
            require(len <= remaining && len == l.pixels.len())?;
            remaining -= len;
            let rect = patch(l, previous(old, l));
            let rows_or_scale = if send_scale && l.tooltip_rows == 0 {
                send_scale = false;
                SCALE_HINT | ((0x8000 | self.scale_milli) << 16)
            } else {
                u32::from(l.tooltip_rows) << 16
            };
            out.write_all(&l.id.to_le_bytes())?;
            out.write_all(&l.revision.to_le_bytes())?;
            for n in [
                l.x as u32,
                l.y as u32,
                l.width,
                l.height,
                l.kind as u32
                    | hint
                    | cursor
                    | (rate << RATE_SHIFT)
                    | rows_or_scale
                    | if l.fullscreen { FULLSCREEN } else { 0 },
                l.hidden as u32,
            ]
            .into_iter()
            .chain(rect)
            {
                out.write_all(&n.to_le_bytes())?;
            }
            let [x, y, w, h] = rect.map(|n| n as usize);
            for row in y..y + h {
                let start = (row * l.width as usize + x) * 4;
                out.write_all(&l.pixels[start..start + w * 4])?;
            }
        }
        out.flush()
    }
    pub fn read(old: &Frame, input: &mut impl Read) -> io::Result<Self> {
        fn read32(r: &mut impl Read) -> io::Result<u32> {
            let mut bytes = [0; 4];
            r.read_exact(&mut bytes)?;
            Ok(u32::from_le_bytes(bytes))
        }
        fn read64(r: &mut impl Read) -> io::Result<u64> {
            let mut bytes = [0; 8];
            r.read_exact(&mut bytes)?;
            Ok(u64::from_le_bytes(bytes))
        }
        require(read32(input)? == MAGIC)?;
        let (width, height, count) = (read32(input)?, read32(input)?, read32(input)?);
        size(width, height)?;
        require(count <= 256)?;
        let mut overlay = [0i32; 4];
        for n in &mut overlay {
            *n = read32(input)? as i32;
        }
        let flat_overlay = overlay[3] < 0;
        require(overlay[3] != i32::MIN)?;
        overlay[3] = overlay[3].abs();
        let overlay = (overlay[2] > 0 && overlay[3] > 0).then_some(overlay);
        let mut layers: Vec<Layer> = vec![];
        let mut remaining = MAX_BYTES;
        let mut eco_glass = false;
        let mut fps_limit = 180;
        let mut cursor = CursorIcon::default();
        let mut scale_milli = 0;
        for index in 0..count {
            let tooltip_rows;
            let fullscreen;
            let mut l = Layer {
                id: read64(input)?,
                revision: read64(input)?,
                x: read32(input)? as i32,
                y: read32(input)? as i32,
                width: read32(input)?,
                height: read32(input)?,
                kind: {
                    let raw = read32(input)?;
                    if index == 0 {
                        eco_glass = raw & ECO_GLASS != 0;
                        fps_limit = match (raw >> RATE_SHIFT) & 3 {
                            1 => 30,
                            2 => 60,
                            3 => 90,
                            _ if eco_glass => 60,
                            _ => 180,
                        };
                        cursor = CursorIcon::decode((raw & CURSOR_MASK) >> CURSOR_SHIFT);
                    }
                    tooltip_rows = if raw & SCALE_HINT != 0 {
                        require(scale_milli == 0)?;
                        scale_milli = (raw >> 16) & 0x7fff;
                        require((750..=3000).contains(&scale_milli))?;
                        0
                    } else {
                        (raw >> 16) as u16
                    };
                    fullscreen = raw & FULLSCREEN != 0;
                    raw as u8
                },
                tooltip_rows,
                fullscreen,
                hidden: read32(input)? != 0,
                ..Default::default()
            };
            let len = size(l.width, l.height)?;
            require(len <= remaining && !layers.iter().any(|other| other.id == l.id))?;
            remaining -= len;
            let (x, y, w, h) = (
                read32(input)?,
                read32(input)?,
                read32(input)?,
                read32(input)?,
            );
            require(
                x <= l.width
                    && w <= l.width - x
                    && y <= l.height
                    && h <= l.height - y
                    && (w == 0) == (h == 0),
            )?;
            if w == l.width && h == l.height {
                let mut buf = vec![0; len];
                input.read_exact(&mut buf)?;
                l.pixels = Arc::new(buf);
            } else {
                let base = previous(old, &l).ok_or(io::ErrorKind::InvalidData)?;
                l.pixels = base.pixels.clone();
                l.damage = Some((base.revision, [x, y, w, h]));
                if h > 0 {
                    require(base.revision != l.revision)?;
                    let pixels = Arc::make_mut(&mut l.pixels);
                    for row in y..y + h {
                        let start = ((row * l.width + x) * 4) as usize;
                        input.read_exact(&mut pixels[start..start + (w * 4) as usize])?;
                    }
                }
            }
            layers.push(l);
        }
        Ok(Self {
            scale_milli,
            width,
            height,
            overlay,
            flat_overlay,
            eco_glass,
            fps_limit,
            cursor,
            layers,
        })
    }
}
