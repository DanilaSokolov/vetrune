//! Nearby lives in one Files window. No listeners, keys or network timers at startup.
mod discovery;
mod transfer;
mod view;

use crate::{
    i18n::tr,
    teleport::{
        lan::{self, Lan, Peer},
        tls,
    },
};
use eframe::egui::{Context, UserAttentionType, ViewportCommand};
use socket2::{Domain, Protocol, Socket, Type};
use std::{
    net::{Ipv4Addr, Shutdown, SocketAddr, SocketAddrV4, TcpListener, TcpStream},
    os::fd::AsRawFd,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};

const PORT: u16 = 39744;
const VISIBLE: Duration = Duration::from_secs(600);
type Result<T> = std::result::Result<T, &'static str>;

struct Offer {
    name: String,
    file: String,
    size: u64,
    code: String,
    decision: Option<SyncSender<bool>>,
}
enum Event {
    Offer(Offer),
    Finished(Result<Option<PathBuf>>),
}

#[derive(Default)]
struct Signal {
    cancelled: AtomicBool,
    socket: Mutex<Option<TcpStream>>,
    bytes: AtomicU64,
}
impl Signal {
    fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        if let Some(socket) = self.socket.lock().unwrap().as_ref() {
            let _ = socket.shutdown(Shutdown::Both);
        }
    }
}

struct Control {
    ctx: Context,
    events: mpsc::Sender<Event>,
    signal: Arc<Signal>,
    last_update: Mutex<Instant>,
}
impl Control {
    fn socket(&self, socket: &TcpStream) {
        let mut slot = self.signal.socket.lock().unwrap();
        if self.cancelled() {
            let _ = socket.shutdown(Shutdown::Both);
        }
        *slot = socket.try_clone().ok();
    }
    fn cancelled(&self) -> bool {
        self.signal.cancelled.load(Ordering::Acquire)
    }
    fn progress(&self, bytes: u64) {
        self.signal.bytes.store(bytes, Ordering::Relaxed);
        let mut last = self.last_update.lock().unwrap();
        if last.elapsed() >= Duration::from_millis(100) {
            *last = Instant::now();
            self.ctx.request_repaint();
        }
    }
    fn confirm(&self, device: &str, filename: &str, size: u64, code: &str) -> Result<()> {
        let (decision, answer) = mpsc::sync_channel(1);
        self.events
            .send(Event::Offer(Offer {
                name: device.into(),
                file: filename.into(),
                size,
                code: code.into(),
                decision: Some(decision),
            }))
            .map_err(|_| "nearby.cancelled")?;
        self.ctx.request_repaint();
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(60) {
            if self.cancelled() {
                return Err("nearby.cancelled");
            }
            match answer.recv_timeout(Duration::from_millis(250)) {
                Ok(true) => return Ok(()),
                Ok(false) => return Err("nearby.declined"),
                Err(mpsc::RecvTimeoutError::Disconnected) => return Err("nearby.cancelled"),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            // While a decision is pending, notice peer shutdown without reading TLS data.
            if let Some(sock) = self.signal.socket.lock().unwrap().as_ref() {
                let mut desc = libc::pollfd {
                    fd: sock.as_raw_fd(),
                    events: libc::POLLRDHUP,
                    revents: 0,
                };
                // SAFETY: desc is a single live pollfd and the socket remains locked.
                if unsafe { libc::poll(&mut desc, 1, 0) } > 0 {
                    return Err("nearby.disconnected");
                }
            }
        }
        Err("nearby.timeout")
    }
}

struct Job {
    signal: Arc<Signal>,
    events: Receiver<Event>,
    incoming: bool,
    ip: Ipv4Addr,
    offer: Option<Offer>,
}
impl Job {
    fn start(
        ctx: &Context,
        ip: Ipv4Addr,
        incoming: bool,
        run: impl FnOnce(Control) -> Result<Option<PathBuf>> + Send + 'static,
    ) -> Self {
        let (tx, events) = mpsc::channel();
        let signal = Arc::new(Signal::default());
        let ctx = ctx.clone();
        let ctrl = Control {
            signal: signal.clone(),
            ctx: ctx.clone(),
            events: tx.clone(),
            last_update: Mutex::new(Instant::now()),
        };
        thread::spawn(move || {
            let result = run(ctrl);
            let _ = tx.send(Event::Finished(result));
            ctx.request_repaint();
        });
        Self {
            events,
            signal,
            ip,
            incoming,
            offer: None,
        }
    }
}
impl Drop for Job {
    fn drop(&mut self) {
        self.signal.cancel();
    }
}

struct Request {
    stream: TcpStream,
    ip: Ipv4Addr,
    config: Arc<rustls::ServerConfig>,
}
struct Session {
    lan: Lan,
    expires: Option<Instant>,
    stop: Arc<AtomicBool>,
    pending: Receiver<Request>,
    peers: Arc<Mutex<Vec<Peer>>>,
    listener: Option<Arc<TcpListener>>,
    fault: Receiver<&'static str>,
}
impl Drop for Session {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(listener) = &self.listener {
            let _ = socket2::SockRef::from(listener.as_ref()).shutdown(Shutdown::Both);
        }
    }
}
fn hostname() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .ok()
        .map(|s| {
            s.trim()
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
                .take(48)
                .collect::<String>()
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Vetrune".into())
}

fn bind(lan: &Lan) -> std::io::Result<TcpListener> {
    let socket = Socket::new(Domain::IPV4, Type::STREAM, Some(Protocol::TCP))?;
    socket.set_reuse_address(true)?;
    socket.bind_device(Some(lan.name.as_bytes()))?;
    socket.set_ttl_v4(1)?;
    socket.bind(&SocketAddrV4::new(lan.ip, PORT).into())?;
    socket.listen(3)?;
    Ok(socket.into())
}

impl Session {
    fn start(ctx: &Context, lan: Lan, visible: bool) -> Result<Self> {
        let (send, pending) = mpsc::sync_channel(1);
        let (errors, fault) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let peers = Arc::new(Mutex::new(Vec::new()));
        let mut listener = None;
        let own = if visible {
            let (config, pin) = tls::identity().map_err(|_| "nearby.secure")?;
            let server = bind(&lan).map_err(|_| "nearby.bind")?;
            listener = Some(Arc::new(server.try_clone().map_err(|_| "nearby.bind")?));
            let (stop, ctx, lan, errors) = (stop.clone(), ctx.clone(), lan.clone(), errors.clone());
            thread::spawn(move || {
                while !stop.load(Ordering::Acquire) {
                    match server.accept() {
                        Ok((stream, SocketAddr::V4(addr))) if lan.permits(*addr.ip()) => {
                            if send
                                .try_send(Request {
                                    stream,
                                    ip: *addr.ip(),
                                    config: config.clone(),
                                })
                                .is_ok()
                            {
                                ctx.request_repaint();
                            }
                            thread::sleep(Duration::from_millis(200));
                        }
                        Ok(_) => {}
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => {
                            if !stop.load(Ordering::Acquire) {
                                let _ = errors.send("nearby.bind");
                                ctx.request_repaint();
                            }
                            break;
                        }
                    }
                }
            });
            Some((hostname(), PORT, pin))
        } else {
            None
        };
        let session = Self {
            lan: lan.clone(),
            expires: visible.then(|| Instant::now() + VISIBLE),
            stop: stop.clone(),
            pending,
            peers: peers.clone(),
            listener: listener.clone(),
            fault,
        };
        let expires = session.expires;
        let ctx = ctx.clone();
        thread::spawn(move || {
            let repaint = ctx.clone();
            discovery::run(lan, own, stop.clone(), expires, move |found| {
                *peers.lock().unwrap() = found;
                repaint.request_repaint();
            });
            // Enforce visibility even if Files is minimized and egui is asleep.
            if !stop.swap(true, Ordering::AcqRel) {
                if let Some(server) = listener {
                    let _ = socket2::SockRef::from(server.as_ref()).shutdown(Shutdown::Both);
                }
                if expires.is_none_or(|t| Instant::now() < t) {
                    let _ = errors.send("nearby.discovery_failed");
                }
                ctx.request_repaint();
            }
        });
        Ok(session)
    }
}

#[derive(Default)]
pub(crate) struct Nearby {
    session: Option<Session>,
    networks: Vec<Lan>,
    open: bool,
    file: Option<PathBuf>,
    job: Option<Job>,
    result: Option<Result<Option<PathBuf>>>,
    choosing: Option<Receiver<std::result::Result<Option<PathBuf>, String>>>,
    message: String,
    closing: bool,
}

impl Nearby {
    pub fn modal(&self) -> bool {
        self.open
            || self
                .job
                .as_ref()
                .is_some_and(|j| !j.incoming || j.offer.is_some())
            || self.result.is_some()
    }
    fn visible(&self) -> bool {
        self.session.as_ref().is_some_and(|s| s.expires.is_some())
    }
    fn configure(&mut self, ctx: &Context, network: Lan, visible: bool) {
        self.session = None;
        self.message.clear();
        match Session::start(ctx, network, visible) {
            Ok(s) => self.session = Some(s),
            Err(e) => self.message = tr(e).into(),
        }
    }
    pub fn browse(&mut self, ctx: &Context, file: Option<PathBuf>) {
        if self.job.is_some() {
            return;
        }
        self.file = file;
        self.open = true;
        self.result = None;
        self.message.clear();
        self.networks = lan::interfaces();
        if self.session.is_none()
            && let Some(lan) = self.networks.first().cloned()
        {
            self.configure(ctx, lan, false);
        }
    }
    fn close_panel(&mut self) {
        self.open = false;
        self.file = None;
        if !self.visible() {
            self.session = None;
        }
    }
    fn send(&mut self, ctx: &Context, peer: Peer, file: PathBuf) {
        if self.job.is_some() {
            return;
        }
        self.close_panel();
        self.job = Some(Job::start(ctx, *peer.addr.ip(), false, move |ctrl| {
            transfer::send(peer, hostname(), file, ctrl).map(|_| None)
        }));
    }
    fn choose(&mut self, ctx: &Context) {
        let (tx, rx) = mpsc::channel();
        self.choosing = Some(rx);
        let ctx = ctx.clone();
        thread::spawn(move || {
            let _ = tx.send(crate::portal::nearby_file());
            ctx.request_repaint();
        });
    }
    pub fn poll(
        &mut self,
        ctx: &Context,
        home: &Path,
        places: &crate::places::Places,
        available: bool,
    ) {
        if self.job.is_some() && ctx.input(|i| i.viewport().close_requested()) {
            // Allow the receive worker to unlink the incomplete document first.
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.closing = true;
            self.job.as_ref().unwrap().signal.cancel();
        }
        if let Some(chooser) = &self.choosing {
            match chooser.try_recv() {
                Ok(Ok(Some(path))) => {
                    if local(&path, home, places) {
                        self.file = Some(path);
                        self.message.clear();
                    } else {
                        self.message = tr("nearby.invalid").into();
                    }
                    self.choosing = None;
                }
                Ok(Ok(None)) => self.choosing = None,
                Err(mpsc::TryRecvError::Empty) => {}
                _ => {
                    self.choosing = None;
                    self.message = tr("nearby.invalid").into();
                }
            }
        }
        if let Some(session) = &self.session {
            let expiry = session
                .expires
                .map(|t| t.saturating_duration_since(Instant::now()));
            if let Ok(error) = session.fault.try_recv() {
                self.session = None;
                self.message = tr(error).into();
                if !self.open {
                    self.result = Some(Err(error));
                }
            } else if expiry == Some(Duration::ZERO) {
                self.session = None;
                self.message = tr("nearby.expired").into();
            } else {
                if let Some(left) = expiry {
                    ctx.request_repaint_after(left.min(Duration::from_secs(30)));
                }
                if let Ok(request) = session.pending.try_recv()
                    && available
                    && self.job.is_none()
                    && self.file.is_none()
                    && self.choosing.is_none()
                {
                    let downloads = home.join("Downloads");
                    let network = session.lan.clone();
                    self.job = Some(Job::start(ctx, request.ip, true, move |ctrl| {
                        transfer::receive(request.stream, network, request.config, downloads, ctrl)
                            .map(Some)
                    }));
                }
            }
        }
        if let Some(job) = &mut self.job {
            loop {
                match job.events.try_recv() {
                    Ok(Event::Offer(offer)) => {
                        self.result = None;
                        if job.incoming {
                            ctx.send_viewport_cmd(ViewportCommand::RequestUserAttention(
                                UserAttentionType::Informational,
                            ));
                        }
                        job.offer = Some(offer);
                    }
                    Ok(Event::Finished(result)) => {
                        let ignore = job.incoming && job.offer.is_none();
                        let cancelled = job.signal.cancelled.load(Ordering::Acquire);
                        self.job = None;
                        if self.closing {
                            ctx.send_viewport_cmd(ViewportCommand::Close);
                        } else if !ignore {
                            self.close_panel();
                            self.result = Some(if cancelled && result.is_err() {
                                Err("nearby.cancelled")
                            } else {
                                result
                            });
                        }
                        break;
                    }
                    Err(mpsc::TryRecvError::Disconnected) => {
                        self.job = None;
                        self.result = Some(Err("nearby.disconnected"));
                        break;
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                }
            }
        }
    }
}
fn local(path: &Path, home: &Path, places: &crate::places::Places) -> bool {
    path.is_absolute()
        && !places.is_remote(path)
        && !path.starts_with(home.join(".local/share/Trash"))
}
