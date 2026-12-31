use crate::Smallvil;
use smithay::reexports::wayland_server::Resource;
use smithay::reexports::{calloop::channel, wayland_protocols::xdg::shell::server::xdg_toplevel};
use smithay::{
    desktop::Window,
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{IsAlive, Logical, Point, Rectangle, SERIAL_COUNTER},
    wayland::{compositor::with_states, seat::WaylandFocus, shell::xdg::XdgToplevelSurfaceData},
};
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    io::{BufRead, BufReader, Read, Write},
    os::unix::net::{UnixListener, UnixStream},
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc, Arc,
    },
    time::Duration,
};

/// The compositor is the only writer. The authenticated control listener must
/// be able to revoke a stream even while a GPU readback is outstanding.
#[derive(Clone, Default)]
pub(crate) struct TeleportEpoch(Arc<AtomicU64>);

impl TeleportEpoch {
    pub(crate) fn set_locked(&self, locked: bool) {
        // Odd generations are locked. Unlocking never revives a previous stream.
        if (self.0.load(Ordering::Relaxed) & 1 != 0) != locked {
            self.0.fetch_add(1, Ordering::Release);
        }
    }

    fn response(&self) -> String {
        let generation = self.0.load(Ordering::Acquire);
        if generation & 1 != 0 {
            return "closed".into();
        }
        let epoch = format!("{}-{generation}", std::process::id());
        serde_json::json!({"epoch": epoch}).to_string()
    }
}

pub struct TeleportRequest {
    pub(crate) id: String,
    pub(crate) last_revision: Option<u64>,
    pub(crate) reply: mpsc::Sender<crate::export::TeleportCapture>,
}

// Send the original readback on the control thread. The render thread never
// serializes pixels or waits for a socket. A zero revision means unchanged.
fn write_capture(
    stream: &mut UnixStream,
    capture: crate::export::TeleportCapture,
) -> std::io::Result<()> {
    use crate::export::TeleportCapture::*;
    match capture {
        Closed => Ok(()),
        Same => stream.write_all(&0u64.to_be_bytes()),
        Frame(frame) => {
            stream.write_all(&frame.revision.to_be_bytes())?;
            stream.write_all(&frame.width.to_be_bytes())?;
            stream.write_all(&frame.height.to_be_bytes())?;
            stream.write_all(&frame.rgba)
        }
    }
}

/// The compositor control socket is also used by non-sensitive window
/// management commands. Teleport is different: it returns application pixels,
/// so only the Vetrune `desktop` client from the same login UID may use it.
/// Checking `/proc/<pid>/exe` rather than a path supplied by the client keeps
/// this valid for both `/usr/lib/vetrune/bin/desktop` and debug copies such as
/// `/tmp/desktop` without allowing an arbitrary socket client.
fn teleport_peer_allowed(stream: &UnixStream) -> bool {
    #[cfg(target_os = "linux")]
    {
        use std::{
            fs,
            os::{fd::AsRawFd, unix::fs::MetadataExt},
            path::{Path, PathBuf},
        };
        let mut cred = libc::ucred {
            pid: 0,
            uid: 0,
            gid: 0,
        };
        let mut length = std::mem::size_of_val(&cred) as libc::socklen_t;
        let ok = unsafe {
            libc::getsockopt(
                stream.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                (&mut cred as *mut libc::ucred).cast(),
                &mut length,
            )
        } == 0;
        if !ok || cred.uid != unsafe { libc::geteuid() } || cred.pid <= 0 {
            return false;
        }
        let peer_exe = PathBuf::from(format!("/proc/{}/exe", cred.pid));
        let Ok(peer_meta) = fs::metadata(&peer_exe) else {
            return false;
        };
        let Some(compositor_exe) = fs::read_link("/proc/self/exe").ok() else {
            return false;
        };
        let Some(bin_dir) = compositor_exe.parent() else {
            return false;
        };
        let mut desktop_paths = vec![bin_dir.join("desktop")];
        // The workspace keeps the compositor in `compositor/target/*`, while
        // the desktop binary is in the workspace-level `target/*` directory.
        // Keep this explicit rather than accepting every file named desktop.
        if bin_dir
            .file_name()
            .is_some_and(|name| name == "debug" || name == "release")
            && bin_dir
                .parent()
                .and_then(Path::file_name)
                .is_some_and(|name| name == "target")
            && bin_dir
                .parent()
                .and_then(Path::parent)
                .and_then(Path::file_name)
                .is_some_and(|name| name == "compositor")
        {
            if let Some(root) = bin_dir
                .parent()
                .and_then(Path::parent)
                .and_then(Path::parent)
            {
                desktop_paths.push(
                    root.join("target")
                        .join(bin_dir.file_name().expect("checked above"))
                        .join("desktop"),
                );
            }
        }
        desktop_paths.into_iter().any(|path| {
            fs::metadata(path)
                .is_ok_and(|meta| meta.dev() == peer_meta.dev() && meta.ino() == peer_meta.ino())
        })
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = stream;
        false
    }
}

pub(crate) fn is_fullscreen(top: &smithay::wayland::shell::xdg::ToplevelSurface) -> bool {
    top.current_state()
        .states
        .contains(xdg_toplevel::State::Fullscreen)
}

/// Return the surface used by the seat for either a native Wayland or an X11
/// window.  X11 windows intentionally have no xdg toplevel, and their
/// associated wl_surface is only available after XWayland has associated it.
pub(crate) fn window_surface(window: &Window) -> Option<WlSurface> {
    window.wl_surface().map(|surface| surface.into_owned())
}

pub(crate) fn is_override_redirect(window: &Window) -> bool {
    window
        .x11_surface()
        .is_some_and(|surface| surface.is_override_redirect())
}

/// Windows with this property are compositor-managed application windows.
/// Override-redirect surfaces are handled as transient X11 surfaces by the
/// XWM and must never enter the normal focus/list/decorations paths.
pub(crate) fn is_managed_window(window: &Window) -> bool {
    window.alive() && !is_override_redirect(window)
}

pub(crate) fn is_fullscreen_window(window: &Window) -> bool {
    window.toplevel().is_some_and(is_fullscreen)
        || window
            .x11_surface()
            .is_some_and(|surface| surface.is_fullscreen())
}

pub(crate) fn is_maximized_window(window: &Window) -> bool {
    window.toplevel().is_some_and(|top| {
        top.current_state()
            .states
            .contains(xdg_toplevel::State::Maximized)
    }) || window
        .x11_surface()
        .is_some_and(|surface| surface.is_maximized())
}

pub(crate) fn is_minimized_window(window: &Window) -> bool {
    window
        .x11_surface()
        .is_some_and(|surface| surface.is_minimized())
}

/// Configure the client-side geometry when possible.  For X11 this must be an
/// explicit X11 configure: mapping an element in `Space` only changes the
/// compositor's location and leaves the X11 client at its old root position.
pub(crate) fn configure_window(window: &Window, geometry: Rectangle<i32, Logical>) {
    if let Some(surface) = window.x11_surface() {
        let _ = surface.configure(geometry);
    } else if let Some(top) = window.toplevel() {
        top.with_pending_state(|state| state.size = Some(geometry.size));
        top.send_pending_configure();
    }
}

pub(crate) fn send_window_configure(window: &Window) {
    if let Some(surface) = window.x11_surface() {
        let _ = surface.configure(Option::<Rectangle<i32, Logical>>::None);
    } else if let Some(top) = window.toplevel() {
        top.send_pending_configure();
    }
}

pub(crate) fn x11_title_and_class(window: &Window) -> Option<(String, String)> {
    let surface = window.x11_surface()?;
    let title = surface.title();
    let class = surface.class();
    Some((
        class,
        if title.is_empty() {
            surface.instance()
        } else {
            title
        },
    ))
}

pub(crate) fn window_title(window: &Window) -> String {
    window
        .toplevel()
        .and_then(|top| {
            with_states(top.wl_surface(), |states| {
                let data = states.data_map.get::<XdgToplevelSurfaceData>()?;
                let attrs = data.lock().ok()?;
                attrs.title.clone()
            })
        })
        .or_else(|| x11_title_and_class(window).map(|(_, title)| title))
        .filter(|title| !title.is_empty())
        .unwrap_or_else(|| "Untitled window".into())
}

pub(crate) fn window_app_id(window: &Window) -> Option<String> {
    window
        .toplevel()
        .and_then(|top| {
            with_states(top.wl_surface(), |states| {
                let data = states.data_map.get::<XdgToplevelSurfaceData>()?;
                let attrs = data.lock().ok()?;
                attrs.app_id.clone()
            })
        })
        .or_else(|| x11_title_and_class(window).map(|(class, _)| class))
}

pub enum Request {
    Capture(String, mpsc::Sender<crate::export::TeleportCapture>),
    Command(String, mpsc::Sender<String>),
    Subscribe(UnixStream),
    Viewer(Option<crate::bridge::Sink>),
}

pub fn listen(tx: channel::Sender<Request>, epoch: TeleportEpoch) -> std::io::Result<()> {
    let listener = UnixListener::bind(std::env::var_os("VETRUNE_SOCKET").unwrap())?;
    // A slow render or a large pixel transfer must not block lock requests,
    // epoch checks or unrelated desktop commands. Bound both work and memory.
    let (capture_tx, captures) = mpsc::sync_channel::<(String, UnixStream)>(1);
    let render = tx.clone();
    std::thread::spawn(move || {
        for (line, mut stream) in captures {
            if matches!(line.trim(), "teleport-list" | "teleport-outputs") {
                let (reply, answer) = mpsc::channel();
                if render.send(Request::Command(line, reply)).is_err() {
                    break;
                }
                let list = match answer.recv_timeout(Duration::from_secs(4)) {
                    Ok(list) => list,
                    Err(mpsc::RecvTimeoutError::Timeout) => "busy".into(),
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                };
                let _ = stream.write_all(list.as_bytes());
                continue;
            }
            let (reply, answer) = mpsc::channel();
            if render.send(Request::Capture(line, reply)).is_err() {
                break;
            }
            match answer.recv_timeout(Duration::from_secs(8)) {
                Ok(capture) => {
                    stream.set_write_timeout(Some(Duration::from_secs(3))).ok();
                    if let Err(err) = write_capture(&mut stream, capture) {
                        eprintln!("Teleport frame transfer failed: {err}");
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    eprintln!("Teleport frame timed out in compositor");
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {}
            }
        }
    });
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let timeout = Duration::from_millis(500);
            stream.set_read_timeout(Some(timeout)).ok();
            stream.set_write_timeout(Some(timeout)).ok();
            let mut line = String::new();
            if BufReader::new((&stream).take(16385))
                .read_line(&mut line)
                .is_err()
                || line.len() > 16384
                || line.is_empty()
            {
                continue;
            }
            if line.trim() == "subscribe" {
                if stream.set_nonblocking(true).is_ok()
                    && tx.send(Request::Subscribe(stream)).is_err()
                {
                    break;
                }
                continue;
            }
            if line.trim_start().starts_with("teleport-") && !teleport_peer_allowed(&stream) {
                // Do not disclose whether a compositor has windows or expose
                // an error oracle to arbitrary users of the socket.
                continue;
            }
            if line.trim() == "teleport-epoch" {
                let _ = stream.write_all(epoch.response().as_bytes());
                continue;
            }
            if line.trim_start().starts_with("teleport-frame")
                || matches!(line.trim(), "teleport-list" | "teleport-outputs")
            {
                match capture_tx.try_send((line, stream)) {
                    Ok(()) => {}
                    Err(mpsc::TrySendError::Full((line, mut stream)))
                        if matches!(line.trim(), "teleport-list" | "teleport-outputs") =>
                    {
                        let _ = stream.write_all(b"busy");
                    }
                    Err(_) => eprintln!("Teleport capture worker unavailable"),
                }
                continue;
            }
            let (reply, answer) = mpsc::channel::<String>();
            let timeout = if line.starts_with("displays ") || line.starts_with("teleport-") {
                Duration::from_secs(4)
            } else {
                timeout
            };
            if tx.send(Request::Command(line, reply)).is_err() {
                break;
            }
            if let Ok(s) = answer.recv_timeout(timeout) {
                let _ = stream.write_all(s.as_bytes());
            }
        }
    });
    Ok(())
}
/// Never block the compositor on a reader. A lagging reader reconnects
/// and immediately receives a complete fresh snapshot.
#[derive(Default)]
pub struct Subscribers {
    last: String,
    streams: Vec<UnixStream>,
}

impl Subscribers {
    fn send(stream: &mut UnixStream, snapshot: &str) -> bool {
        stream
            .write_all(&(snapshot.len() as u32).to_be_bytes())
            .is_ok()
            && stream.write_all(snapshot.as_bytes()).is_ok()
    }

    pub fn subscribe(&mut self, mut stream: UnixStream, state: &mut Smallvil) {
        let snapshot = state.control("snapshot");
        if Self::send(&mut stream, &snapshot) {
            self.streams.push(stream);
        }
    }

    pub fn publish(&mut self, state: &mut Smallvil) {
        if self.streams.is_empty() {
            return;
        }
        let snapshot = state.control("snapshot");
        if self.last != snapshot {
            self.streams.retain_mut(|s| Self::send(s, &snapshot));
            self.last = snapshot;
        }
    }
}

fn id(w: &Window) -> String {
    let mut h = DefaultHasher::new();
    w.hash(&mut h);
    h.finish().to_string()
}

fn rectangle_distance(a: Rectangle<i32, Logical>, b: Rectangle<i32, Logical>) -> f64 {
    let ar = a.loc.x.saturating_add(a.size.w);
    let ab = a.loc.y.saturating_add(a.size.h);
    let br = b.loc.x.saturating_add(b.size.w);
    let bb = b.loc.y.saturating_add(b.size.h);
    let dx = if ar < b.loc.x {
        b.loc.x - ar
    } else if br < a.loc.x {
        a.loc.x - br
    } else {
        0
    } as f64;
    let dy = if ab < b.loc.y {
        b.loc.y - ab
    } else if bb < a.loc.y {
        a.loc.y - bb
    } else {
        0
    } as f64;
    dx.hypot(dy)
}

impl Smallvil {
    fn teleport_candidate(&self, window: &Window) -> bool {
        let app = window_app_id(window).unwrap_or_default();
        let app_lower = app.to_ascii_lowercase();
        is_managed_window(window)
            && self.is_visible_window(window)
            && !self.is_shell_window(window)
            && !self.is_dock_window(window)
            && !self.is_menubar_window(window)
            // Teleport is intentionally Wayland-only. XWayland frames are
            // excluded until their explicit-sync path is independently
            // authorized and tested.
            && window.toplevel().is_some()
            && !app_lower.starts_with("vetrune-share")
            && !app_lower.starts_with("vetrune-teleport")
            && !app_lower.contains("polkit")
            && !matches!(
                app_lower.as_str(),
                "vetrune-greeter"
                    | "vetrune-lock"
                    | "vetrune-portal"
                    | "vetrune-portal-modal"
                    | "vetrune-install"
                    | "vetrune-setup"
            )
    }

    fn teleport_id(&mut self, window: &Window) -> String {
        if let Some(id) = self.teleport_ids.get(window) {
            return id.clone();
        }
        let id = format!("tw{:x}", self.teleport_next);
        self.teleport_next = self.teleport_next.saturating_add(1).max(1);
        self.teleport_ids.insert(window.clone(), id.clone());
        id
    }

    pub(crate) fn teleport_list(&mut self) -> String {
        let mut items = Vec::new();
        let windows: Vec<_> = self.space.elements().cloned().collect();
        for window in windows {
            if !self.teleport_candidate(&window) {
                continue;
            }
            let id = self.teleport_id(&window);
            items.push(serde_json::json!({
                "id": id,
                "title": window_title(&window),
                "app": window_app_id(&window).unwrap_or_default(),
            }));
        }
        serde_json::to_string(&items).unwrap_or_else(|_| "[]".into())
    }

    // Never reuse an output's ordinal after hotplug. A different connector,
    // geometry or Smithay output instance invalidates the original invitation.
    fn share_outputs(
        &self,
    ) -> impl Iterator<Item = (String, String, Rectangle<i32, Logical>)> + '_ {
        self.space.outputs().filter_map(|output| {
            let geometry = self.space.output_geometry(output)?;
            let name = output.name();
            let mut hash = DefaultHasher::new();
            output.hash(&mut hash);
            name.hash(&mut hash);
            (
                geometry.loc.x,
                geometry.loc.y,
                geometry.size.w,
                geometry.size.h,
            )
                .hash(&mut hash);
            Some((format!("screen-{:016x}", hash.finish()), name, geometry))
        })
    }

    pub(crate) fn teleport_outputs(&self) -> String {
        let items: Vec<_> = self
            .share_outputs()
            .map(|(id, name, area)| {
                serde_json::json!({"id": id, "title": name,
                "app": format!("{} × {}", area.size.w, area.size.h)})
            })
            .collect();
        serde_json::to_string(&items).unwrap_or_else(|_| "[]".into())
    }

    pub(crate) fn teleport_output(&self, id: &str) -> Option<Rectangle<i32, Logical>> {
        self.share_outputs()
            .find(|(key, _, _)| key == id)
            .map(|(_, _, rect)| rect)
    }

    pub(crate) fn teleport_window(&self, id: &str) -> Option<Window> {
        self.teleport_ids.iter().find_map(|(window, candidate)| {
            (candidate == id && self.teleport_candidate(window)).then(|| window.clone())
        })
    }

    pub(crate) fn teleport_request(
        &mut self,
        line: &str,
        reply: mpsc::Sender<crate::export::TeleportCapture>,
    ) -> Result<(), &'static str> {
        if self.lock.is_some() {
            return Err("closed");
        }
        let args: Vec<_> = line.split_whitespace().collect();
        if !(args.len() == 2 || args.len() == 3) || args[0] != "teleport-frame" {
            return Err("invalid");
        }
        let Some(id) = args
            .get(1)
            .copied()
            .filter(|id| id.len() <= 128 && id.is_ascii())
        else {
            return Err("invalid");
        };
        let last_revision = args
            .get(2)
            .map(|value| value.parse().map_err(|_| "invalid"))
            .transpose()?;
        if self.teleport_window(id).is_none() && self.teleport_output(id).is_none() {
            return Err("closed");
        }
        if self.teleport_pending.is_some() {
            return Err("busy");
        }
        self.teleport_pending = Some(TeleportRequest {
            id: id.to_owned(),
            last_revision,
            reply,
        });
        self.pending_frame = true;
        Ok(())
    }

    pub(crate) fn take_teleport_request(&mut self) -> Option<TeleportRequest> {
        self.teleport_pending.take()
    }

    pub(crate) fn cancel_teleport(&mut self) {
        self.teleport_pending.take();
    }

    pub(crate) fn is_dock_window(&self, window: &Window) -> bool {
        self.dock_surface.as_ref().is_some_and(|dock| {
            window
                .toplevel()
                .is_some_and(|top| top.wl_surface() == dock)
        })
    }

    pub(crate) fn is_menubar_window(&self, window: &Window) -> bool {
        self.menubar_surface.as_ref().is_some_and(|panel| {
            window
                .toplevel()
                .is_some_and(|top| top.wl_surface() == panel)
        })
    }

    pub(crate) fn is_shell_window(&self, window: &Window) -> bool {
        window.toplevel().is_some_and(|top| {
            let surface = top.wl_surface();
            self.shell
                .as_ref()
                .is_some_and(|root| root.id().same_client_as(&surface.id()))
        })
    }

    // Remapping an element raises it. Keep the dock above the wallpaper
    // but below all clients, including existing maximized/fullscreen windows.
    pub(crate) fn position_dock(&mut self, window: &Window) {
        let size = window.geometry().size;
        if size.is_empty() {
            return;
        }
        let primary = self.primary_rect();
        let origin = (
            primary.loc.x + (primary.size.w - size.w).max(0) / 2,
            primary.loc.y + (primary.size.h - size.h).max(0),
        )
            .into();
        if self.space.element_location(window) == Some(origin) {
            return;
        }
        let above: Vec<_> = self
            .space
            .elements()
            .filter(|w| !self.is_shell_window(w))
            .cloned()
            .collect();
        self.space.map_element(window.clone(), origin, false);
        for other in above {
            self.space.raise_element(&other, false);
        }
    }

    pub(crate) fn is_hidden_location(&self, window: &Window) -> bool {
        self.space
            .element_location(window)
            .is_some_and(|location| (location.x, location.y) == (-20000, -20000))
    }

    fn ensure_workspace_assignments(&mut self) {
        let windows: Vec<Window> = self
            .space
            .elements()
            .filter(|window| is_managed_window(window) && !self.is_shell_window(window))
            .cloned()
            .collect();
        for window in windows {
            self.workspace_windows
                .entry(window)
                .or_insert(self.current_workspace);
        }
        self.workspace_windows.retain(|window, _| window.alive());
    }

    pub(crate) fn workspace_of(&self, window: &Window) -> u8 {
        self.workspace_windows
            .get(window)
            .copied()
            .unwrap_or(self.current_workspace)
    }

    pub(crate) fn switch_workspace(&mut self, delta: i8) {
        if self.overview {
            self.overview_focus = None;
            self.exit_overview();
        }
        if self.desktop_hidden {
            self.toggle_desktop();
        }
        self.ensure_workspace_assignments();
        let next = (i16::from(self.current_workspace) + i16::from(delta)).rem_euclid(4);
        self.current_workspace = next as u8;
        self.pending_frame = true;
        self.focus_next_visible(None);
        self.refresh_output_files();
    }

    pub(crate) fn set_workspace(&mut self, workspace: u8) {
        let target = workspace.min(3);
        let delta = (i16::from(target) - i16::from(self.current_workspace)) as i8;
        if delta != 0 {
            self.switch_workspace(delta);
        }
    }

    pub(crate) fn move_active_to_workspace(&mut self, workspace: u8) {
        if self.overview {
            self.exit_overview();
        }
        self.ensure_workspace_assignments();
        let Some(window) = self.active_window() else {
            return;
        };
        let target = workspace.min(3);
        self.workspace_windows.insert(window, target);
        self.pending_frame = true;
        self.focus_next_visible(None);
        self.refresh_output_files();
    }

    pub(crate) fn toggle_overview(&mut self) {
        if self.overview {
            self.exit_overview();
            return;
        }
        self.ensure_workspace_assignments();
        let windows: Vec<Window> = self
            .space
            .elements()
            .filter(|window| {
                is_managed_window(window)
                    && !self.is_shell_window(window)
                    && self.workspace_of(window) == self.current_workspace
                    && self.is_visible_window(window)
            })
            .cloned()
            .collect();
        if windows.is_empty() {
            return;
        }
        self.overview_focus = self.active_window();
        for window in &windows {
            if let Some(rect) = self.space.element_geometry(window) {
                self.overview_restore.insert(window.clone(), rect);
            }
        }
        let area = self.available_on(self.primary_rect());
        let columns = (windows.len() as f64).sqrt().ceil().max(1.) as i32;
        let rows = ((windows.len() as i32 + columns - 1) / columns).max(1);
        let cell_w = (area.size.w / columns).max(1);
        let cell_h = (area.size.h / rows).max(1);
        for (index, window) in windows.iter().enumerate() {
            let index = index as i32;
            let target: Point<i32, Logical> = (
                area.loc.x + (index % columns) * cell_w,
                area.loc.y + (index / columns) * cell_h,
            )
                .into();
            let margin = self.points(16).max(8);
            let header = crate::decoration::height(window);
            let target = Rectangle::new(
                (target.x + margin, target.y + margin + header).into(),
                (
                    (cell_w - margin * 2).max(1),
                    (cell_h - margin * 2 - header).max(1),
                )
                    .into(),
            );
            configure_window(window, target);
            self.space.map_element(window.clone(), target.loc, true);
        }
        self.overview = true;
        self.pending_frame = true;
    }

    pub(crate) fn exit_overview(&mut self) {
        let restore = std::mem::take(&mut self.overview_restore);
        for (window, rect) in restore {
            if window.alive() {
                self.space.map_element(window.clone(), rect.loc, true);
                configure_window(&window, rect);
            }
        }
        let focus = self.overview_focus.take();
        self.overview = false;
        if let Some(window) = focus.filter(|window| window.alive()) {
            self.focus_window(&window);
        }
        self.pending_frame = true;
    }

    pub(crate) fn tile_active(&mut self, right: bool) {
        if self.overview {
            self.exit_overview();
        }
        let Some(window) = self.active_window() else {
            return;
        };
        if self.maximized.contains_key(&window) || is_maximized_window(&window) {
            self.restore_window(&window);
        }
        let screen = self.screen_for(
            self.space
                .element_geometry(&window)
                .unwrap_or_else(|| Rectangle::from_size(window.geometry().size)),
        );
        let area = self.available_on(screen);
        let half = (area.size.w / 2).max(1);
        let x = if right { area.loc.x + half } else { area.loc.x };
        let target = Rectangle::new(
            (x, area.loc.y + crate::decoration::height(&window)).into(),
            (
                half,
                (area.size.h - crate::decoration::height(&window)).max(1),
            )
                .into(),
        );
        self.space.map_element(window.clone(), target.loc, true);
        configure_window(&window, target);
        self.focus_window(&window);
        self.pending_frame = true;
    }

    pub(crate) fn tile_corner(&mut self, right: bool, bottom: bool) {
        if self.overview {
            self.exit_overview();
        }
        let Some(window) = self.active_window() else {
            return;
        };
        if self.maximized.contains_key(&window) || is_maximized_window(&window) {
            self.restore_window(&window);
        }
        let screen = self.screen_for(
            self.space
                .element_geometry(&window)
                .unwrap_or_else(|| Rectangle::from_size(window.geometry().size)),
        );
        let area = self.available_on(screen);
        let header = crate::decoration::height(&window);
        let half_w = (area.size.w / 2).max(1);
        let half_h = ((area.size.h - header) / 2).max(1);
        let x = if right {
            area.loc.x + half_w
        } else {
            area.loc.x
        };
        let y = area.loc.y + header + if bottom { half_h } else { 0 };
        let target = Rectangle::new((x, y).into(), (half_w, half_h).into());
        self.space.map_element(window.clone(), target.loc, true);
        configure_window(&window, target);
        self.focus_window(&window);
        self.pending_frame = true;
    }

    pub(crate) fn is_visible_window(&self, window: &Window) -> bool {
        window.alive()
            && !self.is_shell_window(window)
            && self.workspace_of(window) == self.current_workspace
            && !self.minimized.contains(window)
            && !is_minimized_window(window)
            && !self.hidden.contains_key(window)
            && !self.is_hidden_location(window)
    }

    // Use geometry, never the iteration order of Space, to identify the primary.
    pub(crate) fn primary_rect(&self) -> Rectangle<i32, Logical> {
        self.space
            .outputs()
            .filter_map(|o| self.space.output_geometry(o))
            .find(|g| (g.loc.x, g.loc.y) == (0, 0))
            .unwrap_or_else(|| Rectangle::from_size((1920, 1080).into()))
    }

    pub(crate) fn output_size(&self) -> (i32, i32) {
        let size = self.primary_rect().size;
        (size.w, size.h)
    }

    pub(crate) fn desktop_rect(&self) -> Rectangle<i32, Logical> {
        self.space
            .outputs()
            .filter_map(|o| self.space.output_geometry(o))
            .reduce(|a, b| a.merge(b))
            .unwrap_or_else(|| self.primary_rect())
    }

    // Project onto the union of monitors so a pointer cannot get lost in
    // the empty space under a shorter display.
    pub(crate) fn constrain_pointer(&self, point: Point<f64, Logical>) -> Point<f64, Logical> {
        self.space
            .outputs()
            .filter_map(|o| self.space.output_geometry(o))
            .map(|g| {
                let x = point
                    .x
                    .clamp(g.loc.x as f64, (g.loc.x + g.size.w - 1) as f64);
                let y = point
                    .y
                    .clamp(g.loc.y as f64, (g.loc.y + g.size.h - 1) as f64);
                ((point.x - x).hypot(point.y - y), Point::from((x, y)))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, p)| p)
            .unwrap_or(point)
    }

    pub(crate) fn screen_for(&self, rect: Rectangle<i32, Logical>) -> Rectangle<i32, Logical> {
        let mut best = self.primary_rect();
        let mut area = -1i64;
        for screen in self
            .space
            .outputs()
            .filter_map(|o| self.space.output_geometry(o))
        {
            if let Some(overlap) = screen.intersection(rect) {
                let pixels = i64::from(overlap.size.w.max(0)) * i64::from(overlap.size.h.max(0));
                if pixels > area {
                    best = screen;
                    area = pixels;
                }
            }
        }
        if area >= 0 {
            return best;
        }
        self.space
            .outputs()
            .filter_map(|o| self.space.output_geometry(o))
            .min_by(|a, b| {
                rectangle_distance(*a, rect)
                    .total_cmp(&rectangle_distance(*b, rect))
                    .then_with(|| (a.loc.x, a.loc.y).cmp(&(b.loc.x, b.loc.y)))
            })
            .unwrap_or(best)
    }

    pub(crate) fn pointer_screen(&self) -> Rectangle<i32, Logical> {
        let p = self
            .seat
            .get_pointer()
            .unwrap()
            .current_location()
            .to_i32_floor();
        self.screen_for(Rectangle::new(p, (1, 1).into()))
    }

    pub(crate) fn available_on(
        &self,
        mut screen: Rectangle<i32, Logical>,
    ) -> Rectangle<i32, Logical> {
        let layer_zone = self.layers.non_exclusive_zone(self, screen);
        // The built-in menubar and dock are regular shell windows on the
        // primary output. Keep their reserved strip out of client geometry.
        if screen.loc == self.primary_rect().loc {
            screen.loc.y += self.points(32);
            screen.size.h = (screen.size.h - self.points(32 + self.dock_reserve)).max(1);
        }
        // Layer-shell exclusive zones are output-local rectangles. Intersect
        // them with the shell-free physical area so a panel cannot be covered
        // by a maximized or newly placed client on any output.
        match layer_zone {
            Some(zone) => screen
                .intersection(zone)
                .unwrap_or_else(|| Rectangle::new(screen.loc, (1, 1).into())),
            None => screen,
        }
    }

    pub(crate) fn set_dock_reserve(&mut self, reserve: i32) {
        if self.dock_reserve == reserve {
            return;
        }
        self.dock_reserve = reserve;
        self.pending_frame = true;
        // Only the bottom edge moves. Preserve focus, stacking and restore geometry.
        let screen = self.primary_rect();
        let area = self.available_on(screen);
        for window in self.maximized.keys() {
            if !self.is_visible_window(window)
                || is_fullscreen_window(window)
                || !self
                    .space
                    .element_geometry(window)
                    .is_some_and(|r| self.screen_for(r) == screen)
            {
                continue;
            }
            let header = crate::decoration::height(window);
            let target = Rectangle::new(
                (area.loc.x, area.loc.y + header).into(),
                (area.size.w, (area.size.h - header).max(1)).into(),
            );
            if let Some(top) = window.toplevel() {
                top.with_pending_state(|s| {
                    s.bounds = Some(area.size);
                    s.size = Some(target.size);
                });
                top.send_configure();
            } else if let Some(x11) = window.x11_surface() {
                let _ = x11.configure(target);
            }
        }
    }

    // Space, hit testing and client configure sizes all use logical points.
    pub(crate) fn points(&self, n: i32) -> i32 {
        n
    }

    // Smithay raises a window on map, even when activate is false.
    pub(crate) fn reposition_in_stack(&mut self, window: &Window, loc: Point<i32, Logical>) {
        if self.space.element_location(window) == Some(loc) {
            return;
        }
        let above: Vec<_> = self
            .space
            .elements()
            .skip_while(|w| *w != window)
            .skip(1)
            .cloned()
            .collect();
        self.space.map_element(window.clone(), loc, false);
        for other in above {
            self.space.raise_element(&other, false);
        }
    }

    /// Recompute compositor-owned geometry. Native clients submit their own
    /// new buffers and the Dock publishes its interactive bounds separately.
    pub(crate) fn reload_scale(&mut self) -> bool {
        if !crate::display::reload() {
            #[cfg(target_os = "linux")]
            return self.reload_x11_scale();
            #[cfg(not(target_os = "linux"))]
            return false;
        }
        if self.space.outputs().any(|out| out.name() == "winit") {
            let (width, height) = self.pixel_size();
            self.resize_nested(width, height);
        }
        true
    }

    pub(crate) fn work_area(&self) -> (i32, i32) {
        let area = self.available_on(self.primary_rect());
        (area.size.w.max(1), area.size.h.max(1))
    }

    // Some clients restore a saved size even when it exceeds xdg bounds.
    // Request a smaller size just once, without fighting subsequent resizes.
    pub(crate) fn place_initial(&mut self, window: Window) {
        let (greeter, fullscreen) = if let Some(top) = window.toplevel() {
            let greeter = with_states(top.wl_surface(), |s| {
                s.data_map
                    .get::<XdgToplevelSurfaceData>()
                    .and_then(|attrs| {
                        Some(attrs.lock().ok()?.app_id.as_deref() == Some("vetrune-greeter"))
                    })
                    .unwrap_or(false)
            });
            (greeter, is_fullscreen(top))
        } else {
            (false, is_fullscreen_window(&window))
        };
        if greeter || fullscreen || !is_managed_window(&window) {
            return;
        }
        let size = window.geometry().size;
        let header = crate::decoration::height(&window);
        let Some(origin) = self.space.element_location(&window) else {
            return;
        };
        let area = self.available_on(self.screen_for(Rectangle::new(origin, (1, 1).into())));
        let fit = (
            size.w.min(area.size.w),
            size.h.min((area.size.h - header).max(1)),
        )
            .into();
        if size != fit {
            configure_window(&window, Rectangle::new(origin, fit));
        }
        let at: Point<i32, Logical> = (
            origin
                .x
                .clamp(area.loc.x, area.loc.x + (area.size.w - size.w).max(0)),
            origin.y.clamp(
                area.loc.y + header,
                area.loc.y + (area.size.h - size.h).max(header),
            ),
        )
            .into();
        if at != origin {
            if window.x11_surface().is_some() {
                configure_window(&window, Rectangle::new(at, fit));
            }
            self.space.map_element(window, at, false);
        }
    }

    pub(crate) fn clamp_location(
        &self,
        window: &Window,
        location: Point<i32, Logical>,
    ) -> Point<i32, Logical> {
        let size = window.geometry().size;
        let screen = self.screen_for(Rectangle::new(location, size));
        if is_fullscreen_window(window) {
            return screen.loc;
        }
        let area = self.available_on(screen);
        // Keep the title reachable while permitting a window to span displays.
        let desktop = self.desktop_rect();
        let min_x = desktop.loc.x;
        let max_x = (min_x + desktop.size.w - size.w.max(1)).max(min_x);
        let header = crate::decoration::height(window);
        let min_y = desktop.loc.y + header;
        let max_y = (desktop.loc.y + desktop.size.h - size.h.max(1)).max(min_y);
        let x = location.x.clamp(min_x, max_x);
        let y = location.y.clamp(min_y, max_y);
        let grip = Rectangle::new(
            (x, y - header).into(),
            (size.w.max(1), header.max(24)).into(),
        );
        if self
            .space
            .outputs()
            .filter_map(|o| self.space.output_geometry(o))
            .any(|g| {
                self.available_on(g)
                    .intersection(grip)
                    .is_some_and(|r| r.size.w >= size.w.clamp(1, 48) && r.size.h >= 16)
            })
        {
            return (x, y).into();
        }
        (
            x.clamp(
                area.loc.x,
                area.loc.x + (area.size.w - size.w.max(1)).max(0),
            ),
            y.clamp(
                area.loc.y + header,
                area.loc.y + (area.size.h - size.h.max(1)).max(header),
            ),
        )
            .into()
    }

    pub fn active_window(&self) -> Option<Window> {
        self.space
            .elements()
            .rev()
            .find(|window| is_managed_window(window) && self.is_visible_window(window))
            .cloned()
    }

    pub(crate) fn focus_next_visible(&mut self, except: Option<&Window>) {
        let next = self
            .space
            .elements()
            .rev()
            .find(|window| {
                Some(*window) != except
                    && is_managed_window(window)
                    && self.is_visible_window(window)
                    && !self.is_hidden_location(window)
            })
            .cloned();
        if let Some(next) = next {
            self.focus_window(&next);
        } else if let Some(shell) = self.shell.clone() {
            self.seat.get_keyboard().unwrap().set_focus(
                self,
                Some(shell),
                SERIAL_COUNTER.next_serial(),
            );
        }
    }

    pub fn focus_window(&mut self, w: &Window) {
        let modal = self.modal_child(w);
        let w = modal.as_ref().unwrap_or(w);
        if self.lock.is_some()
            || is_override_redirect(w)
            || !w.alive()
            || (!self.overview
                && !self.is_shell_window(w)
                && self.workspace_of(w) != self.current_workspace)
        {
            return;
        }
        if self.is_shell_window(w) {
            if let Some(surface) = window_surface(w) {
                self.seat.get_keyboard().unwrap().set_focus(
                    self,
                    Some(surface),
                    SERIAL_COUNTER.next_serial(),
                );
            }
            return;
        }
        if let Some(dest) = self.hidden.remove(w) {
            self.space
                .map_element(w.clone(), self.clamp_location(w, dest), true);
            self.desktop_hidden = !self.hidden.is_empty();
        } else if self.minimized.remove(w) || is_minimized_window(w) || self.is_hidden_location(w) {
            let dest = self.saved.remove(w).unwrap_or_else(|| (100, 64).into());
            let location = self.clamp_location(w, dest);
            if let Some(surface) = w.x11_surface() {
                let _ = surface.set_suspended(false);
                let _ = surface.set_mapped(true);
                let _ = surface.configure(Rectangle::new(location, w.geometry().size));
            }
            self.space.map_element(w.clone(), location, true);
        }
        self.space.raise_element(w, true);
        if let Some(surface) = window_surface(w) {
            self.seat.get_keyboard().unwrap().set_focus(
                self,
                Some(surface),
                SERIAL_COUNTER.next_serial(),
            );
        }
        for window in self.space.elements() {
            if is_override_redirect(window) {
                continue;
            }
            send_window_configure(window);
        }
    }

    pub fn minimize_window(&mut self, w: &Window) {
        if self.is_shell_window(w) || !is_managed_window(w) || !self.is_visible_window(w) {
            return;
        }
        if let Some(location) = self.space.element_location(w) {
            self.saved.insert(w.clone(), location);
            self.minimized.insert(w.clone());
            w.set_activated(false);
            if let Some(surface) = w.x11_surface() {
                let _ = surface.set_suspended(true);
                let _ = surface.set_mapped(false);
            }
            self.space.map_element(w.clone(), (-20000, -20000), false);
            self.focus_next_visible(Some(w));
        }
    }

    pub fn close_window(&mut self, w: &Window) {
        if self.is_shell_window(w) || is_override_redirect(w) {
            return;
        }
        if let Some(top) = w.toplevel() {
            top.send_close();
        } else if let Some(surface) = w.x11_surface() {
            let _ = surface.close();
        }
    }

    pub fn toggle_desktop(&mut self) {
        if self.overview {
            self.exit_overview();
        }
        if self.desktop_hidden {
            let hidden = std::mem::take(&mut self.hidden);
            let order = std::mem::take(&mut self.hidden_order);
            for window in order {
                if let Some(location) = hidden.get(&window).copied() {
                    if self.space.element_location(&window).is_some() {
                        // Restore bottom-to-top so the original z-order survives.
                        self.space.map_element(window, location, true);
                    }
                }
            }
            self.desktop_hidden = false;
            if let Some(window) = self.active_window() {
                self.focus_window(&window);
            }
            return;
        }

        let visible: Vec<_> = self
            .space
            .elements()
            .filter(|window| is_managed_window(window) && self.is_visible_window(window))
            .filter_map(|window| {
                self.space
                    .element_location(window)
                    .map(|location| (window.clone(), location))
            })
            .collect();
        self.hidden_order = visible.iter().map(|(window, _)| window.clone()).collect();
        for (window, location) in visible {
            self.hidden.insert(window.clone(), location);
            self.space.map_element(window, (-20000, -20000), false);
        }
        self.desktop_hidden = !self.hidden.is_empty();
        if let Some(shell) = self.shell.clone() {
            self.seat.get_keyboard().unwrap().set_focus(
                self,
                Some(shell),
                SERIAL_COUNTER.next_serial(),
            );
        }
    }

    pub fn maximize_window(&mut self, w: &Window) {
        if self.is_shell_window(w) || !is_managed_window(w) || !self.is_visible_window(w) {
            return;
        }
        if self.maximized.contains_key(w) {
            return;
        }
        if is_fullscreen_window(w) {
            return;
        }
        let old = self
            .space
            .element_geometry(w)
            .unwrap_or_else(|| Rectangle::from_size(w.geometry().size));
        self.maximized.insert(w.clone(), old);
        let header = crate::decoration::height(w);
        let area = self.available_on(self.screen_for(old));
        let (width, height) = (area.size.w, area.size.h);
        let target = Rectangle::new(
            (area.loc.x, area.loc.y + header).into(),
            (width, (height - header).max(1)).into(),
        );
        self.space.map_element(w.clone(), target.loc, true);
        if let Some(top) = w.toplevel() {
            top.with_pending_state(|state| {
                state.states.set(xdg_toplevel::State::Maximized);
                state.bounds = Some(area.size);
                state.size = Some(target.size);
            });
            top.send_configure();
        } else if let Some(surface) = w.x11_surface() {
            let _ = surface.set_maximized(true);
            let _ = surface.configure(target);
        }
        self.focus_window(w);
    }

    pub fn restore_window(&mut self, w: &Window) {
        let Some(old) = self.maximized.remove(w).or_else(|| {
            let surface = w.x11_surface()?;
            if !surface.is_maximized() {
                return None;
            }
            let location = self
                .saved
                .get(w)
                .copied()
                .or_else(|| self.space.element_location(w))?;
            Some(Rectangle::new(location, surface.geometry().size))
        }) else {
            return;
        };
        // `old.loc` belongs to the pre-maximized geometry.  Clamping against
        // the current maximized size would incorrectly force it to (0, 32).
        self.space.map_element(w.clone(), old.loc, true);
        if let Some(top) = w.toplevel() {
            top.with_pending_state(|state| {
                state.states.unset(xdg_toplevel::State::Maximized);
                state.size = Some(old.size);
            });
            top.send_configure();
        } else if let Some(surface) = w.x11_surface() {
            let _ = surface.set_maximized(false);
            let _ = surface.configure(old);
        }
        self.focus_window(w);
    }

    // Some SDL/X11 clients change resolution without requesting fullscreen.
    // An explicit user action can use the same configure/restore path as XDG.
    pub(crate) fn toggle_fullscreen(&mut self, window: &Window) {
        use smithay::wayland::shell::xdg::XdgShellHandler;
        if !is_managed_window(window)
            || !self.is_visible_window(window)
            || self.is_shell_window(window)
        {
            return;
        }
        if let Some(surface) = window.x11_surface() {
            if surface.is_fullscreen() || self.fullscreen_restore.contains_key(window) {
                let old = self.fullscreen_restore.remove(window).or_else(|| {
                    let location = self
                        .saved
                        .get(window)
                        .copied()
                        .or_else(|| self.space.element_location(window))?;
                    Some(Rectangle::new(location, surface.geometry().size))
                });
                let _ = surface.set_fullscreen(false);
                if let Some(old) = old {
                    let _ = surface.configure(old);
                    self.space.map_element(window.clone(), old.loc, true);
                }
            } else {
                let old = self
                    .space
                    .element_geometry(window)
                    .unwrap_or_else(|| Rectangle::from_size(window.geometry().size));
                let screen = self.screen_for(old);
                self.fullscreen_restore.insert(window.clone(), old);
                let _ = surface.set_fullscreen(true);
                let _ = surface.configure(screen);
                self.space.map_element(window.clone(), screen.loc, true);
            }
            self.focus_window(window);
            self.pending_frame = true;
            return;
        }
        let Some(top) = window.toplevel().cloned() else {
            return;
        };
        if self.fullscreen_restore.contains_key(window) || is_fullscreen(&top) {
            self.unfullscreen_request(top);
        } else {
            self.fullscreen_request(top, None);
        }
        self.pending_frame = true;
    }

    pub fn toggle_zoom(&mut self) {
        if let Some(window) = self.active_window() {
            if self.maximized.contains_key(&window) || is_maximized_window(&window) {
                self.restore_window(&window);
            } else {
                self.maximize_window(&window);
            }
        }
    }

    pub fn control(&mut self, line: &str) -> String {
        match line.trim() {
            "frames" => return self.presented.to_string(),
            "layout" => return self.layout_name().to_owned(),
            "toggle-layout" => {
                self.toggle_layout();
                return String::new();
            }
            "snapshot" => {
                let list = self.control("list");
                return format!(
                    "{}\nworkspace={} overview={}\n{}",
                    self.layout_name(),
                    self.current_workspace + 1,
                    self.overview,
                    list
                );
            }
            _ => {}
        }
        let mut result = String::new();
        let mut words = line.split_whitespace();
        let action = words.next().unwrap_or_default();
        let target = line.split_whitespace().nth(1).unwrap_or_default();
        if action == "window-buttons" {
            if let Some(colors) = words.next().and_then(|json| {
                serde_json::from_str::<crate::window_style::ButtonColors>(json).ok()
            }) {
                self.chrome.colors = Some(colors);
            }
            return result;
        }
        if action == "panel-overlay" {
            self.panel_menu = self.menubar_surface.is_some() && words.next() == Some("open");
            self.pending_frame = true;
            return result;
        }
        if action == "dock-tooltip" {
            if let Some(rows) = words.next().and_then(|s| s.parse::<u16>().ok()) {
                self.dock_tooltip_rows = rows;
            }
            return result;
        }
        if action == "dock-bounds" {
            let (width, height) = self.output_size();
            let bounds = words.map(str::parse::<i32>).collect::<Result<Vec<_>, _>>();
            if let Ok(parts) = bounds {
                if let &[x, y, w, h, ref rest @ ..] = parts.as_slice() {
                    if matches!(rest, [] | [0..=160])
                        && x >= 0
                        && y >= 0
                        && w > 0
                        && h > 0
                        && x <= width - w
                        && y <= height - h
                    {
                        self.dock_bounds = Some(Rectangle::new((x, y).into(), (w, h).into()));
                        self.set_dock_reserve(rest.first().copied().unwrap_or(108));
                    }
                }
            }
            return result;
        }
        if action == "app-drop" {
            let Some(pointer) = self.seat.get_pointer() else {
                return result;
            };
            let pos = pointer.current_location();
            if let Some((window, _)) = self.visible_element_under(pos) {
                if self.is_shell_window(window) && !self.overlay_at(pos) {
                    if self
                        .dock_bounds
                        .is_some_and(|r| r.contains(pos.to_i32_floor()))
                    {
                        return "dock".into();
                    }
                    if pos.y >= self.points(32) as f64
                        && pos.y < (self.output_size().1 - self.points(108)) as f64
                    {
                        return "desktop".into();
                    }
                }
            }
            return result;
        }
        if action == "desktop" {
            self.toggle_desktop();
            return result;
        }
        if action == "overview" {
            self.toggle_overview();
            return result;
        }
        if action == "workspace-next" {
            self.switch_workspace(1);
            return result;
        }
        if action == "workspace-prev" {
            self.switch_workspace(-1);
            return result;
        }
        if action == "workspace" {
            if let Ok(number) = target.parse::<u8>() {
                self.set_workspace(number.saturating_sub(1));
            }
            return result;
        }
        if action == "move-workspace" {
            if let Ok(number) = target.parse::<u8>() {
                self.move_active_to_workspace(number.saturating_sub(1));
            }
            return result;
        }
        if action == "tile-left" {
            self.tile_active(false);
            return result;
        }
        if action == "tile-right" {
            self.tile_active(true);
            return result;
        }
        if action == "tile-top-left" {
            self.tile_corner(false, false);
            return result;
        }
        if action == "tile-top-right" {
            self.tile_corner(true, false);
            return result;
        }
        if action == "tile-bottom-left" {
            self.tile_corner(false, true);
            return result;
        }
        if action == "tile-bottom-right" {
            self.tile_corner(true, true);
            return result;
        }
        if matches!(action, "overlay" | "banner" | "notifications") {
            self.passive_overlay = action == "banner";
            self.flat_overlay = action != "overlay";
            let (width, height) = self.pixel_size();
            let fields: Vec<i32> = words.filter_map(|v| v.parse().ok()).collect();
            self.overlay = match fields.as_slice() {
                &[x, y, w, h]
                    if (0..width).contains(&x)
                        && (0..height).contains(&y)
                        && (1..(800. * self.primary_scale()).round() as i32).contains(&w)
                        && (1..=height).contains(&h) =>
                {
                    Some(smithay::utils::Rectangle::new(
                        (x, y).into(),
                        (w.min(width - x), h.min(height - y)).into(),
                    ))
                }
                _ => None,
            };
            return result;
        }
        let active = self.active_window();
        let windows: Vec<_> = self.space.elements().cloned().collect();
        for w in windows.iter().rev() {
            if self.is_shell_window(w) || !is_managed_window(w) {
                continue;
            }
            if action == "list" {
                let (app, title) = if let Some((class, title)) = x11_title_and_class(w) {
                    (class, title)
                } else if let Some(top) = w.toplevel() {
                    with_states(top.wl_surface(), |s| {
                        let Some(data) = s.data_map.get::<XdgToplevelSurfaceData>() else {
                            return (String::new(), String::new());
                        };
                        let Ok(data) = data.lock() else {
                            return (String::new(), String::new());
                        };
                        (
                            data.app_id.clone().unwrap_or_default(),
                            data.title.clone().unwrap_or_default(),
                        )
                    })
                } else {
                    continue;
                };
                let clean = |s: String| s.replace(['\n', '\r', '\t'], " ");
                let status = if self.workspace_of(w) != self.current_workspace {
                    "workspace"
                } else if self.minimized.contains(w)
                    || self.hidden.contains_key(w)
                    || is_minimized_window(w)
                {
                    "minimized"
                } else if active.as_ref() == Some(w) {
                    "active"
                } else {
                    "normal"
                };
                result.push_str(&format!(
                    "{}\t{}\t{}\t{}\n",
                    id(w),
                    clean(app),
                    clean(title),
                    status
                ));
            } else if id(w) == target {
                match action {
                    "activate" => {
                        self.set_workspace(self.workspace_of(w));
                        self.focus_window(w);
                    }
                    "close" => self.close_window(w),
                    "minimize" => self.minimize_window(w),
                    "fullscreen" => self.toggle_fullscreen(w),
                    "zoom" => {
                        if self.maximized.contains_key(w) || is_maximized_window(w) {
                            self.restore_window(w);
                        } else {
                            self.maximize_window(w);
                        }
                    }
                    _ => {}
                }
            }
        }
        result
    }
}
