mod compositor;
mod xdg_shell;

use crate::Smallvil;

//
// Wl Seat
//

use smithay::input::pointer::{CursorIcon, CursorImageStatus};
use smithay::input::{Seat, SeatHandler, SeatState};
use smithay::reexports::wayland_server::Resource;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::wayland::output::OutputHandler;
use smithay::wayland::selection::data_device::{
    ClientDndGrabHandler, DataDeviceHandler, DataDeviceState, ServerDndGrabHandler,
    set_data_device_focus,
};
use smithay::wayland::selection::primary_selection::{
    PrimarySelectionHandler, PrimarySelectionState, set_primary_focus,
};
use smithay::{
    delegate_data_device, delegate_output, delegate_primary_selection, delegate_seat,
    delegate_viewporter, delegate_xdg_foreign,
};

impl smithay::wayland::xdg_foreign::XdgForeignHandler for Smallvil {
    fn xdg_foreign_state(&mut self) -> &mut smithay::wayland::xdg_foreign::XdgForeignState {
        &mut self.xdg_foreign_state
    }
}

delegate_xdg_foreign!(Smallvil);

impl SeatHandler for Smallvil {
    type KeyboardFocus = WlSurface;
    type PointerFocus = WlSurface;
    type TouchFocus = WlSurface;

    fn seat_state(&mut self) -> &mut SeatState<Smallvil> {
        &mut self.seat_state
    }

    fn cursor_image(&mut self, _seat: &Seat<Self>, image: CursorImageStatus) {
        use CursorIcon::*;
        let hidden = matches!(image, CursorImageStatus::Hidden);
        let icon = match image {
            CursorImageStatus::Named(EResize | WResize | EwResize | ColResize) => EwResize,
            CursorImageStatus::Named(NResize | SResize | NsResize | RowResize) => NsResize,
            CursorImageStatus::Named(NwResize | SeResize | NwseResize) => NwseResize,
            CursorImageStatus::Named(NeResize | SwResize | NeswResize) => NeswResize,
            _ => Default,
        };
        if self.cursor_hidden != hidden || self.client_cursor != icon {
            self.cursor_hidden = hidden;
            self.client_cursor = icon;
            self.pending_frame = true;
        }
    }

    fn focus_changed(&mut self, seat: &Seat<Self>, focused: Option<&WlSurface>) {
        let dh = &self.display_handle;
        let client = focused.and_then(|s| dh.get_client(s.id()).ok());
        set_data_device_focus(dh, seat, client.clone());
        set_primary_focus(dh, seat, client);
    }
}

delegate_seat!(Smallvil);

impl smithay::wayland::tablet_manager::TabletSeatHandler for Smallvil {}
smithay::delegate_cursor_shape!(Smallvil);

//
// Wl Data Device
//

impl DataDeviceHandler for Smallvil {
    fn data_device_state(&self) -> &DataDeviceState {
        &self.data_device_state
    }
}

impl ClientDndGrabHandler for Smallvil {}
impl ServerDndGrabHandler for Smallvil {}

delegate_data_device!(Smallvil);

// Wl Primary Selection (middle-click clipboard)

impl PrimarySelectionHandler for Smallvil {
    fn primary_selection_state(&self) -> &PrimarySelectionState {
        &self.primary_selection_state
    }
}

delegate_primary_selection!(Smallvil);

// wp_viewporter, required by external Xwayland clients such as xwayland-satellite.

delegate_viewporter!(Smallvil);

//
// Wl Output & Xdg Output
//

impl OutputHandler for Smallvil {}
delegate_output!(Smallvil);
