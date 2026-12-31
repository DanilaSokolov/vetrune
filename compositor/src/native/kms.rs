//! Legacy-KMS scanout used by the native VT launcher.

use drm::{
    buffer::{Buffer as DrmBuffer, DrmFourcc},
    control::{
        atomic::AtomicModeReq, connector, crtc, dumbbuffer::DumbBuffer, framebuffer, property,
        AtomicCommitFlags, Device as ControlDevice, Event, Mode, ModeTypeFlags, PageFlipFlags,
        ResourceHandle,
    },
    ClientCapability, Device as DrmDevice,
};
use std::{
    collections::HashMap,
    io,
    os::fd::{AsFd, AsRawFd},
    rc::Rc,
};

use super::{Card, Result};
#[path = "prime.rs"]
pub(in crate::native) mod prime;

const MIN_WIDTH: u32 = 1024;
const MAX_WIDTH: u32 = 5120;
const MIN_HEIGHT: u32 = 720;
const MAX_HEIGHT: u32 = 2880;

#[derive(Clone)]
pub struct Output {
    pub connector: connector::Handle,
    pub name: String,
    pub mode: Mode,
    pub(super) automatic: bool,
    recommended: Mode,
    pub refresh: u32,
    pub(super) gpu: usize,
    pub(super) gpu_name: String,
    pub(super) mirror: bool,
    pub(super) vrr: bool,
    pub(super) vrr_capable: bool,
    /// Per-output logical UI scale in thousandths. `None` is automatic.
    pub(super) scale_milli: Option<u32>,
    pub(crate) crtc: crtc::Handle,
    /// Position in the physical DRM desktop. The fractional publish path
    /// derives logical coordinates without changing this persisted layout.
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

fn property<T: ResourceHandle>(
    card: &Card,
    handle: T,
    name: &[u8],
) -> Option<(property::Handle, u64, property::Info)> {
    let properties = card.get_properties(handle).ok()?;
    let result = properties.iter().find_map(|(handle, value)| {
        let info = card.get_property(*handle).ok()?;
        (info.name().to_bytes() == name).then_some((*handle, *value, info))
    });
    result
}

fn current_property<T: ResourceHandle>(
    card: &Card,
    handle: T,
    id: property::Handle,
) -> Option<u64> {
    let properties = card.get_properties(handle).ok()?;
    let result = properties
        .iter()
        .find_map(|(current, value)| (*current == id).then_some(*value));
    result
}

fn write_property<T: ResourceHandle>(
    card: &Card,
    handle: T,
    id: property::Handle,
    info: &property::Info,
    value: u64,
) -> io::Result<()> {
    if info.atomic() {
        let mut request = AtomicModeReq::new();
        request.add_raw_property(handle.into(), id, value);
        card.atomic_commit(AtomicCommitFlags::ALLOW_MODESET, request)
    } else {
        card.set_property(handle, id, value)
    }
}

fn output_vrr_capable(card: &Card, connector: connector::Handle, crtc: crtc::Handle) -> bool {
    let Some((_, connector_value, _)) = property(card, connector, b"vrr_capable") else {
        return false;
    };
    connector_value != 0
        && property(card, crtc, b"VRR_ENABLED").is_some_and(|(_, _, info)| info.mutable())
}

/// A best-effort VRR property lease. The driver is queried after every write;
/// a successful ioctl that leaves a different value is treated as unsupported.
/// A failed request is deliberately non-fatal so a monitor remains usable with
/// fixed refresh. The old value is restored before the guard is dropped.
pub(super) struct Vrr {
    card: Card,
    crtc: crtc::Handle,
    property: property::Handle,
    info: property::Info,
    original: u64,
    requested: u64,
    attempted: bool,
    active: bool,
}

impl Vrr {
    pub(super) fn for_output(card: Card, output: &Output) -> Option<Self> {
        if !output.vrr_capable {
            return None;
        }
        let (property, original, info) = property(&card, output.crtc, b"VRR_ENABLED")?;
        if !info.mutable() {
            return None;
        }
        let requested = u64::from(output.vrr);
        Some(Self {
            card,
            crtc: output.crtc,
            property,
            info,
            original,
            requested,
            attempted: false,
            active: false,
        })
    }

    pub(super) fn apply_after_modeset(&mut self, output: &str) {
        if self.attempted {
            return;
        }
        self.attempted = true;
        if current_property(&self.card, self.crtc, self.property) == Some(self.requested) {
            self.active = self.requested == 1;
            return;
        }
        if let Err(error) = write_property(
            &self.card,
            self.crtc,
            self.property,
            &self.info,
            self.requested,
        ) {
            eprintln!(
                "Vetrune DRM: cannot {} VRR on {output}: {error}",
                if self.requested == 1 {
                    "enable"
                } else {
                    "disable"
                }
            );
            self.active = current_property(&self.card, self.crtc, self.property) == Some(1);
            return;
        }
        if current_property(&self.card, self.crtc, self.property) == Some(self.requested) {
            self.active = self.requested == 1;
            return;
        }
        eprintln!("Vetrune DRM: driver did not activate requested VRR state on {output}");
        let _ = write_property(
            &self.card,
            self.crtc,
            self.property,
            &self.info,
            self.original,
        );
        self.active = current_property(&self.card, self.crtc, self.property) == Some(1);
    }

    pub(super) fn active(&self) -> bool {
        self.active
    }
}

impl Drop for Vrr {
    fn drop(&mut self) {
        if current_property(&self.card, self.crtc, self.property) == Some(self.original) {
            return;
        }
        if let Err(error) = write_property(
            &self.card,
            self.crtc,
            self.property,
            &self.info,
            self.original,
        ) {
            eprintln!("Vetrune DRM: cannot restore VRR state: {error}");
        }
    }
}

struct DpmsEntry {
    card: Card,
    connector: connector::Handle,
    name: String,
    property: property::Handle,
    info: property::Info,
    original: u64,
}

/// A connector-level DPMS lease. The property is optional on modern drivers,
/// so lack of support remains a recoverable feature failure. Every value is
/// restored on wake and on Drop, including partial failures during suspend.
pub(super) struct Dpms {
    entries: Vec<DpmsEntry>,
    active: bool,
}

impl Dpms {
    pub(super) fn new(outputs: Vec<(Card, connector::Handle, String)>) -> Option<Self> {
        if outputs.is_empty() {
            return None;
        }
        let mut entries = Vec::with_capacity(outputs.len());
        for (card, connector, name) in outputs {
            let Some((property, original, info)) = property(&card, connector, b"DPMS") else {
                eprintln!("Vetrune DRM: DPMS is unavailable on {name}");
                return None;
            };
            if !info.mutable() {
                eprintln!("Vetrune DRM: DPMS is read-only on {name}");
                return None;
            }
            entries.push(DpmsEntry {
                card,
                connector,
                name,
                property,
                info,
                original,
            });
        }
        Some(Self {
            entries,
            active: false,
        })
    }

    pub(super) fn active(&self) -> bool {
        self.active
    }

    pub(super) fn off(&mut self) -> io::Result<()> {
        if self.active {
            return Ok(());
        }
        let mut changed = Vec::new();
        for (index, entry) in self.entries.iter().enumerate() {
            if current_property(&entry.card, entry.connector, entry.property) == Some(3) {
                changed.push(index);
                continue;
            }
            if let Err(error) =
                write_property(&entry.card, entry.connector, entry.property, &entry.info, 3)
            {
                for &changed_index in &changed {
                    let previous = &self.entries[changed_index];
                    let _ = write_property(
                        &previous.card,
                        previous.connector,
                        previous.property,
                        &previous.info,
                        previous.original,
                    );
                }
                return Err(io::Error::other(format!(
                    "cannot disable {}: {error}",
                    entry.name
                )));
            }
            if current_property(&entry.card, entry.connector, entry.property) != Some(3) {
                changed.push(index);
                for &changed_index in &changed {
                    let previous = &self.entries[changed_index];
                    let _ = write_property(
                        &previous.card,
                        previous.connector,
                        previous.property,
                        &previous.info,
                        previous.original,
                    );
                }
                return Err(io::Error::other(format!(
                    "driver did not disable {}",
                    entry.name
                )));
            }
            changed.push(index);
        }
        self.active = true;
        Ok(())
    }

    pub(super) fn on(&mut self) -> io::Result<()> {
        if !self.active {
            return Ok(());
        }
        let mut error = None;
        for entry in &self.entries {
            if let Err(err) = write_property(
                &entry.card,
                entry.connector,
                entry.property,
                &entry.info,
                entry.original,
            ) {
                error.get_or_insert_with(|| {
                    io::Error::other(format!("cannot restore {}: {err}", entry.name))
                });
            }
        }
        self.active = false;
        if let Some(error) = error {
            Err(error)
        } else {
            Ok(())
        }
    }
}

impl Drop for Dpms {
    fn drop(&mut self) {
        if self.active {
            let _ = self.on();
        }
    }
}

pub(super) fn describe(outputs: &[Output]) -> Vec<crate::monitors::Monitor> {
    outputs
        .iter()
        .map(|output| crate::monitors::Monitor {
            name: output.name.clone(),
            automatic: output.automatic,
            recommended: Some(crate::monitors::Mode {
                width: u32::from(output.recommended.size().0),
                height: u32::from(output.recommended.size().1),
                refresh: mode_refresh(output.recommended),
            }),
            x: output.position.0,
            y: output.position.1,
            mode: crate::monitors::Mode {
                width: u32::from(output.mode.size().0),
                height: u32::from(output.mode.size().1),
                refresh: output.refresh,
            },
            gpu: output.gpu_name.clone(),
            mirror: output.mirror,
            vrr: output.vrr,
            vrr_capable: output.vrr_capable,
            scale_milli: output.scale_milli,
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
        let Some((index, current)) = outputs.iter().enumerate().find(|(index, output)| {
            !used.contains(index)
                && output.name == setting.name
                && (setting.gpu.is_empty()
                    || output.gpu_name.is_empty()
                    || output.gpu_name == setting.gpu)
        }) else {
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
        if setting
            .scale_milli
            .is_some_and(|scale| !(750..=3000).contains(&scale))
        {
            return Err(format!("invalid scale for {}", setting.name).into());
        }
        if setting.automatic && mode.size() != current.recommended.size() {
            return Err(format!("stale automatic resolution for {}", setting.name).into());
        }
        output.automatic = setting.automatic;
        output.mode = mode;
        output.refresh = mode_refresh(mode);
        output.position = if setting.mirror {
            (0, 0)
        } else {
            (setting.x, setting.y)
        };
        output.mirror = setting.mirror;
        output.vrr = setting.vrr && !setting.mirror && output.vrr_capable;
        output.scale_milli = setting.scale_milli;
        configured.push(output);
        used.insert(index);
    }

    if used.len() != outputs.len() {
        return Err("incomplete monitor configuration".into());
    }
    Ok(configured)
}

pub(super) fn same_hardware(a: &[Output], b: &[Output]) -> bool {
    // The mode inventory is sorted and deduplicated during probing.
    // Compare connector identities independently of the user's primary order.
    a.len() == b.len()
        && a.iter().all(|left| {
            b.iter().any(|right| {
                left.gpu == right.gpu
                    && left.gpu_name == right.gpu_name
                    && left.name == right.name
                    && left.connector == right.connector
                    && left.crtc == right.crtc
                    && left.vrr_capable == right.vrr_capable
                    && mode_key(left.recommended) == mode_key(right.recommended)
                    && left.available_modes.iter().copied().map(mode_key).eq(right
                        .available_modes
                        .iter()
                        .copied()
                        .map(mode_key))
            })
        })
}

pub(super) fn same_configuration(a: &Output, b: &Output) -> bool {
    a.name == b.name
        && a.gpu == b.gpu
        && a.connector == b.connector
        && a.crtc == b.crtc
        && a.position == b.position
        && a.mode == b.mode
        && a.mirror == b.mirror
        && a.vrr == b.vrr
        && a.scale_milli == b.scale_milli
}

pub(super) fn mode_refresh(mode: Mode) -> u32 {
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
        if output.vrr || limit_hz >= 180 || output.refresh <= ceiling {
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
pub(super) fn choose_mode(modes: &[Mode], requested: Option<&str>) -> Result<Mode> {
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
    if let Some(value) = requested {
        return parse_size(value)
            .and_then(best)
            .ok_or_else(|| format!("invalid or unsupported DRM resolution: {value}").into());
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
pub fn select_all(card: &Card) -> Result<Vec<Output>> {
    if let Err(error) = card.set_client_capability(ClientCapability::Atomic, true) {
        eprintln!("Vetrune DRM: atomic client capability unavailable: {error}");
    }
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
        // Choose from the original list before sorting and deduplication
        // can discard the driver's preferred flag on an equivalent timing.
        let mode = match choose_mode(info.modes(), None) {
            Ok(mode) => mode,
            Err(e) => {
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
                automatic: true,
                recommended: mode,
                refresh: mode_refresh(mode),
                gpu: 0,
                gpu_name: String::new(),
                mirror: false,
                vrr: false,
                vrr_capable: output_vrr_capable(card, info.handle(), crtc),
                scale_milli: crate::display::override_tenths(),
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
    flip_pending: Option<std::time::Instant>,
    modeset: bool,
    vrr: Option<Vrr>,
    client: Option<super::bypass::ClientFrame>,
    pending_client: Option<super::bypass::ClientFrame>,
    /// Previous client scanout held until the page flip retires it.
    retired_client: Option<super::bypass::ClientFrame>,
    prime: Option<Rc<prime::PrimeFramebuffer>>,
    pending_prime: Option<Rc<prime::PrimeFramebuffer>>,
    /// Previous PRIME scanout held until the page flip retires it.
    retired_prime: Option<Rc<prime::PrimeFramebuffer>>,
}

impl Scanout {
    pub fn new(card: Card, output: &Output) -> Result<Self> {
        let vrr = Vrr::for_output(card.clone(), output);
        Ok(Self {
            card,
            output: output.clone(),
            buffers: [None, None],
            front: 0,
            flip_pending: None,
            modeset: false,
            vrr,
            client: None,
            pending_client: None,
            retired_client: None,
            prime: None,
            pending_prime: None,
            retired_prime: None,
        })
    }

    pub(super) fn vrr_active(&self) -> bool {
        self.vrr.as_ref().is_some_and(Vrr::active)
    }

    pub(super) fn retiring_client(&self) -> bool {
        self.retired_client.is_some()
    }

    fn wait_flip(&mut self) -> Result<()> {
        self.poll_flip(true).map(|_| ())
    }

    /// Probe a busy CRTC without blocking other outputs. The fd is shared
    /// per card, so retain every other CRTC's completion for its owner.
    pub(super) fn poll_flip(&mut self, blocking: bool) -> Result<bool> {
        let Some(queued) = self.flip_pending else {
            return Ok(true);
        };
        {
            let mut events = self.card.0.events.borrow_mut();
            if let Some(index) = events.iter().position(
                |event| matches!(event, Event::PageFlip(page) if page.crtc == self.output.crtc),
            ) {
                events.swap_remove(index);
                drop(events);
                self.complete_flip();
                return Ok(true);
            }
        }
        let fd = self.card.as_fd().as_raw_fd();
        let mut pollfd = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        let deadline = queued + std::time::Duration::from_secs(1);
        while self.flip_pending.is_some() {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            // Even a frame queued before a long idle may already be readable.
            let timeout = if blocking && !left.is_zero() {
                left.as_millis().max(1) as i32
            } else {
                0
            };
            // SAFETY: one live pollfd referring to our owned card descriptor.
            let result = unsafe { libc::poll(&mut pollfd, 1, timeout) };
            if result < 0 {
                let error = io::Error::last_os_error();
                if error.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(error.into());
            }
            if result == 0 {
                if std::time::Instant::now() >= deadline {
                    return Err("timed out waiting for DRM page flip".into());
                }
                if !blocking {
                    return Ok(false);
                }
                continue;
            }
            if pollfd.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
                return Err("DRM descriptor unavailable during page flip".into());
            }
            // Other CRTCs on the card share this fd. Drain the entire batch,
            // including events following our own completion.
            for event in self.card.receive_events()? {
                match event {
                    Event::PageFlip(page) if page.crtc == self.output.crtc => self.complete_flip(),
                    other @ Event::PageFlip(_) => self.card.0.events.borrow_mut().push(other),
                    _ => (),
                }
            }
        }
        Ok(true)
    }

    fn promote_prime(&mut self) {
        if self.flip_pending.is_none() {
            if let Some(next) = self.pending_prime.take() {
                self.prime = Some(next);
            }
        }
    }

    fn complete_flip(&mut self) {
        self.flip_pending = None;
        // The old DMA-BUF is no longer scanned out after the page-flip event.
        // Drop its KMS framebuffer and GEM reference before promoting the
        // newly queued PRIME frame.
        self.retired_prime.take();
        self.retired_client.take();
        if let Some(next) = self.pending_client.take() {
            self.client = Some(next);
        }
        self.promote_prime();
    }

    /// Queue an already-rendered Vulkan DMA-BUF directly on the primary plane.
    /// The caller owns the Vulkan image until this method accepts it.  A busy
    /// CRTC returns `Ok(false)` and leaves the supplied buffer untouched.
    ///
    /// The KMS framebuffer is retained across the page flip, so the producer
    /// must not close or reuse its DMA-BUF until the next call accepts a new
    /// frame or the scanout is dropped.
    pub(in crate::native) fn present_prime(
        &mut self,
        frame: Rc<prime::PrimeFramebuffer>,
        independent: bool,
    ) -> Result<bool> {
        let (width, height) = self.output.mode.size();
        if frame.size() != (u32::from(width), u32::from(height))
            || frame.pitch() < u32::from(width) * 4
            || frame.format() != DrmFourcc::Xrgb8888
        {
            return Err("PRIME framebuffer does not match KMS mode".into());
        }
        if !self.poll_flip(!independent)? {
            return Ok(false);
        }
        self.promote_prime();
        if !self.modeset {
            self.card.set_crtc(
                self.output.crtc,
                Some(frame.framebuffer),
                (0, 0),
                &[self.output.connector],
                Some(self.output.mode),
            )?;
            self.modeset = true;
            self.prime = Some(frame);
            if let Some(vrr) = self.vrr.as_mut() {
                vrr.apply_after_modeset(&self.output.name);
            }
            return Ok(true);
        }
        let old_prime = self.prime.take();
        if let Err(error) = self.card.page_flip(
            self.output.crtc,
            frame.framebuffer,
            PageFlipFlags::EVENT,
            None,
        ) {
            self.prime = old_prime;
            return Err(error.into());
        }
        let old_client = self.client.take();
        self.retired_prime = old_prime;
        self.retired_client = old_client;
        self.flip_pending = Some(std::time::Instant::now());
        self.pending_prime = Some(frame);
        if !independent {
            self.wait_flip()?;
            self.promote_prime();
        }
        Ok(true)
    }

    pub(super) fn try_client(
        &mut self,
        buffer: smithay::backend::renderer::utils::Buffer,
    ) -> Result<bool> {
        self.try_client_inner(buffer, false)
    }

    /// Attempt direct scanout without blocking on a different output's page
    /// flip. `independent` is used by the Vulkan path when each output has
    /// its own pacing loop; a busy CRTC returns `Ok(false)`.
    pub(in crate::native) fn try_client_independent(
        &mut self,
        buffer: smithay::backend::renderer::utils::Buffer,
    ) -> Result<bool> {
        self.try_client_inner(buffer, true)
    }

    fn try_client_inner(
        &mut self,
        buffer: smithay::backend::renderer::utils::Buffer,
        independent: bool,
    ) -> Result<bool> {
        if !self.poll_flip(!independent)? {
            return Ok(false);
        }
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
            if let Some(vrr) = self.vrr.as_mut() {
                vrr.apply_after_modeset(&self.output.name);
            }
        } else {
            let old_prime = self.prime.take();
            let old_client = self.client.take();
            if self
                .card
                .page_flip(self.output.crtc, frame.fb, PageFlipFlags::EVENT, None)
                .is_err()
            {
                self.prime = old_prime;
                self.client = old_client;
                return Ok(false);
            }
            self.retired_prime = old_prime;
            self.retired_client = old_client;
            self.flip_pending = Some(std::time::Instant::now());
            self.pending_client = Some(frame);
            if !independent {
                self.wait_flip()?;
            }
            return Ok(true);
        }
        self.client = Some(frame);
        Ok(true)
    }

    /// False means both buffers are still busy and the caller should retry.
    pub fn present(&mut self, bgra: &[u8], stride: usize, independent: bool) -> Result<bool> {
        let (width, height) = self.output.mode.size();
        let width = usize::from(width);
        let height = usize::from(height);
        if stride < width.saturating_mul(4) || bgra.len() < stride.saturating_mul(height) {
            return Err("frame buffer is smaller than the selected DRM mode".into());
        }
        if !self.poll_flip(!independent)? {
            return Ok(false);
        }
        let back = 1 - self.front;
        // Allocate CPU fallback buffers only on demand. A session using
        // PRIME exclusively never needs two extra full-size dumb buffers.
        if self.buffers[back].is_none() {
            let dumb = self.card.create_dumb_buffer(
                (width as u32, height as u32),
                DrmFourcc::Xrgb8888,
                32,
            )?;
            let framebuffer = match self.card.add_framebuffer(&dumb, 24, 32) {
                Ok(fb) => fb,
                Err(e) => {
                    let _ = self.card.destroy_dumb_buffer(dumb);
                    return Err(e.into());
                }
            };
            self.buffers[back] = Some(ScanoutBuffer {
                dumb: Some(dumb),
                framebuffer,
            });
        }
        // A lost DRM device can invalidate the dumb buffers while a page flip
        // is in flight.  Return to the compositor fallback instead of
        // panicking the whole VT session.
        let buffer = self.buffers[back]
            .as_mut()
            .ok_or_else(|| io::Error::other("DRM scanout buffer unavailable"))?;
        let dumb = buffer
            .dumb
            .as_mut()
            .ok_or_else(|| io::Error::other("DRM scanout mapping unavailable"))?;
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
            if let Some(vrr) = self.vrr.as_mut() {
                vrr.apply_after_modeset(&self.output.name);
            }
        } else {
            let old_prime = self.prime.take();
            let old_client = self.client.take();
            if let Err(error) =
                self.card
                    .page_flip(self.output.crtc, framebuffer, PageFlipFlags::EVENT, None)
            {
                self.prime = old_prime;
                self.client = old_client;
                return Err(error.into());
            }
            self.retired_prime = old_prime;
            self.retired_client = old_client;
            self.flip_pending = Some(std::time::Instant::now());
            // The two owned dumb buffers stay alive until the next flip
            // or Drop. A client's DMA-BUF must never be released early.
            if !independent {
                self.wait_flip()?;
            }
        }
        self.front = back;
        Ok(true)
    }
}

impl Drop for Scanout {
    fn drop(&mut self) {
        let _ = self.wait_flip();
        self.promote_prime();
        // Restore the driver's original VRR state before restoring the old
        // framebuffer and connector routing.
        let _ = self.vrr.take();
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
