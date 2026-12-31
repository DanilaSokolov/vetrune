//! Window coordinates in Space refer to the client. The compositor owns
//! the caption immediately above it, including pointer routing and effects.
use crate::{
    control::{is_fullscreen_window, is_managed_window},
    grabs::{resize_grab::ResizeEdge, MoveSurfaceGrab, ResizeSurfaceGrab},
    Smallvil,
};
use smithay::{
    backend::input::ButtonState,
    delegate_xdg_decoration,
    desktop::Window,
    input::pointer::{ButtonEvent, CursorIcon, Focus, GrabStartData, MotionEvent},
    reexports::wayland_protocols::xdg::{
        decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode, shell::server::xdg_toplevel,
    },
    utils::{Logical, Point, Rectangle},
    wayland::{
        compositor::with_states,
        shell::xdg::{decoration::XdgDecorationHandler, ToplevelSurface, XdgToplevelSurfaceData},
    },
};

pub const HEIGHT: i32 = 40;

fn negotiate(top: ToplevelSurface, mode: Mode) {
    top.with_pending_state(|s| s.decoration_mode = Some(mode));
    if top.is_initial_configure_sent() {
        top.send_pending_configure();
    }
}

impl XdgDecorationHandler for Smallvil {
    fn new_decoration(&mut self, top: ToplevelSurface) {
        negotiate(top, Mode::ServerSide);
    }
    fn request_mode(&mut self, top: ToplevelSurface, mode: Mode) {
        // Keep custom, borderless and client-drawn header bars intact.
        negotiate(top, mode);
    }
    fn unset_mode(&mut self, top: ToplevelSurface) {
        negotiate(top, Mode::ServerSide);
    }
}
delegate_xdg_decoration!(Smallvil);

pub fn height(window: &Window) -> i32 {
    if let Some(top) = window.toplevel() {
        let s = top.current_state();
        if s.decoration_mode == Some(Mode::ServerSide)
            && !s.states.contains(xdg_toplevel::State::Fullscreen)
        {
            return HEIGHT;
        }
        return 0;
    }
    // X11 clients have no xdg decoration negotiation.  Add our caption only
    // when the client did not explicitly opt into client-side decorations;
    // override-redirect windows are transient surfaces and never get chrome.
    if window
        .x11_surface()
        .is_some_and(|surface| !surface.is_override_redirect() && !surface.is_decorated())
        && !is_fullscreen_window(window)
    {
        HEIGHT
    } else {
        0
    }
}

#[derive(PartialEq, Eq, Clone)]
pub struct Caption {
    width: i32,
    title: String,
    active: bool,
    hover: Option<usize>,
    maximized: bool,
    colors: crate::window_style::ButtonColors,
}

impl Caption {
    /// Return physical RGBA pixels for the logical caption at `scale`.
    /// Client buffers remain in their original logical coordinate space.
    pub fn pixels(&self, scale: f64) -> Vec<u8> {
        crate::title_pixels::paint_scaled(
            self.width,
            scale,
            &self.title,
            self.active,
            self.hover,
            self.maximized,
            self.colors,
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Close,
    Minimize,
    Zoom,
    Move,
    Resize(ResizeEdge),
}

#[derive(Default)]
pub struct Interaction {
    pub(super) colors: Option<crate::window_style::ButtonColors>,
    pressed: Option<(Window, Action)>,
    double_click: Option<(Window, u32, Point<f64, Logical>)>,
}

impl ResizeEdge {
    fn cursor(self) -> CursorIcon {
        match self {
            Self::LEFT | Self::RIGHT => CursorIcon::EwResize,
            Self::TOP | Self::BOTTOM => CursorIcon::NsResize,
            Self::TOP_LEFT | Self::BOTTOM_RIGHT => CursorIcon::NwseResize,
            Self::TOP_RIGHT | Self::BOTTOM_LEFT => CursorIcon::NeswResize,
            _ => CursorIcon::Default,
        }
    }
}

impl Smallvil {
    pub(crate) fn cursor_icon(&self) -> CursorIcon {
        let Some(pointer) = self.seat.get_pointer().filter(|_| self.lock.is_none()) else {
            return CursorIcon::Default;
        };
        // A resize clears client focus. Keep its direction until the grab ends,
        // even when the pointer outruns the window's configure acknowledgements.
        if let Some(icon) = pointer.with_grab(|_, grab| {
            if let Some(resize) = grab.downcast_ref::<ResizeSurfaceGrab>() {
                resize.edges.cursor()
            } else if grab.is::<MoveSurfaceGrab>() {
                CursorIcon::Default
            } else {
                self.client_cursor
            }
        }) {
            return icon;
        }
        // surface_under already excludes server decorations from client
        // focus. Reuse that hit test for ordinary pointer and frame updates.
        if pointer.current_focus().is_some() {
            return self.client_cursor;
        }
        match self.caption_hit(pointer.current_location()) {
            Some((_, Action::Resize(edge))) => edge.cursor(),
            _ => CursorIcon::Default,
        }
    }

    pub fn caption(&self, w: &Window) -> Option<Caption> {
        if !is_managed_window(w) || height(w) == 0 {
            return None;
        }
        let title = if let Some(surface) = w.x11_surface() {
            let title = surface.title();
            if title.is_empty() {
                surface.class()
            } else {
                title
            }
        } else if let Some(top) = w.toplevel() {
            with_states(top.wl_surface(), |s| {
                let attrs = s.data_map.get::<XdgToplevelSurfaceData>()?.lock().ok()?;
                attrs.title.clone().or_else(|| attrs.app_id.clone())
            })
            .unwrap_or_default()
        } else {
            return None;
        };
        let hover = self
            .seat
            .get_pointer()
            .and_then(|p| self.caption_hit(p.current_location()))
            .and_then(|(win, a)| {
                if win != *w {
                    return None;
                }
                match a {
                    Action::Close => Some(0),
                    Action::Minimize => Some(1),
                    Action::Zoom => Some(2),
                    _ => None,
                }
            });
        Some(Caption {
            width: w.geometry().size.w,
            title,
            active: self.active_window().as_ref() == Some(w),
            hover,
            maximized: self.maximized.contains_key(w),
            colors: self
                .chrome
                .colors
                .unwrap_or(crate::window_style::DEFAULT_BUTTONS),
        })
    }

    pub fn caption_hit(&self, pos: Point<f64, Logical>) -> Option<(Window, Action)> {
        if self.panel_menu || self.overlay_at(pos) {
            return None;
        }
        // Respect stacking, including subsurfaces and popups over other captions.
        let client = self.visible_element_under(pos).map(|(w, _)| w);
        for w in self.stacked_windows().rev() {
            if client == Some(w) {
                break;
            }
            if !is_managed_window(w)
                || !self.is_visible_window(w)
                || self.modal_blocks(w)
                || height(w) == 0
            {
                continue;
            }
            let rect = self.space.element_geometry(w)?;
            let p = pos - rect.loc.to_f64();
            let (x, y) = (p.x, p.y + HEIGHT as f64);
            let (width, h) = (rect.size.w as f64, (rect.size.h + HEIGHT) as f64);
            if width <= 0. || x < -5. || x >= width + 5. || y < -5. || y >= h + 5. {
                continue;
            }
            let mut edge = ResizeEdge::empty();
            if x < 0. {
                edge |= ResizeEdge::LEFT;
            } else if x >= width {
                edge |= ResizeEdge::RIGHT;
            }
            if y < 0. {
                edge |= ResizeEdge::TOP;
            } else if y >= h {
                edge |= ResizeEdge::BOTTOM;
            }
            if !edge.is_empty() && !self.maximized.contains_key(w) {
                return Some((w.clone(), Action::Resize(edge)));
            }
            if x < 0. || x >= width || y < 0. || y >= HEIGHT as f64 {
                continue;
            }
            let a = match x as i32 {
                14..=33 if (10.0..30.).contains(&y) => Action::Close,
                34..=53 if (10.0..30.).contains(&y) => Action::Minimize,
                54..=73 if (10.0..30.).contains(&y) => Action::Zoom,
                _ => Action::Move,
            };
            return Some((w.clone(), a));
        }
        None
    }

    pub fn caption_button(&mut self, event: ButtonEvent) -> bool {
        if event.button != 0x110 {
            return false;
        }
        let pointer = self.seat.get_pointer().unwrap();
        let location = pointer.current_location();
        if event.state == ButtonState::Released {
            let Some((w, action)) = self.chrome.pressed.take() else {
                return false;
            };
            if self.caption_hit(location) == Some((w.clone(), action)) {
                match action {
                    Action::Close => self.close_window(&w),
                    Action::Minimize => self.minimize_window(&w),
                    Action::Zoom => self.toggle_zoom(),
                    _ => {}
                }
            }
            return true;
        }
        if pointer.is_grabbed() {
            return false;
        }
        let Some((window, action)) = self.caption_hit(location) else {
            return false;
        };
        self.focus_window(&window);
        let serial = event.serial;
        // Pointer focus may still belong to a window that moved under a stationary cursor.
        pointer.motion(
            self,
            None,
            &MotionEvent {
                location,
                serial,
                time: event.time,
            },
        );
        pointer.frame(self);
        let last = self.chrome.double_click.take();
        if action == Action::Move {
            if last.is_some_and(|(w, t, p)| {
                w == window
                    && event.time.wrapping_sub(t) < 390
                    && (p.x - location.x).abs() < 5.
                    && (p.y - location.y).abs() < 5.
            }) {
                self.toggle_zoom();
                self.chrome.pressed = Some((window, Action::Move));
                return true;
            }
            self.chrome.double_click = Some((window.clone(), event.time, location));
        }
        if !matches!(action, Action::Move | Action::Resize(_))
            || self.maximized.contains_key(&window)
        {
            self.chrome.pressed = Some((window, action));
            return true;
        }
        let Some(initial_window_location) = self.space.element_location(&window) else {
            return true;
        };
        let start_data = GrabStartData {
            focus: None,
            button: event.button,
            location,
        };
        pointer.button(self, &event);
        if let Action::Resize(edge) = action {
            let rect = Rectangle::new(initial_window_location, window.geometry().size);
            if let Some(top) = window.toplevel() {
                top.with_pending_state(|s| s.states.set(xdg_toplevel::State::Resizing));
                top.send_pending_configure();
            }
            pointer.set_grab(
                self,
                ResizeSurfaceGrab::start(start_data, window, edge, rect),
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
        pointer.frame(self);
        true
    }
}
