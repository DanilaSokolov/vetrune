//! Legacy-KMS scanout used by the native VT launcher.

use drm::{
    buffer::{Buffer as DrmBuffer, DrmFourcc},
    control::{
        connector, crtc, dumbbuffer::DumbBuffer, framebuffer, Device as ControlDevice, Event, Mode,
        ModeTypeFlags, PageFlipFlags,
    },
};
use std::{
    collections::HashMap,
    io,
    os::fd::{AsFd, AsRawFd},
};

use super::{Card, Result};

const MIN_WIDTH: u32 = 1024;
const MAX_WIDTH: u32 = 5120;
const MIN_HEIGHT: u32 = 720;
const MAX_HEIGHT: u32 = 2880;

#[derive(Clone)]
pub struct Output {
    pub connector: connector::Handle,
    pub name: String,
    pub mode: Mode,
    pub refresh: u32,
    pub(crate) crtc: crtc::Handle,
    /// Position in the logical DRM desktop.  The first connector starts at
    /// the origin and additional connectors are laid out left-to-right.
    pub(crate) position: (i32, i32),
    /// All modes advertised by the connector. The selected mode is kept in
    /// mode, while this inventory is retained for display settings and
    /// hotplug reconciliation.
    pub(crate) available_modes: Vec<Mode>,
    old_crtc: crtc::Info,
    old_connectors: Vec<connector::Handle>,
}

fn mode_key(mode: Mode) -> (u16, u16, u32) {
    (mode.size().0, mode.size().1, mode_refresh(mode))
}

pub(super) fn describe(outputs: &[Output]) -> Vec<crate::monitors::Monitor> {
    outputs
        .iter()
        .map(|output| crate::monitors::Monitor {
            name: output.name.clone(),
            x: output.position.0,
            y: output.position.1,
            mode: crate::monitors::Mode {
                width: u32::from(output.mode.size().0),
                height: u32::from(output.mode.size().1),
                refresh: output.refresh,
            },
            modes: output
                .available_modes
                .iter()
                .map(|mode| {
                    let (width, height) = mode.size();
                    crate::monitors::Mode {
                        width: u32::from(width),
                        height: u32::from(height),
                        refresh: mode_refresh(*mode),
                    }
                })
                .collect(),
        })
        .collect()
}

pub(super) fn configure(
    outputs: &[Output],
    settings: &[crate::monitors::Monitor],
) -> Result<Vec<Output>> {
    let mut configured = Vec::with_capacity(outputs.len());
    let mut used = std::collections::HashSet::new();

    for setting in settings {
        let Some((index, current)) = outputs
            .iter()
            .enumerate()
            .find(|(index, output)| !used.contains(index) && output.name == setting.name)
        else {
            return Err(format!("display is no longer connected: {}", setting.name).into());
        };
        let selected_key = (
            setting.mode.width,
            setting.mode.height,
            setting.mode.refresh,
        );
        let mode = current
            .available_modes
            .iter()
            .copied()
            .find(|mode| {
                let (width, height, refresh) = mode_key(*mode);
                (u32::from(width), u32::from(height), refresh) == selected_key
            })
            .ok_or_else(|| {
                format!(
                    "unsupported mode for {}: {}x{} @ {} mHz",
                    setting.name, setting.mode.width, setting.mode.height, setting.mode.refresh
                )
            })?;
        let mut output = current.clone();
        output.mode = mode;
        output.refresh = mode_refresh(mode);
        output.position = (setting.x, setting.y);
        configured.push(output);
        used.insert(index);
    }

    if used.len() != outputs.len() {
        return Err("incomplete monitor configuration".into());
    }
    Ok(configured)
}

pub(super) fn same_hardware(a: &[Output], b: &[Output]) -> bool {
    let mut left: Vec<_> = a
        .iter()
        .map(|output| {
            let mut modes: Vec<_> = output
                .available_modes
                .iter()
                .map(|mode| mode_key(*mode))
                .collect();
            modes.sort_unstable();
            (output.name.clone(), output.connector, output.crtc, modes)
        })
        .collect();
    let mut right: Vec<_> = b
        .iter()
        .map(|output| {
            let mut modes: Vec<_> = output
                .available_modes
                .iter()
                .map(|mode| mode_key(*mode))
                .collect();
            modes.sort_unstable();
            (output.name.clone(), output.connector, output.crtc, modes)
        })
        .collect();
    left.sort_by(|a, b| a.0.cmp(&b.0));
    right.sort_by(|a, b| a.0.cmp(&b.0));
    left == right
}

pub(super) fn same_configuration(a: &Output, b: &Output) -> bool {
    a.connector == b.connector && a.crtc == b.crtc && a.position == b.position && a.mode == b.mode
}

fn mode_refresh(mode: Mode) -> u32 {
    let (_, _, horizontal) = mode.hsync();
    let (_, _, vertical) = mode.vsync();
    let total = u64::from(horizontal) * u64::from(vertical) * u64::from(mode.vscan().max(1));
    if total == 0 || mode.clock() == 0 {
        return mode.vrefresh().saturating_mul(1000);
    }
    ((u64::from(mode.clock()) * 1_000_000 + total / 2) / total).min(u64::from(u32::MAX)) as u32
}

/// Work on a fresh copy of the confirmed layout so switching profiles can
/// always restore a higher rate. The driver supplies every timing we use.
pub(super) fn adaptive_refresh(outputs: &mut [Output], limit_hz: u32) {
    // Allow a nominal 60/90 Hz timing with fractional clock rounding.
    let ceiling = limit_hz * 1000 + 100;
    for output in outputs {
        if limit_hz >= 180 || output.refresh <= ceiling {
            continue;
        }
        let best = output
            .available_modes
            .iter()
            .copied()
            .filter(|mode| mode.size() == output.mode.size())
            .map(|mode| (mode, mode_refresh(mode)))
            // Avoid falling back to 24/30 Hz video timings. Prefer the highest
            // usable rate under the cap, then the lowest mode above it.
            .filter(|(_, rate)| (48_000..=output.refresh).contains(rate))
            .min_by_key(|&(_, rate)| (rate > ceiling, rate.abs_diff(ceiling)));
        if let Some((mode, rate)) = best {
            if rate < output.refresh {
                output.mode = mode;
                output.refresh = rate;
            }
        }
    }
}

fn parse_size(value: &str) -> Option<(u16, u16)> {
    let (w, h) = value.trim().split_once('x')?;
    Some((w.parse().ok()?, h.parse().ok()?))
}

fn valid(mode: &Mode) -> bool {
    let (w, h) = mode.size();
    (MIN_WIDTH..=MAX_WIDTH).contains(&u32::from(w))
        && (MIN_HEIGHT..=MAX_HEIGHT).contains(&u32::from(h))
        && !mode
            .flags()
            .intersects(drm::control::ModeFlags::INTERLACE | drm::control::ModeFlags::DBLSCAN)
        && mode_refresh(*mode) > 0
}
fn choose_mode(modes: &[Mode], primary: bool) -> Result<Mode> {
    let modes: Vec<_> = modes.iter().copied().filter(valid).collect();
    let best = |size| {
        modes
            .iter()
            .copied()
            .filter(|m| m.size() == size)
            .max_by_key(|m| {
                let rate = mode_refresh(*m);
                (rate <= crate::MAX_HZ as u32 * 1000, rate)
            })
    };
    if primary {
        if let Ok(value) = std::env::var("VETRUNE_RESOLUTION") {
            return parse_size(&value)
                .and_then(best)
                .ok_or_else(|| format!("invalid or unsupported DRM resolution: {value}").into());
        }
        // A laptop can boot with a different monitor than the one used to save settings.
        if let Some(mode) = std::fs::read_to_string(crate::preferences::path("resolution"))
            .ok()
            .and_then(|s| parse_size(&s))
            .and_then(best)
        {
            return Ok(mode);
        }
    }
    modes
        .iter()
        .max_by_key(|mode| {
            let (w, h) = mode.size();
            (
                mode.mode_type().contains(ModeTypeFlags::PREFERRED),
                u32::from(w) * u32::from(h),
            )
        })
        .and_then(|m| best(m.size()))
        .ok_or_else(|| "no usable non-interlaced Vetrune display mode".into())
}

/// Select every connected connector that can be driven by a distinct CRTC.
///
/// A DRM connector can share an encoder with another connector, but two
/// independent scanouts cannot use the same CRTC.  We therefore keep a set of
/// claimed CRTCs while walking the connectors and retain the original CRTC
/// routing for restoration on shutdown.  `VETRUNE_DRM_CONNECTOR` remains an
/// explicit single-output override.
pub fn select_all(card: &Card, startup: bool) -> Result<Vec<Output>> {
    let resources = card.resource_handles()?;
    let requested = std::env::var("VETRUNE_DRM_CONNECTOR")
        .ok()
        .filter(|s| !s.is_empty());
    let primary = std::env::var("VETRUNE_DRM_PRIMARY")
        .ok()
        .filter(|s| !s.is_empty());
    let mut routes = HashMap::<_, Vec<_>>::new();
    let mut connectors = Vec::new();
    for &handle in resources.connectors() {
        let info = card.get_connector(handle, true)?;
        let current = info
            .current_encoder()
            .map(|e| card.get_encoder(e))
            .transpose()?
            .and_then(|e| e.crtc());
        if let Some(crtc) = current {
            routes.entry(crtc).or_default().push(handle);
        }
        connectors.push((info, current));
    }
    if let Some(primary) = primary.filter(|_| requested.is_none()) {
        if connectors.iter().any(|(info, _)| {
            info.state() == connector::State::Connected
                && info.to_string().eq_ignore_ascii_case(&primary)
        }) {
            connectors.sort_by_key(|(info, _)| !info.to_string().eq_ignore_ascii_case(&primary));
        }
    }
    let mut encoders = std::collections::HashSet::new();
    // A disconnected output can keep its old CRTC until the next modeset.
    // Preserve its old route for restoration, but let a new connector use it.
    let active_routes: std::collections::HashSet<_> = connectors
        .iter()
        .filter(|(info, _)| info.state() == connector::State::Connected)
        .filter_map(|(_, crtc)| *crtc)
        .collect();
    let reserved: std::collections::HashSet<_> = connectors
        .iter()
        .filter(|(info, _)| info.state() == connector::State::Connected)
        .filter_map(|(info, current)| current.and(info.current_encoder()))
        .collect();
    let mut failures = Vec::new();
    let mut claimed = std::collections::HashSet::new();
    let mut outputs = Vec::new();
    let mut connected = false;
    for (info, current) in connectors {
        let name = info.to_string();
        if info.state() != connector::State::Connected
            || requested
                .as_ref()
                .is_some_and(|s| !s.eq_ignore_ascii_case(&name))
        {
            continue;
        }
        connected = true;
        let mut available_modes: Vec<_> = info.modes().iter().copied().filter(valid).collect();
        available_modes.sort_by_key(|m| mode_key(*m));
        available_modes.dedup_by_key(|m| mode_key(*m));
        let mode = match choose_mode(info.modes(), startup && outputs.is_empty()) {
            Ok(mode) => mode,
            Err(e) => {
                if startup && outputs.is_empty() && std::env::var_os("VETRUNE_RESOLUTION").is_some()
                {
                    return Err(e);
                }
                failures.push(format!("{name}: {e}"));
                continue;
            }
        };
        // Reuse this connector's route before considering any unused CRTC.
        let mut selected_crtc = current.filter(|c| !claimed.contains(c));
        if selected_crtc.is_some() {
            if let Some(handle) = info.current_encoder() {
                encoders.insert(handle);
            }
        }
        if selected_crtc.is_none() {
            for &handle in info.encoders() {
                if encoders.contains(&handle) || reserved.contains(&handle) {
                    continue;
                }
                let encoder = card.get_encoder(handle)?;
                selected_crtc = resources
                    .filter_crtcs(encoder.possible_crtcs())
                    .into_iter()
                    .find(|c| !active_routes.contains(c) && !claimed.contains(c));
                if selected_crtc.is_some() {
                    encoders.insert(handle);
                    break;
                }
            }
        }
        if let Some(crtc) = selected_crtc {
            if !claimed.insert(crtc) {
                failures.push(format!("{name}: CRTC already assigned"));
                continue;
            }
            let output = Output {
                connector: info.handle(),
                name,
                mode,
                refresh: mode_refresh(mode),
                crtc,
                position: (0, 0),
                available_modes,
                old_crtc: card.get_crtc(crtc)?,
                old_connectors: routes.remove(&crtc).unwrap_or_default(),
            };
            outputs.push(output);
            if requested.is_some() {
                break;
            }
            continue;
        }
        failures.push(format!("{name}: no available CRTC"));
    }
    if outputs.is_empty() {
        if !connected {
            return Ok(Vec::new());
        }
        failures.push(format!(
            "no connected DRM output matching {}",
            requested.as_deref().unwrap_or("any connector")
        ));
        return Err(failures.join(", ").into());
    }
    // The DRM API exposes no compositor-wide layout.  Keep the default
    // deterministic and allow callers to place outputs later without changing
    // connector selection or modesetting state.
    let mut x = 0i32;
    for output in &mut outputs {
        output.position = (x, 0);
        x = x.saturating_add(i32::from(output.mode.size().0));
    }
    if !failures.is_empty() {
        eprintln!("Vetrune DRM: skipped outputs: {}", failures.join(", "));
    }
    Ok(outputs)
}

struct ScanoutBuffer {
    dumb: Option<DumbBuffer>,
    framebuffer: framebuffer::Handle,
}

pub struct Scanout {
    card: Card,
    output: Output,
    buffers: [Option<ScanoutBuffer>; 2],
    front: usize,
    flip_pending: bool,
    modeset: bool,
    client: Option<super::bypass::ClientFrame>,
    pending_client: Option<super::bypass::ClientFrame>,
}

impl Scanout {
    pub fn new(card: Card, output: &Output) -> Result<Self> {
        let (width, height) = output.mode.size();
        let size = (u32::from(width), u32::from(height));
        let mut this = Self {
            card,
            output: output.clone(),
            buffers: [None, None],
            front: 0,
            flip_pending: false,
            modeset: false,
            client: None,
            pending_client: None,
        };
        for slot in &mut this.buffers {
            let dumb = this
                .card
                .create_dumb_buffer(size, DrmFourcc::Xrgb8888, 32)?;
            let framebuffer = match this.card.add_framebuffer(&dumb, 24, 32) {
                Ok(fb) => fb,
                Err(e) => {
                    let _ = this.card.destroy_dumb_buffer(dumb);
                    return Err(e.into());
                }
            };
            *slot = Some(ScanoutBuffer {
                dumb: Some(dumb),
                framebuffer,
            });
        }
        Ok(this)
    }

    fn wait_flip(&mut self) -> Result<()> {
        if !self.flip_pending {
            return Ok(());
        }
        {
            let mut events = self.card.0.events.borrow_mut();
            if let Some(index) = events.iter().position(
                |event| matches!(event, Event::PageFlip(page) if page.crtc == self.output.crtc),
            ) {
                events.swap_remove(index);
                self.flip_pending = false;
                return Ok(());
            }
        }
        let fd = self.card.as_fd().as_raw_fd();
        let mut pollfd = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one live pollfd referring to our owned card descriptor.
        let result = unsafe { libc::poll(&mut pollfd, 1, 1000) };
        if result == 0 {
            return Err("timed out waiting for DRM page flip".into());
        }
        if result < 0 {
            return Err(io::Error::last_os_error().into());
        }
        for event in self.card.receive_events()? {
            if matches!(event, Event::PageFlip(ref page) if page.crtc == self.output.crtc) {
                self.flip_pending = false;
                break;
            } else {
                self.card.0.events.borrow_mut().push(event);
            }
        }
        if self.flip_pending {
            return Err("DRM returned no matching page-flip event".into());
        }
        Ok(())
    }

    pub(super) fn try_client(
        &mut self,
        buffer: smithay::backend::renderer::utils::Buffer,
    ) -> Result<bool> {
        self.wait_flip()?;
        let Some(frame) = super::bypass::import(&self.card, buffer) else {
            return Ok(false);
        };
        if !self.modeset {
            if self
                .card
                .set_crtc(
                    self.output.crtc,
                    Some(frame.fb),
                    (0, 0),
                    &[self.output.connector],
                    Some(self.output.mode),
                )
                .is_err()
            {
                return Ok(false);
            }
            self.modeset = true;
        } else {
            if self
                .card
                .page_flip(self.output.crtc, frame.fb, PageFlipFlags::EVENT, None)
                .is_err()
            {
                return Ok(false);
            }
            self.flip_pending = true;
            self.pending_client = Some(frame);
            self.wait_flip()?;
            self.client = self.pending_client.take();
            return Ok(true);
        }
        self.client = Some(frame);
        Ok(true)
    }

    pub fn present(&mut self, bgra: &[u8], stride: usize) -> Result<()> {
        let (width, height) = self.output.mode.size();
        let width = usize::from(width);
        let height = usize::from(height);
        if stride < width.saturating_mul(4) || bgra.len() < stride.saturating_mul(height) {
            return Err("frame buffer is smaller than the selected DRM mode".into());
        }
        self.wait_flip()?;
        let back = 1 - self.front;
        let buffer = self.buffers[back]
            .as_mut()
            .expect("scanout buffer initialized");
        let dumb = buffer.dumb.as_mut().expect("scanout buffer mapped");
        let pitch = dumb.pitch() as usize;
        if pitch < width.saturating_mul(4) {
            return Err("DRM dumb buffer pitch is smaller than the selected mode".into());
        }
        let mut map = self.card.map_dumb_buffer(dumb)?;
        for y in 0..height {
            let src = &bgra[y * stride..y * stride + width * 4];
            let dst = &mut map[y * pitch..y * pitch + width * 4];
            dst.copy_from_slice(src);
        }
        drop(map);
        let framebuffer = buffer.framebuffer;
        if !self.modeset {
            self.card.set_crtc(
                self.output.crtc,
                Some(framebuffer),
                (0, 0),
                &[self.output.connector],
                Some(self.output.mode),
            )?;
            self.modeset = true;
        } else {
            self.card
                .page_flip(self.output.crtc, framebuffer, PageFlipFlags::EVENT, None)?;
            self.flip_pending = true;
            // Complete the flip before returning.  Several Scanout instances
            // share one DRM fd in multi-monitor mode, and leaving events in
            // flight would let one instance consume another CRTC's event.
            // This keeps event ownership deterministic at the cost of one
            // bounded wait per output, while direct Vulkan presentation stays
            // asynchronous.
            self.wait_flip()?;
        }
        // Release the previous wl_buffer only after it has left the CRTC.
        self.client = None;
        self.front = back;
        Ok(())
    }
}

impl Drop for Scanout {
    fn drop(&mut self) {
        let _ = self.wait_flip();
        if self.modeset {
            if let Some(old_fb) = self.output.old_crtc.framebuffer() {
                let _ = self.card.set_crtc(
                    self.output.crtc,
                    Some(old_fb),
                    self.output.old_crtc.position(),
                    &self.output.old_connectors,
                    self.output.old_crtc.mode(),
                );
            } else {
                let _ = self
                    .card
                    .set_crtc(self.output.crtc, None, (0, 0), &[], None);
            }
        }
        for buffer in &mut self.buffers {
            if let Some(mut buffer) = buffer.take() {
                let _ = self.card.destroy_framebuffer(buffer.framebuffer);
                if let Some(dumb) = buffer.dumb.take() {
                    let _ = self.card.destroy_dumb_buffer(dumb);
                }
            }
        }
    }
}
