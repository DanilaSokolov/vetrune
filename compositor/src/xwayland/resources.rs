//! Xft clients such as xterm read RESOURCE_MANAGER when they open DISPLAY.
//! Keep X11 round trips off the Wayland event loop. The connection belongs
//! only to our private server and closes when the native XWM goes away.
use smithay::reexports::x11rb::{
    connection::Connection,
    protocol::xproto::{AtomEnum, ConnectionExt, PropMode},
    rust_connection::{DefaultStream, RustConnection},
    wrapper::ConnectionExt as _,
};
use std::{
    io,
    os::unix::net::UnixStream,
    sync::mpsc::{channel, Sender},
    thread,
};
use zeroize::Zeroizing;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub(super) fn start(number: u16, cookie: Zeroizing<[u8; 16]>) -> io::Result<Sender<u32>> {
    let (tx, rx) = channel();
    thread::Builder::new()
        .name("vetrune-xft".into())
        .spawn(move || {
            let connection = match connect(number, cookie) {
                Ok(conn) => conn,
                Err(e) => {
                    eprintln!("Vetrune Xft: {e}");
                    return;
                }
            };
            let mut previous = None;
            while let Ok(mut dpi) = rx.recv() {
                for next in rx.try_iter() {
                    dpi = next;
                }
                match update(&connection, dpi, previous.as_deref()) {
                    Ok(value) => previous = value,
                    Err(e) => eprintln!("Vetrune Xft: {e}"),
                }
            }
        })?;
    Ok(tx)
}

fn connect(number: u16, cookie: Zeroizing<[u8; 16]>) -> Result<RustConnection> {
    let socket = UnixStream::connect(format!("/tmp/.X11-unix/X{number}"))?;
    let (stream, _) = DefaultStream::from_unix_stream(socket)?;
    Ok(RustConnection::connect_to_stream_with_auth_info(
        stream,
        0,
        b"MIT-MAGIC-COOKIE-1".to_vec(),
        cookie.to_vec(),
    )?)
}

fn update(conn: &RustConnection, dpi: u32, previous: Option<&[u8]>) -> Result<Option<Vec<u8>>> {
    let root = conn.setup().roots[0].root;
    let property = AtomEnum::RESOURCE_MANAGER;
    let reply = conn
        .get_property(false, root, property, AtomEnum::STRING, 0, 32768)?
        .reply()?;
    // Do not replace an oversized, non-text or user-managed resource.
    if reply.bytes_after != 0 || !matches!(reply.format, 0 | 8) {
        return Ok(None);
    }
    let mut updated = Vec::with_capacity(reply.value.len() + 32);
    for line in reply.value.split_inclusive(|&c| c == b'\n') {
        let key = line
            .split(|&b| b == b':')
            .next()
            .unwrap_or_default()
            .trim_ascii();
        if key == b"Xft.dpi" {
            if Some(line.trim_ascii()) != previous {
                return Ok(None);
            }
        } else {
            updated.extend_from_slice(line);
        }
    }
    if !updated.is_empty() && !updated.ends_with(b"\n") {
        updated.push(b'\n');
    }
    let entry = format!("Xft.dpi:\t{dpi}").into_bytes();
    updated.extend_from_slice(&entry);
    updated.push(b'\n');
    conn.change_property8(
        PropMode::REPLACE,
        root,
        property,
        AtomEnum::STRING,
        &updated,
    )?
    .check()?;
    Ok(Some(entry))
}
