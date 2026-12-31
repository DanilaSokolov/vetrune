//! Output capture for the system xdg-desktop-portal-wlr backend.
//! Keep raw screen access private. Authorize the peer, never its app_id.
use crate::Smallvil;
use smithay::{
    output::Output,
    reexports::{
        wayland_protocols_wlr::screencopy::v1::server::{
            zwlr_screencopy_frame_v1::{self as frame, ZwlrScreencopyFrameV1 as Frame},
            zwlr_screencopy_manager_v1::{self as manager, ZwlrScreencopyManagerV1 as Manager},
        },
        wayland_server::{
            protocol::{wl_buffer::WlBuffer, wl_shm::Format},
            Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource,
        },
    },
    wayland::shm::with_buffer_contents_mut,
};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Default)]
pub(crate) struct Capture {
    requests: Vec<(Frame, WlBuffer, bool)>,
}
struct Region {
    output: Output,
    size: (i32, i32),
    rect: [i32; 4],
}
struct Ticket {
    region: Option<Region>,
    copied: AtomicBool,
}

#[cfg(target_os = "linux")]
fn portal(pid: i32) -> bool {
    use std::fs;
    let executable = |pid| fs::read_link(format!("/proc/{pid}/exe")).ok();
    let backend = |pid| {
        executable(pid).is_some_and(|p| {
            p == std::path::Path::new("/usr/libexec/xdg-desktop-portal-wlr")
                || p == std::path::Path::new("/usr/lib/xdg-desktop-portal-wlr")
        })
    };
    if backend(pid) {
        return true;
    }
    // xdpw's Screenshot implementation calls grim, sometimes via /bin/sh.
    if executable(pid).as_deref() != Some(std::path::Path::new("/usr/bin/grim")) {
        return false;
    }
    let parent = |pid| -> Option<i32> {
        fs::read_to_string(format!("/proc/{pid}/status"))
            .ok()?
            .lines()
            .find_map(|line| line.strip_prefix("PPid:")?.trim().parse().ok())
    };
    let Some(ppid) = parent(pid) else {
        return false;
    };
    backend(ppid)
        || (executable(ppid).is_some_and(|p| {
            matches!(
                p.to_str(),
                Some("/usr/bin/dash" | "/usr/bin/bash" | "/usr/bin/sh")
            )
        }) && parent(ppid).is_some_and(backend))
}
fn allowed(client: &Client, dh: &DisplayHandle) -> bool {
    #[cfg(target_os = "linux")]
    return client
        .get_credentials(dh)
        .is_ok_and(|cred| portal(cred.pid));
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (client, dh);
        false
    }
}

// Global filtering runs under the Wayland backend lock. Query the socket
// before insert_client, never re-enter the backend in can_view.
pub fn can_capture_peer(socket: &std::os::unix::net::UnixStream) -> bool {
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        let mut cred = libc::ucred {
            pid: 0,
            uid: 0,
            gid: 0,
        };
        let mut len = std::mem::size_of_val(&cred) as libc::socklen_t;
        let rc = unsafe {
            libc::getsockopt(
                socket.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                (&mut cred as *mut libc::ucred).cast(),
                &mut len,
            )
        };
        rc == 0 && cred.pid > 0 && portal(cred.pid)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = socket;
        false
    }
}

impl GlobalDispatch<Manager, ()> for Smallvil {
    fn can_view(client: Client, _: &()) -> bool {
        client
            .get_data::<crate::state::ClientState>()
            .is_some_and(|d| d.can_capture)
    }
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<Manager>,
        _: &(),
        init: &mut DataInit<'_, Self>,
    ) {
        init.init(resource, ());
    }
}
impl Dispatch<Manager, ()> for Smallvil {
    fn request(
        state: &mut Self,
        client: &Client,
        _: &Manager,
        request: manager::Request,
        _: &(),
        dh: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        let (frame, output, rect) = match request {
            manager::Request::CaptureOutput { frame, output, .. } => (frame, output, None),
            manager::Request::CaptureOutputRegion {
                frame,
                output,
                x,
                y,
                width,
                height,
                ..
            } => (frame, output, Some([x, y, width, height])),
            _ => return,
        };
        let region = (|| {
            if !state.can_capture() || !allowed(client, dh) {
                return None;
            }
            let out = Output::from_resource(&output)?;
            state.space.output_geometry(&out)?;
            let (w, h) = out.current_mode()?.size.into();
            // wlr-screencopy regions are output-local logical coordinates.
            // The advertised SHM buffer and readback rows are physical pixels.
            let scale = out.current_scale().fractional_scale();
            let px = |v: i32| (v as f64 * scale).round() as i32;
            let [x, y, right, bottom] = rect.map_or([0, 0, w, h], |[x, y, cw, ch]| {
                [
                    px(x).max(0),
                    px(y).max(0),
                    px(x.saturating_add(cw)).min(w),
                    px(y.saturating_add(ch)).min(h),
                ]
            });
            if right <= x || bottom <= y || w > 16384 || h > 16384 {
                return None;
            }
            Some(Region {
                output: out,
                size: (w, h),
                rect: [x, y, right - x, bottom - y],
            })
        })();
        let extent = region.as_ref().map(|r| r.rect);
        let frame = init.init(
            frame,
            Ticket {
                region,
                copied: AtomicBool::new(false),
            },
        );
        if let Some([_, _, w, h]) = extent {
            frame.buffer(Format::Xrgb8888, w as u32, h as u32, w as u32 * 4);
            if frame.version() >= 3 {
                frame.buffer_done();
            }
        } else {
            frame.failed();
        }
    }
}
impl Dispatch<Frame, Ticket> for Smallvil {
    fn request(
        state: &mut Self,
        client: &Client,
        frame: &Frame,
        request: frame::Request,
        ticket: &Ticket,
        dh: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        let (buffer, damage) = match request {
            frame::Request::Copy { buffer } => (buffer, false),
            frame::Request::CopyWithDamage { buffer } => (buffer, true),
            _ => return,
        };
        if ticket.copied.swap(true, Ordering::Relaxed) {
            frame.post_error(frame::Error::AlreadyUsed, "Frame already copied");
            return;
        }
        if ticket.region.is_none()
            || !state.can_capture()
            || !allowed(client, dh)
            || state.capture.requests.len() >= 16
        {
            frame.failed();
            return;
        }
        state.capture.requests.push((frame.clone(), buffer, damage));
        state.pending_frame = true;
    }
}
impl Smallvil {
    fn can_capture(&self) -> bool {
        #[cfg(all(target_os = "linux", feature = "drm"))]
        if self.screens.suspended {
            return false;
        }
        self.lock.is_none() && self.viewer.is_none()
    }
}
impl Capture {
    pub fn new(dh: &DisplayHandle) -> Self {
        if cfg!(target_os = "linux") && std::env::var("VETRUNE_SCREENCOPY").as_deref() != Ok("0") {
            dh.create_global::<Smallvil, Manager, _>(3, ());
        }
        Self::default()
    }
    pub fn pending(&self) -> bool {
        !self.requests.is_empty()
    }
    pub fn wants(&self, out: &Output) -> bool {
        self.requests.iter().any(|(f, _, _)| {
            f.data::<Ticket>()
                .and_then(|t| t.region.as_ref())
                .is_some_and(|r| r.output == *out)
        })
    }
    pub fn fail(&mut self) {
        for (f, _, _) in self.requests.drain(..) {
            if f.is_alive() {
                f.failed();
            }
        }
    }
    // Only final composed pixels are read. No intermediate, locked or prior
    // output image is retained. Convert GL RGBA to little-endian XRGB in rows.
    pub fn submit(&mut self, out: &Output, pixels: &[u8], stride: usize, rgba: bool, flip: bool) {
        self.requests.retain(|(frame, buffer, damage)| {
            if !frame.is_alive() {
                return false;
            }
            let Some(r) = frame.data::<Ticket>().and_then(|t| t.region.as_ref()) else {
                return false;
            };
            if &r.output != out {
                return true;
            }
            let [x, y, w, h] = r.rect;
            if !buffer.is_alive()
                || out.current_mode().map(|m| (m.size.w, m.size.h)) != Some(r.size)
                || stride < r.size.0 as usize * 4
                || pixels.len() < stride * r.size.1 as usize
            {
                frame.failed();
                return false;
            }
            let row_bytes = w as usize * 4;
            let copied = with_buffer_contents_mut(buffer, |ptr, len, d| {
                if d.format != Format::Xrgb8888
                    || d.width != w
                    || d.height != h
                    || d.stride != w * 4
                    || d.offset < 0
                    || (d.offset as usize).saturating_add(row_bytes * h as usize) > len
                {
                    return false;
                }
                let mut converted = if rgba { vec![0; row_bytes] } else { vec![] };
                for i in 0..h {
                    let sy = if flip { r.size.1 - 1 - y - i } else { y + i };
                    let start = sy as usize * stride + x as usize * 4;
                    let mut src = &pixels[start..start + row_bytes];
                    if rgba {
                        for (from, to) in src.chunks_exact(4).zip(converted.chunks_exact_mut(4)) {
                            to.copy_from_slice(&[from[2], from[1], from[0], 255]);
                        }
                        src = &converted;
                    }
                    // SAFETY: range checked against the mapped pool above. No
                    // references into memory shared with the client are formed.
                    unsafe {
                        std::ptr::copy_nonoverlapping(
                            src.as_ptr(),
                            ptr.add(d.offset as usize + i as usize * row_bytes),
                            row_bytes,
                        );
                    }
                }
                true
            });
            if !matches!(copied, Ok(true)) {
                frame.failed();
                return false;
            }
            let now = smithay::utils::Clock::<smithay::utils::Monotonic>::new().now();
            let time: std::time::Duration = now.into();
            frame.flags(frame::Flags::empty());
            if *damage {
                frame.damage(0, 0, w as u32, h as u32);
            }
            frame.ready(
                (time.as_secs() >> 32) as u32,
                time.as_secs() as u32,
                time.subsec_nanos(),
            );
            false
        });
    }
}
