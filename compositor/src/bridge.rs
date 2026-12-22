//! At most one attached viewer. Never block the compositor on Docker IO.
use crate::{control::Request, wire::Frame};
use smithay::reexports::calloop::channel::Sender;
use std::{
    io::{self, BufWriter, Read},
    net::Shutdown,
    os::unix::net::{UnixListener, UnixStream},
    sync::{Arc, Condvar, Mutex},
    thread,
    time::Duration,
};

#[derive(Default)]
struct Slot {
    closed: bool,
    frame: Option<Frame>,
}
#[derive(Clone, Default)]
pub struct Sink(Arc<(Mutex<Slot>, Condvar)>);
impl Sink {
    pub fn publish(&self, frame: Frame) {
        let (lock, wake) = &*self.0;
        let mut slot = lock.lock().unwrap();
        if !slot.closed {
            slot.frame = Some(frame);
            wake.notify_one();
        }
    }
    fn close(&self) {
        let (lock, wake) = &*self.0;
        lock.lock().unwrap().closed = true;
        wake.notify_one();
    }
    fn send(&self, stream: &UnixStream) -> io::Result<()> {
        let (lock, wake) = &*self.0;
        let mut sent = Frame::default();
        let mut out = BufWriter::with_capacity(128 * 1024, stream);
        loop {
            let mut slot = wake
                .wait_while(lock.lock().unwrap(), |s| !s.closed && s.frame.is_none())
                .unwrap();
            if slot.closed {
                return Ok(());
            }
            let next = slot.frame.take().unwrap();
            drop(slot);
            if !next.same_scene(&sent) {
                next.write(&sent, &mut out)?;
                sent = next;
            }
        }
    }
}
pub fn listen(tx: Sender<Request>) -> io::Result<()> {
    let path = std::path::PathBuf::from(
        std::env::var_os("VETRUNE_SESSION_DIR")
            .or_else(|| std::env::var_os("XDG_RUNTIME_DIR"))
            .unwrap(),
    )
    .join("vetrune-layers");
    let listener = UnixListener::bind(path)?;
    thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let sink = Sink::default();
            let Ok(output) = stream.try_clone() else {
                continue;
            };
            if tx.send(Request::Viewer(Some(sink.clone()))).is_err() {
                break;
            }
            let writer = sink.clone();
            let send = thread::spawn(move || {
                let _ = output.set_write_timeout(Some(Duration::from_secs(5)));
                if let Err(err) = writer.send(&output) {
                    eprintln!("Native stream ended: {err}");
                }
                let _ = output.shutdown(Shutdown::Both);
            });
            // The input channel is handled by XTest in the exec helper. EOF here
            // also restores noVNC when the scene is idle or the viewer crashes.
            let _ = stream.read(&mut [0u8]);
            sink.close();
            let _ = stream.shutdown(Shutdown::Both);
            let _ = send.join();
            if tx.send(Request::Viewer(None)).is_err() {
                break;
            }
        }
    });
    Ok(())
}
