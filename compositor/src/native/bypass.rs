//! KMS PRIME scanout for a single unoccluded primary or overlay surface. KMS owns
//! the plane in this mode, so neither Vulkan WSI nor a CPU copy is involved.
use super::{Card, GlesRenderer, Smallvil};
use drm::{
    buffer::{DrmFourcc, DrmModifier, Handle, PlanarBuffer},
    control::{framebuffer, Device as _, FbCmd2Flags},
};
use smithay::{
    backend::{
        allocator::Buffer as _,
        renderer::{
            element::{
                surface::WaylandSurfaceRenderElement, AsRenderElements, Element, RenderElement,
                UnderlyingStorage,
            },
            utils::Buffer,
        },
    },
    utils::{Rectangle, Transform},
    wayland::dmabuf::get_dmabuf,
};

struct Plane {
    size: (u32, u32),
    handle: Handle,
    pitch: u32,
    offset: u32,
    modifier: Option<DrmModifier>,
}
impl PlanarBuffer for Plane {
    fn size(&self) -> (u32, u32) {
        self.size
    }
    fn format(&self) -> DrmFourcc {
        DrmFourcc::Xrgb8888
    }
    fn modifier(&self) -> Option<DrmModifier> {
        self.modifier
    }
    fn pitches(&self) -> [u32; 4] {
        [self.pitch, 0, 0, 0]
    }
    fn handles(&self) -> [Option<Handle>; 4] {
        [Some(self.handle), None, None, None]
    }
    fn offsets(&self) -> [u32; 4] {
        [self.offset, 0, 0, 0]
    }
}

pub(super) struct ClientFrame {
    card: Card,
    pub(super) fb: framebuffer::Handle,
    // Smithay sends wl_buffer.release only when the last reference is gone.
    _buffer: Buffer,
}
impl Drop for ClientFrame {
    fn drop(&mut self) {
        let _ = self.card.destroy_framebuffer(self.fb);
    }
}

#[derive(Default, Clone, Copy)]
pub(super) struct Step {
    pub skip: Option<u64>,
    pub direct: bool,
    pub updated: bool,
    pub deferred: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Key {
    pub id: u64,
    pub commit: smithay::backend::renderer::utils::CommitCounter,
    pub dst: [i32; 4],
    pub fullscreen: bool,
}

/// Find one topmost opaque surface entirely contained in this output.
///
/// A direct scanout target is selected per output. Other windows are allowed
/// on the desktop as long as their logical geometry does not intersect this
/// output. This lets a fullscreen game occupy one monitor while an editor or
/// panel remains composited on another monitor.
pub(super) fn candidate_for(
    state: &Smallvil,
    gl: &mut GlesRenderer,
    output: &smithay::output::Output,
    allow_overlay: bool,
) -> Option<(Key, Buffer)> {
    if state.lock.is_some()
        || state.capture.pending()
        || state.overlay.is_some()
        || state.panel_menu
        || output.current_transform() != Transform::Normal
    {
        return None;
    }
    let geometry = state.space.output_geometry(output)?;
    let mode = output.current_mode()?;
    let scale = output.current_scale().fractional_scale();
    if !scale.is_finite() || scale <= 0.0 {
        return None;
    }

    // A software cursor is composited by Vulkan. It is safe to scan out only
    // if the pointer is hidden or currently belongs to another output. A
    // hardware cursor plane can still be used by the other output.
    if !state.cursor_hidden {
        let pointer = state.seat.get_pointer().map(|p| p.current_location());
        if pointer.is_some_and(|point| geometry.to_f64().contains(point)) {
            return None;
        }
    }

    // A layer-shell surface, even a transparent one, can have an input or
    // visual effect that is not represented by the fullscreen client layer.
    // Refuse scanout until every layer for this output is unmapped.
    if state
        .layers
        .mapped_layers()
        .iter()
        .any(|layer| layer.output == *output)
    {
        return None;
    }

    let window = state.stacked_windows().rev().find(|w| {
        (state.is_visible_window(w) || state.is_shell_window(w))
            && state
                .space
                .element_geometry(w)
                .is_some_and(|r| r.overlaps(geometry))
    })?;
    if state.is_shell_window(window) || state.caption(window).is_some() {
        return None;
    }
    let rect = state.space.element_geometry(window)?;
    let fullscreen = crate::control::is_fullscreen_window(window);
    if fullscreen {
        if rect != geometry {
            return None;
        }
    } else if !allow_overlay || rect.intersection(geometry) != Some(rect) {
        return None;
    }
    let relative = rect.loc - geometry.loc;
    let pos = relative.to_physical_precise_round::<f64, i32>(scale);
    let size = rect.size.to_physical_precise_round::<f64, i32>(scale);
    let (width, height) = (size.w, size.h);
    if width <= 0 || height <= 0 || (fullscreen && size != mode.size) {
        return None;
    }
    let geo = window.geometry();
    let parts: Vec<WaylandSurfaceRenderElement<GlesRenderer>> =
        window.render_elements(gl, (-geo.loc.x, -geo.loc.y).into(), scale.into(), 1.0);
    let [part] = parts.as_slice() else {
        return None;
    };
    if part.transform() != Transform::Normal
        || part.alpha() != 1.0
        || part.geometry(scale.into()) != Rectangle::from_size((width, height).into())
        || part.src() != Rectangle::from_size((f64::from(width), f64::from(height)).into())
    {
        return None;
    }
    let UnderlyingStorage::Wayland(buffer) = part.underlying_storage(gl)? else {
        return None;
    };
    let dma = get_dmabuf(buffer).ok()?;
    if dma.num_planes() != 1
        || dma.y_inverted()
        || dma.size() != (width, height).into()
        || dma.format().code != DrmFourcc::Xrgb8888
    {
        return None;
    }
    if !super::import::ready(dma.handles().next()?) {
        return None;
    }
    if !fullscreen && dma.format().modifier != DrmModifier::Linear {
        return None;
    }
    Some((
        Key {
            id: crate::export::stable_id(window),
            commit: part.current_commit(),
            dst: [pos.x, pos.y, width, height],
            fullscreen,
        },
        buffer.clone(),
    ))
}

pub(super) fn import(card: &Card, buffer: Buffer) -> Option<ClientFrame> {
    let dma = get_dmabuf(&buffer).ok()?;
    let modifier = match dma.format().modifier {
        DrmModifier::Invalid => None,
        value => Some(value),
    };
    let flags = if modifier.is_some() {
        FbCmd2Flags::MODIFIERS
    } else {
        FbCmd2Flags::empty()
    };
    let plane = Plane {
        size: (dma.size().w as u32, dma.size().h as u32),
        offset: dma.offsets().next()?,
        pitch: dma.strides().next()?,
        modifier,
        handle: card.prime_fd_to_buffer(dma.handles().next()?).ok()?,
    };
    // The framebuffer holds its own GEM reference. Do not accumulate PRIME
    // handles across commits, including rejected modifier/stride combinations.
    let fb = card.add_planar_framebuffer(&plane, flags);
    let _ = card.close_buffer(plane.handle);
    Some(ClientFrame {
        card: card.clone(),
        fb: fb.ok()?,
        _buffer: buffer,
    })
}
