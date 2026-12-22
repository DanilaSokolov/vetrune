use crate::{Smallvil, grabs::resize_grab, state::ClientState};
use smithay::{
    backend::renderer::utils::on_commit_buffer_handler,
    delegate_compositor, delegate_shm,
    reexports::wayland_server::{
        Client,
        protocol::{wl_buffer, wl_surface::WlSurface},
    },
    wayland::{
        buffer::BufferHandler,
        compositor::{
            CompositorClientState, CompositorHandler, CompositorState, get_parent,
            is_sync_subsurface,
        },
        shm::{ShmHandler, ShmState},
    },
};

use super::xdg_shell;

impl CompositorHandler for Smallvil {
    #[cfg(all(target_os = "linux", feature = "drm"))]
    fn new_surface(&mut self, surface: &WlSurface) {
        crate::native::buffers::attach(surface);
    }

    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor_state
    }

    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        &client.get_data::<ClientState>().unwrap().compositor_state
    }

    fn destroyed(&mut self, _: &WlSurface) {
        self.pending_frame = true;
    }

    fn commit(&mut self, surface: &WlSurface) {
        self.pending_frame = true;
        on_commit_buffer_handler::<Self>(surface);
        // wlr-layer-shell needs its first configure in response to the
        // initial wl_surface commit. Keep layer surfaces outside the xdg
        // window list and let Smithay arrange their exclusive zones.
        let mut layers = std::mem::take(&mut self.layers);
        layers.handle_commit(self, surface);
        self.layers = layers;
        let mut tracked = None;
        if !is_sync_subsurface(surface) {
            let mut root = surface.clone();
            while let Some(parent) = get_parent(&root) {
                root = parent;
            }
            let window = self
                .space
                .elements()
                .find(|w| w.toplevel().unwrap().wl_surface() == &root)
                .cloned();
            if let Some(window) = window {
                let geometry_before = self.space.element_geometry(&window);
                let was_empty = window.geometry().size.is_empty();
                window.on_commit();
                if self.is_dock_window(&window) {
                    self.position_dock(&window);
                } else if was_empty
                    && self.is_visible_window(&window)
                    && !window.geometry().size.is_empty()
                {
                    self.place_initial(window.clone());
                }
                tracked = Some((window, geometry_before));
            }
        };

        xdg_shell::handle_commit(&mut self.popups, &self.space, surface);
        resize_grab::handle_commit(&mut self.space, surface);
        if let Some((window, before)) = tracked {
            if before != self.space.element_geometry(&window) {
                self.refresh_output_file_for_window(&window);
            }
        }
    }
}

impl BufferHandler for Smallvil {
    fn buffer_destroyed(&mut self, _buffer: &wl_buffer::WlBuffer) {}
}

impl ShmHandler for Smallvil {
    fn shm_state(&self) -> &ShmState {
        &self.shm_state
    }
}

delegate_compositor!(Smallvil);
delegate_shm!(Smallvil);
