//! Conservative process termination for the monitor.
//!
//! On Linux this deliberately uses pidfds only.  Opening a pidfd first and
//! then checking `/proc` makes the UID and start-time checks resistant to a
//! PID being recycled between sampling and the user's click.  There is no
//! `kill(2)` or shell fallback here.

use super::sample::Process;
use std::io;

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use std::{
        fs,
        os::fd::{AsRawFd, FromRawFd, OwnedFd},
        ptr,
    };

    fn caller_uid() -> Option<u32> {
        // A root caller would have the privilege to signal unrelated system
        // processes.  The monitor intentionally never operates in that mode.
        let uid = unsafe { libc::getuid() };
        let euid = unsafe { libc::geteuid() };
        (uid == euid && uid != 0).then_some(uid)
    }

    fn syscall_error() -> io::Error {
        let error = io::Error::last_os_error();
        match error.raw_os_error() {
            Some(libc::ENOSYS) => io::ErrorKind::Unsupported.into(),
            Some(libc::ESRCH) => io::ErrorKind::NotFound.into(),
            _ => error,
        }
    }

    fn pidfd_open(pid: u32) -> io::Result<OwnedFd> {
        if pid > libc::pid_t::MAX as u32 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "PID is out of range",
            ));
        }
        let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid as libc::pid_t, 0) };
        if fd < 0 {
            return Err(syscall_error());
        }
        // `pidfd_open` returns a newly-owned file descriptor on success.
        Ok(unsafe { OwnedFd::from_raw_fd(fd as libc::c_int) })
    }

    fn send_signal(fd: &OwnedFd, signal: libc::c_int) -> io::Result<()> {
        let result = unsafe {
            libc::syscall(
                libc::SYS_pidfd_send_signal,
                fd.as_raw_fd(),
                signal,
                ptr::null::<libc::siginfo_t>(),
                0,
            )
        };
        if result < 0 {
            Err(syscall_error())
        } else {
            Ok(())
        }
    }

    // Linux comm is often limited to 15 bytes. These are the session
    // services, including the X server and the transport for Docker.
    fn protected(name: &str) -> bool {
        matches!(
            name,
            "vetrune-composito"
                | "vetrune-compositor"
                | "vetrune-viewer"
                | "vetrune-monitor"
                | "desktop"
                | "Xvfb"
                | "Xorg"
                | "Xwayland"
                | "openbox"
                | "cage"
                | "systemd"
                | "greetd"
                | "x11vnc"
                | "vetrune-vnc"
                | "dbus-daemon"
                | "dbus-broker"
                | "dbus-run-sessio"
                | "dbus-run-session"
        )
    }

    // Used while rendering. Re-read the live identity only on confirmation.
    pub(super) fn allowed(process: &Process) -> bool {
        process.pid > 1
            && process.pid != std::process::id()
            && process.start_time != 0
            && process.uid.is_some()
            && process.uid == caller_uid()
            && !matches!(process.state, 'Z' | 'X' | 'x')
            && !protected(&process.name)
    }

    pub(super) fn send(process: &Process, force: bool) -> io::Result<()> {
        if !allowed(process) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let fd = pidfd_open(process.pid)?;
        let dir = std::path::PathBuf::from(format!("/proc/{}", process.pid));
        let status = fs::read_to_string(dir.join("status"))?;
        let uid = caller_uid().ok_or(io::ErrorKind::PermissionDenied)?;
        let creds = status
            .lines()
            .find_map(|s| s.strip_prefix("Uid:"))
            .ok_or(io::ErrorKind::InvalidData)?
            .split_whitespace();
        if !creds.map(|n| n.parse::<u32>().ok()).eq([Some(uid); 4]) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let stat = super::super::sample::parse_process_stat(&fs::read(dir.join("stat"))?)
            .ok_or(io::ErrorKind::InvalidData)?;
        if stat.name != process.name
            || stat.start_time != process.start_time
            || matches!(stat.state, 'Z' | 'X' | 'x')
        {
            return Err(io::ErrorKind::NotFound.into());
        }
        send_signal(&fd, if force { libc::SIGKILL } else { libc::SIGTERM })
    }
}

/// Whether this sampled process may be terminated by the monitor.
pub fn allowed(process: &Process) -> bool {
    #[cfg(target_os = "linux")]
    {
        linux::allowed(process)
    }

    #[cfg(not(target_os = "linux"))]
    {
        let _ = process;
        false
    }
}

/// Terminate an eligible process with SIGTERM, or SIGKILL when `force` is set.
pub fn send(process: &Process, force: bool) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    {
        linux::send(process, force)
    }

    #[cfg(not(target_os = "linux"))]
    {
        let _ = (process, force);
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "process termination is supported only on Linux",
        ))
    }
}
