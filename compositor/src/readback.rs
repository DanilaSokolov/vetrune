//! Optional readback accounting, separate from GPU-side composition.
//! Sampling runs only when a copy is requested. No client identifiers.
use std::{cell::Cell, time::Instant};

#[derive(Clone, Copy, Default)]
struct Totals {
    copies: u64,
    bytes: u64,
    elapsed_us: u64,
    peak_us: u64,
}
thread_local! {
    static COUNTERS:Cell<[Totals;2]>=Cell::new([Totals::default();2]);
}

pub(crate) enum Path {
    Layer,
    #[cfg(all(target_os = "linux", feature = "drm"))]
    Output,
}

impl Path {
    pub(crate) fn start(&self) -> Option<Instant> {
        (interval() != 0).then(Instant::now)
    }

    pub(crate) fn finish(self, start: Option<Instant>, bytes: u64) {
        let Some(t) = start else { return };
        let (index, kind) = match self {
            Self::Layer => (0, "gles_layer"),
            #[cfg(all(target_os = "linux", feature = "drm"))]
            Self::Output => (1, "vulkan_output"),
        };
        let elapsed = t.elapsed().as_micros() as u64;
        COUNTERS.with(|cell| {
            let mut counters = cell.get();
            let totals = &mut counters[index];
            totals.copies += 1;
            totals.bytes += bytes;
            totals.elapsed_us += elapsed;
            totals.peak_us = totals.peak_us.max(elapsed);
            if totals.copies == interval() {
                eprintln!(
                    "Vetrune readback path={} copies={} bytes={} avg_us={} max_us={}",
                    kind,
                    totals.copies,
                    totals.bytes,
                    totals.elapsed_us / totals.copies,
                    totals.peak_us
                );
                *totals = Totals::default();
            }
            cell.set(counters);
        });
    }
}

fn interval() -> u64 {
    static EVERY: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *EVERY.get_or_init(|| {
        std::env::var("VETRUNE_RENDER_STATS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0)
    })
}
