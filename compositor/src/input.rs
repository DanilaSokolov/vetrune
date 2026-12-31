use smithay::{
    backend::input::{
        AbsolutePositionEvent, Axis, AxisSource, ButtonState, Event, InputBackend, InputEvent,
        KeyState, KeyboardKeyEvent, PointerAxisEvent, PointerButtonEvent,
    },
    input::{
        keyboard::{FilterResult, Layout, XkbConfig},
        pointer::{AxisFrame, ButtonEvent, MotionEvent},
    },
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::SERIAL_COUNTER,
};

use crate::{
    control::{is_managed_window, is_override_redirect, send_window_configure, window_surface},
    keyboard::{Action, Keyboard},
    state::Smallvil,
};

impl Smallvil {
    pub(crate) fn reload_keyboard(&mut self) -> Result<(), String> {
        let next = Keyboard::load()?;
        let layout = if self.layout_name() == "RU" { 1 } else { 0 };
        let old_options = self.keyboard.caps_lock.xkb_options();
        let new_options = next.caps_lock.xkb_options();
        let keyboard = self
            .seat
            .get_keyboard()
            .ok_or_else(|| "keyboard is unavailable".to_owned())?;

        if old_options != new_options {
            keyboard
                .set_xkb_config(
                    self,
                    XkbConfig {
                        layout: "us,ru",
                        options: new_options,
                        ..Default::default()
                    },
                )
                .map_err(|error| format!("cannot apply keyboard map: {error:?}"))?;
            keyboard.with_xkb_state(self, |mut state| state.set_layout(Layout(layout)));
        }
        keyboard.change_repeat_info(next.rate, next.delay);
        self.alt_tab_cycle.clear();
        self.keyboard = next;
        self.pending_frame = true;
        Ok(())
    }

    pub fn process_input_event<I: InputBackend>(&mut self, event: InputEvent<I>) {
        if let Some(lock) = &mut self.lock {
            if let InputEvent::Keyboard { event } = event {
                lock.key(event.key_code(), event.state() == KeyState::Pressed);
            }
            return;
        }
        match event {
            InputEvent::Keyboard { event, .. } => {
                let serial = SERIAL_COUNTER.next_serial();
                let time = Event::time_msec(&event);
                let keycode = event.key_code();
                let key_state = event.state();
                let exclusive = self.layers.exclusive_keyboard(self);
                let keyboard = self.seat.get_keyboard().unwrap();

                // An exclusive layer keeps keyboard focus while it has a
                // real buffer. This is intentionally skipped while locked by
                // LayerManager::exclusive_keyboard.
                if let Some(surface) = exclusive {
                    if keyboard.current_focus().as_ref() != Some(&surface) {
                        keyboard.set_focus(self, Some(surface), serial);
                    }
                }

                // Feed XKB exactly once. Remember intercepted physical keys even
                // if the modifier or keyboard group changes before key-up.
                let action = keyboard.input(
                    self,
                    keycode,
                    key_state,
                    serial,
                    time,
                    |state, mods, key| {
                        let code = keycode.raw();
                        // Keep the snapshot while a configured cycling chord is held.
                        // Changing Shift can reverse the direction without ending the cycle.
                        if !state.alt_tab_cycle.is_empty()
                            && ![Action::Next, Action::Previous].iter().any(|a| {
                                state.keyboard.bindings.get(a).is_some_and(|b| {
                                    (mods.ctrl, mods.alt, mods.logo) == (b.ctrl, b.alt, b.logo)
                                })
                            })
                        {
                            state.alt_tab_cycle.clear();
                        }
                        if key_state == KeyState::Released {
                            return if state.swallowed.remove(&code) {
                                FilterResult::Intercept(None)
                            } else {
                                FilterResult::Forward
                            };
                        }
                        if state.swallowed.contains(&code) {
                            return FilterResult::Intercept(None);
                        }
                        let sym = key
                            .raw_latin_sym_or_raw_current_sym()
                            .unwrap_or_else(|| key.modified_sym())
                            .raw();
                        if state.overview && sym == 0xff1b {
                            state.swallowed.insert(code);
                            return FilterResult::Intercept(Some(Action::Overview));
                        }
                        let action = state
                            .keyboard
                            .resolve(sym, mods.ctrl, mods.alt, mods.shift, mods.logo);
                        let action = action.filter(|action| {
                            !matches!(action, Action::Lock) || crate::lock::available()
                        });
                        if let Some(action) = action {
                            state.swallowed.insert(code);
                            FilterResult::Intercept(Some(action))
                        } else {
                            FilterResult::Forward
                        }
                    },
                );
                if let Some(Some(action)) = action {
                    match action {
                        Action::Lock => {
                            self.lock_session();
                        }
                        Action::Layout => self.toggle_layout(),
                        Action::Next => self.cycle_focus(false),
                        Action::Previous => self.cycle_focus(true),
                        Action::Desktop => self.toggle_desktop(),
                        Action::Overview => self.toggle_overview(),
                        Action::Workspace1 => self.set_workspace(0),
                        Action::Workspace2 => self.set_workspace(1),
                        Action::Workspace3 => self.set_workspace(2),
                        Action::Workspace4 => self.set_workspace(3),
                        Action::WorkspaceNext => self.switch_workspace(1),
                        Action::WorkspacePrevious => self.switch_workspace(-1),
                        Action::TileLeft => self.tile_active(false),
                        Action::TileRight => self.tile_active(true),
                        Action::Zoom => self.toggle_zoom(),
                        Action::Fullscreen => {
                            if let Some(w) = self.active_window() {
                                self.toggle_fullscreen(&w);
                            }
                        }
                        Action::Minimize => {
                            if let Some(w) = self.active_window() {
                                self.minimize_window(&w);
                            }
                        }
                        Action::Close => {
                            if let Some(w) = self.active_window() {
                                self.close_window(&w);
                            }
                        }
                        Action::Apps => self.launch("vetrune-apps"),
                        Action::Files => self.launch("vetrune-files"),
                        Action::Terminal => self.launch("vetrune-terminal"),
                        Action::Settings => self.launch("vetrune-settings"),
                        Action::Displays => self.launch("vetrune-displays"),
                    }
                }
            }
            InputEvent::PointerMotion { .. } => {}
            InputEvent::PointerMotionAbsolute { event, .. } => {
                let bounds = self.desktop_rect();
                let pos = self.constrain_pointer(
                    event.position_transformed(bounds.size) + bounds.loc.to_f64(),
                );

                let serial = SERIAL_COUNTER.next_serial();

                let pointer = self.seat.get_pointer().unwrap();

                let under = self.surface_under(pos);

                pointer.motion(
                    self,
                    under,
                    &MotionEvent {
                        location: pos,
                        serial,
                        time: event.time_msec(),
                    },
                );
                pointer.frame(self);
            }
            InputEvent::PointerButton { event, .. } => {
                let pointer = self.seat.get_pointer().unwrap();
                let keyboard = self.seat.get_keyboard().unwrap();

                let serial = SERIAL_COUNTER.next_serial();

                let button = event.button_code();

                let button_state = event.state();

                // Overview is a compositor-owned selection surface. A click
                // restores the normal layout before forwarding focus, so a
                // title-bar click cannot accidentally start a resize grab.
                if ButtonState::Pressed == button_state && self.overview {
                    if let Some((window, _)) =
                        self.visible_element_under(pointer.current_location())
                    {
                        if is_managed_window(window)
                            && self.workspace_of(window) == self.current_workspace
                        {
                            let selected = window.clone();
                            self.exit_overview();
                            self.focus_window(&selected);
                            return;
                        }
                    }
                    self.exit_overview();
                    return;
                }

                if button_state == ButtonState::Pressed && !pointer.is_grabbed() && !self.panel_menu {
                    if let Some(modal) = self.visible_element_under(pointer.current_location())
                        .and_then(|(w, _)| self.modal_child(w)) {
                        self.focus_window(&modal);
                        return;
                    }
                }
                if self.caption_button(ButtonEvent {
                    button,
                    state: button_state,
                    serial,
                    time: event.time_msec(),
                }) {
                    return;
                }
                if ButtonState::Pressed == button_state && !pointer.is_grabbed() {
                    if let Some(surface) = self.layers.exclusive_keyboard(self) {
                        keyboard.set_focus(self, Some(surface), serial);
                    } else if let Some(surface) = self
                        .layers
                        .focusable_under(self, pointer.current_location())
                    {
                        keyboard.set_focus(self, Some(surface), serial);
                    } else if self.panel_menu {
                        keyboard.set_focus(self, self.menubar_surface.clone(), serial);
                    } else if self.overlay_at(pointer.current_location()) {
                        keyboard.set_focus(self, self.shell.clone(), serial);
                    } else if let Some((window, _loc)) = self
                        .visible_element_under(pointer.current_location())
                        .map(|(w, p)| (w.clone(), p))
                    {
                        if is_managed_window(&window) {
                            // `focus_window` handles both native xdg and X11
                            // windows, and deliberately ignores
                            // override-redirect surfaces.
                            self.focus_window(&window);
                        } else if self.is_shell_window(&window) {
                            keyboard.set_focus(self, window_surface(&window), serial);
                        }
                        self.space.elements().for_each(|window| {
                            if is_override_redirect(window) {
                                return;
                            }
                            send_window_configure(window);
                        });
                    } else {
                        self.space.elements().for_each(|window| {
                            if is_override_redirect(window) {
                                return;
                            }
                            if is_managed_window(window) {
                                window.set_activated(false);
                            }
                            send_window_configure(window);
                        });
                        keyboard.set_focus(self, Option::<WlSurface>::None, serial);
                    }
                };

                pointer.button(
                    self,
                    &ButtonEvent {
                        button,
                        state: button_state,
                        serial,
                        time: event.time_msec(),
                    },
                );
                pointer.frame(self);
            }
            InputEvent::PointerAxis { event, .. } => {
                let source = event.source();

                let horizontal_amount = event.amount(Axis::Horizontal).unwrap_or_else(|| {
                    event.amount_v120(Axis::Horizontal).unwrap_or(0.0) * 15.0 / 120.
                });
                let vertical_amount = event.amount(Axis::Vertical).unwrap_or_else(|| {
                    event.amount_v120(Axis::Vertical).unwrap_or(0.0) * 15.0 / 120.
                });
                let horizontal_amount_discrete = event.amount_v120(Axis::Horizontal);
                let vertical_amount_discrete = event.amount_v120(Axis::Vertical);

                let mut frame = AxisFrame::new(event.time_msec()).source(source);
                if horizontal_amount != 0.0 {
                    frame = frame.value(Axis::Horizontal, horizontal_amount);
                    if let Some(discrete) = horizontal_amount_discrete {
                        frame = frame.v120(Axis::Horizontal, discrete as i32);
                    }
                }
                if vertical_amount != 0.0 {
                    frame = frame.value(Axis::Vertical, vertical_amount);
                    if let Some(discrete) = vertical_amount_discrete {
                        frame = frame.v120(Axis::Vertical, discrete as i32);
                    }
                }

                if source == AxisSource::Finger {
                    if event.amount(Axis::Horizontal) == Some(0.0) {
                        frame = frame.stop(Axis::Horizontal);
                    }
                    if event.amount(Axis::Vertical) == Some(0.0) {
                        frame = frame.stop(Axis::Vertical);
                    }
                }

                let pointer = self.seat.get_pointer().unwrap();
                pointer.axis(self, frame);
                pointer.frame(self);
            }
            _ => {}
        }
    }

    fn launch(&mut self, command: &str) {
        if matches!(
            command,
            "vetrune-apps" | "vetrune-settings" | "vetrune-displays"
        ) {
            let list = self.control("list");
            for line in list.lines() {
                let mut fields = line.split('\t');
                if let (Some(id), Some(class)) = (fields.next(), fields.next()) {
                    if class != command {
                        continue;
                    }
                    let active = fields.nth(1) == Some("active");
                    let action = if active && command == "vetrune-apps" {
                        "close"
                    } else {
                        "activate"
                    };
                    self.control(&format!("{action} {id}"));
                    return;
                }
            }
        }
        let mut process = if command == "vetrune-displays" {
            let mut settings = self.client("vetrune-settings");
            settings.arg("--displays");
            settings
        } else {
            self.client(command)
        };
        if command == "vetrune-apps" {
            process.arg("--search");
        } else if matches!(command, "vetrune-settings" | "vetrune-displays") {
            process.env_remove("VETRUNE_CAN_LOCK");
            if crate::lock::available() {
                process.env("VETRUNE_CAN_LOCK", "1");
            }
        }
        match process.spawn() {
            Ok(mut child) => {
                std::thread::spawn(move || child.wait());
            }
            Err(error) => eprintln!("{command}: {error}"),
        }
    }

    fn cycle_focus(&mut self, backwards: bool) {
        let candidates: Vec<_> = self
            .space
            .elements()
            .rev()
            .filter(|window| is_managed_window(window) && self.is_visible_window(window))
            .cloned()
            .collect();
        if candidates.is_empty() {
            return;
        }

        let reset = self.alt_tab_cycle.len() != candidates.len()
            || self
                .alt_tab_cycle
                .iter()
                .any(|window| !candidates.contains(window));
        if reset {
            self.alt_tab_cycle = candidates;
            let current = self.active_window();
            self.alt_tab_index = current
                .as_ref()
                .and_then(|window| self.alt_tab_cycle.iter().position(|item| item == window))
                .unwrap_or(0);
        }

        let len = self.alt_tab_cycle.len();
        self.alt_tab_index = if backwards {
            (self.alt_tab_index + len - 1) % len
        } else {
            (self.alt_tab_index + 1) % len
        };
        if let Some(window) = self.alt_tab_cycle.get(self.alt_tab_index).cloned() {
            self.focus_window(&window);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Action;
    use smithay::input::keyboard::keysyms;
    #[test]
    fn shortcuts_preserve_regular_input() {
        let keyboard = crate::keyboard::Keyboard::default();
        assert_eq!(
            keyboard.resolve(keysyms::KEY_Tab, false, false, false, false),
            None
        );
        assert_eq!(
            keyboard.resolve(keysyms::KEY_Tab, false, true, true, false),
            Some(Action::Previous)
        );
        assert_eq!(
            keyboard.resolve(keysyms::KEY_space, true, true, true, false),
            None
        );
        assert_eq!(
            keyboard.resolve(keysyms::KEY_space, true, false, true, false),
            Some(Action::Layout)
        );
        assert_eq!(
            keyboard.resolve(keysyms::KEY_d, false, false, false, false),
            None
        );
    }
}
