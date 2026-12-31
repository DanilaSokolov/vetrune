//! One direct Vulkan surface, one queue and at most one frame in flight.
//! Smithay stays on the seat. Only immutable snapshots and guarded Vulkan
//! bindings cross the channel. Raw ownership barriers share the queue gate.
use super::{CursorIcon, Frame, Gpu, Painter, Rendered, Result};
use crate::native::import::Route;
use smithay::reexports::calloop::ping::Ping;
use std::{
    sync::{mpsc, Arc, Mutex},
    thread,
};

pub(super) struct Binding {
    pub(super) index: usize,
    pub(super) buffer: wgpu::Buffer,
    pub(super) params: [u32; 4],
    pub(super) token: Arc<()>,
}

struct Job {
    bindings: Vec<Binding>,
    frame: Frame,
    cursor: Option<[f32; 2]>,
    icon: CursorIcon,
    capture: bool,
}

type Reply = std::result::Result<Option<Rendered>, String>;

pub(super) struct Worker {
    pub(super) route: Option<Route>,
    pub(super) staged: Vec<Binding>,
    requests: Option<mpsc::SyncSender<Job>>,
    replies: mpsc::Receiver<Reply>,
    thread: Option<thread::JoinHandle<()>>,
    busy: bool,
    late: Arc<Mutex<Option<Ping>>>,
}

impl Worker {
    pub(super) fn start(
        gpu: Gpu,
        surface: wgpu::Surface<'static>,
        config: wgpu::SurfaceConfiguration,
        name: &str,
    ) -> Result<Self> {
        let format = config.format;
        let (requests, jobs) = mpsc::sync_channel::<Job>(1);
        let (tx, replies) = mpsc::sync_channel(1);
        let late = Arc::new(Mutex::new(None::<Ping>));
        let notify = late.clone();
        let gate = Arc::new(Mutex::new(()));
        let route = gpu.linear.then(|| Route {
            device: gpu.device.clone(),
            gate: Some(gate.clone()),
        });
        let thread = thread::Builder::new()
            .name(format!("vk-{name}"))
            .spawn(move || {
                let mut painter = {
                    let _guard = gate.lock().unwrap();
                    Painter::new(&gpu, format)
                };
                let mut failures = 0;
                while let Ok(job) = jobs.recv() {
                    let guard = gate.lock().unwrap();
                    for binding in job.bindings {
                        painter.renderer.bind_linear(
                            &gpu.device,
                            &job.frame.layers[binding.index],
                            &binding.buffer,
                            binding.params,
                            binding.token,
                        );
                    }
                    painter.set_cursor(&job.frame, job.cursor, job.icon);
                    let result = painter
                        .direct(
                            &gpu,
                            &surface,
                            &config,
                            &job.frame,
                            job.capture,
                            &mut failures,
                        )
                        .map_err(|error| error.to_string());
                    drop(guard);
                    if tx.send(result).is_err() {
                        break;
                    }
                    if let Some(wake) = notify.lock().unwrap().take() {
                        wake.ping();
                    }
                }
            })?;
        eprintln!("Vetrune Vulkan: independent renderer on {name}");
        Ok(Self {
            route,
            staged: Vec::new(),
            requests: Some(requests),
            replies,
            thread: Some(thread),
            busy: false,
            late,
        })
    }

    pub(super) fn busy(&self) -> bool {
        self.busy
    }

    pub(super) fn submit(
        &mut self,
        frame: &Frame,
        cursor: Option<[f32; 2]>,
        icon: CursorIcon,
        capture: bool,
    ) -> Result<()> {
        if self.busy {
            return Err("Vulkan frame already in flight".into());
        }
        self.requests
            .as_ref()
            .unwrap()
            .try_send(Job {
                bindings: std::mem::take(&mut self.staged),
                frame: frame.clone(),
                cursor,
                icon,
                capture,
            })
            .map_err(|_| "Vulkan output worker unavailable")?;
        self.busy = true;
        Ok(())
    }

    pub(super) fn completion(&mut self, overdue: Option<&Ping>) -> Result<Option<(bool, bool)>> {
        if !self.busy {
            return Ok(None);
        }
        // Arm before checking the reply so a racing completion cannot get
        // lost. On-time frames use only the regular output deadline.
        let mut alarm = self.late.lock().unwrap();
        let reply = match self.replies.try_recv() {
            Ok(reply) => reply,
            Err(mpsc::TryRecvError::Empty) => {
                *alarm = overdue.cloned();
                return Ok(None);
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                return Err("Vulkan output worker stopped".into())
            }
        };
        *alarm = None;
        self.busy = false;
        Ok(Some(reply?.map_or((true, false), |done| (done.more, true))))
    }

    pub(super) fn barrier(
        &mut self,
        frame: &Frame,
        cursor: Option<[f32; 2]>,
        icon: CursorIcon,
        capture: bool,
    ) -> Result<Option<Rendered>> {
        if self.busy {
            self.replies.recv()??;
            self.busy = false;
        }
        self.submit(frame, cursor, icon, capture)?;
        let reply = self.replies.recv()?;
        self.busy = false;
        Ok(reply?)
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        // The reply channel can hold the only outstanding result. Closing the
        // request side and joining drops the swapchain before the DRM lease.
        self.requests.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
