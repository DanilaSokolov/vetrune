//! Opt-in Vetrune session helper. Only the shell has the other endpoint.
//! The socket is inherited as stdin and closes on logout, even after a crash.
use super::{
    Supply,
    profile::{self, Report},
    sampler::Sampler,
};
use std::{
    env,
    io::{self, BufRead, BufReader, Read, Write},
    os::{
        fd::{AsFd, OwnedFd},
        unix::{net::UnixStream, process::CommandExt},
    },
    process::{Child, Command, Stdio},
    time::Duration,
};

pub(super) struct Daemon {
    child: Child,
    channel: BufReader<UnixStream>,
    events: Option<super::kernel::Watch>,
}

impl Daemon {
    pub(super) fn start() -> io::Result<Self> {
        if env::var_os("VETRUNE_SOCKET").is_none() || env::var_os("WAYLAND_DISPLAY").is_none() {
            return Err(io::Error::other("a Vetrune Wayland session is required"));
        }
        let (parent, child) = UnixStream::pair()?;
        // Bound a stalled helper, allowing for the UPower and profile timeouts.
        let timeout = Some(Duration::from_secs(8));
        parent.set_read_timeout(timeout)?;
        parent.set_write_timeout(timeout)?;
        // Run exactly the shell's image, even if a package upgrade has
        // replaced its pathname. Both ends must speak the same private IPC.
        let child = Command::new("/proc/self/exe")
            .arg0("vetrune-powerd")
            .arg("--power-daemon")
            .stdin(Stdio::from(OwnedFd::from(child)))
            .spawn()?;
        Ok(Self {
            child,
            channel: BufReader::new(parent),
            events: None,
        })
    }

    pub(super) fn sample(
        &mut self,
        wake: &std::sync::Weak<std::sync::mpsc::SyncSender<()>>,
    ) -> io::Result<(Supply, Option<Report>, bool)> {
        if self
            .events
            .as_ref()
            .is_none_or(super::kernel::Watch::finished)
        {
            self.events = super::kernel::Watch::start(wake.clone());
        }
        self.channel
            .get_mut()
            .write_all(if self.events.is_some() { b"K" } else { b"?" })?;
        let mut bytes = Vec::new();
        (&mut self.channel)
            .take(16384)
            .read_until(b'\n', &mut bytes)?;
        Ok(serde_json::from_slice(&bytes)?)
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        // Only called between requests or after an IPC failure. Reap the
        // old writer before returning control to the in-process sampler.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub(crate) fn serve() -> io::Result<()> {
    if !profile::experimental()
        || env::var_os("VETRUNE_SOCKET").is_none()
        || env::var_os("WAYLAND_DISPLAY").is_none()
    {
        return Err(io::Error::other("requires an opted-in Vetrune session"));
    }
    let mut socket = UnixStream::from(io::stdin().as_fd().try_clone_to_owned()?);
    socket.peer_addr()?;
    // SAFETY: PR_SET_NAME reads a static NUL-terminated Linux task name.
    unsafe {
        libc::prctl(libc::PR_SET_NAME, c"vetrune-powerd".as_ptr(), 0, 0, 0);
    }
    let mut sampler = Sampler::default();
    let mut request = [0];
    while socket.read(&mut request)? == 1 {
        if !matches!(request[0], b'?' | b'K') || !profile::experimental() {
            break;
        }
        let mut reply = serde_json::to_vec(&sampler.sample(true, request[0] == b'K'))?;
        reply.push(b'\n');
        socket.write_all(&reply)?;
    }
    Ok(())
}
