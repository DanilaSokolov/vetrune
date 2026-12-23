//! Inactivity policy for a native DRM session.
//!
//! The caller arms one calloop timer with [`Idle::deadline`]. Input handlers
//! call [`Idle::input`] and the timer callback calls [`Idle::poll`]. There is
//! no per-frame polling and the policy is disabled when the preference says
//! so or when the compositor is already locked.

use crate::{Smallvil, preferences};
use std::time::{Duration, Instant};

const KEY: &str = "idle-lock";
const MIN_SECONDS: u64 = 60;
const MAX_SECONDS: u64 = 7 * 24 * 60 * 60;

#[derive(Clone, Copy)]
struct Settings {
    enabled: bool,
    seconds: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            seconds: 900,
        }
    }
}

pub struct Idle {
    settings: Settings,
    last_input: Instant,
    attempted: bool,
}

impl Default for Idle {
    fn default() -> Self {
        Self {
            settings: Settings::default(),
            last_input: Instant::now(),
            attempted: false,
        }
    }
}

impl Idle {
    pub fn new() -> Self {
        let mut idle = Self::default();
        idle.reload();
        idle
    }

    pub fn reload(&mut self) {
        self.settings = std::fs::read(preferences::path(KEY))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
            .map(|value| Settings {
                enabled: value
                    .get("enabled")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
                seconds: value
                    .get("seconds")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(900)
                    .clamp(MIN_SECONDS, MAX_SECONDS),
            })
            .unwrap_or_default();
        self.input();
    }

    pub fn input(&mut self) {
        self.last_input = Instant::now();
        self.attempted = false;
    }

    /// Return the delay for the next timer wakeup. The caller should arm a
    /// one-shot timer using this value and re-arm it after every callback.
    pub fn deadline(&self) -> Option<Duration> {
        if !self.settings.enabled || self.attempted {
            return None;
        }
        Some(Duration::from_secs(self.settings.seconds).saturating_sub(self.last_input.elapsed()))
    }

    /// Lock once when the configured timeout expires. A locked session remains
    /// quiet until the first input event resets the policy.
    pub fn poll(&mut self, state: &mut Smallvil) -> bool {
        if !self.settings.enabled
            || self.attempted
            || state.lock.is_some()
            || self.last_input.elapsed() < Duration::from_secs(self.settings.seconds)
        {
            return false;
        }
        self.attempted = true;
        state.lock_session()
    }
}
