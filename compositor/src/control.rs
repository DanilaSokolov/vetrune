use crate::Smallvil;
use smithay::reexports::{calloop::channel, wayland_protocols::xdg::shell::server::xdg_toplevel};
use smithay::{
    desktop::Window,
    utils::{Logical, Point, Rectangle, SERIAL_COUNTER},
    wayland::{compositor::with_states, shell::xdg::XdgToplevelSurfaceData},
};
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    io::{BufRead, BufReader, Read, Write},
    os::unix::net::{UnixListener, UnixStream},
    sync::mpsc,
    time::Duration,
};

pub(crate) fn is_fullscreen(top: &smithay::wayland::shell::xdg::ToplevelSurface) -> bool {
    top.current_state()
        .states
        .contains(xdg_toplevel::State::Fullscreen)
}

pub enum Request {
    Command(String, mpsc::Sender<String>),
    Subscribe(UnixStream),
    Viewer(Option<crate::bridge::Sink>),
    Shutdown,
}

pub fn listen(tx: channel::Sender<Request>) -> std::io::Result<()> {
    let listener = UnixListener::bind(std::env::var_os("VETRUNE_SOCKET").unwrap())?;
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
            let (reply, answer) = mpsc::channel::<String>();
            let timeout = if line.starts_with("displays ") {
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
    pub(crate) fn is_dock_window(&self, window: &Window) -> bool {
        self.dock_surface.as_ref().is_some_and(|dock| {
            window
                .toplevel()
                .is_some_and(|top| top.wl_surface() == dock)
        })
    }

    pub(crate) fn is_shell_window(&self, window: &Window) -> bool {
        window.toplevel().is_some_and(|top| {
            let surface = top.wl_surface();
            self.shell.as_ref() == Some(surface) || self.dock_surface.as_ref() == Some(surface)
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

    pub(crate) fn is_visible_window(&self, window: &Window) -> bool {
        !self.is_shell_window(window)
            && !self.minimized.contains(window)
            && !self.hidden.contains_key(window)
            && !self.is_hidden_location(window)
    }

    // Use geometry, never the iteration order of Space, to identify the primary.
    pub(crate) fn primary_rect(&self) -> Rectangle<i32, Logical> {
        self.space
            .outputs()
            .filter_map(|o| self.space.output_geometry(o))
            .find(|g| (g.loc.x, g.loc.y) == (0, 0))
            .unwrap_or_else(|| Rectangle::from_size((1440, 900).into()))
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
            screen.size.h = (screen.size.h - self.points(140)).max(1);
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

    pub(crate) fn points(&self, n: i32) -> i32 {
        let (w, h) = self.output_size();
        (crate::display::scale(w as u32, h as u32) * n as f32).round() as i32
    }

    pub(crate) fn work_area(&self) -> (i32, i32) {
        let area = self.available_on(self.primary_rect());
        (area.size.w.max(1), area.size.h.max(1))
    }

    // Some clients restore a saved size even when it exceeds xdg bounds.
    // Request a smaller size just once, without fighting subsequent resizes.
    pub(crate) fn place_initial(&mut self, window: Window) {
        let Some(top) = window.toplevel() else { return };
        let greeter = with_states(top.wl_surface(), |s| {
            s.data_map
                .get::<XdgToplevelSurfaceData>()
                .and_then(|attrs| {
                    Some(attrs.lock().ok()?.app_id.as_deref() == Some("vetrune-greeter"))
                })
                .unwrap_or(false)
        });
        if greeter || is_fullscreen(top) {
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
            top.with_pending_state(|state| state.size = Some(fit));
            top.send_pending_configure();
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
        if window.toplevel().is_some_and(is_fullscreen) {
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
            .find(|window| self.is_visible_window(window))
            .cloned()
    }

    pub(crate) fn focus_next_visible(&mut self, except: Option<&Window>) {
        let next = self
            .space
            .elements()
            .rev()
            .find(|window| {
                Some(*window) != except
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
        if self.is_shell_window(w) {
            self.seat.get_keyboard().unwrap().set_focus(
                self,
                Some(w.toplevel().unwrap().wl_surface().clone()),
                SERIAL_COUNTER.next_serial(),
            );
            return;
        }
        if let Some(dest) = self.hidden.remove(w) {
            self.space
                .map_element(w.clone(), self.clamp_location(w, dest), true);
            self.desktop_hidden = !self.hidden.is_empty();
        } else if self.minimized.remove(w) || self.is_hidden_location(w) {
            let dest = self.saved.remove(w).unwrap_or_else(|| (100, 64).into());
            self.space
                .map_element(w.clone(), self.clamp_location(w, dest), true);
        }
        self.space.raise_element(w, true);
        self.seat.get_keyboard().unwrap().set_focus(
            self,
            Some(w.toplevel().unwrap().wl_surface().clone()),
            SERIAL_COUNTER.next_serial(),
        );
        for window in self.space.elements() {
            window.toplevel().unwrap().send_pending_configure();
        }
    }

    pub fn minimize_window(&mut self, w: &Window) {
        if self.is_shell_window(w) || !self.is_visible_window(w) {
            return;
        }
        if let Some(location) = self.space.element_location(w) {
            self.saved.insert(w.clone(), location);
            self.minimized.insert(w.clone());
            self.space.map_element(w.clone(), (-20000, -20000), false);
            self.focus_next_visible(Some(w));
        }
    }

    pub fn close_window(&mut self, w: &Window) {
        if self.is_shell_window(w) {
            return;
        }
        if let Some(top) = w.toplevel() {
            top.send_close();
        }
    }

    pub fn toggle_desktop(&mut self) {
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
            .filter(|window| self.is_visible_window(window))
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
        if self.is_shell_window(w) || !self.is_visible_window(w) {
            return;
        }
        if self.maximized.contains_key(w) {
            return;
        }
        let Some(top) = w.toplevel() else { return };
        if is_fullscreen(top) {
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
        self.space
            .map_element(w.clone(), (area.loc.x, area.loc.y + header), true);
        top.with_pending_state(|state| {
            state.states.set(xdg_toplevel::State::Maximized);
            state.bounds = Some(area.size);
            state.size = Some((width, (height - header).max(1)).into());
        });
        top.send_configure();
        self.focus_window(w);
    }

    pub fn restore_window(&mut self, w: &Window) {
        let Some(old) = self.maximized.remove(w) else {
            return;
        };
        let Some(top) = w.toplevel() else { return };
        // `old.loc` belongs to the pre-maximized geometry.  Clamping against
        // the current maximized size would incorrectly force it to (0, 32).
        self.space.map_element(w.clone(), old.loc, true);
        top.with_pending_state(|state| {
            state.states.unset(xdg_toplevel::State::Maximized);
            state.size = Some(old.size);
        });
        top.send_configure();
        self.focus_window(w);
    }

    // Some SDL/X11 clients change resolution without requesting fullscreen.
    // An explicit user action can use the same configure/restore path as XDG.
    pub(crate) fn toggle_fullscreen(&mut self, window: &Window) {
        use smithay::wayland::shell::xdg::XdgShellHandler;
        if !self.is_visible_window(window) || self.is_shell_window(window) {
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
            if self.maximized.contains_key(&window) {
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
                return format!("{}\n{}", self.layout_name(), self.control("list"));
            }
            _ => {}
        }
        let mut result = String::new();
        let mut words = line.split_whitespace();
        let action = words.next().unwrap_or_default();
        if action == "window-buttons" {
            if let Some(colors) = words.next().and_then(|json| {
                serde_json::from_str::<crate::window_style::ButtonColors>(json).ok()
            }) {
                self.chrome.colors = Some(colors);
            }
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
                if let &[x, y, w, h] = parts.as_slice() {
                    if x >= 0 && y >= 0 && w > 0 && h > 0 && x <= width - w && y <= height - h {
                        self.dock_bounds = Some(Rectangle::new((x, y).into(), (w, h).into()));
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
            if let Some((window, _)) = self.space.element_under(pos) {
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
        if matches!(action, "overlay" | "banner" | "notifications") {
            self.passive_overlay = action == "banner";
            self.flat_overlay = action != "overlay";
            let (width, height) = self.output_size();
            let fields: Vec<i32> = words.filter_map(|v| v.parse().ok()).collect();
            self.overlay = match fields.as_slice() {
                &[x, y, w, h]
                    if (0..width).contains(&x)
                        && (0..height).contains(&y)
                        && (1..self.points(800)).contains(&w)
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
        let target = words.next().unwrap_or_default();
        let active = self.active_window();
        let windows: Vec<_> = self.space.elements().cloned().collect();
        for w in windows.iter().rev() {
            let top = w.toplevel().unwrap();
            if self.is_shell_window(w) {
                continue;
            }
            if action == "list" {
                let (app, title) = with_states(top.wl_surface(), |s| {
                    let data = s
                        .data_map
                        .get::<XdgToplevelSurfaceData>()
                        .unwrap()
                        .lock()
                        .unwrap();
                    (
                        data.app_id.clone().unwrap_or_default(),
                        data.title.clone().unwrap_or_default(),
                    )
                });
                let clean = |s: String| s.replace(['\n', '\r', '\t'], " ");
                let status = if self.minimized.contains(w) || self.hidden.contains_key(w) {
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
                    "activate" => self.focus_window(w),
                    "close" => self.close_window(w),
                    "minimize" => self.minimize_window(w),
                    "fullscreen" => self.toggle_fullscreen(w),
                    "zoom" => {
                        if self.maximized.contains_key(w) {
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
