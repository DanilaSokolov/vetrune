use smithay::{
    delegate_xdg_shell,
    desktop::{
        find_popup_root_surface, get_popup_toplevel_coords, PopupKeyboardGrab, PopupKind,
        PopupManager, PopupPointerGrab, PopupUngrabStrategy, Space, Window,
    },
    input::{
        pointer::{Focus, GrabStartData as PointerGrabStartData},
        Seat,
    },
    reexports::{
        wayland_protocols::xdg::shell::server::xdg_toplevel,
        wayland_server::{
            protocol::{wl_output::WlOutput, wl_seat, wl_surface::WlSurface},
            Resource,
        },
    },
    utils::{Rectangle, Serial},
    wayland::{
        compositor::with_states,
        shell::xdg::{
            PopupSurface, PositionerState, ToplevelSurface, XdgShellHandler, XdgShellState,
            XdgToplevelSurfaceData,
        },
    },
};

use crate::{
    grabs::{MoveSurfaceGrab, ResizeSurfaceGrab},
    Smallvil,
};

impl XdgShellHandler for Smallvil {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.xdg_shell_state
    }

    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        // A client launched during login can map before the desktop. Only
        // the process started by the compositor may own the shell surface.
        let shell =
            self.shell.is_none() && self.client_pid(surface.wl_surface()) == Some(self.shell_pid);
        let window = Window::new_wayland_window(surface);
        if shell {
            let size = self.primary_rect().size;
            window
                .toplevel()
                .unwrap()
                .with_pending_state(|s| s.size = Some(size));
            self.shell = Some(window.toplevel().unwrap().wl_surface().clone());
            let early_clients: Vec<_> = self.space.elements().cloned().collect();
            self.space.map_element(window, (0, 0), false);
            for client in early_clients {
                self.space.raise_element(&client, false);
            }
        } else if self.shell.as_ref().is_some_and(|root| {
            root.id()
                .same_client_as(&window.toplevel().unwrap().wl_surface().id())
        }) {
            // The app ID arrives after new_toplevel. Do not infer the role
            // from viewport creation order or an untrusted client's app ID.
            let clients: Vec<_> = self
                .space
                .elements()
                .filter(|w| !self.is_shell_window(w))
                .cloned()
                .collect();
            self.space.map_element(window, (0, 0), false);
            for client in clients {
                self.space.raise_element(&client, false);
            }
        } else {
            let screen = self.pointer_screen();
            let area = self.available_on(screen);
            // Advertise the area between the menu bar and the Dock before
            // the first configure. Clients can fit their saved window sizes.
            window
                .toplevel()
                .unwrap()
                .with_pending_state(|s| s.bounds = Some(area.size));
            let n = self
                .space
                .elements()
                .filter(|w| !self.is_shell_window(w))
                .count() as i32
                % 6;
            self.space.map_element(
                window.clone(),
                if n == 1 {
                    (screen.loc.x + 630, screen.loc.y + 195)
                } else {
                    (screen.loc.x + 40 + n * 55, screen.loc.y + 60 + n * 30)
                },
                true,
            );
            self.focus_window(&window);
        }
    }

    fn title_changed(&mut self, _surface: ToplevelSurface) {
        self.pending_frame = true;
    }

    fn app_id_changed(&mut self, surface: ToplevelSurface) {
        let app = with_states(surface.wl_surface(), |s| {
            s.data_map
                .get::<XdgToplevelSurfaceData>()
                .unwrap()
                .lock()
                .unwrap()
                .app_id
                .clone()
                .unwrap_or_default()
        });
        let wl = surface.wl_surface();
        if self
            .shell
            .as_ref()
            .is_some_and(|root| root != wl && root.id().same_client_as(&wl.id()))
        {
            match app.as_str() {
                "vetrune-menubar" => self.menubar_surface = Some(wl.clone()),
                "vetrune-dock" => self.dock_surface = Some(wl.clone()),
                _ => (),
            }
            return;
        }
        let win = self
            .space
            .elements()
            .find(|w| w.toplevel() == Some(&surface))
            .cloned();
        if let Some(w) = win {
            let screen = self
                .space
                .element_location(&w)
                .map(|p| self.screen_for(Rectangle::new(p, (1, 1).into())))
                .unwrap_or_else(|| self.primary_rect());
            let area = self.available_on(screen);
            if self.fullscreen_restore.contains_key(&w) {
                return;
            }
            if app == "vetrune-greeter" {
                surface.with_pending_state(|state| state.bounds = None);
                self.space.map_element(w, (0, 0), true);
            } else if app == "vetrune-tour" {
                let fullscreen = surface
                    .with_pending_state(|s| s.states.contains(xdg_toplevel::State::Fullscreen));
                self.place_tour(&w, fullscreen);
            } else if matches!(
                app.as_str(),
                "vetrune-install"
                    | "vetrune-calendar"
                    | "vetrune-notes"
                    | "vetrune-print"
                    | "vetrune-mail"
                    | "vetrune-ui-gallery"
                    | "vetrune-portal"
                    | "vetrune-portal-modal"
            ) {
                let (w0, h0) = match app.as_str() {
                    "vetrune-calendar" => (920, 640),
                    "vetrune-notes" => (900, 620),
                    "vetrune-print" => (952, 640),
                    "vetrune-mail" => (960, 630),
                    "vetrune-ui-gallery" => (1000, 648),
                    "vetrune-portal" | "vetrune-portal-modal" => (780, 524),
                    _ => (952, 632),
                };
                let (width, height) = (area.size.w, area.size.h);
                self.space.map_element(
                    w,
                    (
                        area.loc.x + (width - self.points(w0)).max(0) / 2,
                        area.loc.y + (height - self.points(h0)).max(0) / 2,
                    ),
                    true,
                );
            } else if app == "vetrune-apps" {
                let (width, height) = (area.size.w, area.size.h);
                self.space.map_element(
                    w,
                    (
                        area.loc.x + (width - self.points(760)).max(0) / 2,
                        area.loc.y + (height - self.points(540)).max(0) / 2,
                    ),
                    true,
                );
            } else if matches!(app.as_str(), "vetrune-store" | "vetrune-editor") {
                // These windows are wider than the space to the right of the
                // default second-window position. Keep the actions visible.
                let n = (self
                    .space
                    .elements()
                    .filter(|w| !self.is_shell_window(w))
                    .count() as i32
                    - 1)
                .rem_euclid(5);
                let origin = if app == "vetrune-store" {
                    (255, 122)
                } else {
                    (212, 86)
                };
                self.space.map_element(
                    w,
                    (
                        screen.loc.x + origin.0 + 22 * n,
                        screen.loc.y + origin.1 + 12 * n,
                    ),
                    true,
                );
            } else if app == "vetrune-files"
                && self
                    .space
                    .element_location(&w)
                    .is_some_and(|p| p.x - screen.loc.x > 400)
            {
                self.space
                    .map_element(w, (screen.loc.x + 130, screen.loc.y + 110), true);
            }
        }
    }

    fn parent_changed(&mut self, surface: ToplevelSurface) {
        let Some(child) = self
            .space
            .elements()
            .find(|w| w.toplevel() == Some(&surface))
            .cloned()
        else {
            return;
        };
        let Some(parent_surface) = surface.parent() else {
            self.modal_parents.remove(&child);
            return;
        };
        let Some(parent) = self
            .space
            .elements()
            .find(|w| {
                w.toplevel()
                    .is_some_and(|top| top.wl_surface() == &parent_surface)
            })
            .cloned()
        else {
            return;
        };
        let parent_geometry = self.space.element_geometry(&parent).unwrap_or_default();
        let child_size = child.geometry().size;
        let location = (
            parent_geometry.loc.x + (parent_geometry.size.w - child_size.w).max(0) / 2,
            parent_geometry.loc.y + (parent_geometry.size.h - child_size.h).max(0) / 2,
        );
        self.space.map_element(child.clone(), location, true);
        self.space.raise_element(&parent, true);
        self.space.raise_element(&child, true);

        self.workspace_windows
            .insert(child.clone(), self.workspace_of(&parent));
        let modal = with_states(surface.wl_surface(), |s| {
            s.data_map.get::<XdgToplevelSurfaceData>().is_some_and(|d| {
                d.lock()
                    .ok()
                    .is_some_and(|v| v.app_id.as_deref() == Some("vetrune-portal-modal"))
            })
        });
        if modal && !self.is_shell_window(&parent) {
            self.modal_parents.insert(child.clone(), parent);
            self.focus_window(&child);
        } else {
            self.modal_parents.remove(&child);
        }
        self.pending_frame = true;
    }
    fn fullscreen_request(&mut self, surface: ToplevelSurface, output: Option<WlOutput>) {
        if !self.set_tour_mode(&surface, true) {
            let window = self
                .space
                .elements()
                .find(|w| w.toplevel() == Some(&surface))
                .cloned();
            if let Some(w) = window.filter(|w| !self.is_shell_window(w)) {
                let old = self.space.element_geometry(&w).unwrap_or_default();
                let screen = output
                    .as_ref()
                    .and_then(smithay::output::Output::from_resource)
                    .and_then(|o| self.space.output_geometry(&o))
                    .unwrap_or_else(|| {
                        if old.size.is_empty() {
                            self.pointer_screen()
                        } else {
                            self.screen_for(old)
                        }
                    });
                self.fullscreen_restore.entry(w.clone()).or_insert(old);
                surface.with_pending_state(|st| {
                    st.states.set(xdg_toplevel::State::Fullscreen);
                    st.size = Some(screen.size);
                    st.bounds = Some(screen.size);
                });
                self.space.map_element(w, screen.loc, true);
            }
        }
        surface.send_configure();
    }

    fn unfullscreen_request(&mut self, surface: ToplevelSurface) {
        if !self.set_tour_mode(&surface, false) {
            let window = self
                .space
                .elements()
                .find(|w| w.toplevel() == Some(&surface))
                .cloned();
            if let Some(w) = window {
                if let Some(old) = self.fullscreen_restore.remove(&w) {
                    let area =
                        self.available_on(self.screen_for(Rectangle::new(old.loc, (1, 1).into())));
                    surface.with_pending_state(|st| {
                        st.states.unset(xdg_toplevel::State::Fullscreen);
                        st.bounds = Some(area.size);
                        st.size = (!old.size.is_empty()).then_some(old.size);
                    });
                    self.space.map_element(w, old.loc, true);
                }
            }
        }
        surface.send_configure();
    }

    fn minimize_request(&mut self, surface: ToplevelSurface) {
        let win = self
            .space
            .elements()
            .find(|w| w.toplevel() == Some(&surface))
            .cloned();
        if let Some(w) = win {
            self.minimize_window(&w);
        }
    }
    fn maximize_request(&mut self, surface: ToplevelSurface) {
        let win = self
            .space
            .elements()
            .find(|w| w.toplevel() == Some(&surface))
            .cloned();
        if let Some(w) = win {
            self.maximize_window(&w);
        }
    }
    fn unmaximize_request(&mut self, surface: ToplevelSurface) {
        let win = self
            .space
            .elements()
            .find(|w| w.toplevel() == Some(&surface))
            .cloned();
        if let Some(w) = win {
            if self.maximized.contains_key(&w) {
                self.restore_window(&w);
            } else {
                self.space.map_element(w, (115, 75), true);
                surface.with_pending_state(|st| {
                    st.states.unset(xdg_toplevel::State::Maximized);
                    st.size = None;
                });
                surface.send_configure();
            }
        }
    }

    fn toplevel_destroyed(&mut self, surface: ToplevelSurface) {
        self.teleport_ids.retain(|window, _| {
            window
                .toplevel()
                .is_some_and(|top| top.wl_surface() != surface.wl_surface())
        });
        let had_credentials = self.client_pid(surface.wl_surface()).is_some();
        self.forget_output_file_for_surface(surface.wl_surface());
        if !had_credentials {
            self.refresh_output_files();
        }
        if self.menubar_surface.as_ref() == Some(surface.wl_surface()) {
            self.menubar_surface = None;
            self.panel_menu = false;
        }
        if self.dock_surface.as_ref() == Some(surface.wl_surface()) {
            self.dock_surface = None;
            self.dock_tooltip_rows = 0;
            self.dock_bounds = None;
            self.set_dock_reserve(108);
        }
        let was_active = self.active_window().is_some_and(|window| {
            window
                .toplevel()
                .is_some_and(|top| top.wl_surface() == surface.wl_surface())
        });
        let window = self
            .space
            .elements()
            .find(|window| window.toplevel() == Some(&surface))
            .cloned();
        if let Some(window) = window.as_ref() {
            self.modal_parents
                .retain(|child, parent| child != window && parent != window);
            self.saved.remove(window);
            self.hidden.remove(window);
            self.hidden_order.retain(|item| item != window);
            self.desktop_hidden = !self.hidden.is_empty();
            self.minimized.remove(window);
            self.maximized.remove(window);
            self.fullscreen_restore.remove(window);
            self.workspace_windows.remove(window);
            self.overview_restore.remove(window);
            self.alt_tab_cycle.clear();
        }
        if was_active {
            self.focus_next_visible(window.as_ref());
        }
    }
    fn new_popup(&mut self, surface: PopupSurface, _positioner: PositionerState) {
        if let Some(parent) = surface.get_parent_surface() {
            crate::fractional::inherit(surface.wl_surface(), &parent);
        }
        self.unconstrain_popup(&surface);
        let _ = self.popups.track_popup(PopupKind::Xdg(surface));
    }

    fn reposition_request(
        &mut self,
        surface: PopupSurface,
        positioner: PositionerState,
        token: u32,
    ) {
        surface.with_pending_state(|state| {
            let geometry = positioner.get_geometry();
            state.geometry = geometry;
            state.positioner = positioner;
        });
        self.unconstrain_popup(&surface);
        surface.send_repositioned(token);
    }

    fn move_request(&mut self, surface: ToplevelSurface, seat: wl_seat::WlSeat, serial: Serial) {
        let seat = Seat::from_resource(&seat).unwrap();

        let wl_surface = surface.wl_surface();

        if let Some(start_data) = check_grab(&seat, wl_surface, serial) {
            let pointer = seat.get_pointer().unwrap();

            let window = self
                .space
                .elements()
                .find(|w| {
                    w.toplevel()
                        .is_some_and(|toplevel| toplevel.wl_surface() == wl_surface)
                })
                .cloned();
            let Some(window) = window else { return };
            let Some(initial_window_location) = self.space.element_location(&window) else {
                return;
            };

            let grab = MoveSurfaceGrab {
                start_data,
                window,
                initial_window_location,
            };

            pointer.set_grab(self, grab, serial, Focus::Clear);
        }
    }

    fn resize_request(
        &mut self,
        surface: ToplevelSurface,
        seat: wl_seat::WlSeat,
        serial: Serial,
        edges: xdg_toplevel::ResizeEdge,
    ) {
        let seat = Seat::from_resource(&seat).unwrap();

        let wl_surface = surface.wl_surface();

        if let Some(start_data) = check_grab(&seat, wl_surface, serial) {
            let pointer = seat.get_pointer().unwrap();

            let window = self
                .space
                .elements()
                .find(|w| {
                    w.toplevel()
                        .is_some_and(|toplevel| toplevel.wl_surface() == wl_surface)
                })
                .cloned();
            let Some(window) = window else { return };
            let Some(initial_window_location) = self.space.element_location(&window) else {
                return;
            };
            let initial_window_size = window.geometry().size;

            surface.with_pending_state(|state| {
                state.states.set(xdg_toplevel::State::Resizing);
            });

            surface.send_pending_configure();

            let grab = ResizeSurfaceGrab::start(
                start_data,
                window,
                edges.into(),
                Rectangle::new(initial_window_location, initial_window_size),
            );

            pointer.set_grab(self, grab, serial, Focus::Clear);
        }
    }

    fn grab(&mut self, surface: PopupSurface, seat_resource: wl_seat::WlSeat, serial: Serial) {
        // xdg_popup.grab is an explicit input grab. Keep pointer and keyboard
        // focus on the popup tree until the client dismisses it or the user
        // clicks outside the owning client. Smithay's default grabs enforce
        // nested-popup and topmost-popup rules and send popup_done on dismiss.
        let Some(seat) = Seat::<Smallvil>::from_resource(&seat_resource) else {
            return;
        };
        let popup = PopupKind::Xdg(surface);
        let Ok(root) = find_popup_root_surface(&popup) else {
            return;
        };
        // A background client must not steal input from a focused app or the lock screen.
        if self.lock.is_some()
            || !seat
                .get_keyboard()
                .and_then(|k| k.current_focus())
                .is_some_and(|focus| focus.id().same_client_as(&root.id()))
        {
            if let PopupKind::Xdg(surface) = popup {
                surface.send_popup_done();
            }
            return;
        }
        let Ok(grab) = self.popups.grab_popup::<Self>(root, popup, &seat, serial) else {
            // PopupManager has posted the protocol error for stale or
            // out-of-order requests where appropriate.
            return;
        };

        if let Some(keyboard) = seat.get_keyboard() {
            if keyboard.is_grabbed()
                && !(keyboard.has_grab(serial)
                    || keyboard.has_grab(grab.previous_serial().unwrap_or(serial)))
            {
                let mut grab = grab;
                grab.ungrab(PopupUngrabStrategy::All);
                return;
            }
            keyboard.set_focus(self, grab.current_grab(), serial);
            keyboard.set_grab(self, PopupKeyboardGrab::new(&grab), serial);
        }
        if let Some(pointer) = seat.get_pointer() {
            if pointer.is_grabbed()
                && !(pointer.has_grab(serial)
                    || pointer.has_grab(grab.previous_serial().unwrap_or_else(|| grab.serial())))
            {
                let mut grab = grab;
                grab.ungrab(PopupUngrabStrategy::All);
                return;
            }
            pointer.set_grab(self, PopupPointerGrab::new(&grab), serial, Focus::Keep);
        }
        self.pending_frame = true;
    }
}

// Xdg Shell
delegate_xdg_shell!(Smallvil);

fn check_grab(
    seat: &Seat<Smallvil>,
    surface: &WlSurface,
    serial: Serial,
) -> Option<PointerGrabStartData<Smallvil>> {
    let pointer = seat.get_pointer()?;

    // Check that this surface has a click grab.
    if !pointer.has_grab(serial) {
        return None;
    }

    let start_data = pointer.grab_start_data()?;

    let (focus, _) = start_data.focus.as_ref()?;
    // If the focus was for a different surface, ignore the request.
    if !focus.id().same_client_as(&surface.id()) {
        return None;
    }

    Some(start_data)
}

/// Should be called on `WlSurface::commit`
pub fn handle_commit(popups: &mut PopupManager, space: &Space<Window>, surface: &WlSurface) {
    // Handle toplevel commits.
    if let Some(window) = space
        .elements()
        .find(|w| {
            w.toplevel()
                .is_some_and(|toplevel| toplevel.wl_surface() == surface)
        })
        .cloned()
    {
        let initial_configure_sent = with_states(surface, |states| {
            states
                .data_map
                .get::<XdgToplevelSurfaceData>()
                .and_then(|data| data.lock().ok())
                .is_some_and(|data| data.initial_configure_sent)
        });

        if !initial_configure_sent {
            window.toplevel().unwrap().send_configure();
        }
    }

    // Handle popup commits.
    popups.commit(surface);
    if let Some(popup) = popups.find_popup(surface) {
        match popup {
            PopupKind::Xdg(ref xdg) => {
                if !xdg.is_initial_configure_sent() {
                    // NOTE: This should never fail as the initial configure is always
                    // allowed.
                    xdg.send_configure().expect("initial configure failed");
                }
            }
            PopupKind::InputMethod(ref _input_method) => {}
        }
    }
}

impl Smallvil {
    /// Returns true when another window currently blocks interaction with the
    /// supplied toplevel because it was opened as a modal transient.
    pub(crate) fn modal_blocks(&self, window: &Window) -> bool {
        self.modal_child(window).is_some()
    }

    /// Returns the active modal child for a parent, if one exists.
    pub(crate) fn modal_child(&self, parent: &Window) -> Option<Window> {
        self.space
            .elements()
            .rev()
            .find(|child| {
                self.modal_parents.get(*child) == Some(parent) && self.is_visible_window(child)
            })
            .cloned()
    }

    fn set_tour_mode(&mut self, surface: &ToplevelSurface, fullscreen: bool) -> bool {
        let tour = with_states(surface.wl_surface(), |s| {
            s.data_map
                .get::<XdgToplevelSurfaceData>()
                .is_some_and(|data| data.lock().unwrap().app_id.as_deref() == Some("vetrune-tour"))
        });
        if !tour {
            return false;
        }
        let window = self
            .space
            .elements()
            .find(|w| w.toplevel() == Some(surface))
            .cloned();
        let Some(window) = window else { return false };
        self.place_tour(&window, fullscreen);
        true
    }

    fn place_tour(&mut self, window: &Window, fullscreen: bool) {
        let (bounds, size, location) = if fullscreen {
            let size = self.output_size();
            (size, size, (0, 0))
        } else {
            let (width, height) = self.work_area();
            let size = (self.points(740).min(width), self.points(540).min(height));
            (
                (width, height),
                size,
                (
                    (width - size.0) / 2,
                    self.points(32) + (height - size.1) / 2,
                ),
            )
        };
        window.toplevel().unwrap().with_pending_state(|state| {
            state.bounds = Some(bounds.into());
            state.size = Some(size.into());
            if fullscreen {
                state.states.set(xdg_toplevel::State::Fullscreen);
            } else {
                state.states.unset(xdg_toplevel::State::Fullscreen);
            }
        });
        self.space.map_element(window.clone(), location, true);
    }

    fn unconstrain_popup(&self, popup: &PopupSurface) {
        let Ok(root) = find_popup_root_surface(&PopupKind::Xdg(popup.clone())) else {
            return;
        };
        let Some(window) = self.space.elements().find(|w| {
            w.toplevel()
                .is_some_and(|toplevel| toplevel.wl_surface() == &root)
        }) else {
            return;
        };

        let Some(window_geo) = self.space.element_geometry(window) else {
            return;
        };
        let output_geo = self.screen_for(window_geo);

        // The target geometry for the positioner should be relative to its parent's geometry, so
        // we will compute that here.
        let mut target = output_geo;
        target.loc -= get_popup_toplevel_coords(&PopupKind::Xdg(popup.clone()));
        target.loc -= window_geo.loc;

        popup.with_pending_state(|state| {
            state.geometry = state.positioner.get_unconstrained_geometry(target);
        });
    }
}
