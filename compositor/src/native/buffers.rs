//! Validate Wayland DMA-BUF imports on the same EGL device used for the layer cache.
use super::{GlesRenderer, Rc, RefCell, Smallvil};
use smithay::{
    backend::drm::{DrmDeviceFd, DrmNode, NodeType},
    backend::{allocator::dmabuf::Dmabuf, renderer::ImportDma},
    reexports::{
        calloop::{Interest, LoopHandle},
        wayland_server::{protocol::wl_surface::WlSurface, DisplayHandle, Resource},
    },
    wayland::dmabuf::{DmabufGlobal, DmabufHandler, DmabufState, ImportNotifier},
    wayland::{
        compositor::{
            add_blocker, add_pre_commit_hook, with_states, BufferAssignment, CompositorHandler,
            SurfaceAttributes,
        },
        dmabuf::get_dmabuf,
        drm_syncobj::{
            supports_syncobj_eventfd, DrmSyncobjCachedState, DrmSyncobjHandler, DrmSyncobjState,
        },
    },
};
pub(crate) struct ClientBuffers {
    pub(super) handle: LoopHandle<'static, crate::CalloopData>,
    pub(super) sync: Option<DrmSyncobjState>,
    pub(super) protocols: DmabufState,
    pub(super) gl: Rc<RefCell<GlesRenderer>>,
}
impl DmabufHandler for Smallvil {
    fn dmabuf_state(&mut self) -> &mut DmabufState {
        &mut self
            .native_buffers
            .as_mut()
            .expect("DMA-BUF global installed")
            .protocols
    }
    fn dmabuf_imported(&mut self, _: &DmabufGlobal, buffer: Dmabuf, notifier: ImportNotifier) {
        if self
            .native_buffers
            .as_ref()
            .is_some_and(|b| b.gl.borrow_mut().import_dmabuf(&buffer, None).is_ok())
        {
            let _ = notifier.successful::<Self>();
        } else {
            notifier.failed();
        }
    }
}
smithay::delegate_dmabuf!(Smallvil);

pub(super) fn explicit_sync(dh: &DisplayHandle, node: DrmNode) -> Option<DrmSyncobjState> {
    if node.ty() != NodeType::Render || std::env::var("VETRUNE_EXPLICIT_SYNC").as_deref() == Ok("0")
    {
        return None;
    }
    // Use a separate render fd. A DrmDeviceFd wrapped around libseat's KMS
    // descriptor would try to acquire and later drop its master lock.
    let file = std::fs::File::options()
        .read(true)
        .write(true)
        .open(node.dev_path()?)
        .ok()?;
    let fd: std::os::fd::OwnedFd = file.into();
    let device = DrmDeviceFd::new(fd.into());
    if device.dev_id().ok()? != node.dev_id() || !supports_syncobj_eventfd(&device) {
        return None;
    }
    Some(DrmSyncobjState::new::<Smallvil>(dh, device))
}
impl DrmSyncobjHandler for Smallvil {
    fn drm_syncobj_state(&mut self) -> Option<&mut DrmSyncobjState> {
        self.native_buffers.as_mut()?.sync.as_mut()
    }
}
smithay::delegate_drm_syncobj!(Smallvil);

// The acquire point must delay the whole surface transaction, including
// synchronized subsurfaces. Smithay signals release when the final Buffer
// reference held by the renderer or the scanout is dropped.
pub(crate) fn attach(surface: &WlSurface) {
    add_pre_commit_hook::<Smallvil, _>(surface, |state, _, surface| {
        let Some(buffers) = &state.native_buffers else {
            return;
        };
        let Some(client) = surface.client() else {
            return;
        };
        let ready = move |data: &mut crate::CalloopData| {
            let dh = data.display_handle.clone();
            data.state
                .client_compositor_state(&client)
                .blocker_cleared(&mut data.state, &dh);
            Ok(())
        };
        let Some((dma, point)) = with_states(surface, |states| {
            let mut attrs = states.cached_state.get::<SurfaceAttributes>();
            let Some(BufferAssignment::NewBuffer(buffer)) = &attrs.pending().buffer else {
                return None;
            };
            let dma = get_dmabuf(buffer).ok()?.clone();
            let point = buffers.sync.as_ref().and_then(|_| {
                states
                    .cached_state
                    .get::<DrmSyncobjCachedState>()
                    .pending()
                    .acquire_point
                    .clone()
            });
            Some((dma, point))
        }) else {
            return;
        };
        // add_blocker locks the same surface, so leave with_states first.
        if let Some(point) = point {
            if let Ok((blocker, source)) = point.generate_blocker() {
                if buffers
                    .handle
                    .insert_source(source, move |_, _, data| ready(data))
                    .is_ok()
                {
                    add_blocker(surface, blocker);
                    return;
                }
            }
        } else if let Ok((blocker, source)) = dma.generate_blocker(Interest::READ) {
            if buffers
                .handle
                .insert_source(source, move |_, _, data| ready(data))
                .is_ok()
            {
                add_blocker(surface, blocker);
                return;
            }
        } else {
            return; // Implicit fence is already ready.
        }
        surface.post_error(0u32, "Cannot monitor DMA-BUF acquire fence");
    });
}
