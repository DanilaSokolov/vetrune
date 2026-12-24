//! CPU demand uses existing sample wakeups. No independent polling timer.
use super::{Status, Supply};
use std::{
    fs,
    io::{BufRead, BufReader},
    time::{Duration, Instant},
};

#[derive(Default)]
pub(super) struct Load {
    ticks: Option<(Instant, u64, u64)>,
    consecutive: u8,
    boosted: bool,
}

pub(super) fn on_ac(s: &Supply) -> bool {
    s.online == Some(true) && s.status != Status::Discharging
}

fn ticks() -> Option<(u64, u64)> {
    let mut first = String::new();
    BufReader::new(fs::File::open("/proc/stat").ok()?)
        .read_line(&mut first)
        .ok()?;
    let mut parts = first.split_whitespace();
    if parts.next()? != "cpu" {
        return None;
    }
    let mut t = [0u64; 8];
    // user, nice, system, idle, iowait, irq, softirq, steal. Guest time
    // is already included in the first two counters.
    for value in &mut t {
        *value = parts.next()?.parse().ok()?;
    }
    Some((t.iter().sum(), t[3] + t[4]))
}

impl Load {
    pub(super) fn boost(&mut self, supply: &Supply) -> bool {
        if !on_ac(supply) {
            *self = Self::default();
            return false;
        }
        self.update(20)
    }

    #[cfg(target_os = "linux")]
    pub(super) fn battery_busy(&mut self) -> bool {
        self.update(125)
    }

    fn update(&mut self, max_gap: u64) -> bool {
        let now = Instant::now();
        if self
            .ticks
            .is_some_and(|(t, ..)| now.duration_since(t) < Duration::from_secs(5))
        {
            return self.boosted;
        }
        let Some((total, idle)) = ticks() else {
            *self = Self::default();
            return false;
        };
        let Some((at, t0, i0)) = self.ticks.replace((now, total, idle)) else {
            return false;
        };
        if total <= t0 || idle < i0 || now.duration_since(at) > Duration::from_secs(max_gap) {
            self.consecutive = 0;
            self.boosted = false;
            return false;
        }
        let busy = 1.0 - (idle - i0) as f64 / (total - t0) as f64;
        let change = if self.boosted {
            busy <= 0.35
        } else {
            busy >= 0.70
        };
        self.consecutive = if change { self.consecutive + 1 } else { 0 };
        if self.consecutive >= 2 {
            self.boosted = !self.boosted;
            self.consecutive = 0;
        }
        self.boosted
    }
}
