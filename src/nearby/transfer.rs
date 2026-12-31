//! Authenticated, consent-gated file transfer for Vetrune Nearby.
//!
//! The discovery packet only finds a peer.  File bytes are sent over a fresh
//! TLS 1.3 connection, and only after both users have accepted the same offer
//! and compared the six digit exporter code shown by their clients.

use crate::teleport::{
    lan::{Lan, Peer},
    tls,
};
use ring::digest;
use rustls::{ClientConnection, ServerConfig, ServerConnection, StreamOwned};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpStream},
    os::{fd::AsRawFd, unix::fs::OpenOptionsExt},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

const MAX_FILE: u64 = 4 * 1024 * 1024 * 1024;
const MAX_FRAME: usize = 16 * 1024;
const CHUNK: usize = 128 * 1024;
const IO_TIMEOUT: Duration = Duration::from_secs(60);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const VERSION: u8 = 1;
const LABEL: &[u8] = b"EXPORTER-VETRUNE-NEARBY/1";

#[derive(Debug, Serialize, Deserialize)]
enum Message {
    Offer {
        version: u8,
        device: String,
        filename: String,
        size: u64,
    },
    ReceiverDecision {
        accepted: bool,
    },
    SenderDecision {
        accepted: bool,
    },
    Ready,
    Data {
        size: u64,
    },
    Complete {
        sha256: [u8; 32],
    },
    Saved {
        filename: String,
    },
}

fn io_error(error: io::Error) -> &'static str {
    if matches!(
        error.kind(),
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
    ) {
        "nearby.timeout"
    } else {
        "nearby.network"
    }
}
fn cancelled(ctrl: &super::Control) -> Result<(), &'static str> {
    if ctrl.cancelled() {
        Err("nearby.cancelled")
    } else {
        Ok(())
    }
}
fn decision_error(error: &'static str) -> &'static str {
    if matches!(error, "nearby.cancelled" | "nearby.timeout") {
        error
    } else {
        "nearby.declined"
    }
}
fn write_frame<S: Write>(stream: &mut S, message: &Message) -> Result<(), &'static str> {
    let body = serde_json::to_vec(message).map_err(|_| "nearby.protocol")?;
    if body.is_empty() || body.len() > MAX_FRAME {
        return Err("nearby.protocol");
    }
    stream
        .write_all(&(body.len() as u32).to_be_bytes())
        .map_err(io_error)?;
    stream.write_all(&body).map_err(io_error)?;
    stream.flush().map_err(io_error)
}
fn read_frame<S: Read>(stream: &mut S) -> Result<Message, &'static str> {
    let mut length = [0; 4];
    stream.read_exact(&mut length).map_err(io_error)?;
    let length = u32::from_be_bytes(length) as usize;
    if length == 0 || length > MAX_FRAME {
        return Err("nearby.protocol");
    }
    let mut body = vec![0; length];
    stream.read_exact(&mut body).map_err(io_error)?;
    serde_json::from_slice(&body).map_err(|_| "nearby.protocol")
}
fn valid_text(value: &str, max: usize) -> bool {
    !value.trim().is_empty() && value.len() <= max && !value.chars().any(|c|c.is_control()||matches!(c,'\u{061c}'|'\u{200b}'..='\u{200f}'|'\u{2028}'..='\u{202e}'|'\u{2066}'..='\u{2069}'|'\u{feff}'))
}
fn valid_filename(value: &str) -> bool {
    valid_text(value, 255)
        && value != "."
        && value != ".."
        && !value.contains(['/', '\\'])
        && Path::new(value).file_name().and_then(|v| v.to_str()) == Some(value)
}
fn valid_fingerprint(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}
fn source(path: &Path) -> Result<(String, u64, File), &'static str> {
    let name = path
        .file_name()
        .and_then(|v| v.to_str())
        .ok_or("nearby.invalid_file")?;
    if !path.is_absolute()
        || !valid_filename(name)
        || !fs::symlink_metadata(path).is_ok_and(|m| m.is_file())
    {
        return Err("nearby.invalid_file");
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| "nearby.invalid_file")?;
    let meta = file.metadata().map_err(|_| "nearby.invalid_file")?;
    if !meta.file_type().is_file() || meta.len() > MAX_FILE {
        return Err("nearby.invalid_file");
    }
    Ok((name.to_owned(), meta.len(), file))
}
fn client_code(stream: &StreamOwned<ClientConnection, TcpStream>) -> Result<String, &'static str> {
    let mut bytes = [0; 16];
    stream
        .conn
        .export_keying_material(&mut bytes, LABEL, None)
        .map_err(|_| "nearby.protocol")?;
    Ok(format!(
        "{:06}",
        u32::from_be_bytes(bytes[..4].try_into().unwrap()) % 1_000_000
    ))
}
fn server_code(stream: &StreamOwned<ServerConnection, TcpStream>) -> Result<String, &'static str> {
    let mut bytes = [0; 16];
    stream
        .conn
        .export_keying_material(&mut bytes, LABEL, None)
        .map_err(|_| "nearby.protocol")?;
    Ok(format!(
        "{:06}",
        u32::from_be_bytes(bytes[..4].try_into().unwrap()) % 1_000_000
    ))
}
fn client_handshake(
    stream: &mut StreamOwned<ClientConnection, TcpStream>,
) -> Result<(), &'static str> {
    stream
        .conn
        .complete_io(&mut stream.sock)
        .map(|_| ())
        .map_err(io_error)
}
fn server_handshake(
    stream: &mut StreamOwned<ServerConnection, TcpStream>,
) -> Result<(), &'static str> {
    stream
        .conn
        .complete_io(&mut stream.sock)
        .map(|_| ())
        .map_err(io_error)
}
fn local_socket(peer: &Peer) -> Result<TcpStream, &'static str> {
    let ip = *peer.addr.ip();
    if peer.addr.port() != super::PORT || !peer.lan.permits(ip) {
        return Err("nearby.network");
    }
    let socket = socket2::Socket::new(
        socket2::Domain::IPV4,
        socket2::Type::STREAM,
        Some(socket2::Protocol::TCP),
    )
    .map_err(io_error)?;
    socket
        .bind_device(Some(peer.lan.name.as_bytes()))
        .map_err(io_error)?;
    socket.set_ttl_v4(1).map_err(io_error)?;
    let enabled: libc::c_int = 1;
    // SAFETY: the live socket and integer outlive this setsockopt call.
    if unsafe {
        libc::setsockopt(
            socket.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_DONTROUTE,
            (&enabled as *const libc::c_int).cast(),
            std::mem::size_of_val(&enabled) as libc::socklen_t,
        )
    } != 0
    {
        return Err(io_error(io::Error::last_os_error()));
    }
    socket
        .bind(&SocketAddrV4::new(peer.lan.ip, 0).into())
        .map_err(io_error)?;
    socket
        .connect_timeout(
            &SocketAddrV4::new(ip, peer.addr.port()).into(),
            CONNECT_TIMEOUT,
        )
        .map_err(io_error)?;
    let stream: TcpStream = socket.into();
    stream.set_nodelay(true).map_err(io_error)?;
    stream
        .set_read_timeout(Some(IO_TIMEOUT))
        .map_err(io_error)?;
    stream
        .set_write_timeout(Some(IO_TIMEOUT))
        .map_err(io_error)?;
    Ok(stream)
}
fn incoming_peer(stream: &TcpStream, lan: &Lan) -> Result<Ipv4Addr, &'static str> {
    let SocketAddr::V4(addr) = stream.peer_addr().map_err(io_error)? else {
        return Err("nearby.network");
    };
    lan.permits(*addr.ip())
        .then_some(*addr.ip())
        .ok_or("nearby.network")
}

/// Send one regular file to a discovered peer.
pub(super) fn send(
    peer: Peer,
    own_name: String,
    path: PathBuf,
    ctrl: super::Control,
) -> Result<(), &'static str> {
    let (filename, size, mut file) = source(&path)?;
    let stamp = file
        .metadata()
        .and_then(|m| m.modified())
        .map_err(|_| "nearby.invalid_file")?;
    if !valid_text(&own_name, 96)
        || !valid_text(&peer.name, 96)
        || !valid_fingerprint(&peer.fingerprint)
    {
        return Err("nearby.protocol");
    }
    cancelled(&ctrl)?;
    let tcp = local_socket(&peer)?;
    ctrl.socket(&tcp);
    let mut stream = tls::client(tcp, peer.fingerprint).map_err(|_| "nearby.network")?;
    client_handshake(&mut stream)?;
    let code = client_code(&stream)?;
    write_frame(
        &mut stream,
        &Message::Offer {
            version: VERSION,
            device: own_name,
            filename: filename.clone(),
            size,
        },
    )?;
    if let Err(error) = ctrl.confirm(&peer.name, &filename, size, &code) {
        let _ = write_frame(&mut stream, &Message::SenderDecision { accepted: false });
        return Err(decision_error(error));
    }
    write_frame(&mut stream, &Message::SenderDecision { accepted: true })?;
    match read_frame(&mut stream)? {
        Message::ReceiverDecision { accepted: true } => {}
        Message::ReceiverDecision { accepted: false } => return Err("nearby.declined"),
        _ => return Err("nearby.protocol"),
    }
    match read_frame(&mut stream)? {
        Message::Ready => {}
        _ => return Err("nearby.declined"),
    }
    cancelled(&ctrl)?;
    if !peer.lan.permits(*peer.addr.ip()) {
        return Err("nearby.network");
    }
    let unchanged = |file: &File| {
        file.metadata()
            .is_ok_and(|m| m.len() == size && m.modified().ok() == Some(stamp))
    };
    if !unchanged(&file) {
        return Err("nearby.changed");
    }
    let mut hash = digest::Context::new(&digest::SHA256);
    write_frame(&mut stream, &Message::Data { size })?;
    let mut sent = 0;
    let mut buffer = vec![0; CHUNK];
    while sent < size {
        cancelled(&ctrl)?;
        let wanted = (size - sent).min(buffer.len() as u64) as usize;
        file.read_exact(&mut buffer[..wanted])
            .map_err(|_| "nearby.invalid_file")?;
        hash.update(&buffer[..wanted]);
        stream.write_all(&buffer[..wanted]).map_err(io_error)?;
        sent += wanted as u64;
        ctrl.progress(sent);
    }
    cancelled(&ctrl)?;
    if !unchanged(&file) {
        return Err("nearby.changed");
    }
    let sha256 = hash
        .finish()
        .as_ref()
        .try_into()
        .map_err(|_| "nearby.protocol")?;
    write_frame(&mut stream, &Message::Complete { sha256 })?;
    match read_frame(&mut stream)? {
        Message::Saved { filename: name } if valid_filename(&name) => Ok(()),
        Message::Saved { .. } => Err("nearby.protocol"),
        _ => Err("nearby.transfer"),
    }
}

/// Receive one offer into `downloads`.  The final name is linked atomically,
/// so an existing file is never replaced by a remote sender.
pub(super) fn receive(
    stream: TcpStream,
    lan: Lan,
    config: Arc<ServerConfig>,
    downloads: PathBuf,
    ctrl: super::Control,
) -> Result<PathBuf, &'static str> {
    let remote_ip = incoming_peer(&stream, &lan)?;
    stream.set_nodelay(true).map_err(io_error)?;
    stream
        .set_read_timeout(Some(IO_TIMEOUT))
        .map_err(io_error)?;
    stream
        .set_write_timeout(Some(IO_TIMEOUT))
        .map_err(io_error)?;
    stream
        .set_read_timeout(Some(Duration::from_secs(8)))
        .map_err(io_error)?;
    ctrl.socket(&stream);
    let mut stream = tls::server(stream, config).map_err(|_| "nearby.network")?;
    server_handshake(&mut stream)?;
    let code = server_code(&stream)?;
    let (device, filename, size) = match read_frame(&mut stream)? {
        Message::Offer {
            version,
            device,
            filename,
            size,
        } if version == VERSION
            && valid_text(&device, 96)
            && valid_filename(&filename)
            && size <= MAX_FILE =>
        {
            (device, filename, size)
        }
        _ => {
            let _ = write_frame(&mut stream, &Message::ReceiverDecision { accepted: false });
            return Err("nearby.protocol");
        }
    };
    stream
        .sock
        .set_read_timeout(Some(IO_TIMEOUT))
        .map_err(io_error)?;
    if let Err(error) = ctrl.confirm(&device, &filename, size, &code) {
        let _ = write_frame(&mut stream, &Message::ReceiverDecision { accepted: false });
        return Err(decision_error(error));
    }
    write_frame(&mut stream, &Message::ReceiverDecision { accepted: true })?;
    let accepted = match read_frame(&mut stream)? {
        Message::SenderDecision { accepted } => accepted,
        _ => return Err("nearby.declined"),
    };
    if !accepted {
        return Err("nearby.declined");
    }
    if !downloads.is_absolute() {
        return Err("nearby.invalid_destination");
    }
    match fs::create_dir(&downloads) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(_) => return Err("nearby.invalid_destination"),
    }
    if !fs::symlink_metadata(&downloads).is_ok_and(|m| m.is_dir()) {
        return Err("nearby.invalid_destination");
    }
    if !lan.permits(remote_ip) {
        return Err("nearby.network");
    }
    write_frame(&mut stream, &Message::Ready)?;
    cancelled(&ctrl)?;
    let announced = match read_frame(&mut stream)? {
        Message::Data { size: announced } if announced == size => announced,
        _ => return Err("nearby.protocol"),
    };
    let mut temporary = tempfile::Builder::new()
        .prefix(".vetrune-nearby-")
        .tempfile_in(&downloads)
        .map_err(|_| "nearby.invalid_destination")?;
    receive_bytes(&mut stream, temporary.as_file_mut(), announced, &ctrl)?;
    temporary
        .as_file()
        .sync_all()
        .map_err(|_| "nearby.invalid_destination")?;
    let mut candidate = candidate_path(&downloads, &filename, 0);
    for suffix in 0..1000u32 {
        cancelled(&ctrl)?;
        match temporary.persist_noclobber(&candidate) {
            Ok(_) => {
                // The file is already committed even if the acknowledgement is lost.
                let _ = write_frame(
                    &mut stream,
                    &Message::Saved {
                        filename: candidate
                            .file_name()
                            .and_then(|v| v.to_str())
                            .unwrap_or(&filename)
                            .to_owned(),
                    },
                );
                return Ok(candidate);
            }
            Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
                temporary = error.file;
                candidate = candidate_path(&downloads, &filename, suffix + 1);
            }
            Err(_) => return Err("nearby.invalid_destination"),
        }
    }
    Err("nearby.exists")
}

fn receive_bytes<S: Read>(
    stream: &mut S,
    file: &mut File,
    size: u64,
    ctrl: &super::Control,
) -> Result<(), &'static str> {
    let mut hash = digest::Context::new(&digest::SHA256);
    let mut received = 0;
    let mut buffer = vec![0; CHUNK];
    while received < size {
        cancelled(ctrl)?;
        let wanted = (size - received).min(buffer.len() as u64) as usize;
        stream.read_exact(&mut buffer[..wanted]).map_err(io_error)?;
        hash.update(&buffer[..wanted]);
        file.write_all(&buffer[..wanted])
            .map_err(|_| "nearby.invalid_destination")?;
        received += wanted as u64;
        ctrl.progress(received);
    }
    cancelled(ctrl)?;
    match read_frame(stream)? {
        Message::Complete { sha256 } if hash.finish().as_ref() == sha256 => Ok(()),
        _ => Err("nearby.changed"),
    }
}

fn candidate_path(directory: &Path, filename: &str, suffix: u32) -> PathBuf {
    if suffix == 0 {
        return directory.join(filename);
    }
    let path = Path::new(filename);
    let stem = path
        .file_stem()
        .and_then(|v| v.to_str())
        .unwrap_or(filename);
    let extension = path
        .extension()
        .and_then(|v| v.to_str())
        .map(|v| format!(".{v}"))
        .unwrap_or_default();
    let suffix = format!(" ({suffix})");
    let extension = if extension.len() > 100 {
        String::new()
    } else {
        extension
    };
    let budget = 255 - suffix.len() - extension.len();
    let stem = &stem[..stem.floor_char_boundary(budget.min(stem.len()))];
    directory.join(format!("{stem}{suffix}{extension}"))
}
