//! Keep plain UTF-8 copied from the X11 bridge available when its owner exits.
//! All other selections stay client-owned. Never write clipboard data to disk.
use crate::{CalloopData, Smallvil};
use smithay::{
    input::Seat,
    reexports::calloop::{
        generic::Generic, Interest, LoopHandle, Mode, PostAction, RegistrationToken,
    },
    wayland::selection::{
        data_device::{
            clear_data_device_selection, request_data_device_client_selection,
            set_data_device_selection,
        },
        SelectionHandler, SelectionSource, SelectionTarget,
    },
};
use std::{
    fs::File,
    io::{self, Read, Write},
    os::fd::{AsRawFd, OwnedFd},
    sync::Arc,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const LIMIT: usize = 1024 * 1024;
const MAX_SENDS: usize = 16;
const TEXT: [&str; 3] = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain"];
type Text = Arc<Zeroizing<Vec<u8>>>;

#[derive(Default)]
pub(crate) struct Clipboard {
    generation: u64,
    capture: Option<String>,
    sends: Vec<(OwnedFd, Text)>,
    active: Vec<Transfer>,
    next_id: u64,
}

struct Transfer {
    id: u64,
    generation: u64,
    deadline: Instant,
    token: RegistrationToken,
}

impl Clipboard {
    fn invalidate(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.capture = None;
        self.sends.clear();
    }

    pub(crate) fn timeout(&self) -> Option<Duration> {
        self.active
            .first()
            .map(|t| t.deadline.saturating_duration_since(Instant::now()))
    }

    // A client can stop reading or writing at any point. Remove stalled sources
    // on a deadline, with no periodic wakeups when there is no transfer.
    fn watch(
        &mut self,
        handle: &LoopHandle<CalloopData>,
        fd: OwnedFd,
        interest: Interest,
        mut process: impl FnMut(&File, &mut Smallvil) -> io::Result<()> + 'static,
    ) {
        let raw = fd.as_raw_fd();
        // SAFETY: fd is owned here and remains open for both fcntl calls.
        unsafe {
            let flags = libc::fcntl(raw, libc::F_GETFL);
            if flags < 0 || libc::fcntl(raw, libc::F_SETFL, flags | libc::O_NONBLOCK) < 0 {
                return;
            }
        }
        self.next_id = self.next_id.wrapping_add(1);
        let id = self.next_id;
        let generation = self.generation;
        let source = Generic::new(File::from(fd), interest, Mode::Level);
        if let Ok(token) = handle.insert_source(source, move |_, file, data| {
            let state = &mut data.state;
            if state.clipboard.generation == generation && state.lock.is_none() {
                if let Err(error) = process(file, state) {
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                    ) {
                        return Ok(PostAction::Continue);
                    }
                }
            }
            state.clipboard.active.retain(|t| t.id != id);
            Ok(PostAction::Remove)
        }) {
            self.active.push(Transfer {
                id,
                generation,
                token,
                deadline: Instant::now() + Duration::from_secs(5),
            });
        }
    }
}

impl SelectionHandler for Smallvil {
    type SelectionUserData = Text;

    fn new_selection(
        &mut self,
        ty: SelectionTarget,
        source: Option<SelectionSource>,
        _seat: Seat<Self>,
    ) {
        if ty != SelectionTarget::Clipboard {
            return;
        }
        self.clipboard.invalidate();
        if self.lock.is_some() || !self.bridge_has_focus() {
            return;
        }
        let Some(source) = source else { return };
        let mimes = source.mime_types();
        // A strict allow-list excludes rich formats, file lists and privacy
        // markers (including x-kde-passwordManagerHint) even alongside text.
        if mimes.iter().any(|m| {
            !TEXT.contains(&m.as_str())
                && !matches!(
                    m.as_str(),
                    "TARGETS" | "MULTIPLE" | "SAVE_TARGETS" | "application/x-wayland-targets"
                )
        }) {
            return;
        }
        self.clipboard.capture = TEXT
            .iter()
            .find(|mime| mimes.iter().any(|m| m == **mime))
            .map(|mime| mime.to_string());
    }

    fn send_selection(
        &mut self,
        ty: SelectionTarget,
        mime: String,
        fd: OwnedFd,
        _seat: Seat<Self>,
        text: &Text,
    ) {
        if ty == SelectionTarget::Clipboard
            && self.lock.is_none()
            && TEXT.contains(&mime.as_str())
            && self.clipboard.sends.len() + self.clipboard.active.len() < MAX_SENDS
        {
            self.clipboard.sends.push((fd, text.clone()));
        }
    }
}

impl Smallvil {
    // Smithay only accepts SetSelection from the keyboard-focused client.
    // Match that client to the satellite child, not an untrusted app_id.
    fn bridge_has_focus(&self) -> bool {
        #[cfg(target_os = "linux")]
        {
            use smithay::reexports::wayland_server::Resource;
            let Some(bridge) = &self.xwayland else {
                return false;
            };
            self.seat
                .get_keyboard()
                .and_then(|k| k.current_focus())
                .and_then(|surface| surface.client())
                .and_then(|client| client.get_credentials(&self.display_handle).ok())
                .is_some_and(|cred| cred.pid as u32 == bridge.pid())
        }
        #[cfg(not(target_os = "linux"))]
        {
            false
        }
    }

    pub(crate) fn clear_clipboard(&mut self) {
        self.clipboard.invalidate();
        clear_data_device_selection(&self.display_handle, &self.seat);
    }

    pub(crate) fn dispatch_clipboard(&mut self, handle: &LoopHandle<CalloopData>) {
        let generation = self.clipboard.generation;
        let now = Instant::now();
        self.clipboard.active.retain(|t| {
            let keep = t.generation == generation && t.deadline > now;
            if !keep {
                handle.remove(t.token);
            }
            keep
        });

        for (fd, text) in std::mem::take(&mut self.clipboard.sends) {
            let mut sent = 0;
            self.clipboard
                .watch(handle, fd, Interest::WRITE, move |mut file, _| {
                    while sent < text.len() {
                        let n = file.write(&text[sent..])?;
                        if n == 0 {
                            break;
                        }
                        sent += n;
                    }
                    Ok(())
                });
        }

        // Smithay installs the source after new_selection returns. Request it
        // now, and keep its normal offer intact on failure or oversize data.
        let Some(mime) = self.clipboard.capture.take() else {
            return;
        };
        let Ok((reader, writer)) = io::pipe() else {
            return;
        };
        if request_data_device_client_selection(&self.seat, mime, writer.into()).is_err() {
            return;
        }
        let mut text = Zeroizing::new(Vec::new());
        self.clipboard.watch(
            handle,
            reader.into(),
            Interest::READ,
            move |mut file, state| {
                let mut buf = [0; 8192];
                loop {
                    let n = file.read(&mut buf)?;
                    if n == 0 {
                        if !text.is_empty() && std::str::from_utf8(&text).is_ok() {
                            set_data_device_selection(
                                &state.display_handle,
                                &state.seat,
                                TEXT.map(String::from).to_vec(),
                                Arc::new(std::mem::take(&mut text)),
                            );
                        }
                        return Ok(());
                    }
                    if text.len() + n > LIMIT {
                        return Ok(());
                    }
                    text.extend_from_slice(&buf[..n]);
                }
            },
        );
    }
}
