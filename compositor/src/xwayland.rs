//! Rootless X11 clients get a private display, never the parent X server.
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
    process::{Child, Command, Stdio},
};

pub(crate) struct Bridge {
    display: String,
    authority: OwnedPath,
    _socket: OwnedPath,
    process: Child,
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

fn authority(number: u16) -> io::Result<OwnedPath> {
    let dir = env::var_os("XDG_RUNTIME_DIR")
        .ok_or_else(|| io::Error::other("missing XDG_RUNTIME_DIR"))?;
    let path = Path::new(&dir).join(format!("vetrune-X{}-{}.auth", number, std::process::id()));
    let mut f = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&path)?;
    let owned = OwnedPath::new(path)?;
    let mut cookie = [0u8; 16];
    File::open("/dev/urandom")?.read_exact(&mut cookie)?;
    // Xauthority FamilyWild, empty address, display number, auth name and data.
    f.write_all(&0xffffu16.to_be_bytes())?;
    for field in [
        b"".as_slice(),
        number.to_string().as_bytes(),
        b"MIT-MAGIC-COOKIE-1",
        &cookie,
    ] {
        f.write_all(&(field.len() as u16).to_be_bytes())?;
        f.write_all(field)?;
    }
    Ok(owned)
}

fn sockets() -> io::Result<(u16, OwnedPath, [UnixListener; 2])> {
    let dir = Path::new("/tmp/.X11-unix");
    let meta = fs::symlink_metadata(dir)?;
    // A shared socket directory must not let other users replace our endpoints.
    if !meta.is_dir()
        || (meta.uid() != 0 && meta.uid() != unsafe { libc::geteuid() })
        || (meta.mode() & 0o022 != 0 && meta.mode() & 0o1000 == 0)
    {
        return Err(io::Error::other("unsafe /tmp/.X11-unix"));
    }
    for n in 1..=63 {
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
    pub(crate) fn start(state: &crate::Smallvil) -> io::Result<Option<Self>> {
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
        let (number, socket, listeners) = sockets()?;
        let authority = authority(number)?;
        let display = format!(":{number}");
        let mut cmd = state.client("xwayland-satellite");
        cmd.process_group(0)
            .arg(&display)
            .args(["-nolisten", "tcp", "-auth"])
            .arg(&authority.0);
        let fds = listeners.each_ref().map(AsRawFd::as_raw_fd);
        for fd in fds {
            cmd.arg("-listenfd").arg(fd.to_string());
        }
        // The listeners stay open until spawn returns. Only the child clears
        // CLOEXEC, using async-signal-safe fcntl without allocating in pre_exec.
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
        let process = cmd.spawn()?;
        eprintln!("Xwayland via satellite on {display}");
        Ok(Some(Self {
            display,
            authority,
            _socket: socket,
            process,
        }))
    }

    pub(crate) fn pid(&self) -> u32 {
        self.process.id()
    }

    pub(crate) fn configure(&self, cmd: &mut Command) {
        cmd.env("DISPLAY", &self.display)
            .env("XAUTHORITY", &self.authority.0)
            .env("GDK_BACKEND", "wayland,x11");
    }
    pub(crate) fn exited(&mut self) -> bool {
        if let Ok(Some(status)) = self.process.try_wait() {
            eprintln!("xwayland-satellite exited ({status}), disabling X11 for new clients");
            return true;
        }
        false
    }
}
impl Drop for Bridge {
    fn drop(&mut self) {
        if matches!(self.process.try_wait(), Ok(None)) {
            // Satellite and its Xwayland child have their own process group.
            unsafe {
                libc::kill(-(self.process.id() as i32), libc::SIGTERM);
            }
            let _ = self.process.wait();
        }
    }
}
