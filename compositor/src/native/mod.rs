//! Linux seat, Wayland output and in-process Vulkan composition on a physical VT.
pub(crate) mod buffers;
mod bypass;
mod cursor;
mod devices;
mod hardware;
pub(crate) mod import;
mod kms;
mod outputs;
mod overlay;
mod pacing;
pub(crate) use outputs::Screens;
#[path = "../../../shared/landscape.rs"]
mod landscape;
mod vulkan;
use crate::{export::Exporter, native_input, wire, CalloopData, Draw, Smallvil};
pub(crate) use buffers::ClientBuffers;
use smithay::{
    backend::{
        egl::{native::EGLSurfacelessDisplay, EGLContext, EGLDevice, EGLDisplay},
        renderer::{gles::GlesRenderer, ImportDma},
        session::{libseat::LibSeatSession, Event, Session},
        udev::{all_gpus, primary_gpu, UdevBackend},
    },
    input::pointer::CursorIcon,
    output::{Mode, Output, PhysicalProperties, Subpixel},
    reexports::{calloop::EventLoop, rustix::fs::OFlags},
    utils::Transform,
    wayland::dmabuf::{DmabufFeedbackBuilder, DmabufState},
};
use std::{
    cell::RefCell,
    env,
    os::fd::{AsFd, BorrowedFd, OwnedFd},
    path::{Path, PathBuf},
    rc::Rc,
    time::Duration,
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

struct SeatFile {
    fd: Option<OwnedFd>,
    session: LibSeatSession,
    /// DRM events are read from one fd shared by all monitor scanouts.  A
    /// page-flip callback for another CRTC must remain queued for its owner.
    events: Rc<RefCell<Vec<drm::control::Event>>>,
}
impl Drop for SeatFile {
    fn drop(&mut self) {
        if let Some(fd) = self.fd.take() {
            if let Err(e) = self.session.close(fd) {
                eprintln!("Closing DRM card: {e}");
            }
        }
    }
}
#[derive(Clone)]
struct Card(Rc<SeatFile>);
impl AsFd for Card {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.fd.as_ref().unwrap().as_fd()
    }
}
impl drm::Device for Card {}
impl drm::control::Device for Card {}

fn cards(session: &LibSeatSession) -> Result<Vec<PathBuf>> {
    let mut nodes = all_gpus(session.seat())?;
    nodes.sort();
    if let Some(path) = env::var_os("VETRUNE_DRM_DEVICE").filter(|s| !s.is_empty()) {
        let path = PathBuf::from(path);
        if !nodes.contains(&path) {
            return Err(format!(
                "{} is not a primary DRM device on {}",
                path.display(),
                session.seat()
            )
            .into());
        }
        return Ok(vec![path]);
    }
    if let Ok(Some(primary)) = primary_gpu(session.seat()) {
        nodes.sort_by_key(|p| *p != primary);
    }
    Ok(nodes)
}

fn open(
    session: &mut LibSeatSession,
    path: &Path,
) -> Result<(Card, Vec<kms::Output>, vulkan::Gpu)> {
    let fd = session.open(path, OFlags::RDWR | OFlags::CLOEXEC | OFlags::NONBLOCK)?;
    let card = Card(Rc::new(SeatFile {
        fd: Some(fd),
        session: session.clone(),
        events: Rc::new(RefCell::new(Vec::new())),
    }));
    let outputs = kms::select_all(&card)?;
    if outputs.is_empty() {
        return Err("no connected monitor".into());
    }
    let gpu = vulkan::Gpu::new(&card)?;
    Ok((card, outputs, gpu))
}

/// Create the secondary background once, outside the render loop.
fn background(mode: &kms::Output) -> Option<wire::Layer> {
    if mode.position == (0, 0) {
        return None;
    }
    let (w, h) = mode.mode.size();
    let (width, height) = (u32::from(w), u32::from(h));
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    for j in 0..height {
        for i in 0..width {
            let [r, g, b] = landscape::color(i as f32 / width as f32, j as f32 / height as f32, 0);
            pixels.extend_from_slice(&[r, g, b, 255]);
        }
    }
    Some(wire::Layer {
        id: u64::MAX,
        revision: 1,
        width,
        height,
        kind: 1,
        pixels: std::sync::Arc::new(pixels),
        ..Default::default()
    })
}
fn viewport(
    state: &Smallvil,
    frame: &wire::Frame,
    output: &kms::Output,
    background: Option<&wire::Layer>,
) -> wire::Frame {
    let display = state.space.outputs().find(|o| o.name() == output.name);
    let origin = display
        .and_then(|o| state.space.output_geometry(o))
        .map(|r| r.loc)
        .unwrap_or_default();
    let scale = display.map_or(1., |o| o.current_scale().fractional_scale());
    let px = |n: i32| (f64::from(n) * scale).round() as i32;
    let (width, height) = output.mode.size();
    let mut local = frame.clone();
    local.width = u32::from(width);
    local.height = u32::from(height);
    local.scale_milli = (scale * 1000.).round() as u32;
    // The texture is shared between GPUs, but a spanning window needs a
    // different destination rectangle on each display. Round shared edges
    // together to avoid a pixel gap between tiled neighbours.
    for layer in &mut local.layers {
        if let Some([x, y, w, h]) = layer.logical_rect {
            let (x, y) = (x.saturating_sub(origin.x), y.saturating_sub(origin.y));
            layer.x = px(x);
            layer.y = px(y);
            // Rounding the two edges separately can stretch a native
            // texture by a pixel and filter every glyph as the window moves.
            // Captions and client content are rounded separately on export.
            if layer.kind == 0
                && px(w) == layer.width as i32
                && px(h).abs_diff(layer.height as i32) <= 1
            {
                layer.destination = None;
                continue;
            }
            layer.destination = Some([
                px(x.saturating_add(w)).saturating_sub(layer.x).max(1) as u32,
                px(y.saturating_add(h)).saturating_sub(layer.y).max(1) as u32,
            ]);
        }
    }
    if let Some(background) = background {
        // Only the primary has a live shell. Never mirror its menus or
        // notifications as an unclickable desktop on the other monitors.
        local.layers.retain(|l| l.kind != 1);
        local.overlay = None;
        local.flat_overlay = false;
        local.layers.insert(0, background.clone());
    }
    local
}

// Smithay imports the existing Wayland client buffers into our layer cache.
// No window system or host relay is involved in this offscreen EGL context.
fn importer(path: &Path) -> Result<(GlesRenderer, Option<smithay::backend::drm::DrmNode>)> {
    use smithay::backend::drm::{DrmNode, NodeType};
    let render = DrmNode::from_path(path)
        .ok()
        .and_then(|n| n.node_with_type(NodeType::Render)?.ok());
    let device = EGLDevice::enumerate()?.find(|d| {
        !d.is_software()
            && (d.drm_device_path().is_ok_and(|p| p == path)
                || render.is_some_and(|node| d.try_get_render_node().ok().flatten() == Some(node)))
    });
    let node = device
        .as_ref()
        .and_then(|d| d.try_get_render_node().ok().flatten());
    // SAFETY: EGLDisplay retains the selected native display, and the new
    // context is owned exclusively by the compositor's calloop thread.
    let display = unsafe {
        match device {
            Some(d) => EGLDisplay::new(d),
            None => EGLDisplay::new(EGLSurfacelessDisplay),
        }?
    };
    let context = EGLContext::new(&display)?;
    Ok((unsafe { GlesRenderer::new(context) }?, node))
}

fn finish_frame(state: &mut Smallvil, waylands: &[Output], mut pacing: Option<&mut pacing::Pacer>) {
    // Window and LayerSurface both expose a Smithay surface-tree visitor.
    macro_rules! allowed {
        ($surface:expr, $index:expr) => {
            pacing.as_deref_mut().is_none_or(|pacer| {
                pacer.allow($index, || {
                    use smithay::wayland::compositor::SurfaceAttributes;
                    let mut pending = false;
                    $surface.with_surfaces(|_, data| {
                        pending |= !data
                            .cached_state
                            .get::<SurfaceAttributes>()
                            .current()
                            .frame_callbacks
                            .is_empty();
                    });
                    pending
                })
            })
        };
    }
    let time = state.start_time.elapsed();
    for layer in state.layers.mapped_layers() {
        let out = &layer.output;
        if !allowed!(
            layer.surface,
            waylands.iter().position(|o| o == out).unwrap_or(0)
        ) {
            continue;
        }
        layer
            .surface
            .send_frame(out, time, Some(Duration::ZERO), |_, _| Some(out.clone()));
    }
    for window in state.space.elements() {
        if !state.is_visible_window(window) && !state.is_shell_window(window) {
            continue;
        }
        let screen = state
            .space
            .element_geometry(window)
            .map(|g| state.screen_for(g));
        let index = waylands
            .iter()
            .position(|o| state.space.output_geometry(o) == screen)
            .unwrap_or(0);
        if !allowed!(window, index) {
            continue;
        }
        let out = &waylands[index];
        window.send_frame(out, time, Some(Duration::ZERO), |_, _| Some(out.clone()));
    }
    state.force_redraw = false;
    state.popups.cleanup();
}

/// Keep the captured frame local to this draw. No mirror may replay a
/// desktop frame after lock, a VT switch or primary reassignment.
fn present(
    devices: &devices::Devices,
    modes: &[kms::Output],
    targets: &mut [vulkan::Presentation],
    mut draw: impl FnMut(
        usize,
        &kms::Output,
        &vulkan::Gpu,
        &mut vulkan::Presentation,
    ) -> Result<(bool, bool)>,
) -> Result<(bool, u64)> {
    let mut primary = None;
    let mut retry = false;
    let mut count = 0;
    for (index, (mode, target)) in modes.iter().zip(targets).enumerate() {
        let gpu = &devices.get(mode).gpu;
        let result = if mode.mirror {
            target.draw_mirror(gpu, primary.as_ref().ok_or("primary image unavailable")?)
        } else {
            draw(index, mode, gpu, target)
        };
        let (more, presented) =
            result.map_err(|e| format!("{} on {}: {e}", mode.name, mode.gpu_name))?;
        if index == 0 && presented {
            primary = target.take_mirror_frame();
        }
        count += u64::from(presented);
        retry |= more || !presented;
    }
    Ok((retry, count))
}

// Drop cursor planes before releasing scanouts or the DRM seat.
#[derive(Default)]
struct SeatOutput {
    cursors: cursor::Cursors,
    target: Option<Vec<vulkan::Presentation>>,
}

pub(super) fn init(
    event_loop: &mut EventLoop<'static, CalloopData>,
    data: &mut CalloopData,
) -> Result<Draw> {
    hardware::warn_nvidia_drm();
    if env::var_os("DISPLAY").is_some() || env::var_os("WAYLAND_DISPLAY").is_some() {
        return Err("Direct output needs an active Linux VT outside a graphical session".into());
    }
    let (session, notifier) = LibSeatSession::new().map_err(|e| {
        format!(
            "Cannot acquire local seat via libseat: {e}. Check logind or seatd and the active VT."
        )
    })?;
    let handle = event_loop.handle();
    let output = Rc::new(RefCell::new(SeatOutput::default()));
    let output_events = Rc::downgrade(&output);
    let input = Rc::new(RefCell::new(None::<smithay::reexports::input::Libinput>));
    let input_events = input.clone();
    handle.insert_source(notifier, move |event, _, data| {
        let mut input = input_events.borrow_mut();
        match event {
            Event::PauseSession => {
                data.state.screens.wake_dpms();
                data.state.capture.fail();
                data.state.screens.suspended = true;
                if let Some(input) = input.as_mut() {
                    input.suspend();
                }
                if let Some(out) = output_events.upgrade() {
                    *out.borrow_mut() = SeatOutput::default();
                }
                native_input::release_keys(&mut data.state);
                data.state.pending_frame = false;
            }
            Event::ActivateSession => {
                data.state.screens.suspended = false;
                data.state.screens.rescan(Duration::ZERO);
                if let Some(input) = input.as_mut() {
                    if input.resume().is_err() {
                        eprintln!("Cannot resume libinput");
                        data.state.stopped = true;
                    }
                }
                data.state.force_redraw = true;
                data.state.pending_frame = true;
            }
        }
    })?;
    if !session.is_active() {
        event_loop.dispatch(Duration::from_secs(3), data)?;
        if !session.is_active() {
            return Err("The current VT does not own an active seat".into());
        }
    }
    let monitor = UdevBackend::new(session.seat())?;
    let mut devices = devices::Devices::new(session.clone());
    let modes = devices.scan(true)?;
    let origin = devices.get(&modes[0]);
    let importer_card = Rc::downgrade(&origin.card.0);
    let (renderer, node) = importer(&origin.path)?;
    let gl = Rc::new(RefCell::new(renderer));
    handle.insert_source(monitor, move |_, _, data| {
        // An idle GPU may gain its first external monitor, so listen to
        // changes across the entire seat, including previously unused cards.
        data.state.screens.wake_dpms();
        data.state.screens.rescan(Duration::from_millis(120));
    })?;
    let formats = gl.borrow().dmabuf_formats();
    if let Some(node) = node.filter(|_| formats.iter().next().is_some()) {
        let mut protocols = DmabufState::new();
        let feedback = DmabufFeedbackBuilder::new(node.dev_id(), formats).build()?;
        protocols.create_global_with_default_feedback::<Smallvil>(&data.display_handle, &feedback);
        let sync = buffers::explicit_sync(&data.display_handle, node);
        eprintln!(
            "Vetrune DMA-BUF: {:?}, explicit sync = {}",
            node.dev_path(),
            sync.is_some()
        );
        data.state.native_buffers = Some(ClientBuffers {
            protocols,
            gl: gl.clone(),
            handle: handle.clone(),
            sync,
        });
    } else {
        eprintln!("Vetrune: no matching EGL device or DMA-BUF formats, using shared memory");
    }
    let mut displays = outputs::Outputs::default();
    let mut layers = Exporter::default();

    *input.borrow_mut() = Some(native_input::init(&handle, session.clone())?);
    displays.start(
        &mut data.state,
        &devices,
        &mut output.borrow_mut().target,
        modes,
    )?;
    let mut previous = None;
    let (wake, completed) = smithay::reexports::calloop::ping::make_ping()?;
    handle.insert_source(completed, |_, _, data| {
        let screens = &mut data.state.screens;
        if !screens.suspended && data.state.lock.is_none() {
            screens.repaint_at = Some(std::time::Instant::now());
        }
    })?;
    let mut pacing = pacing::Pacer::default();
    let mut animating = false;
    let zero_copy = env::var("VETRUNE_ZERO_COPY").as_deref() != Ok("0");
    Ok(Box::new(move |state| {
        state.screens.repaint_at = None;
        state.screens.event_at = None;
        if !session.is_active() || (state.lock.is_some() && state.screens.sleeping()) {
            return Ok(false);
        }
        let SeatOutput { cursors, target } = &mut *output.borrow_mut();
        if let Err(err) = displays.update(state, &mut devices, target) {
            cursors.clear();
            displays.failed(state, target, err);
            return Ok(false);
        }
        if state.force_redraw {
            pacing.clear();
            cursors.clear();
            previous = None;
            animating = false;
        }
        if target.is_none() || displays.modes.is_empty() {
            return Ok(false);
        }
        let modes = &displays.modes;
        let main = &modes[0];
        let owner = devices.get(main);
        // A Vulkan buffer belongs to one logical device. For a desktop spanning
        // cards, share the exporter's revision-cached pixel data instead.
        let local_import = importer_card.ptr_eq(&Rc::downgrade(&owner.card.0))
            && modes.iter().all(|m| m.gpu == main.gpu);
        layers.routes.clear();
        if local_import && zero_copy {
            for (output, presentation) in displays.waylands.iter().zip(target.as_ref().unwrap()) {
                if let (Some(bounds), Some(route)) = (
                    state.space.output_geometry(output),
                    presentation.route(&owner.gpu),
                ) {
                    layers.routes.push((bounds, route));
                }
            }
        }
        let waylands = &displays.waylands;
        let wallpapers = &displays.wallpapers;
        let bounds = state.desktop_rect().size;
        let size = (bounds.w, bounds.h).into();
        state.space.refresh();
        state.reflow_layers();
        // A locked frame never imports a Wayland layer, reuses a desktop
        // background, or presents an application's DMA-BUF directly.
        let eco_glass = state.eco_glass();
        if state.lock.is_some() {
            state.cancel_teleport();
        }
        if state.lock.is_none() {
            // Unlock paths can come from an authentication worker as well as
            // libinput. Restore connector power before the first desktop frame.
            state.screens.wake_dpms();
        }
        if let Some(lock) = &mut state.lock {
            pacing.clear();
            cursors.clear();
            previous = None;
            animating = false;
            let result = present(
                &devices,
                modes,
                target.as_mut().unwrap(),
                |_, mode, gpu, presentation| {
                    presentation.disarm()?;
                    let (w, h) = mode.mode.size();
                    let mut local = lock.frame(w.into(), h.into(), eco_glass);
                    if let Some(o) = waylands.iter().find(|o| o.name() == mode.name) {
                        local.scale_milli =
                            (o.current_scale().fractional_scale() * 1000.).round() as u32;
                    }
                    presentation.draw(gpu, &local, None, CursorIcon::Default, None, false)
                },
            );
            match result {
                Ok((retry, count)) => {
                    if count == modes.len() as u64 {
                        displays.consecutive_failures = 0;
                        state
                            .screens
                            .record_vrr(target.as_ref().unwrap(), state.power_hz);
                        // Arm DPMS only after every connector accepted a
                        // complete lock frame. If the deadline has arrived,
                        // this freshly committed frame is the final visible
                        // one before the connector power-down.
                        state.screens.arm_dpms();
                        if let Some(ack) = state.screens.sleep_ack.take() {
                            let _ = ack.send(());
                        }
                        state.screens.suspend_dpms();
                    }
                    state.presented += count;
                    state.force_redraw = false;
                    return Ok(retry);
                }
                Err(e) => {
                    displays.failed(state, target, e);
                    return Ok(false);
                }
            }
        }
        if let Some(request) = state.take_teleport_request() {
            let capture = if request.id.starts_with("screen-") {
                crate::export::capture_teleport_output(
                    state,
                    &mut gl.borrow_mut(),
                    &request.id,
                    request.last_revision,
                )
            } else {
                crate::export::capture_teleport(
                    state,
                    &mut gl.borrow_mut(),
                    &request.id,
                    request.last_revision,
                )
            }
            .unwrap_or(crate::export::TeleportCapture::Closed);
            let _ = request.reply.send(capture);
        }
        if state.cursor_hidden {
            cursors.update(&devices, modes, waylands, None, CursorIcon::Default);
        }
        let independent = outputs::mixed(modes);
        layers.bypassed.clear();
        let mut steps = vec![bypass::Step::default(); modes.len()];
        let allow = zero_copy && !modes.iter().any(|mode| mode.mirror);
        for (i, presentation) in target.as_mut().unwrap().iter_mut().enumerate() {
            let presentation_was_direct = presentation.scanning();
            let result = if allow {
                presentation.offload(
                    state,
                    &mut gl.borrow_mut(),
                    &waylands[i],
                    independent,
                    !independent || pacing.due(i),
                )
            } else {
                presentation.disarm().map(|_| Default::default())
            };
            match result {
                Ok(step) => {
                    if presentation_was_direct && !step.direct && !independent {
                        previous = None;
                    }
                    if let Some(id) = step.skip {
                        layers.bypassed.insert(id);
                    }
                    steps[i] = step;
                }
                Err(error) => {
                    cursors.clear();
                    pacing.clear();
                    displays.failed(state, target, error);
                    return Ok(false);
                }
            }
        }
        if !independent && steps.iter().all(|s| s.direct) {
            previous = None;
            animating = false;
            state
                .screens
                .record_vrr(target.as_ref().unwrap(), state.power_hz);
            displays.consecutive_failures = 0;
            state.presented += steps.iter().filter(|s| s.updated).count() as u64;
            finish_frame(state, waylands, None);
            return Ok(false);
        }
        let frame = layers.capture(state, &mut gl.borrow_mut(), size)?;
        let cursor = state
            .seat
            .get_pointer()
            .map(|p| p.current_location())
            .filter(|_| !state.cursor_hidden);
        // Smithay reports the pointer in logical desktop coordinates. Keep
        // the fractional part until the output-local physical conversion in
        // the hardware/software cursor paths.
        let position = cursor.map(|p| (p.x, p.y));
        let cursor_icon = state.cursor_icon();
        // The first KMS commit establishes the CRTC routing. Only probe the
        // cursor plane once that commit has completed. Hardware motion is not
        // part of the software scene, so it needs no Vulkan present.
        if outputs::mixed(modes) {
            previous = None;
            animating = false;
            let pointer = if pacing.ready()
                && cursors.update(&devices, modes, waylands, position, cursor_icon)
            {
                None
            } else {
                position
            };
            let targets = target.as_mut().unwrap();
            if let Err(e) = pacing.draw(
                state,
                &devices,
                &displays,
                targets,
                &steps,
                &layers,
                &frame,
                pointer,
                cursor_icon,
                &wake,
            ) {
                cursors.clear();
                pacing.clear();
                displays.failed(state, target, e);
            } else if pacing.ready() {
                displays.consecutive_failures = 0;
                state.screens.record_vrr(targets, state.power_hz);
            }
            return Ok(false);
        }
        pacing.clear();
        let first = previous.is_none();
        let cursor = if first
            || position.is_none()
            || cursors.update(&devices, modes, waylands, position, cursor_icon)
        {
            None
        } else {
            cursor
        };
        let changed = previous.as_ref().is_none_or(|(old, pos, icon)| {
            !frame.same_scene(old) || *pos != cursor || (cursor.is_some() && *icon != cursor_icon)
        });
        if !changed && !animating && !state.force_redraw && !state.capture.pending() {
            state.presented += steps.iter().filter(|s| s.updated).count() as u64;
        }
        // A modeset needs its first present even while the shell restarts.
        let mut ready = false;
        if animating || changed || state.force_redraw || state.capture.pending() {
            let result = present(
                &devices,
                modes,
                target.as_mut().unwrap(),
                |i, source, gpu, presentation| {
                    if steps[i].direct {
                        return Ok((false, true));
                    }
                    let local = viewport(state, &frame, source, wallpapers[i].as_ref());
                    let local_cursor =
                        waylands
                            .iter()
                            .find(|o| o.name() == source.name)
                            .and_then(|output| {
                                pacing::local_cursor(output, cursor.map(|p| (p.x, p.y)))
                            });
                    presentation.prepare(gpu, &local, &layers);
                    let capture = waylands
                        .iter()
                        .find(|o| o.name() == source.name && state.capture.wants(o))
                        .map(|o| (&mut state.capture, o));
                    presentation.draw(gpu, &local, local_cursor, cursor_icon, capture, false)
                },
            );
            match result {
                Ok((retry, count)) => {
                    animating = retry;
                    ready = count == modes.len() as u64;
                    if ready {
                        displays.consecutive_failures = 0;
                        state
                            .screens
                            .record_vrr(target.as_ref().unwrap(), state.power_hz);
                    }
                    state.presented += count;
                }
                Err(e) => {
                    cursors.clear();
                    displays.failed(state, target, e);
                    return Ok(false);
                }
            }
        }
        if first && ready && position.is_some() {
            // Schedule one software redraw if the device has no usable plane.
            animating |= !cursors.update(&devices, modes, waylands, position, cursor_icon);
        }
        if !first || ready {
            previous = Some((frame, cursor, cursor_icon));
        }
        finish_frame(state, waylands, None);
        Ok(animating)
    }))
}
