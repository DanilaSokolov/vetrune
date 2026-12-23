//! Translation from a native `winit` window to XTest-friendly input packets.
//!
//! The native Metal/Vulkan viewer owns the visible window, while the Linux DE
//! continues to receive input through Xvfb.  Packets deliberately use a tiny
//! wire format so that the transport can stay independent of this module:
//!
//! * `[0, x, y]` is an absolute pointer position in desktop coordinates.
//! * `[1, button, state]` is a mouse button (`state` is `1` for press and `0`
//!   for release).
//! * `[2, keycode, state]` is an X11 keycode (`state` has the same meaning).
//! * `[3, width, height]` updates the logical desktop dimensions used by the
//!   relay for subsequent pointer packets. It is emitted by the viewer when a
//!   received frame changes size, before native input is forwarded.
//!
//! Coordinates are mapped from the letterboxed native window into the logical
//! desktop.  Keyboard codes use the Linux evdev numbering plus eight, which is
//! the X11 keycode numbering used by Xvfb.

use std::collections::BTreeSet;

use winit::event::{ElementState, MouseButton, MouseScrollDelta, TouchPhase, WindowEvent};
use winit::keyboard::{KeyCode, PhysicalKey};

/// Stateful input translator for one native viewer window.
#[derive(Debug, Default)]
pub struct Input {
    pressed: BTreeSet<i32>,
    buttons: BTreeSet<i32>,
    wheel: [f32; 2],
    pointer_inside: bool,
}

impl Input {
    /// Converts one winit event into zero or more XTest packets.
    ///
    /// `window_size` is in physical pixels. `desktop_size` is the logical
    /// desktop size used by the Linux session, normally 1920×1080.
    pub fn event(
        &mut self,
        event: &WindowEvent,
        window_size: [u32; 2],
        desktop_size: [u32; 2],
    ) -> Vec<[i32; 3]> {
        match event {
            WindowEvent::CursorMoved { position, .. } => {
                let Some([x, y]) = map_position_checked(
                    [position.x as f32, position.y as f32],
                    window_size,
                    desktop_size,
                ) else {
                    self.pointer_inside = false;
                    return Vec::new();
                };
                self.pointer_inside = true;
                vec![[0, x, y]]
            }
            WindowEvent::MouseInput { state, button, .. } => {
                if !self.pointer_inside && *state == ElementState::Pressed {
                    return Vec::new();
                }
                mouse_button(*button).map_or_else(Vec::new, |button| {
                    if *state == ElementState::Pressed {
                        self.buttons.insert(button);
                    } else {
                        self.buttons.remove(&button);
                    }
                    vec![[1, button, state_code(*state)]]
                })
            }
            WindowEvent::MouseWheel { delta, phase, .. } => self.wheel(delta, *phase),
            WindowEvent::KeyboardInput { event, .. } => {
                let PhysicalKey::Code(code) = event.physical_key else {
                    return Vec::new();
                };
                let Some(keycode) = x11_keycode(code) else {
                    return Vec::new();
                };
                let state = state_code(event.state);
                if event.state == ElementState::Pressed {
                    self.pressed.insert(keycode);
                } else {
                    self.pressed.remove(&keycode);
                }
                vec![[2, keycode, state]]
            }
            // winit can synthesize releases on X11, but macOS does not. The
            // explicit flush prevents a stuck modifier when the native window
            // loses focus or is closed while a key is held down.
            WindowEvent::Focused(false) => self.release_all(),
            _ => Vec::new(),
        }
    }

    fn release_all(&mut self) -> Vec<[i32; 3]> {
        let mut packets: Vec<[i32; 3]> = self
            .pressed
            .iter()
            .copied()
            .map(|code| [2, code, 0])
            .collect();
        packets.extend(self.buttons.iter().copied().map(|button| [1, button, 0]));
        self.pressed.clear();
        self.buttons.clear();
        self.pointer_inside = false;
        packets
    }

    fn wheel(&mut self, delta: &MouseScrollDelta, phase: TouchPhase) -> Vec<[i32; 3]> {
        if matches!(phase, TouchPhase::Ended | TouchPhase::Cancelled) {
            return Vec::new();
        }

        let [mut horizontal, mut vertical] = match delta {
            MouseScrollDelta::LineDelta(x, y) => [*x, *y],
            // A trackpad reports pixels. About 40 physical pixels is one
            // traditional X11 wheel notch. Fractional notches are retained
            // between events so slow trackpad scrolling is not lost.
            MouseScrollDelta::PixelDelta(p) => [p.x as f32 / 40., p.y as f32 / 40.],
        };
        horizontal += self.wheel[0];
        vertical += self.wheel[1];
        self.wheel = [horizontal.fract(), vertical.fract()];

        let mut packets = Vec::new();
        append_wheel(&mut packets, horizontal, 6, 7);
        append_wheel(&mut packets, vertical, 4, 5);
        packets
    }
}

fn state_code(state: ElementState) -> i32 {
    i32::from(state == ElementState::Pressed)
}

fn append_wheel(packets: &mut Vec<[i32; 3]>, amount: f32, positive: i32, negative: i32) {
    let count = amount.abs().floor() as usize;
    let button = if amount >= 0. { positive } else { negative };
    // XTest has no fractional wheel event. A bounded packet count protects
    // against a single large or malformed delta flooding the X server.
    for _ in 0..count.min(32) {
        packets.push([1, button, 1]);
        packets.push([1, button, 0]);
    }
}

fn mouse_button(button: MouseButton) -> Option<i32> {
    Some(match button {
        MouseButton::Left => 1,
        MouseButton::Middle => 2,
        MouseButton::Right => 3,
        MouseButton::Back => 8,
        MouseButton::Forward => 9,
        MouseButton::Other(button) => i32::from(button),
    })
}

fn map_position_checked(
    position: [f32; 2],
    window: [u32; 2],
    desktop: [u32; 2],
) -> Option<[i32; 2]> {
    let ww = window[0].max(1) as f32;
    let wh = window[1].max(1) as f32;
    let dw = desktop[0].max(1) as f32;
    let dh = desktop[1].max(1) as f32;
    let scale = (ww / dw).min(wh / dh);
    let ox = (ww - dw * scale) * 0.5;
    let oy = (wh - dh * scale) * 0.5;
    if position[0] < ox
        || position[1] < oy
        || position[0] >= ox + dw * scale
        || position[1] >= oy + dh * scale
    {
        return None;
    }
    let x = ((position[0] - ox) / scale).round();
    let y = ((position[1] - oy) / scale).round();
    Some([x.clamp(0., dw - 1.) as i32, y.clamp(0., dh - 1.) as i32])
}

/// Maps winit's physical `KeyCode` to Linux evdev+8/X11 keycodes.
pub fn x11_keycode(code: KeyCode) -> Option<i32> {
    use KeyCode::*;
    let evdev = match code {
        Escape => 1,
        Digit1 => 2,
        Digit2 => 3,
        Digit3 => 4,
        Digit4 => 5,
        Digit5 => 6,
        Digit6 => 7,
        Digit7 => 8,
        Digit8 => 9,
        Digit9 => 10,
        Digit0 => 11,
        Minus => 12,
        Equal => 13,
        Backspace => 14,
        Tab => 15,
        KeyQ => 16,
        KeyW => 17,
        KeyE => 18,
        KeyR => 19,
        KeyT => 20,
        KeyY => 21,
        KeyU => 22,
        KeyI => 23,
        KeyO => 24,
        KeyP => 25,
        BracketLeft => 26,
        BracketRight => 27,
        Enter => 28,
        ControlLeft => 29,
        KeyA => 30,
        KeyS => 31,
        KeyD => 32,
        KeyF => 33,
        KeyG => 34,
        KeyH => 35,
        KeyJ => 36,
        KeyK => 37,
        KeyL => 38,
        Semicolon => 39,
        Quote => 40,
        Backquote => 41,
        ShiftLeft => 42,
        Backslash => 43,
        KeyZ => 44,
        KeyX => 45,
        KeyC => 46,
        KeyV => 47,
        KeyB => 48,
        KeyN => 49,
        KeyM => 50,
        Comma => 51,
        Period => 52,
        Slash => 53,
        ShiftRight => 54,
        NumpadMultiply => 55,
        AltLeft => 56,
        Space => 57,
        CapsLock => 58,
        F1 => 59,
        F2 => 60,
        F3 => 61,
        F4 => 62,
        F5 => 63,
        F6 => 64,
        F7 => 65,
        F8 => 66,
        F9 => 67,
        F10 => 68,
        NumLock => 69,
        ScrollLock => 70,
        Numpad7 => 71,
        Numpad8 => 72,
        Numpad9 => 73,
        NumpadSubtract => 74,
        Numpad4 => 75,
        Numpad5 => 76,
        Numpad6 => 77,
        NumpadAdd => 78,
        Numpad1 => 79,
        Numpad2 => 80,
        Numpad3 => 81,
        Numpad0 => 82,
        NumpadDecimal => 83,
        F11 => 87,
        F12 => 88,
        NumpadEnter => 96,
        ControlRight => 97,
        NumpadDivide => 98,
        AltRight => 100,
        Home => 102,
        ArrowUp => 103,
        PageUp => 104,
        ArrowLeft => 105,
        ArrowRight => 106,
        End => 107,
        ArrowDown => 108,
        PageDown => 109,
        Insert => 110,
        Delete => 111,
        SuperLeft => 125,
        SuperRight => 126,
        ContextMenu => 127,
        _ => return None,
    };
    Some(evdev + 8)
}
