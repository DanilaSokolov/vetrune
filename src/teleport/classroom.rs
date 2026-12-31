//! An opt-in classroom session. Only the presenter talks to the compositor.
//! Each viewer can hold one in-flight JPEG and otherwise sees the latest frame.
use super::*;
use ring::rand::{SecureRandom, SystemRandom};
use std::{collections::HashMap, sync::Condvar};
use tungstenite::{Bytes, Message};

#[path = "classroom/invitation.rs"]
mod invitation;
#[path = "classroom/web.rs"]
mod web;

const PORT: u16 = 39743;
const CAPACITY: usize = CLASS_CAPACITY;
const JOIN_WINDOW: Duration = Duration::from_secs(300);
const IDLE: Duration = Duration::from_secs(3);

fn new_code() -> Result<String> {
    let mut buf = [0; 4];
    SystemRandom::new().fill(&mut buf).map_err(|_| "random")?;
    Ok(format!("{:08}", u32::from_be_bytes(buf) % 100_000_000))
}

struct State {
    code: String,
    until: Instant,
    failures: HashMap<Ipv4Addr, usize>,
    viewers: usize,
    paused: bool,
    generation: u64,
    latest: Option<Bytes>,
    sockets: HashMap<u64, (TcpStream, Option<Instant>)>,
    stopped: bool,
}

impl State {
    fn outbound(&self, seen: &mut Option<u64>) -> Message {
        let changed = *seen != Some(self.generation);
        *seen = Some(self.generation);
        match &self.latest {
            _ if self.paused => Message::text("paused"),
            Some(image) if changed => Message::Binary(image.clone()),
            _ => Message::text("alive"),
        }
    }

    fn admit(&mut self, ip: Ipv4Addr, pin: &str) -> &'static str {
        if self.stopped || Instant::now() >= self.until {
            return "closed";
        }
        if self.viewers >= CAPACITY {
            return "full";
        }
        // Limit both a single address and distributed attempts per invitation.
        if self.failures.get(&ip).copied().unwrap_or(0) >= 5 {
            return "denied";
        }
        if pin != self.code {
            *self.failures.entry(ip).or_default() += 1;
            if self.failures.values().sum::<usize>() >= 60 {
                self.until = Instant::now();
            }
            return "denied";
        }
        self.viewers += 1;
        if self.viewers == CAPACITY {
            self.until = Instant::now();
        }
        "ok"
    }
}

struct Room {
    state: Mutex<State>,
    changed: Condvar,
    updates: tokio::sync::watch::Sender<()>,
    cancelled: Arc<AtomicBool>,
    lan: Lan,
    authority: String,
}

impl Room {
    fn wake_viewers(&self) {
        self.changed.notify_all();
        self.updates.send_replace(());
    }
}

struct Host(Arc<Room>);
impl Drop for Host {
    fn drop(&mut self) {
        let mut state = self.0.state.lock().unwrap();
        state.stopped = true;
        state.latest = None;
        for (socket, _) in state.sockets.values() {
            let _ = socket.shutdown(Shutdown::Both);
        }
        self.0.wake_viewers();
    }
}

struct Guest {
    tcp_id: Option<u64>,
    room: Arc<Room>,
    admitted: bool,
}

impl Drop for Guest {
    fn drop(&mut self) {
        let mut state = self.room.state.lock().unwrap();
        if let Some(id) = self.tcp_id {
            state.sockets.remove(&id);
        }
        if self.admitted {
            state.viewers -= 1;
            if state.viewers == 0 {
                state.latest = None;
            }
        }
    }
}

impl Guest {
    fn serve(mut self, tcp: TcpStream, ip: Ipv4Addr, tls: Arc<rustls::ServerConfig>) -> Result<()> {
        let room = &self.room;
        tcp.set_read_timeout(Some(NETWORK_WAIT))?;
        tcp.set_write_timeout(Some(NETWORK_WAIT))?;
        tcp.set_nodelay(true)?;
        tcp.set_ttl(1)?;
        let Some(mut ws) = web::connect(tcp, tls, &room.authority)? else {
            return Ok(());
        };
        let Message::Text(pin) = ws.read()? else {
            return Ok(());
        };
        if !room.lan.permits(ip) || room.cancelled.load(Ordering::Acquire) {
            return Ok(());
        }
        let result = {
            let mut state = room.state.lock().unwrap();
            let Some((_, deadline)) = state.sockets.get_mut(&self.tcp_id.unwrap()) else {
                return Ok(());
            };
            if deadline.is_some_and(|end| Instant::now() >= end) {
                return Ok(());
            }
            *deadline = None;
            state.admit(ip, &pin)
        };
        self.admitted = result == "ok";
        ws.send(Message::text(result))?;
        if !self.admitted {
            let _ = ws.close(None);
            return Ok(());
        }

        let mut seen = None;
        loop {
            let outbound = {
                let (state, _) = room
                    .changed
                    .wait_timeout_while(room.state.lock().unwrap(), IDLE, |s| {
                        !s.stopped && Some(s.generation) == seen
                    })
                    .unwrap();
                if state.stopped || room.cancelled.load(Ordering::Acquire) {
                    return Ok(());
                }
                state.outbound(&mut seen)
            };
            // Never hold the room mutex over network I/O.
            if !room.lan.permits(ip) {
                return Ok(());
            }
            ws.send(outbound)?;
            if !matches!(ws.read()?, Message::Text(text) if text.as_str() == "ack") {
                return Ok(());
            }
        }
    }
}

impl Worker {
    pub(super) fn classroom(&self, win: Window, lan: Lan) -> Result<()> {
        let screen = win.id.starts_with("screen-");
        let source_list = if screen {
            "teleport-outputs"
        } else {
            "teleport-list"
        };
        let tls = web::config(lan.ip).map_err(|_| "class-cert")?;
        let preview = capture(&win.id, &mut 0)?.ok_or("window")?;
        self.check()?;
        self.show(ColorImage::from_rgb(
            [preview.width() as usize, preview.height() as usize],
            &preview,
        ));
        drop(preview);
        self.notify(Event::ClassPreview)?;
        loop {
            self.check()?;
            match self.accept.recv_timeout(Duration::from_millis(300)) {
                Ok(()) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(_) => return Ok(()),
            }
        }
        if !self.list(source_list)?.iter().any(|w| w.id == win.id) {
            return Err("window".into());
        }
        let lease = crate::share::Lease::start(Some(0)).map_err(|_| "presenting")?;
        let authority = format!("{}:{PORT}", lan.ip);
        let host = Host(Arc::new(Room {
            state: Mutex::new(State {
                code: new_code()?,
                until: Instant::now() + JOIN_WINDOW,
                failures: HashMap::new(),
                viewers: 0,
                paused: screen,
                generation: 0,
                latest: None,
                sockets: HashMap::new(),
                stopped: false,
            }),
            changed: Condvar::new(),
            updates: tokio::sync::watch::channel(()).0,
            cancelled: self.cancelled.clone(),
            lan: lan.clone(),
            authority: authority.clone(),
        }));
        let (access, listener, _transport) = if let Some(tls) = tls {
            let socket = socket(&lan, PORT).map_err(|_| "class-bind")?;
            socket.listen(48)?;
            socket.set_nonblocking(true)?;
            (
                ClassAccess::Link(format!("https://{authority}/")),
                Some((TcpListener::from(socket), tls)),
                None,
            )
        } else {
            let (access, server) = invitation::start(host.0.clone())?;
            (access, None, Some(server))
        };
        let mut next_id = 0u64;
        let mut previous = None;
        let mut frames = None;
        let mut waiting = None;
        let mut due = Instant::now();
        let mut validate_at = due;
        let mut check_source = due;
        let room = &host.0;
        loop {
            if lease.stopped() {
                return Err("stopped".into());
            }
            if self.cancelled.load(Ordering::Acquire) {
                return Ok(());
            }
            let now = Instant::now();
            if now >= validate_at {
                self.check()?;
                if !lan::interfaces().contains(&lan) {
                    return Err("network".into());
                }
                validate_at = now + Duration::from_millis(250);
            }

            let (status, active) = {
                let mut s = room.state.lock().unwrap();
                // Per-read timeouts alone do not bound a partial TLS/HTTP handshake.
                for (socket, deadline) in s.sockets.values() {
                    if deadline.is_some_and(|end| now >= end) {
                        let _ = socket.shutdown(Shutdown::Both);
                    }
                }
                for command in self.class.try_iter() {
                    match command {
                        ClassCommand::Admission(true)
                            if (screen && !s.paused) || s.viewers >= CAPACITY =>
                        {
                            continue;
                        }
                        ClassCommand::Admission(true) => {
                            s.code = new_code()?;
                            s.until = now + JOIN_WINDOW;
                            s.failures.clear();
                        }
                        ClassCommand::Admission(false) => s.until = now,
                        ClassCommand::Pause(paused) => {
                            if screen && !paused {
                                s.until = now;
                            }
                            s.paused = paused;
                            s.latest = None;
                            s.generation += 1;
                            frames = None;
                            waiting = None;
                            room.wake_viewers();
                        }
                    }
                }
                // The last viewer can leave and another join between polls.
                // If the cached JPEG was discarded, reset the revision cursor
                // so an unchanged slide is captured again for the new audience.
                if s.latest.is_none() && waiting.is_none() {
                    frames = None;
                }
                let open = now < s.until;
                let status = (
                    s.viewers,
                    open,
                    s.paused,
                    if open { s.code.clone() } else { String::new() },
                );
                (status, !s.paused && s.viewers > 0)
            };
            if previous.as_ref() != Some(&status) {
                lease.update(status.0)?;
                self.notify(Event::Classroom {
                    access: access.clone(),
                    viewers: status.0,
                    open: status.1,
                    paused: status.2,
                    code: status.3.clone(),
                })?;
                previous = Some(status);
            }
            if let Some((listener, tls)) = &listener {
                for _ in 0..8 {
                    let (tcp, addr) = match listener.accept() {
                        Ok(pair) => pair,
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                        Err(e) => return Err(e.into()),
                    };
                    let SocketAddr::V4(peer) = addr else { continue };
                    let ip = *peer.ip();
                    if !lan.permits(ip) {
                        continue;
                    }
                    {
                        let mut s = room.state.lock().unwrap();
                        // Leave bounded space for HTTPS requests and handshakes.
                        if s.sockets.len() >= CAPACITY + 12 {
                            continue;
                        }
                        s.sockets.insert(
                            next_id,
                            (
                                tcp.try_clone()?,
                                Some(Instant::now() + Duration::from_secs(12)),
                            ),
                        );
                    }
                    let guest = Guest {
                        tcp_id: Some(next_id),
                        room: room.clone(),
                        admitted: false,
                    };
                    next_id += 1;
                    let tls = tls.clone();
                    let _ = thread::Builder::new()
                        .name("teleport-view".into())
                        .spawn(move || {
                            let _ = guest.serve(tcp, ip, tls);
                        });
                }
            }

            if active {
                if frames.is_none() {
                    frames = Some(Frames::start(win.id.clone())?);
                    due = now;
                }
                let source = frames.as_ref().unwrap();
                if waiting.is_none() && now >= due {
                    source.next.send(()).map_err(|_| "render")?;
                    waiting = Some(now);
                }
                if let Some(start) = waiting {
                    match source.ready.try_recv() {
                        Ok(frame) => {
                            let image = frame?;
                            waiting = None;
                            self.check()?;
                            let mut s = room.state.lock().unwrap();
                            // Bound average fan-out to about 24 Mbit/s for slides.
                            let interval = Duration::from_secs_f64(
                                image.len() as f64 * s.viewers as f64 / 3_000_000.0,
                            );
                            due = now
                                + interval
                                    .clamp(Duration::from_millis(200), Duration::from_secs(5));
                            if !image.is_empty() && s.viewers > 0 {
                                s.latest = Some(image.into());
                                s.generation += 1;
                                room.wake_viewers();
                            }
                        }
                        Err(mpsc::TryRecvError::Empty) if start.elapsed() < FRAME_WAIT => {}
                        Err(_) => return Err("render".into()),
                    }
                }
            } else {
                frames = None;
                waiting = None;
                if now >= check_source {
                    if !self.list(source_list)?.iter().any(|w| w.id == win.id) {
                        return Err("window".into());
                    }
                    check_source = now + Duration::from_secs(1);
                }
            }
            // WebTransport accepts viewers on its own runtime. When idle,
            // only check presenter commands and the source's lifetime.
            let delay = if !active && listener.is_none() {
                200
            } else {
                50
            };
            thread::sleep(Duration::from_millis(delay));
        }
    }
}
