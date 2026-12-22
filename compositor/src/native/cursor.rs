//! Cursor planes for the legacy KMS path. The compositor invalidates these
//! buffers on every modeset, hotplug, seat change and lock.
use super::{devices::Devices, kms::Output, Card};
use drm::{
    buffer::{Buffer, DrmFourcc},
    control::{crtc, dumbbuffer::DumbBuffer, Device as ControlDevice},
    Device, DriverCapability,
};
use smithay::input::pointer::CursorIcon;
use std::io;
use std::rc::Rc;

pub(super) const CURSOR_WIDTH: usize = 16;
pub(super) const CURSOR_HEIGHT: usize = 22;

pub(super) const POINTER: [&str; 22] = [
    "#",
    "##",
    "#.#",
    "#..#",
    "#...#",
    "#....#",
    "#.....#",
    "#......#",
    "#.......#",
    "#........#",
    "#.........#",
    "#..........#",
    "#...........#",
    "#............#",
    "#......########",
    "#...#...#",
    "#..# #...#",
    "#.#  #...#",
    "##    #...#",
    "#     #...#",
    "       ###",
    "",
];

pub(super) fn icon_index(icon: CursorIcon) -> usize {
    match icon {
        CursorIcon::EwResize => 1,
        CursorIcon::NsResize => 2,
        CursorIcon::NwseResize => 3,
        CursorIcon::NeswResize => 4,
        _ => 0,
    }
}

pub(super) fn hotspot(icon: CursorIcon, scale: f32) -> (i32, i32) {
    if !matches!(
        icon,
        CursorIcon::EwResize
            | CursorIcon::NsResize
            | CursorIcon::NwseResize
            | CursorIcon::NeswResize
    ) {
        return (0, 0);
    }
    (
        (CURSOR_WIDTH as f32 * scale * 0.5).round() as i32,
        (CURSOR_HEIGHT as f32 * scale * 0.5).round() as i32,
    )
}

fn resize_filled(icon: CursorIcon, x: i32, y: i32) -> bool {
    // Pixel pairs on either side of the hotspot form a centred shaft.
    let dx = x.min(15 - x);
    let dy = y.min(21 - y);
    match icon {
        CursorIcon::EwResize => dx >= 1 && (dy == 10 || (dx <= 5 && dy >= 11 - dx)),
        CursorIcon::NsResize => dy >= 1 && (dx == 7 || (dy <= 5 && dx >= 8 - dy)),
        CursorIcon::NwseResize | CursorIcon::NeswResize => {
            let x = if icon == CursorIcon::NeswResize {
                15 - x
            } else {
                x
            };
            let y = y - 3;
            (1..=14).contains(&x)
                && (1..=14).contains(&y)
                && ((x - y).abs() <= 1 || x + y <= 7 || x + y >= 23)
        }
        _ => false,
    }
}

fn pixel(icon: CursorIcon, x: usize, y: usize) -> Option<[u8; 4]> {
    if matches!(icon, CursorIcon::Default) {
        return match POINTER[y].as_bytes().get(x).copied() {
            Some(b'#') => Some([255, 255, 255, 255]),
            Some(b'.') => Some([18, 21, 28, 255]),
            _ => None,
        };
    }
    let filled = resize_filled(icon, x as i32, y as i32);
    if filled {
        return Some([255, 255, 255, 255]);
    }
    for dy in -1..=1 {
        for dx in -1..=1 {
            if dx == 0 && dy == 0 {
                continue;
            }
            let nx = x as i32 + dx;
            let ny = y as i32 + dy;
            if (0..CURSOR_WIDTH as i32).contains(&nx)
                && (0..CURSOR_HEIGHT as i32).contains(&ny)
                && resize_filled(icon, nx, ny)
            {
                return Some([18, 21, 28, 255]);
            }
        }
    }
    None
}

pub(super) fn paint_rgba(icon: CursorIcon, pixels: &mut [u8; CURSOR_WIDTH * CURSOR_HEIGHT * 4]) {
    pixels.fill(0);
    for y in 0..CURSOR_HEIGHT {
        for x in 0..CURSOR_WIDTH {
            let Some(color) = pixel(icon, x, y) else {
                continue;
            };
            let offset = (y * CURSOR_WIDTH + x) * 4;
            pixels[offset..offset + 4].copy_from_slice(&color);
        }
    }
}

struct CursorSurface {
    card: Card,
    crtc: crtc::Handle,
    buffer: DumbBuffer,
    position: Option<(i32, i32)>,
    scale: f32,
    icon: CursorIcon,
    hotspot: (i32, i32),
}

// The rest of this backend uses legacy set_crtc/page_flip. Use the matching
// cursor ioctls, without taking over the primary plane from Vulkan WSI.
#[allow(deprecated)]
impl CursorSurface {
    fn new(card: &Card, output: &Output, icon: CursorIcon) -> io::Result<Self> {
        // WSI can pick a different route than the one selected by KMS.
        // Never install a pointer on another display's CRTC.
        let encoder = card
            .get_connector(output.connector, false)?
            .current_encoder()
            .ok_or_else(|| io::Error::other("no active encoder"))?;
        if card.get_encoder(encoder)?.crtc() != Some(output.crtc) {
            return Err(io::Error::other("display route changed"));
        }
        // Some drivers accept only the precise padded cursor dimensions.
        let dimension = |cap| {
            card.get_driver_capability(cap)
                .ok()
                .filter(|n| (1..=1024).contains(n))
                .unwrap_or(64) as u32
        };
        let size = (
            dimension(DriverCapability::CursorWidth),
            dimension(DriverCapability::CursorHeight),
        );
        let (w, h) = output.mode.size();
        let scale = crate::display::scale(w.into(), h.into());
        let mut surface = Self {
            card: card.clone(),
            crtc: output.crtc,
            buffer: card.create_dumb_buffer(size, DrmFourcc::Argb8888, 32)?,
            position: None,
            scale,
            icon,
            hotspot: hotspot(icon, scale),
        };
        let width = (16.0 * scale).round().max(1.) as usize;
        let height = (22.0 * scale).round().max(1.) as usize;
        let pitch = surface.buffer.pitch() as usize;
        if width > size.0 as usize || height > size.1 as usize || pitch < 4 * width {
            return Err(io::Error::other("cursor too large for plane"));
        }
        surface.paint(width, height, pitch)?;
        Ok(surface)
    }

    fn paint(&mut self, width: usize, height: usize, pitch: usize) -> io::Result<()> {
        let mut mapping = self.card.map_dumb_buffer(&mut self.buffer)?;
        if mapping.len() < pitch * height {
            return Err(io::Error::other("short cursor mapping"));
        }
        mapping.fill(0);
        for y in 0..height {
            let sy = y * CURSOR_HEIGHT / height;
            for x in 0..width {
                let sx = x * CURSOR_WIDTH / width;
                let Some([r, g, b, a]) = pixel(self.icon, sx, sy) else {
                    continue;
                };
                let offset = y * pitch + 4 * x;
                mapping[offset..offset + 4].copy_from_slice(&[b, g, r, a]);
            }
        }
        Ok(())
    }

    fn set_icon(&mut self, icon: CursorIcon) -> io::Result<()> {
        if self.icon == icon {
            return Ok(());
        }
        let width = (CURSOR_WIDTH as f32 * self.scale).round().max(1.) as usize;
        let height = (CURSOR_HEIGHT as f32 * self.scale).round().max(1.) as usize;
        let pitch = self.buffer.pitch() as usize;
        self.icon = icon;
        self.hotspot = hotspot(icon, self.scale);
        self.paint(width, height, pitch)?;
        if let Some(position) = self.position {
            self.card
                .set_cursor2(self.crtc, Some(&self.buffer), self.hotspot)?;
            self.card.move_cursor(self.crtc, position)?;
        }
        Ok(())
    }

    fn place(&mut self, next: Option<(i32, i32)>) -> io::Result<()> {
        if self.position == next {
            return Ok(());
        }
        if let Some(position) = next {
            if self.position.is_none() {
                self.card
                    .set_cursor2(self.crtc, Some(&self.buffer), self.hotspot)?;
                // Do not leave the plane marked active when the first move is
                // rejected.  The caller may immediately fall back to the
                // software cursor and drop this surface.
                if let Err(error) = self.card.move_cursor(self.crtc, position) {
                    let _ = self
                        .card
                        .set_cursor2(self.crtc, None::<&DumbBuffer>, (0, 0));
                    return Err(error);
                }
                self.position = next;
                return Ok(());
            }
            self.card.move_cursor(self.crtc, position)?;
        } else {
            self.card
                .set_cursor2(self.crtc, None::<&DumbBuffer>, (0, 0))?;
        }
        self.position = next;
        Ok(())
    }
}

impl Drop for CursorSurface {
    fn drop(&mut self) {
        let _ = self.place(None);
        let _ = self.card.destroy_dumb_buffer(self.buffer);
    }
}

pub(super) struct Cursors {
    enabled: bool,
    failed: bool,
    surfaces: Vec<CursorSurface>,
}

impl Default for Cursors {
    fn default() -> Self {
        Self {
            enabled: std::env::var("VETRUNE_HW_CURSOR").as_deref() != Ok("0"),
            failed: false,
            surfaces: Vec::new(),
        }
    }
}

impl Cursors {
    pub(super) fn clear(&mut self) {
        self.surfaces.clear();
        self.failed = false;
    }

    /// False requests a software cursor until the next output reconfiguration.
    pub(super) fn update(
        &mut self,
        devices: &Devices,
        modes: &[Output],
        pos: Option<(i32, i32)>,
        icon: CursorIcon,
    ) -> bool {
        // Mirror destinations share the software pointer with the primary
        // so scaling, bars and the click location always agree.
        if !self.enabled || self.failed || modes.iter().any(|m| m.mirror) {
            return pos.is_none();
        }
        let active = pos.and_then(|(x, y)| {
            modes.iter().find_map(|output| {
                let (w, h) = output.mode.size();
                let (dx, dy) = (x - output.position.0, y - output.position.1);
                ((0..i32::from(w)).contains(&dx) && (0..i32::from(h)).contains(&dy))
                    .then_some((output, (dx, dy)))
            })
        });
        match self.place(devices, active, icon) {
            Ok(()) => true,
            Err(e) => {
                eprintln!("Vetrune DRM: using software cursor ({e})");
                self.surfaces.clear();
                self.failed = true;
                false
            }
        }
    }

    fn place(
        &mut self,
        devices: &Devices,
        active: Option<(&Output, (i32, i32))>,
        icon: CursorIcon,
    ) -> io::Result<()> {
        for surface in &mut self.surfaces {
            if active.is_none_or(|(output, _)| {
                output.crtc != surface.crtc
                    || !Rc::ptr_eq(&devices.get(output).card.0, &surface.card.0)
            }) {
                surface.place(None)?;
            }
        }
        let Some((output, position)) = active else {
            return Ok(());
        };
        let card = &devices.get(output).card;
        if let Some(surface) = self
            .surfaces
            .iter_mut()
            .find(|s| s.crtc == output.crtc && Rc::ptr_eq(&s.card.0, &card.0))
        {
            surface.set_icon(icon)?;
            return surface.place(Some(position));
        }
        let mut surface = CursorSurface::new(card, output, icon)?;
        surface.place(Some(position))?;
        eprintln!("Vetrune DRM: hardware cursor on {}", output.name);
        self.surfaces.push(surface);
        Ok(())
    }
}
