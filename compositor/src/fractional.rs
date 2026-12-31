//! Protocol and geometry share exactly the same 1/120 scale. The monitor
//! profile retains the more precise percentage entered in Settings.
#[cfg(feature = "drm")]
use crate::monitors::Monitor;
use crate::Smallvil;
use smithay::{
    delegate_fractional_scale,
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{Logical, Rectangle, Transform},
    wayland::{
        compositor::{send_surface_state, with_states, SurfaceData},
        fractional_scale::{with_fractional_scale, FractionalScaleHandler},
    },
};

type Rect = Rectangle<i32, Logical>;

pub(crate) fn quantize(scale: f64) -> f64 {
    (scale * 120.).round().clamp(90., 360.) / 120.
}

pub(crate) fn nested_scale(w: i32, h: i32) -> f64 {
    quantize(crate::display::scale(w as u32, h as u32).into())
}

#[cfg(feature = "drm")]
pub(crate) fn monitor_scale(m: &Monitor) -> f64 {
    quantize(m.scale_milli.map_or_else(
        || f64::from(crate::display::automatic(m.mode.width, m.mode.height)),
        |s| f64::from(s) / 1000.,
    ))
}

/// Profiles keep physical pixels for compatibility. Shrink each rectangle
/// about its shared edge before reattaching it. Keep the primary at (0,0).
#[cfg(feature = "drm")]
pub(crate) fn logical_layout(physical: &[Monitor]) -> Vec<Monitor> {
    let mut layout = crate::monitors::compact(physical);
    for m in &mut layout {
        let scale = monitor_scale(m);
        // Space::output_geometry uses ceil, including non-integral heights.
        m.mode.width = (m.mode.width as f64 / scale).ceil() as u32;
        m.mode.height = (m.mode.height as f64 / scale).ceil() as u32;
    }
    if layout.len() < 2 {
        return layout;
    }
    let mut placed = vec![false; layout.len()];
    placed[0] = true;
    for _ in 1..layout.len() {
        let mut progress = false;
        for i in 1..layout.len() {
            let b = &physical[i];
            if placed[i] || b.mirror {
                continue;
            }
            for (j, a) in physical.iter().enumerate() {
                if !placed[j] {
                    continue;
                }
                let (dx, dy) = (b.x - a.x, b.y - a.y);
                let (aw, ah) = (a.mode.width as i32, a.mode.height as i32);
                let (bw, bh) = (b.mode.width as i32, b.mode.height as i32);
                let (x, y) = (layout[j].x, layout[j].y);
                let (w, h) = (layout[j].mode.width as i32, layout[j].mode.height as i32);
                let (u, v) = (layout[i].mode.width as i32, layout[i].mode.height as i32);
                let offset = |d, end, other_end| {
                    if d == 0 {
                        0
                    } else if d == end {
                        other_end
                    } else {
                        (d as f64 / monitor_scale(a)).round() as i32
                    }
                };
                let pos = if (dx == aw || dx == -bw) && dy < ah && dy > -bh {
                    (
                        if dx == aw { x + w } else { x - u },
                        y + offset(dy, ah - bh, h - v).clamp(1 - v, h - 1),
                    )
                } else if (dy == ah || dy == -bh) && dx < aw && dx > -bw {
                    (
                        x + offset(dx, aw - bw, w - u).clamp(1 - u, w - 1),
                        if dy == ah { y + h } else { y - v },
                    )
                } else {
                    continue;
                };
                (layout[i].x, layout[i].y) = pos;
                placed[i] = true;
                progress = true;
                break;
            }
        }
        if !progress {
            break;
        }
    }
    crate::monitors::arrange(&mut layout, usize::MAX);
    layout
}

pub(crate) fn prefer(wl: &WlSurface, data: &SurfaceData, scale: f64) {
    with_fractional_scale(data, |state| state.set_preferred_scale(scale));
    send_surface_state(wl, data, scale.ceil() as i32, Transform::Normal);
}

#[derive(Default)]
struct LastPlacement(std::cell::Cell<Option<Rect>>);

pub(crate) fn inherit(surface: &WlSurface, parent: &WlSurface) {
    let scale = with_states(parent, |data| {
        with_fractional_scale(data, |s| s.preferred_scale())
    });
    if let Some(scale) = scale {
        with_states(surface, |data| prefer(surface, data, scale));
    }
}

impl Smallvil {
    pub(crate) fn scale_for_rect(&self, rect: Rect) -> f64 {
        if self.space.outputs().nth(1).is_none() {
            return self.primary_scale();
        }
        let owner = self.screen_for(rect);
        self.space
            .outputs()
            .find(|o| self.space.output_geometry(o) == Some(owner))
            .map_or(1., |o| o.current_scale().fractional_scale())
    }

    pub(crate) fn primary_scale(&self) -> f64 {
        self.space
            .outputs()
            .find(|o| {
                self.space
                    .output_geometry(o)
                    .is_some_and(|r| r.loc.x == 0 && r.loc.y == 0)
            })
            .map_or(1., |o| o.current_scale().fractional_scale())
    }

    pub(crate) fn pixel_size(&self) -> (i32, i32) {
        self.space
            .outputs()
            .find(|o| {
                self.space
                    .output_geometry(o)
                    .is_some_and(|r| r.loc.x == 0 && r.loc.y == 0)
            })
            .and_then(|o| o.current_mode())
            .map_or((1920, 1080), |mode| mode.size.into())
    }

    pub(crate) fn prefer_window(&self, w: &smithay::desktop::Window) {
        if w.toplevel().is_none() {
            return;
        }
        if self.is_hidden_location(w) && self.space.outputs().nth(1).is_some() {
            // A parked window has no meaningful overlap. Invalidate its
            // cached placement so restoring to the same position after a
            // modeset still picks up the new scale.
            w.user_data()
                .get_or_insert(LastPlacement::default)
                .0
                .set(None);
            return;
        }
        let scale = if self.is_shell_window(w) || self.is_hidden_location(w) {
            self.primary_scale()
        } else if let Some(mut r) = self.space.element_geometry(w) {
            if r.size.is_empty() {
                r.size = (1, 1).into();
            }
            self.scale_for_rect(r)
        } else {
            return;
        };
        w.user_data()
            .get_or_insert(LastPlacement::default)
            .0
            .set(self.space.element_geometry(w));
        w.with_surfaces(|wl, data| prefer(wl, data, scale));
    }

    /// Catch placement changes without a matching commit (restore, snap,
    /// fullscreen). Never walk unchanged surface trees on a video frame.
    pub(crate) fn update_moved_scales(&mut self) {
        let moved: Vec<_> = self
            .space
            .elements()
            .filter(|w| {
                w.toplevel().is_some()
                    && !self.is_hidden_location(w)
                    && w.user_data().get_or_insert(LastPlacement::default).0.get()
                        != self.space.element_geometry(w)
            })
            .cloned()
            .collect();
        for window in moved {
            self.refresh_output_file_for_window(&window);
        }
    }

    pub(crate) fn refresh_scales(&mut self) {
        for w in self.space.elements() {
            self.prefer_window(w);
        }
        for info in self.layers.mapped_layers() {
            let scale = info.output.current_scale().fractional_scale();
            info.surface
                .with_surfaces(|wl, data| prefer(wl, data, scale));
        }

        self.refresh_output_files();
    }
}

impl FractionalScaleHandler for Smallvil {
    fn new_fractional_scale(&mut self, surface: WlSurface) {
        // A client may request the object before assigning an xdg role.
        // If it already belongs to a tree, prefer its actual output.
        let initial = self.scale_for_rect(self.pointer_screen());
        with_states(&surface, |data| {
            let missing = with_fractional_scale(data, |s| s.preferred_scale().is_none());
            if missing {
                prefer(&surface, data, initial);
            }
        });
    }
}
delegate_fractional_scale!(Smallvil);
