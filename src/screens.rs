//! A single worker per open Settings instance. No socket I/O on the UI thread.
//! No polling while the Displays pane is closed.
use crate::monitors::{self, Change, Monitor, Snapshot};
use eframe::egui::Context;
use std::{
    env,
    io::{self, Read, Write},
    os::unix::net::UnixStream,
    sync::mpsc,
    time::{Duration, Instant},
};

fn request(change: Option<Change>) -> io::Result<Snapshot> {
    let mut socket =
        UnixStream::connect(env::var_os("VETRUNE_SOCKET").ok_or(io::ErrorKind::NotConnected)?)?;
    socket.set_read_timeout(Some(Duration::from_secs(5)))?;
    socket.set_write_timeout(Some(Duration::from_millis(500)))?;
    if let Some(change) = change {
        writeln!(socket, "displays {}", serde_json::to_string(&change)?)?;
    } else {
        writeln!(socket, "displays")?;
    }
    let mut buf = Vec::new();
    socket.take(1 << 20).read_to_end(&mut buf)?;
    Ok(serde_json::from_slice(&buf)?)
}

/// Send a display transaction from a non-UI worker. Projector mode uses this
/// for its rollback lease so it remains alive while the Share window is
/// minimized.
#[cfg(target_os = "linux")]
pub(crate) fn background(change: Change) -> io::Result<Snapshot> {
    request(Some(change))
}

#[derive(Default)]
pub struct Client {
    last: Option<Snapshot>,
    next: Option<Instant>,
    worker: Option<(
        mpsc::Sender<Option<Change>>,
        mpsc::Receiver<io::Result<Snapshot>>,
    )>,
    pending: usize,
}
impl Client {
    pub fn poll(&mut self, ctx: &Context) -> Option<&Snapshot> {
        if env::var("VETRUNE_NATIVE_DISPLAYS").as_deref() != Ok("1") {
            return None;
        }
        if self.worker.is_none() {
            let (tx, jobs) = mpsc::channel();
            let (reply, rx) = mpsc::channel();
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                for change in jobs {
                    if reply.send(request(change)).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                }
            });
            self.worker = Some((tx, rx));
        }
        let (tx, rx) = self.worker.as_ref()?;
        while let Ok(result) = rx.try_recv() {
            self.pending = self.pending.saturating_sub(1);
            let mut snap = result.unwrap_or_else(|_| Snapshot {
                error: "disconnected".into(),
                ..Default::default()
            });
            if snap.error.is_empty()
                && self.last.as_ref().is_some_and(|last| {
                    last.generation == snap.generation && last.error != "disconnected"
                })
            {
                snap.error = self.last.as_ref().unwrap().error.clone();
            }
            self.last = Some(snap);
            let interval = if self.last.as_ref().is_some_and(|s| s.remaining > 0) {
                250
            } else {
                850
            };
            self.next = Some(Instant::now() + Duration::from_millis(interval));
        }
        if self.pending == 0
            && self.next.is_none_or(|deadline| Instant::now() >= deadline)
            && tx.send(None).is_ok()
        {
            self.pending = 1;
        }
        ctx.request_repaint_after(if self.pending > 0 {
            Duration::from_millis(300)
        } else {
            self.next
                .unwrap_or_else(Instant::now)
                .saturating_duration_since(Instant::now())
        });
        self.last.as_ref()
    }
    fn change(&mut self, action: Change) {
        if let Some((tx, _)) = &self.worker {
            if self.pending < 2 && tx.send(Some(action)).is_ok() {
                self.pending += 1;
                if let Some(last) = self.last.as_mut() {
                    last.error.clear();
                }
            }
        }
    }
    pub fn apply(&mut self, generation: u64, outputs: Vec<Monitor>) {
        if !monitors::valid(&outputs) {
            if let Some(last) = self.last.as_mut() {
                last.error = "invalid".into();
            }
            return;
        }
        self.change(Change::Apply(generation, monitors::compact(&outputs)));
    }
    pub fn confirm(&mut self, generation: u64) {
        self.change(Change::Confirm(generation));
    }
    pub fn revert(&mut self, generation: u64) {
        self.change(Change::Revert(generation));
    }
}
