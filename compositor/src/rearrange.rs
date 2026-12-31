//! Window and seat geometry migration for physical and nested outputs.
//!
//! Output discovery owns the `wl_output` objects.  This module only migrates
//! compositor-owned geometry and sends fresh xdg-shell/X11 configurations to
//! the clients, so it is safe to call after the Space has been remapped.

use crate::{
    control::{is_fullscreen_window, is_minimized_window},
    monitors::Monitor,
    Smallvil,
};
use smithay::{
    desktop::Window,
    utils::{Logical, Point, Rectangle},
};

type Rect = Rectangle<i32, Logical>;

fn rect(monitor: &Monitor) -> Rect {
    Rectangle::new(
        (monitor.x, monitor.y).into(),
        (monitor.mode.width as i32, monitor.mode.height as i32).into(),
    )
}

fn overlap(a: Rect, b: Rect) -> i64 {
    a.intersection(b)
        .map(|r| i64::from(r.size.w.max(0)) * i64::from(r.size.h.max(0)))
        .unwrap_or(0)
}

fn distance(a: Rect, b: Rect) -> f64 {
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

fn owner<'a>(
    position: Point<i32, Logical>,
    size: (i32, i32),
    monitors: &'a [Monitor],
) -> Option<&'a Monitor> {
    let window = Rectangle::new(position, size.into());
    monitors.iter().max_by(|a, b| {
        overlap(rect(a), window)
            .cmp(&overlap(rect(b), window))
            .then_with(|| {
                distance(rect(a), window)
                    .total_cmp(&distance(rect(b), window))
                    .reverse()
            })
    })
}

fn same_or_nearest<'a>(old: &Monitor, new: &'a [Monitor]) -> Option<&'a Monitor> {
    new.iter()
        .find(|candidate| candidate.name == old.name)
        .or_else(|| {
            new.iter().min_by(|a, b| {
                distance(rect(a), rect(old)).total_cmp(&distance(rect(b), rect(old)))
            })
        })
}

fn remap_rect(value: Rect, old: &[Monitor], new: &[Monitor]) -> Rect {
    let Some(source) = owner(value.loc, (value.size.w.max(1), value.size.h.max(1)), old) else {
        return value;
    };
    let Some(target) = same_or_nearest(source, new) else {
        return value;
    };
    let source_rect = rect(source);
    let target_rect = rect(target);
    let x = target_rect
        .loc
        .x
        .saturating_add(value.loc.x.saturating_sub(source_rect.loc.x));
    let y = target_rect
        .loc
        .y
        .saturating_add(value.loc.y.saturating_sub(source_rect.loc.y));
    let (x, y) = if source.name != target.name || source_rect.size != target_rect.size {
        let x = x.clamp(
            target.x,
            target.x + (target_rect.size.w - value.size.w).max(0),
        );
        let y = y.clamp(
            target.y,
            target.y + (target_rect.size.h - value.size.h).max(0),
        );
        (x, y)
    } else {
        (x, y)
    };
    Rectangle::new((x, y).into(), value.size)
}

fn configure(window: &Window, bounds: Rect, size: Option<(i32, i32)>) {
    if let Some(surface) = window.x11_surface() {
        let mut rect = bounds;
        if let Some((width, height)) = size {
            rect.size = (width.max(1), height.max(1)).into();
        }
        let _ = surface.configure(rect);
    } else if let Some(top) = window.toplevel() {
        top.with_pending_state(|state| {
            state.bounds = Some(bounds.size.into());
            if let Some((width, height)) = size {
                state.size = Some((width.max(1), height.max(1)).into());
            }
        });
        top.send_pending_configure();
    }
}

impl Smallvil {
    /// The nested Wayland output may be larger than the backing Xvfb screen.
    /// The framebuffer stays in physical pixels. Remap windows and input
    /// using the logical extents on both sides of the change.
    pub(crate) fn resize_nested(&mut self, width: i32, height: i32) {
        let old = self.output_size();
        if width <= 0 || height <= 0 {
            return;
        }
        let Some(output) = self.space.outputs().next().cloned() else {
            return;
        };
        let mode = smithay::output::Mode {
            size: (width, height).into(),
            refresh: crate::MAX_HZ * 1000,
        };
        let scale = crate::fractional::nested_scale(width, height);
        if self.pixel_size() == (width, height)
            && output.current_scale().fractional_scale() == scale
        {
            return;
        }
        #[cfg(target_os = "linux")]
        let x11_changed = self.update_x11_scale(std::iter::once(scale));
        #[cfg(not(target_os = "linux"))]
        let x11_changed = false;
        output.change_current_state(
            Some(mode),
            None,
            Some(smithay::output::Scale::Fractional(scale)),
            None,
        );
        output.set_preferred(mode);
        self.space.map_output(&output, (0, 0));
        let monitor = |(w, h): (i32, i32)| Monitor {
            name: output.name(),
            mode: crate::monitors::Mode {
                width: w as u32,
                height: h as u32,
                refresh: mode.refresh as u32,
            },
            ..Default::default()
        };
        self.overlay = None;
        self.dock_bounds = None;
        self.rearrange(&[monitor(old)], &[monitor(self.output_size())], x11_changed);
        self.reflow_layers();
        self.refresh_scales();
        self.force_redraw = true;
        self.pending_frame = true;
        crate::nested_diagnostics(self);
    }

    pub(crate) fn reconfigure_x11(&self) {
        for surface in self.space.elements().filter_map(Window::x11_surface) {
            if !surface.is_override_redirect() {
                let _ = surface.configure(None);
            }
        }
    }

    /// Migrate compositor-owned geometry after the set or mode of outputs has
    /// changed. `Space` must already contain the new output rectangles.
    pub(crate) fn rearrange(&mut self, old: &[Monitor], new: &[Monitor], x11_changed: bool) {
        // A refresh-only modeset must not move windows, reconfigure clients
        // or reset the pointer to the primary output.
        if new.is_empty()
            || (old.len() == new.len()
                && old
                    .iter()
                    .zip(new)
                    .all(|(a, b)| a.name == b.name && rect(a) == rect(b)))
        {
            // A mode and DPI change can leave the logical desktop identical.
            if x11_changed {
                self.reconfigure_x11();
            }
            return;
        }

        let primary = new
            .iter()
            .find(|monitor| monitor.x == 0 && monitor.y == 0)
            .unwrap_or(&new[0]);
        let primary_rect = rect(primary);
        let windows: Vec<Window> = self.space.elements().cloned().collect();

        // Persisted locations must follow the same migration as visible ones,
        // otherwise restoring a hidden or minimized window would resurrect it
        // on a disconnected output.
        for location in self.saved.values_mut() {
            *location = remap_rect(Rectangle::new(*location, (1, 1).into()), old, new).loc;
        }
        for location in self.hidden.values_mut() {
            *location = remap_rect(Rectangle::new(*location, (1, 1).into()), old, new).loc;
        }
        for geometry in self.maximized.values_mut() {
            *geometry = remap_rect(*geometry, old, new);
        }
        for geometry in self.fullscreen_restore.values_mut() {
            *geometry = remap_rect(*geometry, old, new);
        }

        let active = self.active_window();
        for window in windows {
            let focused = active.as_ref() == Some(&window);
            if window
                .x11_surface()
                .is_some_and(|surface| surface.is_override_redirect())
            {
                continue;
            }
            if self.is_shell_window(&window) {
                if self.is_dock_window(&window) {
                    self.position_dock(&window);
                } else {
                    if self.space.element_location(&window) != Some(primary_rect.loc) {
                        self.space
                            .map_element(window.clone(), primary_rect.loc, false);
                    }
                    // The panel uses its own viewport height, including open menus.
                    if !self.is_menubar_window(&window) {
                        configure(
                            &window,
                            primary_rect,
                            Some((primary_rect.size.w, primary_rect.size.h)),
                        );
                    }
                }
                continue;
            }

            let Some(current) = self.space.element_geometry(&window) else {
                continue;
            };
            let minimized = self.minimized.contains(&window)
                || is_minimized_window(&window)
                || self.is_hidden_location(&window);
            let hidden = self.hidden.contains_key(&window);
            let fullscreen =
                is_fullscreen_window(&window) || self.fullscreen_restore.contains_key(&window);

            if minimized || hidden {
                if x11_changed {
                    if let Some(surface) = window.x11_surface() {
                        let _ = surface.configure(None);
                    }
                }
                // Keep parking positions out of the monitor union.  `saved`
                // and `hidden` were migrated above for future restoration.
                self.space.map_element(window, (-20_000, -20_000), false);
                continue;
            }

            if fullscreen {
                let target = owner(
                    current.loc,
                    (current.size.w.max(1), current.size.h.max(1)),
                    old,
                )
                .and_then(|source| same_or_nearest(source, new))
                .map(rect)
                .unwrap_or(primary_rect);
                self.space.map_element(window.clone(), target.loc, focused);
                configure(&window, target, Some((target.size.w, target.size.h)));
                continue;
            }

            if self.maximized.contains_key(&window) {
                let target = owner(
                    current.loc,
                    (current.size.w.max(1), current.size.h.max(1)),
                    old,
                )
                .and_then(|source| same_or_nearest(source, new))
                .map(rect)
                .unwrap_or(primary_rect);
                let area = self.available_on(target);
                let header = crate::decoration::height(&window);
                self.space
                    .map_element(window.clone(), (area.loc.x, area.loc.y + header), focused);
                configure(
                    &window,
                    area,
                    Some((area.size.w, (area.size.h - header).max(1))),
                );
                continue;
            }

            let migrated = remap_rect(current, old, new);
            let area = self.available_on(self.screen_for(migrated));
            let header = crate::decoration::height(&window);
            let fit = (
                current.size.w.min(area.size.w),
                current.size.h.min((area.size.h - header).max(1)),
            );
            if !current.size.is_empty()
                && (fit.0 != current.size.w || fit.1 != current.size.h)
                && !new.iter().any(|m| {
                    rect(m).contains(migrated.loc)
                        && rect(m).size.w >= current.size.w
                        && rect(m).size.h >= current.size.h
                })
            {
                configure(&window, area, Some(fit));
            }
            let location = self.clamp_location(&window, migrated.loc);
            if window.x11_surface().is_some() {
                configure(
                    &window,
                    Rectangle::new(location, (fit.0.max(1), fit.1.max(1)).into()),
                    None,
                );
            }
            self.space.map_element(window, location, focused);
        }

        if let Some(pointer) = self.seat.get_pointer() {
            let current = pointer.current_location();
            let initial = current.to_i32_floor();
            let next = remap_rect(Rectangle::new(initial, (1, 1).into()), old, new);
            let location = self.constrain_pointer(next.loc.to_f64());
            let under = self.surface_under(location);
            let event = smithay::input::pointer::MotionEvent {
                location,
                serial: smithay::utils::SERIAL_COUNTER.next_serial(),
                time: self.start_time.elapsed().as_millis() as u32,
            };
            pointer.motion(self, under, &event);
            pointer.frame(self);
        }
        self.pending_frame = true;
        self.force_redraw = true;
    }
}
