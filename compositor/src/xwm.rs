//! X11 window management for the Smithay XWayland connection.

use std::{cell::Cell, os::fd::OwnedFd};

use smithay::{
    delegate_xwayland_shell,
    desktop::Window,
    reexports::wayland_server::{protocol::wl_surface::WlSurface, Resource},
    utils::{Logical, Rectangle},
    wayland::selection::SelectionTarget,
    wayland::xwayland_shell::{XWaylandShellHandler, XWaylandShellState},
    xwayland::{
        xwm::{Reorder, ResizeEdge, WmWindowProperty, WmWindowType, XwmId},
        X11Surface, X11Wm, XwmHandler,
    },
};

use crate::Smallvil;

/// Per-X11-surface bookkeeping.  X11 mapping can happen before XWayland has
/// associated a wl_surface, so the mapping request is intentionally deferred.
struct ManagedX11Window {
    map_requested: Cell<bool>,
    mapped: Cell<bool>,
    initial_popup: Cell<Option<smithay::utils::Point<i32, Logical>>>,
}

fn managed_window(surface: &X11Surface) {
    surface.user_data().insert_if_missing(|| ManagedX11Window {
        map_requested: Cell::new(false),
        mapped: Cell::new(false),
        initial_popup: Cell::new(None),
    });
}

fn managed_data(surface: &X11Surface) -> Option<&ManagedX11Window> {
    surface.user_data().get::<ManagedX11Window>()
}

impl Smallvil {
    // Smithay 0.7 divides by the integer part of client_scale only in
    // CreateNotify. Subsequent ConfigureNotify events already use f64.
    #[cfg(target_os = "linux")]
    fn initial_x11_geometry(&self, window: &X11Surface) -> Option<Rectangle<i32, Logical>> {
        let scale = self.xserver.as_ref()?.scale();
        if scale.fract() == 0. {
            return None;
        }
        let initial = window.geometry();
        let mut logical: Rectangle<i32, Logical> = initial
            .to_f64()
            .upscale(scale.floor() / scale)
            .to_i32_round();
        logical.size.w = logical.size.w.max(1);
        logical.size.h = logical.size.h.max(1);
        // A 1x1 placeholder round-trips to 2x2 at 150%. Sending that
        // resize before map can make Firefox restore its minimum size.
        (logical != initial).then_some(logical)
    }

    fn x11_window(&self, surface: &X11Surface) -> Option<Window> {
        self.space
            .elements()
            .find(|window| {
                window.x11_surface().is_some_and(|x| {
                    x.window_id() == surface.window_id() && x.xwm_id() == surface.xwm_id()
                })
            })
            .cloned()
    }

    /// The XWayland bridge is one Wayland client, so this check is the
    /// strongest compositor-side identity check available to XWM callbacks.
    /// It prevents clipboard access when a native client owns keyboard focus.
    fn x11_focus_is_allowed(&self) -> bool {
        self.seat
            .get_keyboard()
            .and_then(|keyboard| keyboard.current_focus())
            .and_then(|surface| surface.client())
            .is_some_and(|client| {
                client
                    .get_data::<smithay::xwayland::XWaylandClientData>()
                    .is_some()
            })
    }

    fn map_x11_surface(&mut self, surface: &X11Surface, activate: bool) {
        let Some(data) = managed_data(surface) else {
            return;
        };
        if !data.mapped.get() || surface.wl_surface().is_none() || self.lock.is_some() {
            return;
        }
        let existing = self.x11_window(surface);
        // An unpositioned X11 toplevel starts at (0,0), which would hide
        // the server caption above the panel. Preserve explicit placement.
        let place = existing.is_none()
            && !surface.is_override_redirect()
            && !surface.is_popup()
            && !surface.is_maximized()
            && surface.is_transient_for().is_none()
            && matches!(surface.window_type(), None | Some(WmWindowType::Normal))
            && surface.size_hints().is_none_or(|h| h.position.is_none())
            && surface.geometry().loc == (0, 0).into()
            && surface.geometry().size.w > 1
            && surface.geometry().size.h > 1;
        let window = existing.unwrap_or_else(|| Window::new_x11_window(surface.clone()));
        self.space.map_element(
            window.clone(),
            data.initial_popup
                .get()
                .unwrap_or_else(|| surface.geometry().loc),
            activate,
        );
        if place {
            self.place_initial(window.clone());
        }
        if activate {
            self.focus_window(&window);
        }
        self.pending_frame = true;
    }

    fn set_x11_mapping(&mut self, surface: &X11Surface, requested: bool, activate: bool) {
        let Some(data) = managed_data(surface) else {
            return;
        };
        data.map_requested.set(requested);
        data.mapped.set(requested);
        if requested {
            if let Err(error) = surface.set_mapped(true) {
                eprintln!(
                    "failed to map X11 surface {}: {error:?}",
                    surface.window_id()
                );
                data.mapped.set(false);
                return;
            }
            self.map_x11_surface(surface, activate);
        } else {
            let _ = surface.set_mapped(false);
            if let Some(window) = self.x11_window(surface) {
                self.space.unmap_elem(&window);
            }
            self.pending_frame = true;
        }
    }

    fn forget_x11_window(&mut self, window: &Window, focus_next: bool) {
        let was_active = self.active_window().as_ref() == Some(window);
        self.space.unmap_elem(window);
        self.saved.remove(window);
        self.hidden.remove(window);
        self.hidden_order.retain(|item| item != window);
        self.minimized.remove(window);
        self.maximized.remove(window);
        self.fullscreen_restore.remove(window);
        self.workspace_windows.remove(window);
        self.overview_restore.remove(window);
        self.alt_tab_cycle.retain(|item| item != window);
        self.desktop_hidden = !self.hidden.is_empty();
        self.pending_frame = true;
        if focus_next && was_active {
            self.focus_next_visible(Some(window));
        }
    }

    fn sync_x11_stacking(&mut self) {
        let surfaces: Vec<X11Surface> = self
            .space
            .elements()
            .filter_map(|window| window.x11_surface().cloned())
            .collect();
        if let Some(xwm) = self.xwm.as_mut() {
            if let Err(error) = xwm.update_stacking_order_downwards(surfaces.iter()) {
                eprintln!("unable to synchronize X11 stacking order: {error:?}");
            }
        }
    }

    fn configure_x11_request(
        &mut self,
        surface: &X11Surface,
        x: Option<i32>,
        y: Option<i32>,
        width: Option<u32>,
        height: Option<u32>,
        reorder: Option<Reorder>,
    ) {
        // Smithay also reports border-only requests. Before mapping,
        // replaying stale geometry here races the client's real size.
        if x.is_none()
            && y.is_none()
            && width.is_none()
            && height.is_none()
            && reorder.is_none()
            && managed_data(surface).is_some_and(|d| !d.mapped.get())
        {
            return;
        }
        let mut geometry = surface.geometry();
        if let Some(x) = x {
            geometry.loc.x = x;
        }
        if let Some(y) = y {
            geometry.loc.y = y;
        }
        if let Some(width) = width {
            geometry.size.w = width.min(i32::MAX as u32) as i32;
        }
        if let Some(height) = height {
            geometry.size.h = height.min(i32::MAX as u32) as i32;
        }
        geometry.size.w = geometry.size.w.max(1);
        geometry.size.h = geometry.size.h.max(1);

        if let Err(error) = surface.configure(geometry) {
            eprintln!(
                "X11 configure request failed for {}: {error:?}",
                surface.window_id()
            );
            return;
        }
        if let Some(window) = self.x11_window(surface) {
            if self.space.element_location(&window).is_some() {
                self.space.map_element(window.clone(), geometry.loc, false);
            }
            if matches!(reorder, Some(Reorder::Top | Reorder::Above(_))) {
                self.space.raise_element(&window, false);
            }
        }
        self.sync_x11_stacking();
        self.pending_frame = true;
    }

    fn x11_grab(&mut self, surface: X11Surface, button: u32, edge: Option<ResizeEdge>) {
        use crate::grabs::{resize_grab::ResizeEdge as Edge, MoveSurfaceGrab, ResizeSurfaceGrab};
        use smithay::{input::pointer::Focus, utils::SERIAL_COUNTER};
        let Some(window) = self.x11_window(&surface) else {
            return;
        };
        if self.lock.is_some()
            || self.panel_menu
            || !self.is_visible_window(&window)
            || surface.is_override_redirect()
            || surface.is_maximized()
            || surface.is_fullscreen()
        {
            return;
        }
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        let Some(start_data) = pointer.grab_start_data() else {
            return;
        };
        let Some((focus, _)) = &start_data.focus else {
            return;
        };
        // X11 numbers mouse buttons from one. Smithay uses Linux BTN_*.
        let expected = match button {
            1 => 0x110,
            2 => 0x112,
            3 => 0x111,
            _ => return,
        };
        if start_data.button != expected || surface.wl_surface().as_ref() != Some(focus) {
            return;
        }
        let Some(initial_window_location) = self.space.element_location(&window) else {
            return;
        };
        self.focus_window(&window);
        let serial = SERIAL_COUNTER.next_serial();
        if let Some(edge) = edge {
            let edges = match edge {
                ResizeEdge::Top => Edge::TOP,
                ResizeEdge::Bottom => Edge::BOTTOM,
                ResizeEdge::Left => Edge::LEFT,
                ResizeEdge::Right => Edge::RIGHT,
                ResizeEdge::TopLeft => Edge::TOP_LEFT,
                ResizeEdge::TopRight => Edge::TOP_RIGHT,
                ResizeEdge::BottomLeft => Edge::BOTTOM_LEFT,
                ResizeEdge::BottomRight => Edge::BOTTOM_RIGHT,
            };
            let rect = Rectangle::new(initial_window_location, window.geometry().size);
            pointer.set_grab(
                self,
                ResizeSurfaceGrab::start(start_data, window, edges, rect),
                serial,
                Focus::Clear,
            );
        } else {
            pointer.set_grab(
                self,
                MoveSurfaceGrab {
                    start_data,
                    window,
                    initial_window_location,
                },
                serial,
                Focus::Clear,
            );
        }
    }

    fn cleanup_xwm_windows(&mut self, xwm: XwmId) {
        let windows: Vec<Window> = self
            .space
            .elements()
            .filter(|window| window.x11_surface().and_then(X11Surface::xwm_id) == Some(xwm))
            .cloned()
            .collect();
        for window in windows {
            self.forget_x11_window(&window, false);
        }
        self.pending_frame = true;
    }
}

impl XwmHandler for Smallvil {
    fn xwm_state(&mut self, xwm: XwmId) -> &mut X11Wm {
        self.xwm
            .as_mut()
            .filter(|wm| wm.id() == xwm)
            .expect("XWayland callback for an unknown X11 WM")
    }

    fn new_window(&mut self, _xwm: XwmId, window: X11Surface) {
        managed_window(&window);
        #[cfg(target_os = "linux")]
        if let Some(logical) = self.initial_x11_geometry(&window) {
            if let Err(err) = window.configure(logical) {
                eprintln!("X11 initial geometry: {err:?}");
            }
        }
        self.pending_frame = true;
    }

    fn new_override_redirect_window(&mut self, _xwm: XwmId, window: X11Surface) {
        managed_window(&window);
        // An override-redirect popup cannot be reconfigured by the WM.
        #[cfg(target_os = "linux")]
        if let Some(data) = managed_data(&window) {
            data.initial_popup
                .set(self.initial_x11_geometry(&window).map(|r| r.loc));
        }
        self.pending_frame = true;
    }

    fn map_window_request(&mut self, _xwm: XwmId, window: X11Surface) {
        let activate = self.lock.is_none();
        self.set_x11_mapping(&window, activate, activate);
    }

    fn map_window_notify(&mut self, _xwm: XwmId, window: X11Surface) {
        let Some(data) = managed_data(&window) else {
            return;
        };
        data.mapped.set(true);
        self.map_x11_surface(&window, data.map_requested.get() && self.lock.is_none());
    }

    fn mapped_override_redirect_window(&mut self, _xwm: XwmId, window: X11Surface) {
        let Some(data) = managed_data(&window) else {
            return;
        };
        data.map_requested.set(true);
        data.mapped.set(true);
        self.map_x11_surface(&window, false);
    }

    fn unmapped_window(&mut self, _xwm: XwmId, window: X11Surface) {
        if let Some(data) = managed_data(&window) {
            data.map_requested.set(false);
            data.mapped.set(false);
            if let Some(managed) = self.x11_window(&window) {
                // The dock and control API enumerate Space. Keep minimized
                // windows at their hidden location until restore or destroy.
                if !self.minimized.contains(&managed) {
                    self.forget_x11_window(&managed, true);
                }
            }
        }
    }

    fn destroyed_window(&mut self, _xwm: XwmId, window: X11Surface) {
        if managed_data(&window).is_some() {
            if let Some(managed) = self.x11_window(&window) {
                self.forget_x11_window(&managed, true);
            }
        }
    }

    fn configure_request(
        &mut self,
        _xwm: XwmId,
        window: X11Surface,
        x: Option<i32>,
        y: Option<i32>,
        width: Option<u32>,
        height: Option<u32>,
        reorder: Option<Reorder>,
    ) {
        self.configure_x11_request(&window, x, y, width, height, reorder);
    }

    fn configure_notify(
        &mut self,
        _xwm: XwmId,
        window: X11Surface,
        geometry: Rectangle<i32, Logical>,
        _above: Option<u32>,
    ) {
        if let Some(data) = managed_data(&window) {
            data.initial_popup.set(None);
        }
        if let Some(managed) = self.x11_window(&window) {
            if self.space.element_location(&managed).is_some() {
                self.space.map_element(managed, geometry.loc, false);
                self.pending_frame = true;
            }
        }
    }

    fn property_notify(&mut self, _xwm: XwmId, _window: X11Surface, property: WmWindowProperty) {
        if matches!(
            property,
            WmWindowProperty::Title
                | WmWindowProperty::Class
                | WmWindowProperty::WindowType
                | WmWindowProperty::MotifHints
        ) {
            self.pending_frame = true;
        }
    }

    fn maximize_request(&mut self, _xwm: XwmId, window: X11Surface) {
        if let Some(window) = self.x11_window(&window) {
            self.maximize_window(&window);
        }
    }

    fn unmaximize_request(&mut self, _xwm: XwmId, window: X11Surface) {
        if let Some(window) = self.x11_window(&window) {
            self.restore_window(&window);
        }
    }

    fn fullscreen_request(&mut self, _xwm: XwmId, window: X11Surface) {
        if let Some(window) = self.x11_window(&window) {
            if !self.fullscreen_restore.contains_key(&window)
                && !crate::control::is_fullscreen_window(&window)
            {
                self.toggle_fullscreen(&window);
            }
        }
    }

    fn unfullscreen_request(&mut self, _xwm: XwmId, window: X11Surface) {
        if let Some(window) = self.x11_window(&window) {
            if self.fullscreen_restore.contains_key(&window)
                || crate::control::is_fullscreen_window(&window)
            {
                self.toggle_fullscreen(&window);
            }
        }
    }

    fn minimize_request(&mut self, _xwm: XwmId, window: X11Surface) {
        if let Some(window) = self.x11_window(&window) {
            self.minimize_window(&window);
        }
    }

    fn unminimize_request(&mut self, _xwm: XwmId, window: X11Surface) {
        if let Some(window) = self.x11_window(&window) {
            self.focus_window(&window);
        }
    }

    fn resize_request(
        &mut self,
        _xwm: XwmId,
        window: X11Surface,
        button: u32,
        resize_edge: ResizeEdge,
    ) {
        self.x11_grab(window, button, Some(resize_edge));
    }

    fn move_request(&mut self, _xwm: XwmId, window: X11Surface, button: u32) {
        self.x11_grab(window, button, None);
    }

    fn allow_selection_access(&mut self, _xwm: XwmId, selection: SelectionTarget) -> bool {
        selection == SelectionTarget::Clipboard
            && self.lock.is_none()
            && self.x11_focus_is_allowed()
    }

    fn send_selection(
        &mut self,
        xwm: XwmId,
        selection: SelectionTarget,
        mime: String,
        fd: OwnedFd,
    ) {
        if !self.allow_selection_access(xwm, selection) {
            return;
        }
        self.x11_send_selection(mime, fd);
    }

    fn new_selection(&mut self, _xwm: XwmId, selection: SelectionTarget, mime_types: Vec<String>) {
        if selection != SelectionTarget::Clipboard {
            return;
        }
        if self.lock.is_some() || !self.x11_focus_is_allowed() {
            self.x11_clear_selection();
            return;
        }
        self.x11_selection(mime_types);
    }

    fn cleared_selection(&mut self, _xwm: XwmId, selection: SelectionTarget) {
        if selection == SelectionTarget::Clipboard {
            self.x11_clear_selection();
        }
    }

    fn randr_primary_output_change(&mut self, _xwm: XwmId, _output_name: Option<String>) {
        self.pending_frame = true;
    }

    fn disconnected(&mut self, xwm: XwmId) {
        self.x11_clear_selection();
        self.cleanup_xwm_windows(xwm);
        #[cfg(target_os = "linux")]
        self.xwm_disconnected(xwm);
    }
}

impl XWaylandShellHandler for Smallvil {
    fn xwayland_shell_state(&mut self) -> &mut XWaylandShellState {
        &mut self.xwayland_shell
    }

    fn surface_associated(&mut self, _xwm: XwmId, _surface: WlSurface, window: X11Surface) {
        if let Some(data) = managed_data(&window) {
            self.map_x11_surface(&window, data.map_requested.get() && self.lock.is_none());
        }
        self.pending_frame = true;
    }
}

delegate_xwayland_shell!(Smallvil);
