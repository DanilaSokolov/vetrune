//! KMS PRIME scanout for a single unoccluded fullscreen surface. KMS owns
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

pub(super) fn candidate(state: &Smallvil, gl: &mut GlesRenderer) -> Option<Buffer> {
    if !state.cursor_hidden
        || state.overlay.is_some()
        || state.panel_menu
        || state.space.outputs().count() != 1
    {
        return None;
    }
    // Direct scanout has no logical-to-physical compositor stage. Refuse it
    // for fractional output scales rather than presenting a buffer with a
    // subtly wrong size or offset. A 1.0 scale remains byte-for-byte exact.
    if (state.primary_scale() - 1.0).abs() > f64::EPSILON {
        return None;
    }
    let window = state
        .space
        .elements()
        .rev()
        .find(|w| state.is_visible_window(w) || state.is_shell_window(w))?;
    if state.is_shell_window(window)
        || !crate::control::is_fullscreen(window.toplevel()?)
        || state.space.element_geometry(window)? != state.primary_rect()
    {
        return None;
    }
    let geo = window.geometry();
    let parts: Vec<WaylandSurfaceRenderElement<GlesRenderer>> =
        window.render_elements(gl, (-geo.loc.x, -geo.loc.y).into(), 1.0.into(), 1.0);
    let [part] = parts.as_slice() else {
        return None;
    };
    let (w, h) = state.output_size();
    if part.transform() != Transform::Normal
        || part.alpha() != 1.0
        || part.geometry(1.0.into()) != Rectangle::from_size((w, h).into())
        || part.src() != Rectangle::from_size((w as f64, h as f64).into())
    {
        return None;
    }
    let UnderlyingStorage::Wayland(buffer) = part.underlying_storage(gl)? else {
        return None;
    };
    let dma = get_dmabuf(buffer).ok()?;
    if dma.num_planes() != 1
        || dma.y_inverted()
        || dma.size() != (w, h).into()
        || dma.format().code != DrmFourcc::Xrgb8888
    {
        return None;
    }
    Some(buffer.clone())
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
