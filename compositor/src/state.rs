use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    fs,
    path::PathBuf,
    sync::Arc,
};

use smithay::{
    desktop::{PopupManager, Space, Window, WindowSurfaceType},
    input::{Seat, SeatState},
    reexports::{
        calloop::{generic::Generic, EventLoop, Interest, Mode, PostAction},
        wayland_server::{
            backend::{ClientData, ClientId, DisconnectReason},
            protocol::wl_surface::WlSurface,
            Display, DisplayHandle, Resource,
        },
    },
    utils::{Logical, Point, Rectangle},
    wayland::{
        compositor::{CompositorClientState, CompositorState},
        output::OutputManagerState,
        selection::data_device::DataDeviceState,
        selection::primary_selection::PrimarySelectionState,
        shell::wlr_layer::WlrLayerShellState,
        shell::xdg::XdgShellState,
        shm::ShmState,
        socket::ListeningSocketSource,
        viewporter::ViewporterState,
    },
};

use crate::CalloopData;

pub struct Smallvil {
    pub(crate) capture: crate::screencopy::Capture,
    pub(crate) lock: Option<crate::lock::Lock>,
    pub start_time: std::time::Instant,
    #[cfg(target_os = "linux")]
    pub(crate) xwayland: Option<crate::xwayland::Bridge>,
    pub(crate) xwm: Option<smithay::xwayland::X11Wm>,
    pub(crate) xwayland_shell: smithay::wayland::xwayland_shell::XWaylandShellState,
    pub(crate) xwm_loop: Option<smithay::reexports::calloop::LoopHandle<'static, Self>>,
    #[cfg(target_os = "linux")]
    pub(crate) xserver: Option<crate::xwayland::native::Server>,
    pub(crate) xwm_failed: bool,
    pub socket_name: OsString,
    pub display_handle: DisplayHandle,

    pub space: Space<Window>,
    pub viewer: Option<crate::bridge::Sink>,
    pub pending_frame: bool,
    pub cursor_hidden: bool,
    pub(crate) client_cursor: smithay::input::pointer::CursorIcon,
    #[cfg(all(target_os = "linux", feature = "drm"))]
    pub(crate) screens: crate::native::Screens,
    #[cfg(all(target_os = "linux", feature = "drm"))]
    pub(crate) native_buffers: Option<crate::native::ClientBuffers>,
    pub stopped: bool,
    pub presented: u64,
    pub force_redraw: bool,
    pub(crate) power_hz: u32,
    pub(crate) native_login: bool,

    // Smithay State
    pub compositor_state: CompositorState,
    pub(crate) keyboard: crate::keyboard::Keyboard,
    pub chrome: crate::decoration::Interaction,
    _decorations: smithay::wayland::shell::xdg::decoration::XdgDecorationState,
    pub xdg_shell_state: XdgShellState,
    pub(crate) xdg_foreign_state: smithay::wayland::xdg_foreign::XdgForeignState,
    pub(crate) layer_shell_state: WlrLayerShellState,
    pub shm_state: ShmState,
    _viewporter: ViewporterState,
    _fractional_scale: smithay::wayland::fractional_scale::FractionalScaleManagerState,
    pub output_manager_state: OutputManagerState,
    pub dock_tooltip_rows: u16,
    pub dock_bounds: Option<smithay::utils::Rectangle<i32, Logical>>,
    /// Logical points reserved below maximized windows. Zero means auto-hide.
    pub dock_reserve: i32,
    /// Last effective output size published for each Wayland client PID.
    /// Files are rewritten only when this value changes.
    pub(crate) output_files: HashMap<u32, (i32, i32, u32)>,
    pub passive_overlay: bool,
    pub flat_overlay: bool,
    pub overlay: Option<smithay::utils::Rectangle<i32, smithay::utils::Physical>>,
    pub saved: std::collections::HashMap<Window, Point<i32, Logical>>,
    /// Windows hidden by the desktop toggle, with their original locations.
    pub hidden: HashMap<Window, Point<i32, Logical>>,
    /// Bottom-to-top order of windows hidden by the desktop toggle.
    pub hidden_order: Vec<Window>,
    /// Windows currently minimized to the off-screen parking location.
    pub minimized: HashSet<Window>,
    /// Previous geometry for windows maximized by the compositor.
    pub maximized: HashMap<Window, Rectangle<i32, Logical>>,
    /// Previous geometry of a client using xdg fullscreen (independent of maximize).
    pub fullscreen_restore: HashMap<Window, Rectangle<i32, Logical>>,
    /// Stable candidate list while Alt is held for Alt+Tab cycling.
    pub alt_tab_cycle: Vec<Window>,
    pub alt_tab_index: usize,
    pub desktop_hidden: bool,
    /// Four independent workspaces.  Windows are assigned lazily so existing
    /// sessions keep their current layout when this feature is introduced.
    pub(crate) current_workspace: u8,
    pub(crate) workspace_windows: HashMap<Window, u8>,
    /// The overview temporarily arranges current-workspace windows in a grid.
    pub(crate) overview: bool,
    pub(crate) overview_restore: HashMap<Window, Rectangle<i32, Logical>>,
    pub(crate) overview_focus: Option<Window>,
    /// Physical keycodes whose compositor shortcut press was consumed.
    pub swallowed: HashSet<u32>,
    pub shell_pid: u32,
    pub(crate) restoring: HashMap<u32, crate::restore::Pending>,
    pub shell: Option<WlSurface>,
    pub dock_surface: Option<WlSurface>,
    pub menubar_surface: Option<WlSurface>,
    pub panel_menu: bool,
    /// Modal transient windows and the toplevel they block while open.
    pub(crate) modal_parents: HashMap<Window, Window>,
    /// Session-unique opaque IDs exposed by the one-window Teleport API.
    /// IDs increase monotonically. Closing a window releases its entry.
    pub(crate) teleport_ids: HashMap<Window, String>,
    pub(crate) teleport_next: u64,
    pub(crate) teleport_epoch: crate::control::TeleportEpoch,
    pub(crate) teleport_pending: Option<crate::control::TeleportRequest>,
    pub seat_state: SeatState<Smallvil>,
    pub data_device_state: DataDeviceState,
    pub primary_selection_state: PrimarySelectionState,
    pub(crate) clipboard: crate::clipboard::Clipboard,
    pub(crate) layers: crate::layers::LayerManager,
    pub popups: PopupManager,

    pub seat: Seat<Self>,
}

impl Smallvil {
    pub(crate) fn eco_glass(&self) -> bool {
        self.power_hz <= 60
    }

    pub(crate) fn client(&self, program: &str) -> std::process::Command {
        let mut command = crate::session_proxy::command(program);
        command.env_remove("VETRUNE_DRM_SESSION");
        if self.native_login {
            command.env("VETRUNE_DRM_SESSION", "1");
        }
        let (w, h) = self.pixel_size();
        command
            .env_remove("DISPLAY")
            .env_remove("XAUTHORITY")
            .env("WAYLAND_DISPLAY", &self.socket_name)
            .env(
                "VETRUNE_NATIVE_DISPLAYS",
                if self.space.outputs().any(|out| out.name() == "winit") {
                    "0"
                } else {
                    "1"
                },
            )
            .env("VETRUNE_FRACTIONAL_SCALE", "1")
            .env(
                "VETRUNE_PRIMARY_SCALE",
                ((self.primary_scale() * 120.).round() as u32).to_string(),
            )
            .env("VETRUNE_RESOLUTION", format!("{w}x{h}"))
            .env("GDK_BACKEND", "wayland");
        #[cfg(target_os = "linux")]
        command.env(
            "VETRUNE_INTEGRATED_X11",
            if self.xserver.is_some() { "1" } else { "0" },
        );
        #[cfg(target_os = "linux")]
        if let Some(bridge) = &self.xwayland {
            bridge.configure(&mut command);
        } else if let Some(server) = &self.xserver {
            server.configure(&mut command);
        }
        command
    }
    pub fn new(
        event_loop: &mut EventLoop<CalloopData>,
        display: Display<Self>,
        seat_name: &str,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let start_time = std::time::Instant::now();

        let dh = display.handle();

        let compositor_state = CompositorState::new::<Self>(&dh);
        let xdg_shell_state = XdgShellState::new::<Self>(&dh);
        let xdg_foreign_state = smithay::wayland::xdg_foreign::XdgForeignState::new::<Self>(&dh);
        let layer_shell_state = WlrLayerShellState::new::<Self>(&dh);
        let decorations =
            smithay::wayland::shell::xdg::decoration::XdgDecorationState::new::<Self>(&dh);
        let shm_state = ShmState::new::<Self>(&dh, vec![]);
        smithay::wayland::cursor_shape::CursorShapeManagerState::new::<Self>(&dh);
        let fractional_scale =
            smithay::wayland::fractional_scale::FractionalScaleManagerState::new::<Self>(&dh);
        let viewporter = ViewporterState::new::<Self>(&dh);
        let output_manager_state = OutputManagerState::new_with_xdg_output::<Self>(&dh);
        let mut seat_state = SeatState::new();
        let data_device_state = DataDeviceState::new::<Self>(&dh);
        let primary_selection_state = PrimarySelectionState::new::<Self>(&dh);
        let popups = PopupManager::default();

        // A seat is a group of keyboards, pointer and touch devices.
        // A seat typically has a pointer and maintains a keyboard focus and a pointer focus.
        let mut seat: Seat<Self> = seat_state.new_wl_seat(&dh, seat_name);

        let keyboard = match crate::keyboard::Keyboard::load() {
            Ok(keyboard) => keyboard,
            Err(error) => {
                eprintln!("Keyboard settings could not be loaded: {error}");
                crate::keyboard::Keyboard::default()
            }
        };
        let keyboard_options = keyboard.caps_lock.xkb_options();

        // Notify clients that we have a keyboard, for the sake of the example we assume that keyboard is always present.
        // You may want to track keyboard hot-plug in real compositor.
        seat.add_keyboard(
            smithay::input::keyboard::XkbConfig {
                layout: "us,ru",
                options: keyboard_options,
                ..Default::default()
            },
            keyboard.delay,
            keyboard.rate,
        )
        .map_err(|e|format!("Cannot initialize the US/RU keyboard map: {e:?}. Install xkb-data or xkeyboard-config."))?;

        // Notify clients that we have a pointer (mouse)
        // Here we assume that there is always pointer plugged in
        seat.add_pointer();

        // A space represents a two-dimensional plane. Windows and Outputs can be mapped onto it.
        //
        // Windows get a position and stacking order through mapping.
        // Outputs become views of a part of the Space and can be rendered via Space::render_output.
        let space = Space::default();

        let socket_name = Self::init_wayland_listener(display, event_loop);

        let mut state = Self {
            capture: crate::screencopy::Capture::new(&dh),
            lock: None,
            dock_tooltip_rows: 0,
            dock_bounds: None,
            dock_reserve: 108,
            passive_overlay: false,
            flat_overlay: false,
            overlay: None,
            saved: Default::default(),
            hidden: Default::default(),
            hidden_order: Vec::new(),
            minimized: Default::default(),
            maximized: Default::default(),
            fullscreen_restore: Default::default(),
            alt_tab_cycle: Vec::new(),
            alt_tab_index: 0,
            desktop_hidden: false,
            current_workspace: 0,
            workspace_windows: HashMap::new(),
            overview: false,
            overview_restore: HashMap::new(),
            overview_focus: None,
            swallowed: HashSet::new(),
            shell_pid: 0,
            restoring: HashMap::new(),
            shell: None,
            dock_surface: None,
            menubar_surface: None,
            panel_menu: false,
            modal_parents: HashMap::new(),
            teleport_ids: HashMap::new(),
            teleport_next: 1,
            teleport_epoch: Default::default(),
            teleport_pending: None,
            start_time,
            display_handle: dh.clone(),

            space,
            viewer: None,
            pending_frame: true,
            cursor_hidden: false,
            client_cursor: Default::default(),
            #[cfg(all(target_os = "linux", feature = "drm"))]
            screens: Default::default(),
            #[cfg(all(target_os = "linux", feature = "drm"))]
            native_buffers: None,
            stopped: false,
            presented: 0,
            force_redraw: true,
            power_hz: crate::MAX_HZ as u32,
            native_login: seat_name != "winit" && crate::lock::available(),
            #[cfg(target_os = "linux")]
            xwayland: None,
            xwm: None,
            xwayland_shell: smithay::wayland::xwayland_shell::XWaylandShellState::new::<Self>(&dh),
            xwm_loop: None,
            #[cfg(target_os = "linux")]
            xserver: None,
            xwm_failed: false,
            socket_name,

            compositor_state,
            keyboard,
            chrome: Default::default(),
            _decorations: decorations,
            xdg_shell_state,
            xdg_foreign_state,
            layer_shell_state,
            shm_state,
            _viewporter: viewporter,
            _fractional_scale: fractional_scale,
            output_manager_state,
            output_files: HashMap::new(),
            seat_state,
            data_device_state,
            primary_selection_state,
            clipboard: Default::default(),
            layers: Default::default(),
            popups,
            seat,
        };
        // Apply the persisted group before main.rs starts the Vetrune shell, so
        // its first keymap and the first ordinary client see the same layout.
        state.restore_layout();
        Ok(state)
    }

    fn init_wayland_listener(
        display: Display<Smallvil>,
        event_loop: &mut EventLoop<CalloopData>,
    ) -> OsString {
        // Creates a new listening socket, automatically choosing the next available `wayland` socket name.
        let listening_socket = ListeningSocketSource::new_auto().unwrap();

        // Get the name of the listening socket.
        // Clients will connect to this socket.
        let socket_name = listening_socket.socket_name().to_os_string();

        let loop_handle = event_loop.handle();

        loop_handle
            .insert_source(listening_socket, move |client_stream, _, state| {
                let can_capture = crate::screencopy::can_capture_peer(&client_stream);
                state
                    .display_handle
                    .insert_client(
                        client_stream,
                        Arc::new(ClientState {
                            can_capture,
                            ..Default::default()
                        }),
                    )
                    .unwrap();
            })
            .expect("Failed to init the wayland event source.");

        // You also need to add the display itself to the event loop, so that client events will be processed by wayland-server.
        loop_handle
            .insert_source(
                Generic::new(display, Interest::READ, Mode::Level),
                |_, display, state| {
                    // Safety: we don't drop the display
                    unsafe {
                        display
                            .get_mut()
                            .dispatch_clients(&mut state.state)
                            .unwrap();
                    }
                    Ok(PostAction::Continue)
                },
            )
            .unwrap();

        socket_name
    }

    // A notification banner must not intercept input outside its bounds.
    pub fn overlay_at(&self, pos: Point<f64, Logical>) -> bool {
        self.overlay.is_some_and(|rect| {
            let pos = pos.to_physical(self.primary_scale());
            !self.passive_overlay
                || (pos.x >= rect.loc.x as f64
                    && pos.x < (rect.loc.x + rect.size.w) as f64
                    && pos.y >= rect.loc.y as f64
                    && pos.y < (rect.loc.y + rect.size.h) as f64)
        })
    }

    pub(crate) fn dock_hit(&self, pos: Point<f64, Logical>) -> bool {
        self.dock_bounds.is_some_and(|r| {
            if self.dock_reserve == 0 {
                return r.contains(pos.to_i32_floor());
            }
            let x = pos.x as i32 - r.loc.x;
            let y = pos.y as i32 - r.loc.y;
            let dx = self.points(48);
            x >= -dx && x < r.size.w + dx && y >= -self.points(36)
        })
    }

    fn output_file(pid: u32) -> Option<PathBuf> {
        if pid == 0 {
            return None;
        }
        let socket = PathBuf::from(std::env::var_os("VETRUNE_SOCKET")?);
        Some(socket.parent()?.join(format!("vetrune-output-{pid}")))
    }

    pub(crate) fn client_pid(&self, surface: &WlSurface) -> Option<u32> {
        let client = self.display_handle.get_client(surface.id()).ok()?;
        let credentials = client.get_credentials(&self.display_handle).ok()?;
        (credentials.pid > 0).then_some(credentials.pid as u32)
    }

    fn window_pid(&self, window: &Window) -> Option<u32> {
        self.client_pid(window.toplevel()?.wl_surface())
    }

    fn replace_output_file(pid: u32, size: (i32, i32, u32)) -> std::io::Result<()> {
        let Some(path) = Self::output_file(pid) else {
            return Ok(());
        };
        crate::preferences::replace_file(
            &path,
            format!("{}x{}@{}\n", size.0, size.1, size.2).as_bytes(),
        )
    }

    fn remove_output_file(&mut self, pid: u32) {
        if self.output_files.remove(&pid).is_none() {
            return;
        }
        if let Some(path) = Self::output_file(pid) {
            match fs::remove_file(path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => eprintln!("Vetrune: cannot remove output file for {pid}: {error}"),
            }
        }
    }

    fn refresh_output_file_for_pid(&mut self, pid: u32, excluded: Option<&WlSurface>) {
        let mut best: Option<(i64, Rectangle<i32, Logical>)> = None;
        for window in self.space.elements() {
            let Some(top) = window.toplevel() else {
                continue;
            };
            if excluded.is_some_and(|surface| top.wl_surface() == surface)
                || (!self.is_visible_window(window) && !self.is_shell_window(window))
                || self.window_pid(window) != Some(pid)
            {
                continue;
            }
            let Some(geometry) = self.space.element_geometry(window) else {
                continue;
            };
            let output = self.screen_for(geometry);
            let overlap = output
                .intersection(geometry)
                .map(|rect| i64::from(rect.size.w.max(0)) * i64::from(rect.size.h.max(0)))
                .unwrap_or(0);
            if best.as_ref().is_none_or(|(current, _)| overlap > *current) {
                best = Some((overlap, output));
            }
        }

        let Some((_, output)) = best else {
            self.remove_output_file(pid);
            return;
        };
        let Some(display) = self
            .space
            .outputs()
            .find(|o| self.space.output_geometry(o) == Some(output))
        else {
            return;
        };
        let Some(mode) = display.current_mode() else {
            return;
        };
        let size = (
            mode.size.w,
            mode.size.h,
            (display.current_scale().fractional_scale() * 120.).round() as u32,
        );
        if self.output_files.get(&pid) == Some(&size) {
            return;
        }
        match Self::replace_output_file(pid, size) {
            Ok(()) => {
                self.output_files.insert(pid, size);
            }
            Err(error) => eprintln!("Vetrune: cannot publish output for {pid}: {error}"),
        }
    }

    pub(crate) fn refresh_output_file_for_window(&mut self, window: &Window) {
        self.prefer_window(window);
        if let Some(pid) = self.window_pid(window) {
            self.refresh_output_file_for_pid(pid, None);
        }
    }

    pub(crate) fn refresh_output_files(&mut self) {
        let pids: HashSet<u32> = self
            .space
            .elements()
            .filter(|window| self.is_visible_window(window) || self.is_shell_window(window))
            .filter_map(|window| self.window_pid(window))
            .collect();
        for pid in &pids {
            self.refresh_output_file_for_pid(*pid, None);
        }
        let stale: Vec<u32> = self
            .output_files
            .keys()
            .copied()
            .filter(|pid| !pids.contains(pid))
            .collect();
        for pid in stale {
            self.remove_output_file(pid);
        }
    }

    pub(crate) fn clear_output_files(&mut self) {
        let pids: Vec<u32> = self.output_files.keys().copied().collect();
        for pid in pids {
            self.remove_output_file(pid);
        }
    }

    pub(crate) fn forget_output_file_for_surface(&mut self, surface: &WlSurface) {
        if let Some(pid) = self.client_pid(surface) {
            self.refresh_output_file_for_pid(pid, Some(surface));
        }
    }

    // Use the same order for input, GLES and exported Vulkan/Metal layers.
    // Auto-hide floats over ordinary windows without changing keyboard focus
    // or raising the shell above a fullscreen client on the primary output.
    pub(crate) fn stacked_windows(&self) -> impl DoubleEndedIterator<Item = &Window> {
        let floating = if self.dock_reserve == 0 && self.dock_surface.is_some() {
            let primary = self.primary_rect();
            let fullscreen = self.space.elements().any(|w| {
                !self.is_shell_window(w)
                    && self.is_visible_window(w)
                    && crate::control::is_fullscreen_window(w)
                    && self
                        .space
                        .element_geometry(w)
                        .is_some_and(|r| r.overlaps(primary))
            });
            if fullscreen {
                None
            } else {
                self.space.elements().find(|w| self.is_dock_window(w))
            }
        } else {
            None
        };
        self.space
            .elements()
            .filter(move |w| Some(*w) != floating)
            .chain(floating)
    }

    /// Exclude windows parked by inactive workspaces and transparent Dock margins.
    pub(crate) fn visible_element_under(
        &self,
        pos: Point<f64, Logical>,
    ) -> Option<(&Window, Point<i32, Logical>)> {
        self.stacked_windows().rev().find_map(|window| {
            if self.is_dock_window(window) && !self.dock_hit(pos) {
                return None;
            }
            if !self.is_shell_window(window) && !self.is_visible_window(window) {
                return None;
            }
            let location = self.space.element_location(window)? - window.geometry().loc;
            window
                .surface_under(pos - location.to_f64(), WindowSurfaceType::ALL)
                .map(|_| (window, location))
        })
    }

    pub fn surface_under(
        &self,
        pos: Point<f64, Logical>,
    ) -> Option<(WlSurface, Point<f64, Logical>)> {
        if let Some(surface) = self.layers.under(self, pos) {
            return Some(surface);
        }
        if self.panel_menu {
            return self.menubar_surface.clone().map(|s| (s, (0., 0.).into()));
        }
        if self.overlay_at(pos) {
            return self.shell.clone().map(|s| (s, (0., 0.).into()));
        }
        if self.caption_hit(pos).is_some() {
            return None;
        }
        self.visible_element_under(pos)
            .and_then(|(window, location)| {
                // A transparent margin accommodates the icon wave and tooltips.
                // Forward pointer events outside the actual shelf to the desktop.
                if self.is_menubar_window(window) && pos.y >= self.points(32) as f64 {
                    return self.shell.clone().map(|s| (s, (0., 0.).into()));
                }
                if self.modal_blocks(window) {
                    return None;
                }
                window
                    .surface_under(pos - location.to_f64(), WindowSurfaceType::ALL)
                    .map(|(s, p)| (s, (p + location).to_f64()))
            })
    }
}

#[derive(Default)]
pub struct ClientState {
    pub(crate) can_capture: bool,
    pub compositor_state: CompositorClientState,
}

impl ClientData for ClientState {
    fn initialized(&self, _client_id: ClientId) {}
    fn disconnected(&self, _client_id: ClientId, _reason: DisconnectReason) {}
}
