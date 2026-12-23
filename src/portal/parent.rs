//! Wayland transient-parent support for portal dialogs.
//!
//! Portal clients pass a `wayland:<handle>` identifier obtained from
//! `xdg-foreign`. The chooser is a separate process, so it must import the
//! parent and attach its own toplevel after winit has created the surface.

use eframe::CreationContext;
use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle,
    backend::ObjectId,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{wl_registry, wl_surface::WlSurface},
};
use wayland_protocols::xdg::foreign::zv2::client::{
    zxdg_imported_v2::ZxdgImportedV2, zxdg_importer_v2::ZxdgImporterV2,
};

#[derive(Debug, Default)]
struct ParentState;

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for ParentState {
    fn event(
        _state: &mut Self,
        _proxy: &wl_registry::WlRegistry,
        _event: wl_registry::Event,
        _data: &GlobalListContents,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZxdgImporterV2, ()> for ParentState {
    fn event(
        _state: &mut Self,
        _proxy: &ZxdgImporterV2,
        _event: <ZxdgImporterV2 as Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZxdgImportedV2, ()> for ParentState {
    fn event(
        _state: &mut Self,
        _proxy: &ZxdgImportedV2,
        _event: <ZxdgImportedV2 as Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

/// Keeps the imported relationship alive for the lifetime of the chooser.
pub(super) struct Binding {
    _imported: ZxdgImportedV2,
    _importer: ZxdgImporterV2,
    _queue: EventQueue<ParentState>,
    _connection: Connection,
}

impl Binding {
    /// Attach the newly-created native surface to a portal parent handle.
    ///
    /// This deliberately accepts only `wayland:` handles. X11 identifiers
    /// cannot be made into an xdg-foreign relationship for a Wayland surface.
    pub(super) fn attach(parent: &str, cc: &CreationContext<'_>) -> Option<Self> {
        let handle = parent.strip_prefix("wayland:")?;
        if handle.is_empty() || handle.chars().any(|c| c.is_ascii_whitespace()) {
            return None;
        }

        let display = cc.display_handle().ok()?.as_raw();
        let window = cc.window_handle().ok()?.as_raw();
        let (RawDisplayHandle::Wayland(display), RawWindowHandle::Wayland(window)) =
            (display, window)
        else {
            return None;
        };

        // Winit owns the display connection. The system backend's foreign
        // mode borrows it and never closes it when this binding is dropped.
        let backend = unsafe {
            wayland_client::backend::Backend::from_foreign_display(display.display.as_ptr().cast())
        };
        let connection = Connection::from_backend(backend);
        let (globals, queue) = registry_queue_init::<ParentState>(&connection).ok()?;
        let qh = queue.handle();
        let importer = globals.bind::<ZxdgImporterV2, _, _>(&qh, 1..=1, ()).ok()?;
        let id = unsafe {
            ObjectId::from_ptr(WlSurface::interface(), window.surface.as_ptr().cast()).ok()?
        };
        let surface = WlSurface::from_id(&connection, id).ok()?;
        let imported = importer.import_toplevel(handle.to_owned(), &qh, ());
        imported.set_parent_of(&surface);
        connection.flush().ok()?;

        Some(Self {
            _imported: imported,
            _importer: importer,
            _queue: queue,
            _connection: connection,
        })
    }
}
