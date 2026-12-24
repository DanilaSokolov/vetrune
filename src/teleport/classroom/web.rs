//! Small, dependency-light HTTPS/WebSocket front end for Classroom Teleport.
//!
//! The classroom listener is intentionally a single-origin service.  It serves
//! the embedded viewer over HTTPS and accepts one WebSocket endpoint.  There is
//! no fallback to plaintext, no external asset loading, and no cross-origin
//! access.  The caller owns the accepted socket after `connect` returns.

use std::{
    fs,
    io::{self, Read, Write},
    net::TcpStream,
    path::PathBuf,
    sync::Arc,
    time::Duration,
};

use rustls::{
    ServerConfig, ServerConnection, StreamOwned,
    pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
};
use tungstenite::{
    WebSocket,
    handshake::derive_accept_key,
    protocol::{Role, WebSocketConfig},
};

const HTTP_WAIT: Duration = Duration::from_secs(5);
const MAX_HEADERS: usize = 16 * 1024;

type SecureStream = StreamOwned<ServerConnection, TcpStream>;
type ViewerSocket = WebSocket<SecureStream>;

/// The browser page is compiled into the binary so the classroom service has
/// no CDN, font, analytics, or other network dependency.
pub(super) const VIEWER: &str = include_str!("viewer.html");

fn config_dir() -> io::Result<PathBuf> {
    if let Some(root) = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
    {
        return Ok(root.join("vetrune/teleport"));
    }
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .map(|root| root.join(".config/vetrune/teleport"))
        .ok_or_else(|| io::Error::other("no configuration directory"))
}

#[cfg(unix)]
fn ensure_private_key(path: &std::path::Path) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    let metadata = fs::metadata(path)?;
    if metadata.mode() & 0o077 != 0 || metadata.uid() != unsafe { libc::geteuid() as u32 } {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "classroom private key must be owned by the current user and mode 0600 or stricter",
        ));
    }
    Ok(())
}

#[cfg(not(unix))]
fn ensure_private_key(path: &std::path::Path) -> io::Result<()> {
    let _ = fs::metadata(path)?;
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "classroom private-key permission checks are unavailable on this platform",
    ))
}

/// Load the user-provided certificate chain and private key.
///
/// The key is never generated, silently replaced, or accepted when its file is
/// readable by another user. Only an absent pair selects offline invitations.
/// A broken or partial managed configuration must still produce an error.
pub(super) fn config(
    ip: std::net::Ipv4Addr,
) -> Result<Option<Arc<ServerConfig>>, Box<dyn std::error::Error>> {
    let directory = config_dir()?;
    let certificate_path = directory.join("classroom.crt");
    let key_path = directory.join("classroom.key");
    let absent = |path: &std::path::Path| {
        fs::symlink_metadata(path).is_err_and(|err| err.kind() == std::io::ErrorKind::NotFound)
    };
    if absent(&certificate_path) && absent(&key_path) {
        return Ok(None);
    }
    ensure_private_key(&key_path)?;
    let certificate_pem = fs::read(&certificate_path)?;
    let key_pem = zeroize::Zeroizing::new(fs::read(&key_path)?);
    let certificates: Vec<CertificateDer<'static>> =
        CertificateDer::pem_slice_iter(&certificate_pem).collect::<Result<_, _>>()?;
    if certificates.is_empty() {
        return Err("classroom.crt does not contain a certificate".into());
    }
    let leaf = rustls::server::ParsedCertificate::try_from(&certificates[0])?;
    rustls::client::verify_server_name(
        &leaf,
        &rustls::pki_types::ServerName::IpAddress(ip.into()),
    )?;
    let key = PrivateKeyDer::from_pem_slice(&key_pem)?;
    let mut server =
        ServerConfig::builder_with_provider(Arc::new(crate::teleport::tls::default_provider()))
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .with_no_client_auth()
            .with_single_cert(certificates, key)?;
    server.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(Some(Arc::new(server)))
}

fn write_http(
    stream: &mut SecureStream,
    status: &str,
    content_type: &str,
    body: &[u8],
) -> io::Result<()> {
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nContent-Security-Policy: default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src blob:; connect-src 'self' wss://{}; frame-ancestors 'none'; form-action 'none'; base-uri 'none'\r\nConnection: close\r\n\r\n",
        body.len(),
        stream.sock.local_addr()?
    )?;
    stream.write_all(body)?;
    stream.flush()
}

fn read_request(stream: &mut SecureStream) -> io::Result<Vec<u8>> {
    let mut request = Vec::with_capacity(1024);
    let mut byte = [0u8; 1];
    while request.len() < MAX_HEADERS {
        stream.read_exact(&mut byte)?;
        request.push(byte[0]);
        if request.ends_with(b"\r\n\r\n") {
            return Ok(request);
        }
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidData,
        "classroom HTTP headers are too large",
    ))
}

fn header<'a>(headers: &'a [(&'a str, &'a str)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find_map(|(key, value)| key.eq_ignore_ascii_case(name).then_some(*value))
}

fn contains_token(value: Option<&str>, token: &str) -> bool {
    value.is_some_and(|value| {
        value
            .split(',')
            .any(|item| item.trim().eq_ignore_ascii_case(token))
    })
}

fn parse_request(bytes: &[u8]) -> io::Result<(&str, &str, Vec<(&str, &str)>)> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "classroom HTTP is not UTF-8"))?;
    let mut lines = text.split("\r\n");
    let request_line = lines
        .next()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing HTTP request line"))?;
    let mut parts = request_line.split_ascii_whitespace();
    let method = parts.next().unwrap_or_default();
    let target = parts.next().unwrap_or_default();
    let version = parts.next().unwrap_or_default();
    if method != "GET" || version != "HTTP/1.1" || target.is_empty() || parts.next().is_some() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid classroom HTTP request",
        ));
    }
    let mut headers = Vec::new();
    for line in lines {
        if line.is_empty() {
            break;
        }
        let Some((key, value)) = line.split_once(':') else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid classroom HTTP header",
            ));
        };
        if key.trim() != key || header(&headers, key).is_some() {
            return Err(io::Error::other("invalid or duplicate header"));
        }
        headers.push((key, value.trim()));
    }
    Ok((target, method, headers))
}

/// Complete the TLS and HTTP/WebSocket handshake for a classroom browser.
///
/// `authority` must be the exact `ip:port` advertised to the browser.  `Ok(None)`
/// means that a static HTTPS page or an HTTP error was sent and the connection
/// can be closed.  `Ok(Some(socket))` is an authenticated-origin WebSocket.
pub(super) fn connect(
    tcp: TcpStream,
    tls: Arc<ServerConfig>,
    authority: &str,
) -> io::Result<Option<ViewerSocket>> {
    tcp.set_read_timeout(Some(HTTP_WAIT))?;
    tcp.set_write_timeout(Some(HTTP_WAIT))?;
    let connection = ServerConnection::new(tls).map_err(io::Error::other)?;
    let mut stream = StreamOwned::new(connection, tcp);
    let request = read_request(&mut stream)?;
    let (target, _, headers) = parse_request(&request)?;
    let expected_origin = format!("https://{authority}");
    let host_ok = header(&headers, "Host") == Some(authority);
    let origin_ok = header(&headers, "Origin") == Some(expected_origin.as_str());
    // A top-level address bar navigation normally has no Origin header.
    // Require a matching Origin on every WebSocket upgrade.
    if !host_ok || (!origin_ok && (target != "/" || header(&headers, "Origin").is_some())) {
        write_http(
            &mut stream,
            "403 Forbidden",
            "text/plain; charset=utf-8",
            b"Forbidden",
        )?;
        return Ok(None);
    }
    if target == "/" {
        write_http(
            &mut stream,
            "200 OK",
            "text/html; charset=utf-8",
            VIEWER.as_bytes(),
        )?;
        return Ok(None);
    }
    if target != "/watch"
        || !contains_token(header(&headers, "Connection"), "upgrade")
        || !header(&headers, "Upgrade").is_some_and(|value| value.eq_ignore_ascii_case("websocket"))
        || header(&headers, "Sec-WebSocket-Version") != Some("13")
    {
        write_http(
            &mut stream,
            "404 Not Found",
            "text/plain; charset=utf-8",
            b"Not found",
        )?;
        return Ok(None);
    }
    let Some(key) = header(&headers, "Sec-WebSocket-Key") else {
        write_http(
            &mut stream,
            "400 Bad Request",
            "text/plain; charset=utf-8",
            b"Missing WebSocket key",
        )?;
        return Ok(None);
    };
    if key.is_empty() || key.len() > 128 || key.bytes().any(|byte| byte.is_ascii_whitespace()) {
        write_http(
            &mut stream,
            "400 Bad Request",
            "text/plain; charset=utf-8",
            b"Invalid WebSocket key",
        )?;
        return Ok(None);
    }
    let accept = derive_accept_key(key.as_bytes());
    write!(
        stream,
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
    )?;
    stream.flush()?;
    let mut config = WebSocketConfig::default();
    config.max_message_size = Some(64);
    config.max_frame_size = Some(128);
    let socket = WebSocket::from_raw_socket(stream, Role::Server, Some(config));
    Ok(Some(socket))
}
