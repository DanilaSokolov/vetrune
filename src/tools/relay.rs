//! Private viewer transport: frame stream on stdout, fixed-size input on stdin.
//! Packet type `3` updates the logical desktop size. Pointer packets are then
//! scaled into the fixed Xvfb screen, so resizing the Wayland desktop does not
//! change the X server or invalidate its input coordinate range.
use std::{
    collections::BTreeSet,
    env,
    fs::OpenOptions,
    io::{self, Read, Write},
    os::unix::{fs::OpenOptionsExt, net::UnixStream},
    path::PathBuf,
    thread,
    time::Duration,
};
use x11rb::{
    connection::Connection,
    protocol::{xproto::*, xtest},
};

pub(super) fn run() -> super::Result {
    let runtime = PathBuf::from(env::var_os("XDG_RUNTIME_DIR").ok_or("missing XDG_RUNTIME_DIR")?);
    let lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(runtime.join("vetrune-layers.lock"))?;
    lock.try_lock()
        .map_err(|_| "This desktop already has a native viewer.")?;
    let mut attempts = 200;
    let mut stream = loop {
        attempts -= 1;
        match UnixStream::connect(runtime.join("vetrune-layers")) {
            Ok(s) => break s,
            Err(e)
                if attempts > 0
                    && matches!(
                        e.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                    ) =>
            {
                thread::sleep(Duration::from_millis(50))
            }
            Err(e) => return Err(e.into()),
        }
    };
    let (x, screen) = x11rb::connect(None)?;
    xtest::get_version(&x, 2, 2)?.reply()?;
    let screen = &x.setup().roots[screen];
    let physical_size = [
        u32::from(screen.width_in_pixels).max(1),
        u32::from(screen.height_in_pixels).max(1),
    ];
    let mut pressed = BTreeSet::new();
    let result = (|| -> super::Result {
        use std::os::fd::{AsFd, AsRawFd};
        let mut fds = [0, stream.as_raw_fd()].map(|fd| libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        });
        let mut bytes = [0; 4096 + 12];
        let mut used = 0;
        let mut frame = vec![0; 256 * 1024];
        let mut stdin = std::fs::File::from(std::io::stdin().as_fd().try_clone_to_owned()?);
        let mut stdout = io::stdout().lock();
        let mut logical_size = physical_size;
        loop {
            // SAFETY: both descriptors remain open and the slice has exactly two entries.
            if unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, -1) } < 0 {
                let error = io::Error::last_os_error();
                if error.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(error.into());
            }
            if fds[0].revents != 0 {
                let n = stdin.read(&mut bytes[used..])?;
                if n == 0 {
                    break;
                }
                used += n;
                for chunk in bytes[..used].chunks_exact(12) {
                    let [kind, a, b] =
                        [0, 4, 8].map(|i| i32::from_le_bytes(chunk[i..i + 4].try_into().unwrap()));
                    match (kind, a, b) {
                        (3, w, h) if w > 0 && h > 0 => {
                            logical_size = [w as u32, h as u32];
                        }
                        (0, 0..=32767, 0..=32767)
                            if (a as u32) < logical_size[0] && (b as u32) < logical_size[1] =>
                        {
                            let mapped_x = map_axis(a as u32, logical_size[0], physical_size[0]);
                            let mapped_y = map_axis(b as u32, logical_size[1], physical_size[1]);
                            xtest::fake_input(
                                &x,
                                MOTION_NOTIFY_EVENT,
                                0,
                                0,
                                screen.root,
                                mapped_x as i16,
                                mapped_y as i16,
                                0,
                            )?;
                        }
                        (1, 1..=12, 0..=1) | (2, 8..=255, 0..=1) => {
                            let code = if kind == 1 {
                                BUTTON_PRESS_EVENT
                            } else {
                                KEY_PRESS_EVENT
                            };
                            let key = (code, a as u8);
                            if b == 1 {
                                pressed.insert(key);
                            } else {
                                pressed.remove(&key);
                            }
                            xtest::fake_input(&x, code + (1 - b) as u8, key.1, 0, 0, 0, 0, 0)?;
                        }
                        _ => {}
                    }
                }
                bytes.copy_within(used - used % 12..used, 0);
                used %= 12;
                x.flush()?;
            }
            if fds[1].revents != 0 {
                let n = stream.read(&mut frame)?;
                if n == 0 {
                    break;
                }
                stdout.write_all(&frame[..n])?;
                stdout.flush()?;
            }
        }
        Ok(())
    })();
    for (code, detail) in pressed {
        let _ = xtest::fake_input(&x, code + 1, detail, 0, 0, 0, 0, 0);
    }
    let _ = x.flush();
    result
}

fn map_axis(value: u32, logical: u32, physical: u32) -> u32 {
    let logical_max = logical.saturating_sub(1).max(1);
    let physical_max = physical.saturating_sub(1);
    value
        .min(logical_max)
        .saturating_mul(physical_max)
        .saturating_add(logical_max / 2)
        / logical_max
}
