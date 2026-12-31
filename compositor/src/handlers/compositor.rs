use crate::{grabs::resize_grab, state::ClientState, Smallvil};
use smithay::{
    backend::renderer::utils::on_commit_buffer_handler,
    delegate_compositor, delegate_shm,
    reexports::wayland_server::{
        protocol::{wl_buffer, wl_surface::WlSurface},
        Client,
    },
    wayland::{
        buffer::BufferHandler,
        compositor::{
            get_parent, is_sync_subsurface, CompositorClientState, CompositorHandler,
            CompositorState,
        },
        shm::{ShmHandler, ShmState},
    },
};

use super::xdg_shell;

impl CompositorHandler for Smallvil {
    fn new_surface(&mut self, surface: &WlSurface) {
        #[cfg(all(target_os = "linux", feature = "drm"))]
        crate::native::buffers::attach(surface);
        use smithay::reexports::wayland_server::Resource;
        // Xwayland already renders in X-server pixels. Advertising the
        // output scale again would invite double scaling.
        let scale = if surface.client().is_some_and(|c| {
            c.get_data::<smithay::xwayland::XWaylandClientData>()
                .is_some()
        }) {
            1.
        } else {
            self.scale_for_rect(self.pointer_screen())
        };
        smithay::wayland::compositor::with_states(surface, |data| {
            crate::fractional::prefer(surface, data, scale)
        });
    }

    fn new_subsurface(&mut self, surface: &WlSurface, parent: &WlSurface) {
        crate::fractional::inherit(surface, parent);
    }

    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor_state
    }

    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        get_client_state(client)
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
            // XWayland surfaces are represented by `Window` too, but they do
            // not have an xdg toplevel.  Match through the common Wayland
            // surface handle instead of unwrapping `toplevel()`.
            let window = self
                .space
                .elements()
                .find(|w| {
                    w.toplevel().is_some_and(|top| top.wl_surface() == &root)
                        || w.x11_surface()
                            .and_then(|surface| surface.wl_surface())
                            .is_some_and(|surface| surface == root)
                })
                .cloned();
            if let Some(window) = window {
                let geometry_before = self.space.element_geometry(&window);
                let previous_size = window.bbox().size;
                let was_empty = window.geometry().size.is_empty();
                window.on_commit();
                if self.is_dock_window(&window) {
                    self.position_dock(&window);
                } else if window.toplevel().is_some()
                    && was_empty
                    && self.is_visible_window(&window)
                    && !window.geometry().size.is_empty()
                {
                    self.place_initial(window.clone());
                    self.place_restored(&window);
                    if let Some(parent) = self.modal_parents.get(&window) {
                        if let Some(area) = self.space.element_geometry(parent) {
                            let size = window.geometry().size;
                            let dest = (
                                area.loc.x + (area.size.w - size.w) / 2,
                                area.loc.y + (area.size.h - size.h) / 2,
                            );
                            let location = self.clamp_location(&window, dest.into());
                            self.space.map_element(window.clone(), location, true);
                        }
                    }
                }
                // A Vetrune client can grow in place when the user changes
                // the interface scale. Keep an already-contained window on
                // its output without raising it over its siblings.
                let size = window.geometry().size;
                if let Some(rect) = geometry_before.filter(|_| {
                    !was_empty
                        && (size.w > previous_size.w || size.h > previous_size.h)
                        && window.toplevel().is_some()
                        && !resize_grab::resizing(&root)
                        && !self.is_shell_window(&window)
                        && self.is_visible_window(&window)
                        && !self.maximized.contains_key(&window)
                        && !crate::control::is_fullscreen_window(&window)
                        && crate::control::window_app_id(&window)
                            .is_some_and(|id| id.starts_with("vetrune-"))
                }) {
                    let old = smithay::utils::Rectangle::new(rect.loc, previous_size);
                    let screen = self.screen_for(old);
                    if screen.intersection(old) == Some(old) {
                        let area = self.available_on(screen);
                        let mut loc = rect.loc;
                        loc.x = loc
                            .x
                            .clamp(screen.loc.x, screen.loc.x + (screen.size.w - size.w).max(0));
                        loc.y = loc
                            .y
                            .clamp(area.loc.y, area.loc.y + (area.size.h - size.h).max(0));
                        self.reposition_in_stack(&window, loc);
                    }
                }
                tracked = Some((window, geometry_before));
            }
        };

        xdg_shell::handle_commit(&mut self.popups, &self.space, surface);
        // The resize grab stores its state in an xdg surface's data map and
        // assumes the matching space element has a toplevel.  An associated
        // X11 surface may commit the same Wayland surface, so only invoke it
        // for an actual xdg toplevel.
        if self
            .space
            .elements()
            .any(|w| w.toplevel().is_some_and(|top| top.wl_surface() == surface))
        {
            resize_grab::handle_commit(&mut self.space, surface);
        }
        if let Some((window, before)) = tracked {
            if before != self.space.element_geometry(&window) {
                self.refresh_output_file_for_window(&window);
            }
        }
    }
}

/// Return the compositor state attached to either a normal Wayland client or
/// the special client data Smithay installs for XWayland.  XWayland surfaces
/// are dispatched through the same compositor handler, so looking only for
/// `ClientState` would panic on their first commit.
fn get_client_state(client: &Client) -> &CompositorClientState {
    if let Some(state) = client.get_data::<smithay::xwayland::XWaylandClientData>() {
        return &state.compositor_state;
    }
    client
        .get_data::<ClientState>()
        .map(|state| &state.compositor_state)
        .expect("unknown Wayland client data")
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
