//! Compiled only into the Polkit helper. No user paths, sysfs values or
//! command lines are accepted. The shell owns the other end of the pipe.
use crate::{
    linux::Error::{self, *},
    supply,
    tuning::{self, Kind, Knob},
};
use std::{
    fs::{File, OpenOptions},
    io::{self, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::{FileExt, OpenOptionsExt},
    },
    path::Path,
};

type Result<T = ()> = std::result::Result<T, Error>;

struct Change {
    knob: Knob,
    // Keep the exact kernel attribute open until rollback. Reusing a USB
    // port or a PCI address must never redirect an old write to a new device.
    file: Option<File>,
}

impl Change {
    fn open(knob: Knob) -> Result<Self> {
        let file = if knob.kind == Kind::Wifi {
            None
        } else {
            Some(
                OpenOptions::new()
                    .read(true)
                    .write(true)
                    .custom_flags(libc::O_NOFOLLOW)
                    .open(&knob.path)
                    .map_err(|_| Failed)?,
            )
        };
        Ok(Self { knob, file })
    }

    fn value(&self) -> Result<String> {
        let Some(file) = &self.file else {
            return tuning::scan(Path::new("/sys"), Kind::Wifi.bit())
                .into_iter()
                .find(|v| v.id == self.knob.id && v.identity == self.knob.identity)
                .map(|v| v.current)
                .ok_or(Stale);
        };
        let mut buf = [0; 4096];
        let n = file.read_at(&mut buf, 0).map_err(|_| Failed)?;
        let raw = std::str::from_utf8(&buf[..n]).map_err(|_| Failed)?.trim();
        if matches!(self.knob.kind, Kind::Aspm | Kind::Sleep) {
            let mut selected = raw
                .split_whitespace()
                .filter_map(|v| v.strip_prefix('[')?.strip_suffix(']'));
            let value = selected.next().ok_or(Stale)?;
            if selected.next().is_some() {
                return Err(Stale);
            }
            return Ok(value.into());
        }
        Ok(raw.into())
    }

    fn set(&self, expected: &str, target: &str) -> Result {
        if let Some(file) = &self.file {
            if self.value()? != expected {
                return Err(Stale);
            }
            let line = format!("{target}\n");
            if file.write_at(line.as_bytes(), 0).ok() != Some(line.len()) || self.value()? != target
            {
                return Err(Failed);
            }
        } else {
            let mut wifi = self.knob.clone();
            wifi.current = expected.into();
            tuning::set_wifi(&wifi, target).map_err(|_| Failed)?;
        }
        Ok(())
    }
}

#[derive(Default)]
struct Lease {
    mask: u8,
    changed: Vec<Change>,
}

impl Lease {
    fn release(&mut self, keep: u8) -> Result {
        let mut failed = false;
        // Restore in reverse order. Respect later writes by other managers.
        for i in (0..self.changed.len()).rev() {
            let item = &self.changed[i];
            if item.knob.kind.bit() & keep != 0 {
                continue;
            }
            let ok = match item.value() {
                Ok(value) if value == item.knob.saving => {
                    item.set(&value, &item.knob.current).is_ok()
                }
                Ok(_) => true,
                Err(_) => false,
            };
            if ok {
                self.changed.remove(i);
            } else {
                failed = true;
            }
        }
        self.mask &= keep;
        if failed { Err(RestoreFailed) } else { Ok(()) }
    }

    fn transition(&mut self, mask: u8) -> Result {
        self.release(mask)?;
        let add = mask & !self.mask;
        if add == 0 {
            return Ok(());
        }
        let choices = tuning::scan(Path::new("/sys"), add);
        let available = choices.iter().fold(0u8, |m, k| m | k.kind.bit());
        if available != add {
            return Err(Unsupported);
        }
        for knob in choices {
            if knob.current == knob.saving {
                continue;
            }
            let item = Change::open(knob)?;
            if item.value()? != item.knob.current {
                return Err(Stale);
            }
            // Include the last attempted write even if verification fails.
            self.changed.push(item);
            let item = self.changed.last().unwrap();
            item.set(&item.knob.current, &item.knob.saving)?;
        }
        self.mask = mask;
        Ok(())
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        let _ = self.release(0);
    }
}

fn lock(file: &str) -> Result<File> {
    let lock = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(file)
        .map_err(|_| Failed)?;
    lock.try_lock().map_err(|_| Busy)?;
    Ok(lock)
}

// Handle termination in the ordinary rollback path rather than running
// Rust or driver code from an asynchronous signal handler.
fn termination() -> Result<File> {
    // SAFETY: the helper is single threaded. The mask is initialized before
    // use, and ownership is transferred only for a valid signalfd.
    unsafe {
        let mut mask = std::mem::zeroed();
        libc::sigemptyset(&mut mask);
        for signal in [libc::SIGTERM, libc::SIGHUP, libc::SIGINT] {
            libc::sigaddset(&mut mask, signal);
        }
        if libc::sigprocmask(libc::SIG_BLOCK, &mask, std::ptr::null_mut()) != 0 {
            return Err(Failed);
        }
        let fd = libc::signalfd(-1, &mask, libc::SFD_CLOEXEC);
        if fd < 0 {
            return Err(Failed);
        }
        Ok(File::from_raw_fd(fd))
    }
}

fn next_command(stop: &File, active: bool) -> Result<Option<u8>> {
    let mut events = [0, stop.as_raw_fd()].map(|fd| libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    });
    let mut byte = 0u8;
    // SAFETY: both descriptors stay open. Poll writes only these two entries
    // and read is limited to a single initialized byte.
    unsafe {
        let n = libc::poll(events.as_mut_ptr(), 2, if active { 180_000 } else { -1 });
        if n <= 0 {
            return Err(Failed);
        }
        if events[1].revents != 0 {
            return Ok(None);
        }
        match libc::read(0, (&mut byte as *mut u8).cast(), 1) {
            0 => Ok(None),
            1 => Ok(Some(byte)),
            _ => Err(Failed),
        }
    }
}

pub(crate) fn run(allowed: u8) -> Result {
    let _session = lock("/run/vetrune-power-session.lock")?;
    let stop = termination()?;
    let mut lease = Lease::default();
    let result = (|| {
        let mut reply = io::stdout().lock();
        writeln!(reply, "ready").map_err(|_| Failed)?;
        let mut previous = None;
        while let Some(command) = next_command(&stop, lease.mask != 0)? {
            let mut mask = match command {
                b'B' => allowed,
                b'L' => allowed & !(Kind::Epp.bit() | Kind::Boost.bit()),
                b'W' | b'X' => 0,
                _ => return Err(Invalid),
            };
            // Never rely solely on a request from an unprivileged process.
            if mask != 0 {
                let supply = supply::read(Path::new("/sys"));
                if supply.batteries == 0 || supply.status != supply::Status::Discharging {
                    mask = 0;
                }
            }
            if mask != lease.mask {
                let _guard = lock("/run/vetrune-power-helper.lock")?;
                lease.transition(mask)?;
            }
            let state = match command {
                b'X' => "blocked",
                b'L' => "light",
                b'B' if mask != 0 => "saving",
                _ => "waiting",
            };
            let report = (state, lease.changed.len());
            if previous != Some(report) {
                writeln!(reply, "{state} {}", report.1).map_err(|_| Failed)?;
                previous = Some(report);
            }
        }
        Ok(())
    })();
    lease.release(0)?;
    result
}
