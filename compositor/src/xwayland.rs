//! Rootless X11 clients get a private display, never the parent X server.
pub(crate) mod native;
mod resources;
use smithay::reexports::calloop::channel;
use std::{
    env,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::{
        fd::AsRawFd,
        linux::net::SocketAddrExt,
        unix::{
            fs::{MetadataExt, OpenOptionsExt},
            net::{SocketAddr, UnixListener},
            process::CommandExt,
        },
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::Duration,
};

pub(crate) enum Event {
    Exited { pid: u32 },
    Retry,
    Stable { pid: u32 },
}

/// Wait in a dedicated thread instead of polling the child from the compositor
/// loop. The loop is woken only after the child has actually exited, or after a
/// delayed retry requested by the backoff policy.
pub(crate) fn schedule_retry(sender: channel::Sender<Event>, attempt: u32) {
    let shift = attempt.min(7);
    let delay = Duration::from_millis(250u64.saturating_mul(1u64 << shift).min(30_000));
    eprintln!("Retrying xwayland-satellite in {} ms", delay.as_millis());
    thread::spawn(move || {
        thread::sleep(delay);
        let _ = sender.send(Event::Retry);
    });
}

pub(crate) fn schedule_stability(sender: channel::Sender<Event>, pid: u32) {
    thread::spawn(move || {
        // Do not reset backoff just because a process managed to spawn. A
        // satellite that crashes immediately must still back off exponentially.
        thread::sleep(Duration::from_secs(10));
        let _ = sender.send(Event::Stable { pid });
    });
}

pub(crate) struct Bridge {
    display: String,
    authority: OwnedPath,
    _socket: OwnedPath,
    // Keep both listener fds open in the compositor so a crashed satellite can
    // be replaced without changing DISPLAY or invalidating Xauthority.
    _listeners: [UnixListener; 2],
    pid: Option<u32>,
    alive: Arc<AtomicBool>,
}

// Only unlink the inode we created, including on partial startup failure.
struct OwnedPath(PathBuf, u64, u64);
impl OwnedPath {
    fn new(path: PathBuf) -> io::Result<Self> {
        let m = fs::symlink_metadata(&path)?;
        Ok(Self(path, m.dev(), m.ino()))
    }
}
impl Drop for OwnedPath {
    fn drop(&mut self) {
        if let Ok(m) = fs::symlink_metadata(&self.0) {
            if (m.dev(), m.ino()) == (self.1, self.2) {
                let _ = fs::remove_file(&self.0);
            }
        }
    }
}

fn authority(number: u16) -> io::Result<(OwnedPath, zeroize::Zeroizing<[u8; 16]>)> {
    let dir = env::var_os("XDG_RUNTIME_DIR")
        .ok_or_else(|| io::Error::other("missing XDG_RUNTIME_DIR"))?;
    let path = Path::new(&dir).join(format!("vetrune-X{}-{}.auth", number, std::process::id()));
    let mut f = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&path)?;
    let owned = OwnedPath::new(path)?;
    let mut cookie = zeroize::Zeroizing::new([0u8; 16]);
    File::open("/dev/urandom")?.read_exact(&mut *cookie)?;
    // Xauthority FamilyWild, empty address, display number, auth name and data.
    f.write_all(&0xffffu16.to_be_bytes())?;
    for field in [
        b"".as_slice(),
        number.to_string().as_bytes(),
        b"MIT-MAGIC-COOKIE-1",
        &*cookie,
    ] {
        f.write_all(&(field.len() as u16).to_be_bytes())?;
        f.write_all(field)?;
    }
    Ok((owned, cookie))
}

fn socket_dir() -> io::Result<&'static Path> {
    let dir = Path::new("/tmp/.X11-unix");
    let meta = fs::symlink_metadata(dir)?;
    // A shared socket directory must not let other users replace our endpoints.
    if !meta.is_dir()
        || (meta.uid() != 0 && meta.uid() != unsafe { libc::geteuid() })
        || (meta.mode() & 0o022 != 0 && meta.mode() & 0o1000 == 0)
    {
        return Err(io::Error::other("unsafe /tmp/.X11-unix"));
    }
    Ok(dir)
}

fn sockets(number: Option<u16>) -> io::Result<(u16, OwnedPath, [UnixListener; 2])> {
    let dir = socket_dir()?;
    for n in number.unwrap_or(1)..=number.unwrap_or(63) {
        let path = dir.join(format!("X{n}"));
        if Path::new(&format!("/tmp/.X{n}-lock")).try_exists()? {
            continue;
        }
        let addr = SocketAddr::from_abstract_name(path.as_os_str().as_encoded_bytes())?;
        let abstract_socket = match UnixListener::bind_addr(&addr) {
            Ok(s) => s,
            Err(e) if e.kind() == io::ErrorKind::AddrInUse => continue,
            Err(e) => return Err(e),
        };
        let socket = match UnixListener::bind(&path) {
            Ok(s) => s,
            Err(e) if e.kind() == io::ErrorKind::AddrInUse => continue,
            Err(e) => return Err(e),
        };
        return Ok((n, OwnedPath::new(path)?, [socket, abstract_socket]));
    }
    Err(io::Error::other("no available local X11 display"))
}

impl Bridge {
    fn start(
        state: &crate::Smallvil,
        sender: channel::Sender<Event>,
        reuse: Option<(u16, OwnedPath)>,
    ) -> io::Result<Option<Self>> {
        if matches!(
            env::var("VETRUNE_XWAYLAND").as_deref(),
            Ok("0" | "off" | "false")
        ) {
            return Ok(None);
        }
        for (bin, arg) in [
            ("Xwayland", "-version"),
            ("xwayland-satellite", "--test-listenfd-support"),
        ] {
            match Command::new(bin)
                .arg(arg)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
            {
                Ok(status) if status.success() => (),
                _ => return Err(io::Error::other(format!("missing or incompatible {bin}"))),
            }
        }
        let (number, socket, listeners) = sockets(reuse.as_ref().map(|(n, _)| *n))?;
        let authority = match reuse {
            Some((_, file)) => file,
            None => authority(number)?.0,
        };
        let display = format!(":{number}");
        let mut bridge = Self {
            display,
            authority,
            _socket: socket,
            _listeners: listeners,
            pid: None,
            alive: Arc::new(AtomicBool::new(false)),
        };
        bridge.spawn(state.socket_name.as_os_str(), state.output_size(), sender)?;
        eprintln!("Xwayland via satellite on {}", bridge.display);
        Ok(Some(bridge))
    }

    pub(crate) fn pid(&self) -> u32 {
        self.pid.unwrap_or(0)
    }

    fn spawn(
        &mut self,
        wayland_display: &std::ffi::OsStr,
        resolution: (i32, i32),
        sender: channel::Sender<Event>,
    ) -> io::Result<()> {
        let Some((width, height)) = (resolution.0 > 0 && resolution.1 > 0).then_some(resolution)
        else {
            return Err(io::Error::other("invalid compositor output size"));
        };
        let mut cmd = Command::new("xwayland-satellite");
        cmd.env_remove("DISPLAY")
            .env_remove("XAUTHORITY")
            .env("WAYLAND_DISPLAY", wayland_display)
            .env("VETRUNE_RESOLUTION", format!("{width}x{height}"))
            .env("GDK_BACKEND", "wayland,x11")
            .process_group(0)
            .arg(&self.display)
            .args(["-nolisten", "tcp", "-auth"])
            .arg(&self.authority.0);
        let fds = self._listeners.each_ref().map(AsRawFd::as_raw_fd);
        for fd in fds {
            cmd.arg("-listenfd").arg(fd.to_string());
        }
        // The parent retains the listeners for a later restart. Only the child
        // clears CLOEXEC, using async-signal-safe fcntl in pre_exec.
        unsafe {
            cmd.pre_exec(move || {
                for fd in fds {
                    if libc::fcntl(fd, libc::F_SETFD, 0) < 0 {
                        return Err(io::Error::last_os_error());
                    }
                }
                Ok(())
            });
        }
        let mut child = cmd.spawn()?;
        let pid = child.id();
        let alive = Arc::new(AtomicBool::new(true));
        self.alive = alive.clone();
        self.pid = Some(pid);
        thread::Builder::new()
            .name("vetrune-xwayland-watch".into())
            .spawn(move || {
                let _status = child.wait();
                // satellite owns the Xwayland child in this process group. If
                // satellite dies first, terminate the group before notifying
                // the compositor so the next instance can reuse the display.
                unsafe {
                    libc::kill(-(pid as i32), libc::SIGTERM);
                }
                alive.store(false, Ordering::Release);
                let _ = sender.send(Event::Exited { pid });
            })
            .map(|_| ())
            .map_err(|error| {
                // The child must not be left running when a watcher cannot be
                // created. This path is exceptionally rare, but deterministic.
                unsafe { libc::kill(-(pid as i32), libc::SIGTERM) };
                io::Error::other(format!("unable to watch xwayland-satellite: {error}"))
            })
    }

    pub(crate) fn is_pid(&self, pid: u32) -> bool {
        self.pid == Some(pid)
    }

    pub(crate) fn is_alive(&self, pid: u32) -> bool {
        self.pid == Some(pid) && self.alive.load(Ordering::Acquire)
    }

    pub(crate) fn mark_exited(&mut self, pid: u32) -> bool {
        if self.pid == Some(pid) && !self.alive.load(Ordering::Acquire) {
            self.pid = None;
            true
        } else {
            false
        }
    }

    pub(crate) fn restart(
        &mut self,
        wayland_display: &std::ffi::OsStr,
        resolution: (i32, i32),
        sender: channel::Sender<Event>,
    ) -> io::Result<()> {
        if self.pid.is_some() {
            return Ok(());
        }
        self.spawn(wayland_display, resolution, sender)
    }

    pub(crate) fn configure(&self, cmd: &mut Command) {
        cmd.env("DISPLAY", &self.display)
            .env("XAUTHORITY", &self.authority.0)
            .env("GDK_BACKEND", "wayland,x11");
    }
}
impl Drop for Bridge {
    fn drop(&mut self) {
        if let Some(pid) = self.pid.take() {
            if self.alive.load(Ordering::Acquire) {
                // Satellite and its Xwayland child have their own process group.
                unsafe {
                    libc::kill(-(pid as i32), libc::SIGTERM);
                }
            }
        }
    }
}
