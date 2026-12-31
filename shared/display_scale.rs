//! Session scale shared by native apps and the compositor. Read preferences
//! at startup and on change notifications, never on the render hot path.
#[path = "display.rs"]
mod metrics;
pub use metrics::*;
use std::sync::{
    OnceLock,
    atomic::{AtomicU32, Ordering},
};

pub const FILE: &str = "interface-scale";

pub const X11_FILE: &str = "xwayland-scale";

/// A single X server has one pixel grid for all applications and outputs.
pub fn x11_whole_ui() -> bool {
    !std::fs::read_to_string(crate::preferences::path(X11_FILE))
        .is_ok_and(|mode| mode.trim() == "native")
}

fn read() -> u32 {
    std::fs::read_to_string(crate::preferences::path(FILE))
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok())
        .filter(|n| (750..=3000).contains(n))
        .unwrap_or(0)
}

fn value() -> &'static AtomicU32 {
    static VALUE: OnceLock<AtomicU32> = OnceLock::new();
    VALUE.get_or_init(|| AtomicU32::new(read()))
}

pub fn reload() -> bool {
    let next = read();
    value().swap(next, Ordering::Relaxed) != next
}

pub fn override_tenths() -> Option<u32> {
    let n = value().load(Ordering::Relaxed);
    (n != 0).then_some(n)
}

pub fn scale(w: u32, h: u32) -> f32 {
    override_tenths().map_or_else(|| automatic(w, h), |n| n as f32 / 1000.)
}
