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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub modes: Vec<Mode>,
}

#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Snapshot {
    pub generation: u64,
    pub outputs: Vec<Monitor>,
    /// Current millihertz in outputs order. Never persist a temporary power mode.
    #[serde(default)]
    pub active_refresh: Vec<u32>,
    pub remaining: u32,
    pub error: String,
}

#[derive(Serialize, Deserialize, Debug)]
pub enum Change {
    Apply(u64, Vec<Monitor>),
    Confirm(u64),
    Revert(u64),
}

pub fn compact(monitors: &[Monitor]) -> Vec<Monitor> {
    monitors
        .iter()
        .map(|m| Monitor {
            name: m.name.clone(),
            x: m.x,
            y: m.y,
            mode: m.mode,
            modes: vec![],
        })
        .collect()
}

pub fn valid(layout: &[Monitor]) -> bool {
    if layout.is_empty() || layout.len() > 32 || (layout[0].x, layout[0].y) != (0, 0) {
        return false;
    }
    for (i, m) in layout.iter().enumerate() {
        if m.x.unsigned_abs() > 262144
            || m.y.unsigned_abs() > 262144
            || !(1..=8192).contains(&m.mode.width)
            || !(1..=8192).contains(&m.mode.height)
            || m.mode.refresh == 0
            || layout[..i]
                .iter()
                .any(|o| o.name == m.name || overlap(m, o))
        {
            return false;
        }
    }
    // A positive length of shared edge is required. A corner alone leaves
    // the pointer no usable path between the two parts of the desktop.
    let mut seen = vec![false; layout.len()];
    seen[0] = true;
    loop {
        let mut progress = false;
        for (i, m) in layout.iter().enumerate() {
            if !seen[i]
                && layout
                    .iter()
                    .enumerate()
                    .any(|(j, o)| seen[j] && adjacent(m, o))
            {
                seen[i] = true;
                progress = true;
            }
        }
        if !progress {
            return seen.iter().all(|v| *v);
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
    if index >= layout.len() {
        return;
    }
    layout[..=index].rotate_right(1);
    normalize(layout);
}

fn normalize(layout: &mut [Monitor]) {
    let Some(first) = layout.first() else { return };
    let (x, y) = (first.x, first.y);
    for m in layout {
        m.x -= x;
        m.y -= y;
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
    if layout.len() < 2 {
        normalize(layout);
        return;
    }
    let anchor = if moved == 0 { 1 } else { 0 };
    let mut fixed = vec![anchor];
    let mut waiting: Vec<_> = (0..layout.len())
        .filter(|&i| i != anchor && i != moved)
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
    if moved < layout.len() {
        attach(layout, &fixed, moved);
    }
    normalize(layout);
}
