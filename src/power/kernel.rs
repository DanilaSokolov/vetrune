//! Optional wakeups from vetrune_power. Events carry no policy or telemetry.
//! Always sample the current supply through the normal UPower/sysfs path.
use std::{
    fs::{self, File},
    io,
    os::{
        fd::AsRawFd,
        unix::{fs::FileExt, net::UnixStream},
    },
    path::Path,
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, SyncSender},
    },
    thread,
};

const ABI: u64 = 1;

#[derive(serde::Serialize)]
pub(super) struct Info {
    abi_version: u64,
    event_seq: u64,
    resume_count: u64,
}

pub(super) fn info(root: &Path) -> Option<Info> {
    let dir = root.join("kernel/vetrune_power");
    let read = |name: &str| {
        fs::read_to_string(dir.join(name))
            .ok()?
            .trim()
            .parse::<u64>()
            .ok()
    };
    let abi_version = read("abi_version")?;
    if abi_version != ABI {
        return None;
    }
    Some(Info {
        abi_version,
        event_seq: read("event_seq")?,
        resume_count: read("resume_count")?,
    })
}

type Wake = Weak<SyncSender<()>>;

pub(super) struct Watch {
    stop: UnixStream,
    disconnected: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Watch {
    pub(super) fn start(wake: Wake) -> Option<Self> {
        let dir = Path::new("/sys/kernel/vetrune_power");
        let file = File::open(dir.join("event_seq")).ok()?;
        let abi = fs::read_to_string(dir.join("abi_version")).ok()?;
        if abi.trim().parse::<u64>().ok()? != ABI {
            return None;
        }
        // A sysfs notification is acknowledged by reading from offset zero.
        let first = sequence(&file)?;
        let (stop, end) = UnixStream::pair().ok()?;
        let disconnected = Arc::new(AtomicBool::new(false));
        let closed = disconnected.clone();
        let worker = thread::Builder::new()
            .name("vetrune-power".into())
            .spawn(move || {
                if listen(file, end, first, &wake).is_err() {
                    // Publish failure before waking the sampler, including
                    // when a module unload races with an ordinary sample.
                    closed.store(true, Ordering::Release);
                    if let Some(tx) = wake.upgrade() {
                        let _ = tx.try_send(());
                    }
                }
            })
            .ok()?;
        Some(Self {
            stop,
            disconnected,
            worker: Some(worker),
        })
    }

    pub(super) fn finished(&self) -> bool {
        self.disconnected.load(Ordering::Acquire)
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        // Wake poll even when the kernel never sends another notification.
        let _ = self.stop.shutdown(std::net::Shutdown::Both);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn sequence(file: &File) -> Option<u64> {
    let mut bytes = [0u8; 32];
    let n = file.read_at(&mut bytes, 0).ok()?;
    std::str::from_utf8(&bytes[..n]).ok()?.trim().parse().ok()
}

fn listen(file: File, stop: UnixStream, mut last: u64, wake: &Wake) -> Result<(), ()> {
    let mut fds = [
        libc::pollfd {
            fd: file.as_raw_fd(),
            events: libc::POLLPRI,
            revents: 0,
        },
        libc::pollfd {
            fd: stop.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        },
    ];
    loop {
        // SAFETY: both descriptors remain open and the array is writable
        // for exactly two entries until poll returns.
        let ready = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, -1) };
        if ready < 0 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
            continue;
        }
        if ready < 0 {
            return Err(());
        }
        if fds[1].revents != 0 {
            return Ok(());
        }
        let Some(tx) = wake.upgrade() else {
            return Ok(());
        };
        // sysfs reports POLLERR alongside POLLPRI for ordinary changes.
        // An unreadable attribute or a hung-up descriptor means removal.
        if fds[0].revents & libc::POLLPRI == 0
            || fds[0].revents & (libc::POLLHUP | libc::POLLNVAL) != 0
        {
            return Err(());
        }
        let next = sequence(&file).ok_or(())?;
        if next != last {
            last = next;
            let _ = tx.try_send(());
        }
    }
}

/// Diagnostic for the same event path used by the session. No profile writes.
pub(crate) fn wait_event() -> io::Result<()> {
    if !super::profile::experimental() {
        return Err(io::Error::other("experimental Vetrune Power is disabled"));
    }
    let (tx, rx) = mpsc::sync_channel(1);
    let tx = Arc::new(tx);
    let watch = Watch::start(Arc::downgrade(&tx))
        .ok_or_else(|| io::Error::other("kernel event interface v1 unavailable"))?;
    rx.recv_timeout(std::time::Duration::from_secs(60))
        .map_err(io::Error::other)?;
    if watch.finished() {
        return Err(io::Error::other("kernel event interface disconnected"));
    }
    Ok(())
}
