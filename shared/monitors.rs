//! The primary display is always the origin. Keep monitor positions in
//! compositor pixels (signed, so another screen can sit above or to the left).
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Mode {
    pub width: u32,
    pub height: u32,
    /// Millihertz. Never round a selector to integer Hz (59.94 and 60 differ).
    pub refresh: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Monitor {
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub mode: Mode,
    /// Old profiles store a fixed mode. New automatic profiles recompute
    /// the size on every probe, even if a different panel uses the same port.
    #[serde(default)]
    pub automatic: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommended: Option<Mode>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub modes: Vec<Mode>,
    /// Mirror the primary output instead of extending the desktop geometry.
    #[serde(default)]
    pub mirror: bool,
    /// User-selected variable refresh mode. The compositor may ignore it when
    /// the output is not capable or is currently mirrored.
    #[serde(default)]
    pub vrr: bool,
    /// Reported by the active compositor snapshot, never sent in a compact
    /// apply request.
    #[serde(default)]
    pub vrr_capable: bool,
    /// Reported GPU/adapter label, never sent in a compact apply request.
    #[serde(default)]
    pub gpu: String,
    /// Per-output UI scale in thousandths. `None` requests automatic scale;
    /// serializing `null` preserves an explicit automatic choice in profiles.
    #[serde(default)]
    pub scale_milli: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Snapshot {
    pub generation: u64,
    pub outputs: Vec<Monitor>,
    /// Current millihertz in outputs order. Never persist a temporary power mode.
    #[serde(default)]
    pub active_refresh: Vec<u32>,
    /// CRTC VRR readback, in output order. Empty until the first modeset.
    #[serde(default)]
    pub active_vrr: Vec<bool>,
    #[serde(default)]
    pub presenting: bool,
    pub remaining: u32,
    pub error: String,
}

#[derive(Serialize, Deserialize, Debug)]
pub enum Change {
    Apply(u64, Vec<Monitor>),
    Present(u64, Vec<Monitor>),
    /// Keep a temporary display transaction alive without writing a profile.
    Extend(u64),
    Confirm(u64),
    Revert(u64),
}

/// Stable across primary changes and physical rearrangements.
#[allow(dead_code)]
pub fn profile_filename(layout: &[Monitor]) -> String {
    let mut names: Vec<_> = layout.iter().map(|m| m.name.as_str()).collect();
    names.sort_unstable();
    let key = names.join("_");
    if key.len() <= 200 {
        return format!("displays-{key}.json");
    }
    // Leave space for the temporary suffix used by preferences::write.
    // Profile loading also validates the full connector set against the file.
    let fingerprint = key.bytes().fold(0xcbf29ce484222325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3)
    });
    format!("displays-set-{fingerprint:016x}.json")
}

pub fn compact(monitors: &[Monitor]) -> Vec<Monitor> {
    monitors
        .iter()
        .map(|m| Monitor {
            name: m.name.clone(),
            x: if m.mirror { 0 } else { m.x },
            y: if m.mirror { 0 } else { m.y },
            mode: m.mode,
            automatic: m.automatic,
            recommended: None,
            modes: vec![],
            mirror: m.mirror,
            vrr: m.vrr && !m.mirror,
            vrr_capable: false,
            gpu: String::new(),
            scale_milli: m.scale_milli,
        })
        .collect()
}

pub fn valid(layout: &[Monitor]) -> bool {
    if layout.is_empty()
        || layout.len() > 32
        || layout[0].mirror
        || (layout[0].x, layout[0].y) != (0, 0)
    {
        return false;
    }
    for (i, m) in layout.iter().enumerate() {
        if m.x.unsigned_abs() > 262144
            || m.y.unsigned_abs() > 262144
            || !(1..=8192).contains(&m.mode.width)
            || !(1..=8192).contains(&m.mode.height)
            || m.mode.refresh == 0
            || m.scale_milli
                .is_some_and(|scale| !(750..=3000).contains(&scale))
            || layout[..i]
                .iter()
                .any(|o| o.name == m.name || (!m.mirror && !o.mirror && overlap(m, o)))
        {
            return false;
        }
        if m.mirror && ((m.x, m.y) != (0, 0) || m.vrr) {
            return false;
        }
    }
    // A positive length of shared edge is required. A corner alone leaves
    // the pointer no usable path between the two parts of the desktop.
    let physical: Vec<_> = layout
        .iter()
        .enumerate()
        .filter_map(|(i, m)| (!m.mirror).then_some(i))
        .collect();
    let mut seen = vec![false; layout.len()];
    seen[0] = true;
    loop {
        let mut progress = false;
        for &i in &physical {
            let m = &layout[i];
            if !seen[i]
                && layout
                    .iter()
                    .enumerate()
                    .any(|(j, o)| !o.mirror && seen[j] && adjacent(m, o))
            {
                seen[i] = true;
                progress = true;
            }
        }
        if !progress {
            return physical.iter().all(|&i| seen[i]);
        }
    }
}
fn edges(a: &Monitor, b: &Monitor) -> (i32, i32) {
    (
        (a.x + a.mode.width as i32).min(b.x + b.mode.width as i32) - a.x.max(b.x),
        (a.y + a.mode.height as i32).min(b.y + b.mode.height as i32) - a.y.max(b.y),
    )
}
fn overlap(a: &Monitor, b: &Monitor) -> bool {
    let (x, y) = edges(a, b);
    x > 0 && y > 0
}
fn adjacent(a: &Monitor, b: &Monitor) -> bool {
    let (x, y) = edges(a, b);
    (x == 0 && y > 0) || (y == 0 && x > 0)
}

#[allow(dead_code)]
pub fn primary(layout: &mut [Monitor], index: usize) {
    if index >= layout.len() || layout[index].mirror {
        return;
    }
    layout[..=index].rotate_right(1);
    normalize(layout);
}

fn normalize(layout: &mut [Monitor]) {
    let Some(first) = layout.iter().find(|m| !m.mirror) else {
        return;
    };
    let (x, y) = (first.x, first.y);
    for m in layout {
        if m.mirror {
            m.x = 0;
            m.y = 0;
        } else {
            m.x -= x;
            m.y -= y;
        }
    }
}

// Attach a rectangle to the nearest free edge. Prefer preserving the
// perpendicular offset but snap close edges and centres into alignment.
fn attach(layout: &mut [Monitor], fixed: &[usize], idx: usize) {
    let m = &layout[idx];
    let (w, h) = (m.mode.width as i32, m.mode.height as i32);
    let mut best = None;
    let mut consider = |x: i32, y: i32| {
        let trial = Monitor {
            x,
            y,
            mode: m.mode,
            ..Default::default()
        };
        if fixed.iter().any(|&j| overlap(&trial, &layout[j])) {
            return;
        }
        let distance = i64::from(x - m.x).pow(2) + i64::from(y - m.y).pow(2);
        if best.is_none_or(|(d, _, _)| distance < d) {
            best = Some((distance, x, y));
        }
    };
    for &i in fixed {
        let a = &layout[i];
        let (r, b) = (a.x + a.mode.width as i32, a.y + a.mode.height as i32);
        let snap = |value: i32, start: i32, end: i32, length: i32| {
            let min = 64.min(length).min(end - start);
            let value = value.clamp(start - length + min, end - min);
            [start, end - length, (start + end - length) / 2]
                .into_iter()
                .min_by_key(|p| (p - value).abs())
                .filter(|p| (p - value).abs() < 48)
                .unwrap_or(value)
        };
        for y in [snap(m.y, a.y, b, h), a.y, b - h] {
            consider(a.x - w, y);
            consider(r, y);
        }
        for x in [snap(m.x, a.x, r, w), a.x, r - w] {
            consider(x, a.y - h);
            consider(x, b);
        }
    }
    if let Some((_, x, y)) = best {
        layout[idx].x = x;
        layout[idx].y = y;
    }
}

/// Keep a connected group intact and reattach displaced displays, placing
/// the dragged rectangle last so that dragging never pushes the primary.
pub fn arrange(layout: &mut [Monitor], moved: usize) {
    for monitor in layout.iter_mut().filter(|m| m.mirror) {
        monitor.x = 0;
        monitor.y = 0;
    }
    let physical: Vec<_> = layout
        .iter()
        .enumerate()
        .filter_map(|(i, m)| (!m.mirror).then_some(i))
        .collect();
    let moved_position = physical.iter().position(|&i| i == moved);
    // Mirroring a middle display can split the desktop. Reattach all
    // remaining logical outputs even when the moved output is now a mirror.
    if physical.len() < 2 {
        normalize(layout);
        return;
    }
    let anchor = if moved_position == Some(0) {
        physical[1]
    } else {
        physical[0]
    };
    let mut fixed = vec![anchor];
    let mut waiting: Vec<_> = physical
        .iter()
        .copied()
        .filter(|&i| i != anchor && (moved == usize::MAX || i != moved))
        .collect();
    while !waiting.is_empty() {
        let index = waiting.iter().position(|&i| {
            fixed.iter().any(|&j| adjacent(&layout[i], &layout[j]))
                && !fixed.iter().any(|&j| overlap(&layout[i], &layout[j]))
        });
        let idx = waiting.remove(index.unwrap_or(0));
        if index.is_none() {
            attach(layout, &fixed, idx);
        }
        fixed.push(idx);
    }
    if moved_position.is_some() {
        attach(layout, &fixed, moved);
    }
    normalize(layout);
}
