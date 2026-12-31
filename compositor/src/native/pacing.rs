//! Scheduling for extended desktops with different refresh rates. All Wayland
//! objects and KMS state remain on the seat thread. Never queue a stale scene
//! behind an in-flight frame: at the deadline take the newest client revisions.
use super::{
    devices::Devices, outputs::Outputs, viewport, vulkan::Presentation, wire, CursorIcon, Exporter,
    Output, Result, Smallvil,
};
use smithay::reexports::calloop::ping::Ping;
use std::time::{Duration, Instant};

#[derive(Default)]
struct Clock {
    next: Option<Instant>,
    period: Duration,
    last: Option<wire::Frame>,
    cursor: Option<[f32; 2]>,
    icon: Option<CursorIcon>,
    animate: bool,
    initialized: bool,
    // Per-pass decisions shared with the callback walk.
    blocked: bool,
    used: bool,
    wake: bool,
    late: bool,
}

impl Clock {
    fn begin(&mut self, now: Instant, refresh: u32, cap: u32) {
        let rate = refresh.min(cap.saturating_mul(1000));
        let rate = if rate == 0 { 60_000 } else { rate };
        let period = Duration::from_nanos(1_000_000_000_000u64.div_ceil(u64::from(rate)));
        if self.period != period {
            self.period = period;
            self.next = None;
        }
        self.blocked = self.next.is_some_and(|next| next > now);
        self.used = false;
        self.wake = false;
        self.late = false;
    }

    fn finish(&mut self, now: Instant) -> Option<Instant> {
        if self.late {
            // The worker pings calloop on completion. Keep a low-frequency
            // watchdog in case the thread exits without sending a reply.
            return Some(now + Duration::from_secs(1));
        }
        if self.used {
            // Preserve phase across small event-loop delays. Never replay
            // missed refreshes after an idle period or a slow frame.
            self.next = Some(
                self.next
                    .filter(|t| *t <= now)
                    .map(|t| t + self.period)
                    .filter(|t| *t > now)
                    .unwrap_or(now + self.period),
            );
        }
        self.wake.then(|| {
            self.next
                .filter(|t| *t > now)
                .unwrap_or(now + Duration::from_millis(2))
        })
    }
}

#[derive(Default)]
pub(super) struct Pacer(Vec<Clock>);

impl Pacer {
    pub(super) fn clear(&mut self) {
        self.0.clear();
    }

    pub(super) fn due(&self, i: usize) -> bool {
        self.0
            .get(i)
            .and_then(|c| c.next)
            .is_none_or(|deadline| deadline <= Instant::now())
    }

    pub(super) fn ready(&self) -> bool {
        !self.0.is_empty() && self.0.iter().all(|clock| clock.initialized)
    }

    // Even a commit without damage can request a callback. Keep the timer
    // armed for that output only, and only while a callback is outstanding.
    pub(super) fn allow(&mut self, i: usize, pending: impl FnOnce() -> bool) -> bool {
        let clock = &mut self.0[i];
        if clock.used {
            return true;
        }
        if !pending() {
            return false;
        }
        if clock.blocked {
            clock.wake = true;
            return false;
        }
        clock.used = true;
        true
    }

    pub(super) fn draw(
        &mut self,
        state: &mut Smallvil,
        devices: &Devices,
        displays: &Outputs,
        targets: &mut [Presentation],
        steps: &[super::bypass::Step],
        layers: &Exporter,
        frame: &wire::Frame,
        pointer: Option<(f64, f64)>,
        icon: CursorIcon,
        wake: &Ping,
    ) -> Result<()> {
        let now = Instant::now();
        self.0.resize_with(targets.len(), Clock::default);
        for (i, (clock, target)) in self.0.iter_mut().zip(targets).enumerate() {
            let mode = &displays.modes[i];
            let out = &displays.waylands[i];
            let context = |e| format!("{} on {}: {e}", mode.name, mode.gpu_name);
            clock.begin(now, mode.refresh, state.power_hz);
            let step = steps[i];
            clock.wake = target.retiring_client();
            if step.deferred {
                clock.wake = true;
                clock.blocked = true;
                continue;
            }
            if step.updated {
                clock.used = true;
                state.presented += 1;
            }
            if step.direct {
                clock.last = None;
                clock.animate = false;
                clock.initialized = true;
                // Poll the submitted flip even if the client stops committing.
                clock.wake = step.updated;
                continue;
            }
            if let Some((more, accepted)) = target
                .completion((!clock.blocked).then_some(wake))
                .map_err(context)?
            {
                state.presented += u64::from(accepted);
                clock.initialized |= accepted;
                clock.animate = more || !accepted;
            }
            let capture = state.capture.wants(out);
            if target.busy() && !capture {
                clock.late = !clock.blocked;
                clock.blocked = true;
                clock.wake = true;
                continue;
            }
            let cursor = local_cursor(out, pointer);
            let local = viewport(state, frame, mode, displays.wallpapers[i].as_ref());
            // Compare only visible layers but preserve off-screen geometry in
            // the renderer. Crossing an edge must not play a close/open pair.
            let mut scene = local.clone();
            scene.layers.retain(|l| {
                let [w, h] = l.destination.unwrap_or([l.width, l.height]);
                let pad = if l.fullscreen || matches!(l.kind, 1 | wire::PANEL) {
                    0
                } else {
                    62
                };
                l.x < local.width as i32 + pad
                    && l.y < local.height as i32 + pad
                    && i64::from(l.x) + i64::from(w) > -i64::from(pad)
                    && i64::from(l.y) + i64::from(h) > -i64::from(pad)
            });
            if !capture {
                if !clock.animate
                    && clock.cursor == cursor
                    && (cursor.is_none() || clock.icon == Some(icon))
                    && clock
                        .last
                        .as_ref()
                        .is_some_and(|old| old.same_scene(&scene))
                {
                    continue;
                }
                if clock.blocked {
                    clock.wake = true;
                    continue;
                }
            }
            let gpu = &devices.get(mode).gpu;
            target.prepare(gpu, &local, layers);
            if target.threaded() && !capture {
                target.dispatch(&local, cursor, icon).map_err(context)?;
                clock.animate = false;
                clock.wake = true;
            } else {
                let request = capture.then_some((&mut state.capture, out));
                let (more, accepted) = target
                    .draw(gpu, &local, cursor, icon, request, !capture)
                    .map_err(context)?;
                clock.wake = more || !accepted || target.retiring_client();
                if !accepted {
                    clock.blocked = true;
                    clock.animate = true;
                    continue;
                }
                state.presented += 1;
                clock.initialized = true;
                clock.animate = more;
            }
            // An early capture is a barrier, not an extra animation tick.
            // Keep the original deadline for the client's next callback.
            clock.used = !clock.blocked;
            // Revisions and geometry are enough for comparison. Don't pin
            // out-of-date client buffers on a slow monitor.
            let empty = std::sync::Arc::new(Vec::new());
            for layer in &mut scene.layers {
                layer.pixels = empty.clone();
            }
            clock.last = Some(scene);
            clock.cursor = cursor;
            clock.icon = Some(icon);
        }
        super::finish_frame(state, &displays.waylands, Some(self));
        state.screens.repaint_at = self.0.iter_mut().filter_map(|c| c.finish(now)).min();
        // New input can arrive before the global power tick. An idle clock
        // bounds event coalescing but does not wake the loop on its own.
        state.screens.event_at = self
            .0
            .iter()
            .filter_map(|c| c.next.filter(|t| *t > now))
            .min();
        Ok(())
    }
}

pub(super) fn local_cursor(output: &Output, pointer: Option<(f64, f64)>) -> Option<[f32; 2]> {
    let (x, y) = pointer?;
    let mode = output.current_mode()?;
    let scale = output.current_scale().fractional_scale();
    let location = output.current_location();
    let x = (x - f64::from(location.x)) * scale;
    let y = (y - f64::from(location.y)) * scale;
    (x >= 0. && y >= 0. && x < f64::from(mode.size.w) && y < f64::from(mode.size.h))
        .then_some([x as f32, y as f32])
}
