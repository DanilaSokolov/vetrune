//! Optional non-blocking GPU timestamp queries for renderer telemetry.
//!
//! The feature is opt-in because timestamp queries can add a small amount of
//! driver work and are unavailable on some adapters. Query results are mapped
//! asynchronously and are only exposed after a later device poll.

use std::sync::mpsc::{self, Receiver, Sender};

const QUERY_BYTES: u64 = 16;

/// Build the descriptor used by the compositor when creating a WGPU device.
/// Timestamp features are requested only when the user explicitly enables
/// render statistics and the adapter exposes both required capabilities.
pub(crate) fn descriptor(adapter: &wgpu::Adapter) -> wgpu::DeviceDescriptor<'static> {
    let mut features = wgpu::Features::empty();
    if render_stats_enabled()
        && adapter.features().contains(
            wgpu::Features::TIMESTAMP_QUERY | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS,
        )
    {
        features |=
            wgpu::Features::TIMESTAMP_QUERY | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS;
    }
    wgpu::DeviceDescriptor {
        label: Some("vetrune-renderer"),
        required_features: features,
        required_limits: wgpu::Limits::default(),
        memory_hints: wgpu::MemoryHints::default(),
        trace: wgpu::Trace::Off,
    }
}

fn render_stats_enabled() -> bool {
    std::env::var("VETRUNE_RENDER_STATS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .is_some_and(|value| value > 0)
}

pub(super) struct Timer {
    query: wgpu::QuerySet,
    resolve: wgpu::Buffer,
    readback: wgpu::Buffer,
    completed: Receiver<bool>,
    completion: Sender<bool>,
    mapping: bool,
    active: bool,
    timestamp_period: f32,
}

impl Timer {
    /// Returns `None` when timestamps were not requested or are unavailable.
    pub(super) fn new(device: &wgpu::Device) -> Option<Self> {
        let features = device.features();
        if !features.contains(
            wgpu::Features::TIMESTAMP_QUERY | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS,
        ) {
            return None;
        }
        let query = device.create_query_set(&wgpu::QuerySetDescriptor {
            label: Some("vetrune-render-timestamps"),
            ty: wgpu::QueryType::Timestamp,
            count: 2,
        });
        let resolve = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("vetrune-render-timestamp-resolve"),
            size: QUERY_BYTES,
            usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("vetrune-render-timestamp-readback"),
            size: QUERY_BYTES,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let (completion, completed) = mpsc::channel();
        Some(Self {
            query,
            resolve,
            readback,
            completed,
            completion,
            mapping: false,
            active: false,
            timestamp_period: 0.,
        })
    }

    /// Writes the opening timestamp and returns the newest completed duration.
    /// Count each completed sample once, even if the next frame is late.
    pub(super) fn start(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
    ) -> Option<u64> {
        let mut elapsed = None;
        if self.mapping {
            let _ = device.poll(wgpu::PollType::Poll);
        }
        if let Ok(result) = self.completed.try_recv() {
            self.mapping = false;
            if result {
                let bytes = self.readback.slice(..).get_mapped_range();
                let start = bytes
                    .get(0..8)
                    .and_then(|value| value.try_into().ok())
                    .map(u64::from_le_bytes);
                let end = bytes
                    .get(8..16)
                    .and_then(|value| value.try_into().ok())
                    .map(u64::from_le_bytes);
                if let (Some(start), Some(end)) = (start, end) {
                    elapsed = end
                        .checked_sub(start)
                        .map(|ticks| (ticks as f64 * f64::from(self.timestamp_period)) as u64);
                }
                drop(bytes);
                self.readback.unmap();
            }
        }
        if self.mapping {
            return None;
        }
        encoder.write_timestamp(&self.query, 0);
        self.active = true;
        elapsed
    }

    pub(super) fn end(&mut self, encoder: &mut wgpu::CommandEncoder) {
        if !self.active {
            return;
        }
        encoder.write_timestamp(&self.query, 1);
        encoder.resolve_query_set(&self.query, 0..2, &self.resolve, 0);
        encoder.copy_buffer_to_buffer(&self.resolve, 0, &self.readback, 0, QUERY_BYTES);
        self.active = false;
    }

    /// Start an asynchronous readback after the command buffer was submitted.
    /// This method never waits for the GPU and permits one result in flight.
    pub(super) fn submitted(&mut self, queue: &wgpu::Queue) {
        if self.mapping {
            return;
        }
        self.timestamp_period = queue.get_timestamp_period();
        let sender = self.completion.clone();
        self.readback
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = sender.send(result.is_ok());
            });
        self.mapping = true;
    }
}
