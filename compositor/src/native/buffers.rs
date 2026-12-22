//! Validate Wayland DMA-BUF imports on the same EGL device used for the layer cache.
use super::{GlesRenderer, Rc, RefCell, Smallvil};
use smithay::{
    backend::{allocator::dmabuf::Dmabuf, renderer::ImportDma},
    wayland::dmabuf::{DmabufGlobal, DmabufHandler, DmabufState, ImportNotifier},
};
pub(crate) struct ClientBuffers {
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
