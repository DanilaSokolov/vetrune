//! Session-scoped LAN discovery used by Vetrune Nearby.
//!
//! The loop is deliberately synchronous.  Files owns it from a worker thread
//! and drops that worker when the Nearby view closes.  It uses a private
//! multicast group with an IPv4 broadcast fallback, so it also works on small
//! networks where Avahi is not installed or multicast DNS is filtered.

use crate::teleport::lan::{Lan, Peer};
#[cfg(target_os = "linux")]
use socket2::{Domain, Protocol, Socket, Type};
use std::{
    collections::HashMap,
    net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket},
    os::fd::AsRawFd,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

const GROUP: Ipv4Addr = Ipv4Addr::new(239, 255, 77, 78);
const MDNS_GROUP: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
const MDNS_PORT: u16 = 5353;
const SERVICE: &str = "_vetrune-nearby._tcp.local";
const MDNS_TTL: u32 = 7;
const PORT: u16 = 39_743;
const MAGIC: &str = "VETRUNE-NEARBY/1";
const MAX_PACKET: usize = 512;
const MAX_NAME: usize = 96;
const MAX_FINGERPRINT: usize = 64;
const MAX_PEERS: usize = 64;
const TRANSFER_PORT: u16 = super::PORT;
const PEER_TTL: Duration = Duration::from_secs(7);
const ANNOUNCE_INTERVAL: Duration = Duration::from_secs(2);

/// Run discovery until `stop` is set. `own` enables a temporary advertisement
/// for this session. A discovery-only view passes `None`.
pub(super) fn run(
    lan: Lan,
    own: Option<(String, u16, String)>,
    stop: Arc<AtomicBool>,
    expires: Option<Instant>,
    publish: impl Fn(Vec<Peer>) + Send + 'static,
) {
    // The private socket is mandatory.  A failed bind means this session must
    // stop immediately instead of leaving a half-visible Nearby view behind.
    let Ok(socket) = bind_socket(&lan, PORT) else {
        publish(Vec::new());
        return;
    };
    let mdns = bind_socket(&lan, MDNS_PORT).ok();
    let _ = socket.join_multicast_v4(&GROUP, &lan.ip);
    if let Some(mdns) = &mdns {
        let _ = mdns.set_multicast_ttl_v4(255);
        let _ = mdns.join_multicast_v4(&MDNS_GROUP, &lan.ip);
    }
    let own = own.filter(|(name, port, fingerprint)| {
        valid_field(name, MAX_NAME)
            && *port == TRANSFER_PORT
            && fingerprint.len() == MAX_FINGERPRINT
            && fingerprint.bytes().all(|byte| byte.is_ascii_hexdigit())
    });
    let mut peers: HashMap<SocketAddrV4, (Peer, Instant)> = HashMap::new();
    let mut next_announce = Instant::now();
    let mut next_response = Instant::now();
    let mut next_query = Instant::now();
    let mut sockets = vec![&socket];
    sockets.extend(mdns.iter());
    let mut fds: Vec<_> = sockets
        .iter()
        .map(|s| libc::pollfd {
            fd: s.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        })
        .collect();
    while !stop.load(Ordering::Acquire) && expires.is_none_or(|t| Instant::now() < t) {
        let now = Instant::now();
        if now >= next_announce {
            if !crate::teleport::lan::interfaces().contains(&lan) {
                break;
            }
            if let Some((name, port, pin)) = &own {
                let _ = announce(&lan, name, *port, pin);
                if let Some(sock) = &mdns {
                    let _ = send_mdns(sock, &lan, name, *port, pin);
                }
            }
            if now >= next_query
                && let Some(sock) = &mdns
            {
                let _ = send_mdns_query(sock);
                next_query = now + Duration::from_secs(30);
            }
            next_announce = now + ANNOUNCE_INTERVAL;
        }
        // SAFETY: poll only borrows the entries in this stable, live vector.
        let ready = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, 450) };
        if stop.load(Ordering::Acquire) {
            break;
        }
        if ready < 0 {
            if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            break;
        }
        let now = Instant::now();
        let mut changed = false;
        for (index, fd) in fds.iter().enumerate() {
            if fd.revents & libc::POLLIN == 0 {
                continue;
            }
            let mut buf = [0; MAX_PACKET + 1];
            let Ok((n, SocketAddr::V4(source))) = sockets[index].recv_from(&mut buf) else {
                continue;
            };
            if n > MAX_PACKET || *source.ip() == lan.ip {
                continue;
            }
            let packet = &buf[..n];
            if index == 1 && is_mdns_query(packet) {
                if now >= next_response
                    && let Some((name, port, pin)) = &own
                    && lan.permits(*source.ip())
                {
                    let _ = send_mdns(sockets[index], &lan, name, *port, pin);
                    next_response = now + Duration::from_millis(800);
                }
                continue;
            }
            let Some((port, name, fingerprint)) = (if index == 0 {
                parse(packet)
            } else if source.port() == MDNS_PORT {
                parse_mdns(packet)
            } else {
                None
            }) else {
                continue;
            };
            let addr = SocketAddrV4::new(*source.ip(), port);
            if let Some((old, seen)) = peers.get_mut(&addr)
                && old.fingerprint == fingerprint
                && old.name == name
            {
                *seen = now;
                continue;
            }
            if (peers.len() < MAX_PEERS || peers.contains_key(&addr)) && lan.permits(*source.ip()) {
                peers.insert(
                    addr,
                    (
                        Peer {
                            lan: lan.clone(),
                            addr,
                            name,
                            fingerprint,
                        },
                        now,
                    ),
                );
                changed = true;
            }
        }
        let before = peers.len();
        peers.retain(|_, (_, seen)| now.duration_since(*seen) <= PEER_TTL);
        if !changed && peers.len() == before {
            continue;
        }
        let mut current: Vec<Peer> = peers.values().map(|(peer, _)| peer.clone()).collect();
        current.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.addr.cmp(&b.addr)));
        publish(current);
    }
}

fn announce(lan: &Lan, name: &str, port: u16, fingerprint: &str) -> std::io::Result<()> {
    if !valid_field(name, MAX_NAME)
        || port != TRANSFER_PORT
        || fingerprint.len() != MAX_FINGERPRINT
        || !fingerprint.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "invalid Nearby advertisement",
        ));
    }
    let socket = bind_socket(lan, 0)?;
    socket.set_ttl(1)?;
    socket.set_broadcast(true)?;
    socket.set_multicast_ttl_v4(1)?;
    let packet = format!("{MAGIC}\tA\t{port}\t{name}\t{fingerprint}");
    if packet.len() > MAX_PACKET {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Nearby packet too large",
        ));
    }
    let multicast = socket.send_to(packet.as_bytes(), SocketAddrV4::new(GROUP, PORT));
    let broadcast = socket.send_to(packet.as_bytes(), SocketAddrV4::new(lan.broadcast, PORT));
    broadcast.or(multicast).map(|_| ())
}

fn bind_socket(lan: &Lan, port: u16) -> std::io::Result<UdpSocket> {
    #[cfg(target_os = "linux")]
    {
        let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
        socket.set_reuse_address(true)?;
        socket.bind_device(Some(lan.name.as_bytes()))?;
        socket.set_multicast_if_v4(&lan.ip)?;
        socket.bind(&SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, port).into())?;
        socket.set_nonblocking(true)?;
        return Ok(socket.into());
    }
    #[cfg(not(target_os = "linux"))]
    {
        let socket = UdpSocket::bind(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, port))?;
        socket.set_nonblocking(true)?;
        Ok(socket)
    }
}

fn send_mdns_query(socket: &UdpSocket) -> std::io::Result<()> {
    let mut packet = Vec::with_capacity(128);
    packet.extend_from_slice(&[0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
    dns_name(SERVICE, &mut packet);
    packet.extend_from_slice(&12u16.to_be_bytes());
    packet.extend_from_slice(&1u16.to_be_bytes());
    socket.send_to(&packet, SocketAddrV4::new(MDNS_GROUP, MDNS_PORT))?;
    Ok(())
}

fn send_mdns(
    socket: &UdpSocket,
    lan: &Lan,
    name: &str,
    port: u16,
    fingerprint: &str,
) -> std::io::Result<()> {
    if !valid_field(name, 63) || port != TRANSFER_PORT {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "invalid Nearby mDNS record",
        ));
    }
    let instance = format!(
        "{}-{}.{}",
        name.replace('.', "-"),
        &fingerprint[..8],
        SERVICE
    );
    let host = format!("vetrune-{:08x}.local", u32::from(lan.ip));
    let mut packet = Vec::with_capacity(MAX_PACKET);
    packet.extend_from_slice(&[0, 0, 0x84, 0, 0, 0, 0, 1, 0, 0, 0, 3]);

    // PTR _vetrune-nearby._tcp.local -> <display-name>._vetrune-nearby._tcp.local
    rr_name(SERVICE, 12, MDNS_TTL, &instance, &mut packet);
    // SRV <instance> -> vetrune-<ip>.local:39744
    let mut srv = Vec::new();
    srv.extend_from_slice(&[0, 0, 0, 0]);
    srv.extend_from_slice(&port.to_be_bytes());
    dns_name(&host, &mut srv);
    rr_raw(&instance, 33, MDNS_TTL, &srv, &mut packet);
    // TXT carries only non-secret metadata.  A TXT record is bounded by the
    // same packet limit as the fallback announcement.
    let txt = format!("name={name}");
    let pin = format!("fingerprint={fingerprint}");
    let mut txt_data = Vec::with_capacity(txt.len() + pin.len() + 2);
    txt_data.push(txt.len() as u8);
    txt_data.extend_from_slice(txt.as_bytes());
    txt_data.push(pin.len() as u8);
    txt_data.extend_from_slice(pin.as_bytes());
    rr_raw(&instance, 16, MDNS_TTL, &txt_data, &mut packet);
    // A record lets non-rust DNS-SD browsers display the endpoint.  The
    // transfer socket still validates the source address and pinned key.
    rr_raw(&host, 1, MDNS_TTL, &lan.ip.octets(), &mut packet);
    if packet.len() > MAX_PACKET {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Nearby mDNS packet too large",
        ));
    }
    socket.send_to(&packet, SocketAddrV4::new(MDNS_GROUP, MDNS_PORT))?;
    Ok(())
}

fn rr_name(owner: &str, kind: u16, ttl: u32, target: &str, out: &mut Vec<u8>) {
    let mut data = Vec::new();
    dns_name(target, &mut data);
    rr_raw(owner, kind, ttl, &data, out);
}

fn rr_raw(owner: &str, kind: u16, ttl: u32, data: &[u8], out: &mut Vec<u8>) {
    dns_name(owner, out);
    out.extend_from_slice(&kind.to_be_bytes());
    out.extend_from_slice(&1u16.to_be_bytes());
    out.extend_from_slice(&ttl.to_be_bytes());
    out.extend_from_slice(&(data.len() as u16).to_be_bytes());
    out.extend_from_slice(data);
}

fn dns_name(name: &str, out: &mut Vec<u8>) {
    for label in name.trim_end_matches('.').split('.') {
        if label.is_empty() || label.len() > 63 {
            return;
        }
        out.push(label.len() as u8);
        out.extend_from_slice(label.as_bytes());
    }
    out.push(0);
}

fn is_mdns_query(packet: &[u8]) -> bool {
    if packet.len() < 12 || packet[2] & 0x80 != 0 {
        return false;
    }
    let qd = u16::from_be_bytes([packet[4], packet[5]]);
    if qd == 0 {
        return false;
    }
    let Some((name, offset)) = read_name(packet, 12) else {
        return false;
    };
    name.eq_ignore_ascii_case(SERVICE) && offset.saturating_add(4) <= packet.len()
}

fn parse_mdns(packet: &[u8]) -> Option<(u16, String, String)> {
    if packet.len() < 12 || packet[2] & 0x80 == 0 {
        return None;
    }
    let qd = u16::from_be_bytes([packet[4], packet[5]]) as usize;
    let an = u16::from_be_bytes([packet[6], packet[7]]) as usize;
    let ns = u16::from_be_bytes([packet[8], packet[9]]) as usize;
    let ar = u16::from_be_bytes([packet[10], packet[11]]) as usize;
    let mut offset = 12usize;
    for _ in 0..qd {
        let (_, next) = read_name(packet, offset)?;
        offset = next.checked_add(4)?;
        if offset > packet.len() {
            return None;
        }
    }
    let mut service = false;
    let mut instance = String::new();
    let mut name = None;
    let mut fingerprint = None;
    let mut port = None;
    for _ in 0..an.saturating_add(ns).saturating_add(ar).min(128) {
        let (owner, next) = read_name(packet, offset)?;
        offset = next;
        if offset.checked_add(10)? > packet.len() {
            return None;
        }
        let kind = u16::from_be_bytes([packet[offset], packet[offset + 1]]);
        let length = u16::from_be_bytes([packet[offset + 8], packet[offset + 9]]) as usize;
        offset += 10;
        let end = offset.checked_add(length)?;
        if end > packet.len() {
            return None;
        }
        match kind {
            12 => {
                if owner.eq_ignore_ascii_case(SERVICE) {
                    service = true;
                    if let Some((target, _)) = read_name(packet, offset) {
                        instance = target;
                    }
                }
            }
            33 if owner.eq_ignore_ascii_case(&instance) && length >= 6 => {
                port = Some(u16::from_be_bytes([packet[offset + 4], packet[offset + 5]]));
            }
            16 if owner.eq_ignore_ascii_case(&instance) => {
                let mut pos = offset;
                while pos < end {
                    let size = packet[pos] as usize;
                    pos += 1;
                    if size == 0 || pos.checked_add(size)? > end {
                        break;
                    }
                    let value = std::str::from_utf8(&packet[pos..pos + size]).ok()?;
                    if let Some(value) = value.strip_prefix("name=") {
                        name = Some(value.to_owned());
                    } else if let Some(value) = value.strip_prefix("fingerprint=") {
                        fingerprint = Some(value.to_owned());
                    }
                    pos += size;
                }
            }
            _ => {}
        }
        offset = end;
    }
    let port = port.filter(|value| *value == TRANSFER_PORT)?;
    let name = name.filter(|value| valid_field(value, MAX_NAME))?;
    let fingerprint = fingerprint.filter(|value| {
        value.len() == MAX_FINGERPRINT && value.bytes().all(|byte| byte.is_ascii_hexdigit())
    })?;
    service.then_some((port, name, fingerprint))
}

fn read_name(packet: &[u8], start: usize) -> Option<(String, usize)> {
    let mut offset = start;
    let mut next = None;
    let mut labels = Vec::new();
    let mut expanded = 1usize;
    for _ in 0..32 {
        let length = *packet.get(offset)?;
        if length == 0 {
            return Some((labels.join("."), next.unwrap_or(offset + 1)));
        }
        if length & 0xc0 == 0xc0 {
            let low = *packet.get(offset + 1)? as usize;
            let pointer = (((length & 0x3f) as usize) << 8) | low;
            if !(12..offset).contains(&pointer) {
                return None;
            }
            if next.is_none() {
                next = Some(offset + 2);
            }
            offset = pointer;
            continue;
        }
        if length > 63 {
            return None;
        }
        expanded += 1 + length as usize;
        if expanded > 255 {
            return None;
        }
        let end = offset.checked_add(1 + length as usize)?;
        let label = std::str::from_utf8(packet.get(offset + 1..end)?).ok()?;
        labels.push(label.to_owned());
        offset = end;
    }
    None
}

fn parse(packet: &[u8]) -> Option<(u16, String, String)> {
    let text = std::str::from_utf8(packet).ok()?;
    let mut fields = text.split('\t');
    if fields.next()? != MAGIC || fields.next()? != "A" {
        return None;
    }
    let port = fields
        .next()?
        .parse::<u16>()
        .ok()
        .filter(|port| *port == TRANSFER_PORT)?;
    let name = fields.next()?.to_owned();
    let fingerprint = fields.next()?.to_owned();
    if fields.next().is_some()
        || !valid_field(&name, MAX_NAME)
        || fingerprint.len() != MAX_FINGERPRINT
        || !fingerprint.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return None;
    }
    Some((port, name, fingerprint))
}

fn valid_field(value: &str, max: usize) -> bool {
    !value.is_empty()
        && value.len() <= max
        && !value.chars().any(char::is_control)
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b" ._-".contains(&byte))
}
