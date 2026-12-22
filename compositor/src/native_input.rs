//! Native Linux input source for the DRM/KMS compositor.
//!
//! The winit backend is deliberately kept for the Docker and desktop-preview
//! paths.  A DRM session has no X11 or winit input source, so this module
//! registers libinput with the compositor's calloop and feeds the same input
//! state machine used by the preview backend.

use smithay::{
    backend::{
        input::{Event, InputEvent, KeyState, KeyboardKeyEvent, PointerMotionEvent},
        libinput::{LibinputInputBackend, LibinputSessionInterface},
        session::{Session, libseat::LibSeatSession},
    },
    reexports::{calloop::LoopHandle, input::Libinput},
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
        let _ = handle_vt_switch(&event, &data.state, &mut vt_session);
        if data.state.lock.is_some() || !handle_relative_motion(&event, &mut data.state) {
            data.state.process_input_event(event);
        }
        data.state.pending_frame = true;
    })?;
    Ok(control)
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
