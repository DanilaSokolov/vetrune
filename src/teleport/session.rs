use super::{
    Result,
    lan::{self, Lan, Peer, SESSION_PORT},
    tls,
};
#[path = "classroom.rs"]
mod classroom;
pub(super) const CLASS_CAPACITY: usize = 30;
use eframe::egui::{ColorImage, Context};
use image::{
    ImageDecoder,
    codecs::jpeg::{JpegDecoder, JpegEncoder},
};
use serde::Deserialize;
use socket2::{Domain, Protocol, Socket, Type};
use std::{
    io::{BufReader, Cursor, Read, Write},
    net::{Ipv4Addr, Shutdown, SocketAddr, SocketAddrV4, TcpListener, TcpStream},
    os::{fd::AsRawFd, unix::net::UnixStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread,
    time::{Duration, Instant},
};

const LIMIT: usize = 16 * 1024 * 1024;
const PIXELS: usize = 16_000_000;
const NETWORK_WAIT: Duration = Duration::from_secs(3);
// The compositor allows eight seconds for readback. This budget also covers
// local transfer and JPEG encoding, independently of peer liveness.
const FRAME_WAIT: Duration = Duration::from_secs(12);
const HEARTBEAT: Duration = Duration::from_millis(600);
#[derive(Clone, Deserialize, PartialEq)]
pub(super) struct Window {
    pub id: String,
    pub title: String,
    pub app: String,
}
pub(super) enum Job {
    List,
    Sources,
    Idle,
    Browse,
    Share(Window, Lan),
    Classroom(Window, Lan),
    Receive(Peer),
}
pub(super) enum ClassCommand {
    Pause(bool),
    Admission(bool),
}
#[derive(Clone, PartialEq)]
pub(super) enum ClassAccess {
    Link(String),
    Invitation { ip: String, hash: String },
}
pub(super) enum Event {
    ClassPreview,
    Classroom {
        access: ClassAccess,
        code: String,
        viewers: usize,
        open: bool,
        paused: bool,
    },
    Windows(Vec<Window>, Vec<Lan>),
    Nearby(Vec<Peer>),
    Invite(String),
    Pair(String, String),
    Live,
    End(&'static str),
}
pub(super) struct Session {
    pub class: Sender<ClassCommand>,
    pub events: Receiver<Event>,
    pub accept: Sender<()>,
    pub frame: Arc<Mutex<Option<ColorImage>>>,
    cancelled: Arc<AtomicBool>,
    socket: Arc<Mutex<Option<TcpStream>>>,
}
impl Drop for Session {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
        if let Some(s) = self.socket.lock().unwrap().take() {
            let _ = s.shutdown(Shutdown::Both);
        }
    }
}
struct Worker {
    class: Receiver<ClassCommand>,
    ctx: Context,
    events: Sender<Event>,
    accept: Receiver<()>,
    frame: Arc<Mutex<Option<ColorImage>>>,
    cancelled: Arc<AtomicBool>,
    socket: Arc<Mutex<Option<TcpStream>>>,
    epoch: String,
}
impl Session {
    pub fn start(ctx: &Context, job: Job) -> Self {
        let (tx, events) = mpsc::channel();
        let (accept, rx) = mpsc::channel();
        let (class, commands) = mpsc::channel();
        let session = Self {
            class,
            events,
            accept,
            frame: Default::default(),
            cancelled: Default::default(),
            socket: Default::default(),
        };
        let mut worker = Worker {
            class: commands,
            ctx: ctx.clone(),
            events: tx,
            accept: rx,
            frame: session.frame.clone(),
            cancelled: session.cancelled.clone(),
            socket: session.socket.clone(),
            epoch: String::new(),
        };
        thread::spawn(move || {
            if let Err(e) = worker.run(job) {
                if let Some(s) = worker.socket.lock().unwrap().take() {
                    let _ = s.shutdown(Shutdown::Both);
                }
                if !worker.cancelled.load(Ordering::Acquire) {
                    eprintln!("Vetrune Teleport: {e}");
                    let key = match e.to_string().as_str() {
                        "class-cert" => "teleport.classCert",
                        "class-identity" => "teleport.classSecureFailed",
                        "presenting" => "share.busy",
                        "class-bind" => "teleport.classBind",
                        "timeout" => "teleport.timeout",
                        "compositor" => "teleport.compositor",
                        "render" => "teleport.render",
                        "window" => "teleport.closed",
                        "network" => "teleport.network",
                        _ => "teleport.ended",
                    };
                    let _ = worker.notify(Event::End(key));
                }
            }
        });
        session
    }
}
fn request(command: &str) -> Result<UnixStream> {
    let mut conn = UnixStream::connect(std::env::var_os("VETRUNE_SOCKET").ok_or("compositor")?)?;
    let wait = if command.starts_with("teleport-frame ") {
        FRAME_WAIT
    } else {
        Duration::from_secs(5)
    };
    conn.set_read_timeout(Some(wait))?;
    conn.set_write_timeout(Some(Duration::from_secs(1)))?;
    writeln!(conn, "{command}")?;
    conn.shutdown(Shutdown::Write)?;
    Ok(conn)
}
fn control(command: &str, max: u64) -> Result<String> {
    let conn = request(command)?;
    let mut result = String::new();
    conn.take(max + 1)
        .read_to_string(&mut result)
        .map_err(|_| "compositor")?;
    if result.is_empty() {
        return Err("compositor".into());
    }
    if result.len() as u64 > max || result.trim() == "closed" {
        return Err("window".into());
    }
    result.truncate(result.trim_end().len());
    Ok(result)
}
pub(crate) fn epoch() -> Result<String> {
    let value: serde_json::Value = serde_json::from_str(&control("teleport-epoch", 256)?)?;
    Ok(value["epoch"].as_str().ok_or("compositor")?.into())
}
fn socket(lan: &Lan, port: u16) -> Result<Socket> {
    let sock = Socket::new(Domain::IPV4, Type::STREAM, Some(Protocol::TCP))?;
    sock.set_reuse_address(true)?;
    bind_local(sock, lan, port)
}
fn bind_local(sock: Socket, lan: &Lan, port: u16) -> Result<Socket> {
    sock.bind_device(Some(lan.name.as_bytes()))?;
    // Ask Linux to reject gateway routes even if policy routing changes mid-stream.
    let enabled: libc::c_int = 1;
    // SAFETY: the socket and integer remain valid for the duration of setsockopt.
    if unsafe {
        libc::setsockopt(
            sock.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_DONTROUTE,
            std::ptr::addr_of!(enabled).cast(),
            std::mem::size_of_val(&enabled) as libc::socklen_t,
        )
    } != 0
    {
        return Err(std::io::Error::last_os_error().into());
    }
    sock.set_ttl_v4(1)?;
    sock.bind(&SocketAddrV4::new(lan.ip, port).into())?;
    Ok(sock)
}
fn valid_size(w: u32, h: u32) -> Result<usize> {
    if w == 0 || h == 0 || w > 8192 || h > 8192 || w as usize * h as usize > PIXELS {
        return Err("invalid dimensions".into());
    }
    Ok(w as usize * h as usize)
}
fn decode(jpeg: &[u8]) -> Result<ColorImage> {
    let decoder = JpegDecoder::new(BufReader::new(Cursor::new(jpeg)))?;
    let (w, h) = decoder.dimensions();
    let pixels = valid_size(w, h)?;
    if decoder.color_type() != image::ColorType::Rgb8 {
        return Err("unsupported frame".into());
    }
    let mut rgb = vec![0; pixels * 3];
    decoder.read_image(&mut rgb)?;
    Ok(ColorImage::from_rgb([w as usize, h as usize], &rgb))
}
fn capture(id: &str, last: &mut u64) -> Result<Option<image::RgbImage>> {
    let mut stream = request(&format!("teleport-frame {id} {last}"))?;
    let mut bytes = [0u8; 8];
    stream.read_exact(&mut bytes).map_err(|e| match e.kind() {
        std::io::ErrorKind::UnexpectedEof => "window",
        _ => "render",
    })?;
    let revision = u64::from_be_bytes(bytes);
    if revision == 0 {
        return Ok(None);
    }
    stream.read_exact(&mut bytes)?;
    let width = u32::from_be_bytes(bytes[..4].try_into()?);
    let height = u32::from_be_bytes(bytes[4..].try_into()?);
    let size = valid_size(width, height)?;
    let mut rgba = vec![0u8; size * 4];
    stream.read_exact(&mut rgba)?;
    // The compositor supplies premultiplied RGBA. Never use the desktop as backing.
    let mut rgb = Vec::with_capacity(size * 3);
    for p in rgba.chunks_exact(4) {
        let base = (255 - p[3]) / 8;
        rgb.extend_from_slice(&[
            p[0].saturating_add(base),
            p[1].saturating_add(base),
            p[2].saturating_add(base),
        ]);
    }
    *last = revision;
    let img = image::RgbImage::from_raw(width, height, rgb).ok_or("bad frame")?;
    Ok(Some(img))
}

fn encode_frame(id: &str, revision: &mut u64) -> Result<Vec<u8>> {
    let mut jpeg = Vec::new();
    if let Some(img) = capture(id, revision)? {
        JpegEncoder::new_with_quality(&mut jpeg, 87).encode_image(&img)?;
        if jpeg.len() > LIMIT {
            return Err("frame too large".into());
        }
    }
    Ok(jpeg)
}

// One producer per active share. A new capture is requested only after the
// previous frame was acknowledged. Dropping either channel stops the producer.
struct Frames {
    next: mpsc::SyncSender<()>,
    ready: Receiver<std::result::Result<Vec<u8>, String>>,
}

impl Frames {
    fn start(id: String) -> Result<Self> {
        let (next, requests) = mpsc::sync_channel(1);
        let (results, ready) = mpsc::sync_channel(0);
        thread::Builder::new()
            .name("teleport-capture".into())
            .spawn(move || {
                let mut revision = 0;
                while requests.recv().is_ok() {
                    let frame = encode_frame(&id, &mut revision).map_err(|e| e.to_string());
                    if results.send(frame).is_err() {
                        break;
                    }
                }
            })?;
        Ok(Self { next, ready })
    }
}

// A zero-length frame is already part of the protocol for unchanged windows.
// It carries no pixels and requires the same acknowledgement as a new frame.
fn send_frame(stream: &mut (impl Read + Write), jpeg: &[u8]) -> Result<()> {
    stream.write_all(&(jpeg.len() as u32).to_be_bytes())?;
    stream.write_all(jpeg)?;
    stream.flush()?;
    let mut ack = [0];
    stream.read_exact(&mut ack)?;
    if ack != [1] {
        return Err("bad acknowledgement".into());
    }
    Ok(())
}

impl Worker {
    fn notify(&self, e: Event) -> Result<()> {
        self.events.send(e).map_err(|_| "cancel")?;
        self.ctx.request_repaint();
        Ok(())
    }
    fn show(&self, image: ColorImage) {
        *self.frame.lock().unwrap() = Some(image);
        self.ctx.request_repaint();
    }
    fn check(&self) -> Result<()> {
        if self.cancelled.load(Ordering::Acquire) || self.epoch != epoch()? {
            return Err("cancel".into());
        }
        Ok(())
    }
    fn windows(&self) -> Result<Vec<Window>> {
        self.list("teleport-list")
    }
    fn list(&self, command: &str) -> Result<Vec<Window>> {
        // The first list may coincide with shader compilation on a cold start.
        // Retry only an explicit busy reply, never a denial or a lock.
        for attempt in 0..3 {
            self.check()?;
            let list = control(command, 1 << 20)?;
            self.check()?;
            if list != "busy" {
                return Ok(serde_json::from_str(&list)?);
            }
            if attempt < 2 {
                thread::sleep(Duration::from_millis(250));
            }
        }
        Err("render".into())
    }
    fn run(&mut self, job: Job) -> Result<()> {
        if matches!(job, Job::Idle) {
            return Ok(());
        }
        self.epoch = epoch().map_err(|_| "compositor")?;
        match job {
            Job::Idle => Ok(()),
            Job::List | Job::Sources => {
                let mut last = None;
                loop {
                    let mut windows = self.windows()?;
                    if matches!(job, Job::Sources) {
                        windows.extend(self.list("teleport-outputs")?);
                    }
                    let current = (windows, lan::interfaces());
                    if last.as_ref() != Some(&current) {
                        self.notify(Event::Windows(current.0.clone(), current.1.clone()))?;
                        last = Some(current);
                    }
                    thread::sleep(Duration::from_millis(1200));
                }
            }
            Job::Browse => {
                let mut last = None;
                loop {
                    self.check()?;
                    if lan::interfaces().is_empty() {
                        return Err("network".into());
                    }
                    let peers = lan::discover(Duration::from_millis(1550));
                    if last.as_ref() != Some(&peers) {
                        self.notify(Event::Nearby(peers.clone()))?;
                        last = Some(peers);
                    }
                    thread::sleep(Duration::from_millis(120));
                }
            }
            Job::Share(window, lan) => self.share(window, lan),
            Job::Classroom(window, lan) => self.classroom(window, lan),
            Job::Receive(peer) => self.receive(peer),
        }
    }
    fn prepare(&self, s: &TcpStream) -> Result<()> {
        s.set_nodelay(true)?;
        s.set_read_timeout(Some(NETWORK_WAIT))?;
        s.set_write_timeout(Some(NETWORK_WAIT))?;
        s.set_ttl(1)?;
        *self.socket.lock().unwrap() = Some(s.try_clone()?);
        self.check()
    }
    fn validate(&self, lan: &Lan, ip: Ipv4Addr) -> Result<()> {
        self.check()?;
        if !lan.permits(ip) {
            return Err("network".into());
        }
        Ok(())
    }
    fn confirm(
        &self,
        channel: &mut (impl Read + Write),
        ip: Ipv4Addr,
        lan: &Lan,
        code: [u8; 4],
    ) -> Result<()> {
        self.notify(Event::Pair(
            format!("{:06}", u32::from_be_bytes(code) % 1_000_000),
            ip.to_string(),
        ))?;
        let deadline = Instant::now() + Duration::from_secs(75);
        let mut yes = false;
        loop {
            self.validate(lan, ip)?;
            if Instant::now() >= deadline {
                return Err("timeout".into());
            }
            yes |= self.accept.try_recv().is_ok();
            channel.write_all(&[u8::from(yes)])?;
            channel.flush()?;
            let mut other = [0];
            channel.read_exact(&mut other)?;
            if yes && other == [1] {
                return Ok(());
            }
            if other[0] > 1 {
                return Err("bad confirmation".into());
            }
            thread::sleep(Duration::from_millis(250));
        }
    }
    fn share(&self, win: Window, lan: Lan) -> Result<()> {
        let (config, pin) = tls::identity()?;
        let listener = socket(&lan, SESSION_PORT)?;
        listener.listen(1)?;
        listener.set_nonblocking(true)?;
        let listener = TcpListener::from(listener);
        let name = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default();
        let name = name.trim();
        let name = if name.is_empty() { "Vetrune" } else { name };
        let mut rev = 0;
        let preview = capture(&win.id, &mut rev)?.ok_or("window")?;
        self.show(ColorImage::from_rgb(
            [preview.width() as usize, preview.height() as usize],
            &preview,
        ));
        drop(preview);
        self.notify(Event::Invite(name.into()))?;
        let start = Instant::now();
        let mut next = start;
        let (tcp, ip) = loop {
            if self.cancelled.load(Ordering::Acquire) {
                return Err("cancel".into());
            }
            if start.elapsed() > Duration::from_secs(120) {
                return Err("timeout".into());
            }
            if Instant::now() >= next {
                if !self.windows()?.iter().any(|w| w.id == win.id) {
                    return Err("window".into());
                }
                lan.advertise(name, SESSION_PORT, &pin)?;
                next = Instant::now() + Duration::from_millis(600);
            }
            match listener.accept() {
                Ok((stream, SocketAddr::V4(peer))) if lan.permits(*peer.ip()) => {
                    break (stream, *peer.ip());
                }
                Err(e) if e.kind() != std::io::ErrorKind::WouldBlock => return Err(e.into()),
                _ => thread::sleep(Duration::from_millis(80)),
            }
        };
        drop(listener);
        self.prepare(&tcp)?;
        let mut stream = tls::server(tcp, config)?;
        while stream.conn.is_handshaking() {
            stream.conn.complete_io(&mut stream.sock)?;
        }
        let code =
            stream
                .conn
                .export_keying_material([0; 4], b"EXPORTER-VetruneTeleport-v1", None)?;
        self.confirm(&mut stream, ip, &lan, code)?;
        let frames = Frames::start(win.id)?;
        let mut live = false;
        loop {
            let tick = Instant::now();
            self.validate(&lan, ip)?;
            frames.next.send(()).map_err(|_| "render")?;
            let jpeg = loop {
                match frames.ready.recv_timeout(HEARTBEAT) {
                    Ok(frame) => break frame?,
                    Err(mpsc::RecvTimeoutError::Timeout) if tick.elapsed() < FRAME_WAIT => {
                        self.validate(&lan, ip)?;
                        send_frame(&mut stream, &[])?;
                    }
                    Err(_) => return Err("render".into()),
                }
            };
            // A lock, disconnect or interface change during readback revokes
            // the frame, including one that arrived while waiting for an ACK.
            self.validate(&lan, ip)?;
            send_frame(&mut stream, &jpeg)?;
            if !live && !jpeg.is_empty() {
                self.notify(Event::Live)?;
                live = true;
            }
            thread::sleep(
                Duration::from_millis(if jpeg.is_empty() { 200 } else { 84 })
                    .saturating_sub(tick.elapsed()),
            );
        }
    }
    fn receive(&self, peer: Peer) -> Result<()> {
        let ip = *peer.addr.ip();
        self.validate(&peer.lan, ip)?;
        let sock = socket(&peer.lan, 0)?;
        sock.connect_timeout(&peer.addr.into(), NETWORK_WAIT)?;
        let tcp = TcpStream::from(sock);
        self.prepare(&tcp)?;
        let mut stream = tls::client(tcp, peer.fingerprint)?;
        while stream.conn.is_handshaking() {
            stream.conn.complete_io(&mut stream.sock)?;
        }
        let code =
            stream
                .conn
                .export_keying_material([0; 4], b"EXPORTER-VetruneTeleport-v1", None)?;
        self.confirm(&mut stream, ip, &peer.lan, code)?;
        let mut live = false;
        loop {
            self.validate(&peer.lan, ip)?;
            let mut header = [0; 4];
            stream.read_exact(&mut header)?;
            let len = u32::from_be_bytes(header) as usize;
            if len > LIMIT {
                return Err("frame too large".into());
            }
            if len > 0 {
                let mut jpeg = vec![0; len];
                stream.read_exact(&mut jpeg)?;
                let image = decode(&jpeg)?;
                self.check()?;
                self.show(image);
                if !live {
                    self.notify(Event::Live)?;
                    live = true;
                }
            }
            stream.write_all(&[1])?;
            stream.flush()?;
        }
    }
}

pub(crate) fn import_invitation(path: &std::path::Path) -> Result<std::path::PathBuf> {
    use std::os::unix::fs::OpenOptionsExt;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err("invalid file".into());
    }
    let mut text = String::new();
    file.take(128 * 1024).read_to_string(&mut text)?;
    #[derive(Deserialize)]
    struct Invite {
        ip: Ipv4Addr,
        hash: String,
    }
    let data = text
        .lines()
        .find_map(|l| {
            l.trim()
                .strip_prefix("const invitation = ")?
                .strip_suffix(';')
        })
        .ok_or("missing invitation")?;
    let invite: Invite = serde_json::from_str(data)?;
    if !lan::interfaces().iter().any(|l| l.permits(invite.ip)) {
        return Err("network".into());
    }
    Ok(ClassAccess::Invitation {
        ip: invite.ip.to_string(),
        hash: invite.hash,
    }
    .save()?)
}
