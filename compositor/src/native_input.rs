//! Native Linux input source for the DRM/KMS compositor.
//!
//! The winit backend is deliberately kept for the Docker and desktop-preview
//! paths.  A DRM session has no X11 or winit input source, so this module
//! registers libinput with the compositor's calloop and feeds the same input
//! state machine used by the preview backend.

use smithay::{
    backend::{
        input::{
            Event, GestureBeginEvent, GestureEndEvent,
            GestureSwipeUpdateEvent, InputEvent, KeyState, KeyboardKeyEvent, PointerMotionEvent,
        },
        libinput::{LibinputInputBackend, LibinputSessionInterface},
        session::{libseat::LibSeatSession, Session},
    },
    reexports::{
        calloop::LoopHandle,
        input::{Device, DeviceCapability, Libinput},
    },
};

use crate::CalloopData;

/// Build and register the libinput source for a native seat.
///
/// The returned context is a reference-counted libinput handle.  It shares the
/// underlying context with the registered source, which lets the DRM session
/// suspend or resume devices when libseat sends a pause/activate notification.
/// The caller must retain it for the lifetime of the compositor.
pub fn init<'a>(
    handle: &LoopHandle<'a, CalloopData>,
    session: LibSeatSession,
) -> Result<Libinput, Box<dyn std::error::Error>> {
    let seat = session.seat();
    let mut vt_session = session.clone();
    let mut context = Libinput::new_with_udev(LibinputSessionInterface::from(session));
    context
        .udev_assign_seat(&seat)
        .map_err(|_| format!("libinput could not assign seat {seat}"))?;

    let control = context.clone();
    let backend = LibinputInputBackend::new(context);
    handle.insert_source(backend, move |event, _, data| {
        // Any input is a wake request for a connector suspended by DPMS.
        // Restore power before the next lock/application frame is rendered.
        data.state.screens.wake_dpms();
        if !matches!(&event, InputEvent::DeviceAdded { .. } | InputEvent::DeviceRemoved { .. }) {
            if let Some(idle) = &mut data.idle {
                idle.input();
            }
        }
        data.touchpads.handle_device(&event);
        data.touchpads.handle_gesture(&event, &mut data.state);
        let _ = handle_vt_switch(&event, &data.state, &mut vt_session);
        if data.state.lock.is_some() || !handle_relative_motion(&event, &mut data.state) {
            data.state.process_input_event(event);
        }
        data.state.pending_frame = true;
    })?;
    Ok(control)
}

/// Apply the user's touchpad preferences as each device appears. Libinput
/// owns the actual filtering, which keeps tap, natural scrolling and
/// disable-while-typing behaviour consistent with native Linux clients.
/// Unsupported properties are deliberately ignored for mice and older
/// touchpads.
fn configure_device(
    event: &InputEvent<LibinputInputBackend>,
    config: TouchpadConfig,
) -> Option<Device> {
    let InputEvent::DeviceAdded { device } = event else {
        return None;
    };
    let mut device = device.clone();
    // `Touch` means a touchscreen in libinput. Touchpads expose their
    // capabilities through the tap and natural-scroll configuration APIs.
    if !device.has_capability(DeviceCapability::Pointer) || device.config_tap_finger_count() == 0 {
        return None;
    }
    apply_config(&mut device, config);
    Some(device)
}

fn apply_config(device: &mut Device, config: TouchpadConfig) {
    let _ = device.config_tap_set_enabled(config.tap_to_click);
    let _ = device.config_scroll_set_natural_scroll_enabled(config.natural_scroll);
    let _ = device.config_accel_set_speed(config.pointer_speed);
    let _ = device.config_dwt_set_enabled(config.disable_while_typing);
}

/// Runtime touchpad state kept by the DRM input source. Settings writes call
/// `reload`, so changes take effect without reconnecting the device.
pub struct Touchpads {
    devices: Vec<Device>,
    config: TouchpadConfig,
    swipe: Option<Swipe>,
}

#[derive(Default)]
struct Swipe {
    x: f64,
    y: f64,
}

impl Touchpads {
    pub fn new() -> Self {
        Self {
            devices: Vec::new(),
            config: TouchpadConfig::load(),
            swipe: None,
        }
    }

    pub fn reload(&mut self) {
        self.config = TouchpadConfig::load();
        for device in &mut self.devices {
            apply_config(device, self.config);
        }
    }

    pub fn handle_device(&mut self, event: &InputEvent<LibinputInputBackend>) {
        if let InputEvent::DeviceRemoved { device } = event {
            self.devices
                .retain(|known| known.sysname() != device.sysname());
        }
        if let Some(device) = configure_device(event, self.config) {
            self.devices
                .retain(|known| known.sysname() != device.sysname());
            self.devices.push(device);
        }
    }

    pub fn handle_gesture(
        &mut self,
        event: &InputEvent<LibinputInputBackend>,
        state: &mut crate::Smallvil,
    ) {
        if state.lock.is_some() {
            self.swipe = None;
            return;
        }
        match event {
            InputEvent::GestureSwipeBegin { event } => {
                self.swipe = (self.config.gestures && event.fingers() == 3).then(Swipe::default);
            }
            InputEvent::GestureSwipeUpdate { event } => {
                let Some(swipe) = &mut self.swipe else { return };
                swipe.x += event.delta_x();
                swipe.y += event.delta_y();
            }
            InputEvent::GestureSwipeEnd { event } => {
                let Some(swipe) = self.swipe.take() else { return };
                if event.cancelled() || swipe.x.abs().max(swipe.y.abs()) < 80.0 { return; }
                if swipe.x.abs() >= swipe.y.abs() {
                    state.switch_workspace(if swipe.x > 0.0 { -1 } else { 1 });
                } else if (swipe.y < 0.0) != state.overview {
                    state.toggle_overview();
                }
            }
            _ => {}
        }
    }
}

#[derive(Clone, Copy)]
struct TouchpadConfig {
    gestures: bool,
    tap_to_click: bool,
    natural_scroll: bool,
    pointer_speed: f64,
    disable_while_typing: bool,
}

impl Default for TouchpadConfig {
    fn default() -> Self {
        Self {
            gestures: true,
            tap_to_click: true,
            natural_scroll: true,
            pointer_speed: 0.0,
            disable_while_typing: true,
        }
    }
}

impl TouchpadConfig {
    fn load() -> Self {
        let mut result = Self::default();
        let Ok(text) = std::fs::read_to_string(crate::preferences::path("settings")) else {
            return result;
        };
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            match key.trim() {
                "gestures" => result.gestures = parse_bool(value, result.gestures),
                "tap_to_click" => result.tap_to_click = parse_bool(value, result.tap_to_click),
                "natural_scroll" => {
                    result.natural_scroll = parse_bool(value, result.natural_scroll)
                }
                "disable_while_typing" => {
                    result.disable_while_typing = parse_bool(value, result.disable_while_typing)
                }
                "pointer_speed" => {
                    result.pointer_speed =
                        value.trim().parse::<f64>().ok().filter(|v|v.is_finite()).unwrap_or(0.0).clamp(-1.0, 1.0)
                }
                _ => {}
            }
        }
        result
    }
}

fn parse_bool(value: &str, fallback: bool) -> bool {
    match value.trim() {
        "1" | "true" | "yes" | "on" => true,
        "0" | "false" | "no" | "off" => false,
        _ => fallback,
    }
}

// Key releases can go to another VT after a seat switch.
pub fn release_keys(state: &mut crate::Smallvil) {
    if let Some(keyboard) = state.seat.get_keyboard() {
        let time = state.start_time.elapsed().as_millis() as u32;
        for key in keyboard.pressed_keys() {
            let serial = smithay::utils::SERIAL_COUNTER.next_serial();
            keyboard.input::<(), _>(state, key, KeyState::Released, serial, time, |_, _, _| {
                smithay::input::keyboard::FilterResult::Forward
            });
        }
    }
    state.swallowed.clear();
    state.alt_tab_cycle.clear();
}

/// Intercept the conventional Ctrl+Alt+Fn VT switch chord.
///
/// libinput reports Linux evdev keycodes offset by eight, as required by the
/// Smithay keyboard API.  We still forward the events to the compositor so
/// its XKB state remains correct.  libseat performs the actual switch and
/// sends the resulting activate/pause event through its notifier.
fn handle_vt_switch<I>(
    event: &InputEvent<I>,
    state: &crate::Smallvil,
    session: &mut LibSeatSession,
) -> bool
where
    I: smithay::backend::input::InputBackend,
{
    let InputEvent::Keyboard { event } = event else {
        return false;
    };
    let key = event.key_code().raw();
    let pressed = event.state() == KeyState::Pressed;
    if !pressed || !matches!(key, 67..=76 | 95 | 96) {
        return false;
    }

    // The state machine already tracks the active modifiers through XKB.  A
    // small physical-key check avoids depending on the current keyboard group
    // while the user is switching VTs.
    let modifiers = state
        .seat
        .get_keyboard()
        .map(|keyboard| keyboard.modifier_state())
        .unwrap_or_default();
    let ctrl_down = modifiers.ctrl;
    let alt_down = modifiers.alt;
    if !(ctrl_down && alt_down) {
        return false;
    }
    let vt = match key {
        67..=76 => (key - 66) as i32,
        95 => 11,
        96 => 12,
        _ => return false,
    };
    session.change_vt(vt).is_ok()
}

/// Translate a relative libinput motion into the compositor's absolute
/// pointer position.  Smithay's winit path reports absolute coordinates, while
/// a real mouse or touchpad reports deltas.  Keep the pointer inside the connected
/// outputs and send one complete pointer frame for each libinput event.
fn handle_relative_motion<I>(event: &InputEvent<I>, state: &mut crate::Smallvil) -> bool
where
    I: smithay::backend::input::InputBackend,
{
    let InputEvent::PointerMotion { event } = event else {
        return false;
    };
    let pointer = state.seat.get_pointer().unwrap();
    let current = pointer.current_location();
    let location =
        state.constrain_pointer((current.x + event.delta_x(), current.y + event.delta_y()).into());
    let serial = smithay::utils::SERIAL_COUNTER.next_serial();
    let under = state.surface_under(location);
    pointer.motion(
        state,
        under,
        &smithay::input::pointer::MotionEvent {
            location,
            serial,
            time: event.time_msec(),
        },
    );
    pointer.frame(state);
    true
}
