//! Local, opt-in measurements. No screenshots, window names or user data.
use super::{timing::Timer, Renderer};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Default)]
pub(super) struct Stats {
    every: u64,
    id: u64,
    frames: u64,
    cpu_us: u64,
    cpu_max_us: u64,
    gpu_ns: u64,
    samples: u64,
    pub upload: u64,
    pub copy: u64,
    pub pixels: u64,
    pub culled: u64,
    pub hits: u64,
    pub reused: u64,
    pub partial: u64,
    pub timer: Option<Timer>,
}
impl Stats {
    pub fn new(device: &wgpu::Device) -> Self {
        let every = std::env::var("VETRUNE_RENDER_STATS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0);
        if every == 0 {
            return Self::default();
        }
        Self {
            every,
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            timer: Timer::new(device),
            ..Default::default()
        }
    }
    pub fn start(&self) -> Option<Instant> {
        (self.every != 0).then(Instant::now)
    }
    pub fn begin(&mut self, device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder) {
        if let Some(n) = self
            .timer
            .as_mut()
            .and_then(|timer| timer.start(device, encoder))
        {
            self.gpu_ns = self.gpu_ns.saturating_add(n);
            self.samples += 1;
        }
    }
}
impl Renderer {
    pub(super) fn report(&mut self, start: Option<Instant>) {
        let Some(start) = start else {
            return;
        };
        let s = &mut self.stats;
        s.frames += 1;
        let us = start.elapsed().as_micros() as u64;
        s.cpu_us += us;
        s.cpu_max_us = s.cpu_max_us.max(us);
        if s.frames < s.every {
            return;
        }
        let [w, h] = self.scene_size;
        let rgba = |w: u32, h: u32| u64::from(w) * u64::from(h) * 4;
        let glass = self
            .history
            .glass
            .as_ref()
            .map_or(0, |t| rgba(t.width(), t.height()));
        let mut owned = rgba(w, h) * (1 + u64::from(self.scratch.is_some()))
            + glass
            + self.vertex_capacity as u64;
        let mut imported = 0;
        for t in self.textures.values() {
            let bytes = rgba(t.width, t.height);
            if t.texture.is_some() {
                owned += bytes;
            } else {
                imported += bytes;
            }
        }
        let gpu = s
            .gpu_ns
            .checked_div(s.samples)
            .map(|v| (v / 1000).to_string())
            .unwrap_or_else(|| "n/a".into());
        eprintln!("Vetrune renderer id={} size={}x{} frames={} cpu_avg_us={} cpu_max_us={} gpu_avg_us={} gpu_samples={} upload_bytes={} gpu_copy_bytes={} owned_bytes_est={} imported_bytes_est={} scene_pixels={} partial={} reused={} culled={} glass_hits={}",
            s.id,w,h,s.frames,s.cpu_us/s.frames,s.cpu_max_us,gpu,s.samples,s.upload,s.copy,owned,imported,s.pixels,s.partial,s.reused,s.culled,s.hits);
        *s = Stats {
            every: s.every,
            id: s.id,
            timer: s.timer.take(),
            ..Default::default()
        };
    }
}
