//! Local-network discovery for Vetrune Teleport.
//!
//! This module deliberately has no connection or authentication code.  It only
//! discovers peers on a directly-connected Ethernet or Wi-Fi network while the
//! caller has an active sharing or browsing session.  Discovery packets carry
//! a display name and a public fingerprint, never a password or a session key.

use std::{
    io,
    net::{Ipv4Addr, SocketAddrV4, UdpSocket},
    time::Duration,
};

const DISCOVERY_GROUP: Ipv4Addr = Ipv4Addr::new(239, 255, 77, 77);
const DISCOVERY_PORT: u16 = 39_741;
const MAGIC: &str = "VETRUNE-TELEPORT/1";
const MAX_PACKET: usize = 512;
const MAX_NAME: usize = 96;
const MAX_FINGERPRINT: usize = 128;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lan {
    pub name: String,
    pub ip: Ipv4Addr,
    pub prefix_len: u8,
    pub ifindex: u32,
    pub broadcast: Ipv4Addr,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Peer {
    pub lan: Lan,
    pub addr: SocketAddrV4,
    pub name: String,
    pub fingerprint: String,
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use std::{
        collections::HashMap,
        ffi::CString,
        mem::{size_of, zeroed},
        os::fd::AsRawFd,
        ptr,
    };

    pub(super) fn interfaces() -> Vec<Lan> {
        let mut result = Vec::new();
        let mut head = ptr::null_mut();
        // SAFETY: getifaddrs allocates a linked list owned by this function.
        let status = unsafe { libc::getifaddrs(&mut head) };
        if status != 0 {
            return result;
        }
        let mut current = head;
        while !current.is_null() {
            // SAFETY: current points into the list returned by getifaddrs until
            // freeifaddrs below.
            let item = unsafe { &*current };
            current = item.ifa_next;
            if item.ifa_addr.is_null()
                || unsafe { (*item.ifa_addr).sa_family as i32 } != libc::AF_INET
            {
                continue;
            }
            let Some(name) = (unsafe { item.ifa_name.as_ref() })
                .and_then(|_| {
                    unsafe { std::ffi::CStr::from_ptr(item.ifa_name) }
                        .to_str()
                        .ok()
                })
                .map(str::to_owned)
            else {
                continue;
            };
            let flags = item.ifa_flags as i32;
            if flags & libc::IFF_UP as i32 == 0
                || flags & libc::IFF_RUNNING as i32 == 0
                || flags & libc::IFF_LOOPBACK as i32 != 0
                || flags & libc::IFF_POINTOPOINT as i32 != 0
                || flags & libc::IFF_BROADCAST as i32 == 0
                || rejected_name(&name)
                || item.ifa_netmask.is_null()
            {
                continue;
            }
            let addr = unsafe { &*(item.ifa_addr as *const libc::sockaddr_in) };
            let mask = unsafe { &*(item.ifa_netmask as *const libc::sockaddr_in) };
            let ip = from_network(addr.sin_addr.s_addr);
            let netmask = from_network(mask.sin_addr.s_addr);
            let Some(prefix_len) = prefix(netmask) else {
                continue;
            };
            if !valid_peer(ip)
                || !(1..=30).contains(&prefix_len)
                || std::fs::read_to_string(format!("/sys/class/net/{name}/type"))
                    .ok()
                    .is_none_or(|kind| kind.trim() != "1")
            {
                continue;
            }
            let Ok(c_name) = CString::new(name.as_bytes()) else {
                continue;
            };
            // SAFETY: c_name is NUL terminated and remains alive for the call.
            let ifindex = unsafe { libc::if_nametoindex(c_name.as_ptr()) };
            if ifindex == 0 || !direct_route(&name, ip, prefix_len) {
                continue;
            }
            let network = network(ip, prefix_len);
            result.push(Lan {
                name,
                ip,
                prefix_len,
                ifindex,
                broadcast: Ipv4Addr::from(network | !mask_u32(prefix_len)),
            });
        }
        // SAFETY: head is exactly the list returned by getifaddrs.
        unsafe { libc::freeifaddrs(head) };
        result.sort_by_key(|lan| (lan.ifindex, lan.ip));
        result.dedup();
        result
    }

    pub(super) fn permits(lan: &Lan, peer: Ipv4Addr) -> bool {
        if !lan.permits_without_refresh(peer) {
            return false;
        }
        interfaces().into_iter().any(|current| {
            current.ifindex == lan.ifindex
                && current.ip == lan.ip
                && current.prefix_len == lan.prefix_len
                && same_subnet(current.ip, peer, current.prefix_len)
                && direct_route(&current.name, current.ip, current.prefix_len)
        })
    }

    pub(super) fn advertise(lan: &Lan, name: &str, port: u16, fingerprint: &str) -> io::Result<()> {
        if port == 0 || !valid_field(name, MAX_NAME) || !valid_field(fingerprint, MAX_FINGERPRINT) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid discovery data",
            ));
        }
        if !interfaces().into_iter().any(|current| current == *lan) {
            return Err(io::Error::new(
                io::ErrorKind::NotConnected,
                "LAN route changed",
            ));
        }
        let socket = UdpSocket::bind(SocketAddrV4::new(lan.ip, 0))?;
        socket2::SockRef::from(&socket).bind_device(Some(lan.name.as_bytes()))?;
        socket.set_ttl(1)?;
        socket.set_broadcast(true)?;
        socket.set_multicast_loop_v4(false)?;
        socket.set_multicast_ttl_v4(1)?;
        set_multicast_interface(&socket, lan.ip)?;
        let packet = format!("{MAGIC}\t{port}\t{name}\t{fingerprint}");
        if packet.len() > MAX_PACKET {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "discovery packet too large",
            ));
        }
        let multicast = socket.send_to(
            packet.as_bytes(),
            SocketAddrV4::new(DISCOVERY_GROUP, DISCOVERY_PORT),
        );
        // Some access points suppress multicast. Never send to a routed subnet.
        socket
            .send_to(
                packet.as_bytes(),
                SocketAddrV4::new(lan.broadcast, DISCOVERY_PORT),
            )
            .or(multicast)?;
        Ok(())
    }

    pub(super) fn discover(timeout: Duration) -> Vec<Peer> {
        let timeout = timeout.min(Duration::from_secs(60));
        if timeout.is_zero() {
            return Vec::new();
        }
        let Ok(socket) = UdpSocket::bind(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, DISCOVERY_PORT))
        else {
            return Vec::new();
        };
        let _ = socket.set_read_timeout(Some(Duration::from_millis(100)));
        if enable_packet_info(&socket).is_err() {
            return Vec::new();
        }
        let mut joined = HashMap::new();
        for lan in interfaces() {
            if joined.get(&lan.ifindex) != Some(&lan.ip) {
                joined.insert(lan.ifindex, lan.ip);
                let _ = socket.join_multicast_v4(&DISCOVERY_GROUP, &lan.ip);
            }
        }
        let deadline = std::time::Instant::now() + timeout;
        let mut next_recheck = std::time::Instant::now();
        let mut peers = Vec::new();
        while std::time::Instant::now() < deadline {
            let now = std::time::Instant::now();
            if now >= next_recheck {
                // The next packet is checked against a fresh interface list,
                // so a removed route cannot leave a stale peer usable.
                for lan in interfaces() {
                    if joined.get(&lan.ifindex) != Some(&lan.ip) {
                        joined.insert(lan.ifindex, lan.ip);
                        let _ = socket.join_multicast_v4(&DISCOVERY_GROUP, &lan.ip);
                    }
                }
                next_recheck = now + Duration::from_secs(1);
            }
            let mut packet = [0u8; MAX_PACKET];
            let Ok((size, source, ifindex)) = recv_datagram(&socket, &mut packet) else {
                continue;
            };
            let Some(ifindex) = ifindex else {
                continue;
            };
            if peers.len() >= 64 {
                break;
            }
            let source_ip = *source.ip();
            let current = interfaces()
                .into_iter()
                .find(|lan| lan.ifindex == ifindex && lan.permits_without_refresh(source_ip));
            let Some(lan) = current else {
                continue;
            };
            let Some((port, name, fingerprint)) = parse_packet(&packet[..size]) else {
                continue;
            };
            let peer = Peer {
                lan,
                addr: SocketAddrV4::new(source_ip, port),
                name,
                fingerprint,
            };
            if !peers
                .iter()
                .any(|old: &Peer| old.addr == peer.addr && old.fingerprint == peer.fingerprint)
            {
                peers.push(peer);
            }
        }
        peers
    }

    impl Lan {
        pub(super) fn permits_without_refresh(&self, peer: Ipv4Addr) -> bool {
            valid_peer(peer)
                && peer != self.ip
                && peer != self.broadcast
                && u32::from(peer) != network(self.ip, self.prefix_len)
                && same_subnet(self.ip, peer, self.prefix_len)
        }
    }

    fn parse_packet(packet: &[u8]) -> Option<(u16, String, String)> {
        let text = std::str::from_utf8(packet).ok()?;
        let mut fields = text.split('\t');
        if fields.next()? != MAGIC {
            return None;
        }
        let port = fields
            .next()?
            .parse::<u16>()
            .ok()
            .filter(|port| *port == super::SESSION_PORT)?;
        let name = fields.next()?.to_owned();
        let fingerprint = fields.next()?.to_owned();
        if fields.next().is_some()
            || !valid_field(&name, MAX_NAME)
            || fingerprint.len() != 64
            || !fingerprint.bytes().all(|c| c.is_ascii_hexdigit())
        {
            return None;
        }
        Some((port, name, fingerprint))
    }

    fn valid_field(value: &str, max: usize) -> bool {
        !value.is_empty()
            && value.len() <= max
            && value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    }

    fn valid_peer(ip: Ipv4Addr) -> bool {
        ip.octets()[0] != 0 && !ip.is_loopback() && ip.octets()[0] < 224
    }

    fn rejected_name(name: &str) -> bool {
        [
            "lo",
            "docker",
            "br-",
            "veth",
            "virbr",
            "tun",
            "tap",
            "wg",
            "zt",
            "tailscale",
            "flannel",
            "cni",
            "podman",
            "vmnet",
            "utun",
        ]
        .iter()
        .any(|prefix| name == *prefix || name.starts_with(prefix))
    }

    fn from_network(value: u32) -> Ipv4Addr {
        Ipv4Addr::from(value.to_be())
    }

    fn prefix(mask: Ipv4Addr) -> Option<u8> {
        let value = u32::from_be_bytes(mask.octets());
        let count = value.leading_ones() as u8;
        (value
            == if count == 0 {
                0
            } else {
                u32::MAX << (32 - count)
            })
        .then_some(count)
    }

    fn mask_u32(prefix: u8) -> u32 {
        if prefix == 0 {
            0
        } else {
            u32::MAX << (32 - prefix)
        }
    }

    fn network(ip: Ipv4Addr, prefix: u8) -> u32 {
        u32::from_be_bytes(ip.octets()) & mask_u32(prefix)
    }

    fn same_subnet(left: Ipv4Addr, right: Ipv4Addr, prefix: u8) -> bool {
        network(left, prefix) == network(right, prefix)
    }

    fn direct_route(name: &str, ip: Ipv4Addr, prefix: u8) -> bool {
        let Ok(route) = std::fs::read_to_string("/proc/net/route") else {
            return false;
        };
        let wanted = network(ip, prefix);
        let wanted_mask = mask_u32(prefix);
        route.lines().skip(1).any(|line| {
            let fields: Vec<_> = line.split_whitespace().collect();
            if fields.len() < 8 || fields[0] != name {
                return false;
            }
            let Ok(destination) = u32::from_str_radix(fields[1], 16) else {
                return false;
            };
            let Ok(gateway) = u32::from_str_radix(fields[2], 16) else {
                return false;
            };
            let Ok(mask) = u32::from_str_radix(fields[7], 16) else {
                return false;
            };
            gateway == 0 && u32::from_be(destination) == wanted && u32::from_be(mask) == wanted_mask
        })
    }

    fn set_multicast_interface(socket: &UdpSocket, ip: Ipv4Addr) -> io::Result<()> {
        let raw = u32::from_be_bytes(ip.octets()).to_be();
        // SAFETY: IP_MULTICAST_IF expects an in_addr and the socket remains
        // owned by the caller for the duration of this call.
        let result = unsafe {
            libc::setsockopt(
                socket.as_raw_fd(),
                libc::IPPROTO_IP,
                libc::IP_MULTICAST_IF,
                &raw as *const u32 as *const libc::c_void,
                size_of::<u32>() as libc::socklen_t,
            )
        };
        (result == 0)
            .then_some(())
            .ok_or_else(io::Error::last_os_error)
    }

    fn enable_packet_info(socket: &UdpSocket) -> io::Result<()> {
        let enabled: libc::c_int = 1;
        // SAFETY: IP_PKTINFO is a boolean integer socket option and the fd is
        // owned by `socket` for this call.
        let result = unsafe {
            libc::setsockopt(
                socket.as_raw_fd(),
                libc::IPPROTO_IP,
                libc::IP_PKTINFO,
                &enabled as *const libc::c_int as *const libc::c_void,
                size_of::<libc::c_int>() as libc::socklen_t,
            )
        };
        (result == 0)
            .then_some(())
            .ok_or_else(io::Error::last_os_error)
    }

    fn recv_datagram(
        socket: &UdpSocket,
        packet: &mut [u8],
    ) -> io::Result<(usize, SocketAddrV4, Option<u32>)> {
        // SAFETY: all structures are zeroed POD values and pointers remain
        // valid for the synchronous recvmsg call.
        unsafe {
            let mut storage: libc::sockaddr_storage = zeroed();
            let mut iov = libc::iovec {
                iov_base: packet.as_mut_ptr().cast(),
                iov_len: packet.len(),
            };
            let mut control = [0usize; 32];
            let mut message: libc::msghdr = zeroed();
            message.msg_name = ptr::addr_of_mut!(storage).cast();
            message.msg_namelen = size_of::<libc::sockaddr_storage>() as libc::socklen_t;
            message.msg_iov = &mut iov;
            message.msg_iovlen = 1;
            message.msg_control = control.as_mut_ptr().cast();
            message.msg_controllen = size_of::<[usize; 32]>();
            let size = libc::recvmsg(socket.as_raw_fd(), &mut message, 0);
            if size < 0 {
                return Err(io::Error::last_os_error());
            }
            let address = &*ptr::addr_of!(storage).cast::<libc::sockaddr_in>();
            if address.sin_family as i32 != libc::AF_INET {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "non-IPv4 peer"));
            }
            let source = SocketAddrV4::new(
                from_network(address.sin_addr.s_addr),
                u16::from_be(address.sin_port),
            );
            let mut ifindex = None;
            let mut header = libc::CMSG_FIRSTHDR(&message);
            while !header.is_null() {
                if (*header).cmsg_level == libc::IPPROTO_IP
                    && (*header).cmsg_type == libc::IP_PKTINFO
                {
                    let info = libc::CMSG_DATA(header).cast::<libc::in_pktinfo>();
                    if !info.is_null() {
                        ifindex = Some((*info).ipi_ifindex as u32);
                    }
                    break;
                }
                header = libc::CMSG_NXTHDR(&message, header);
            }
            Ok((size as usize, source, ifindex))
        }
    }
}

pub const SESSION_PORT: u16 = 39742;
pub fn interfaces() -> Vec<Lan> {
    linux::interfaces()
}
impl Lan {
    pub fn permits(&self, peer: Ipv4Addr) -> bool {
        linux::permits(self, peer)
    }
    pub fn advertise(&self, name: &str, port: u16, fingerprint: &str) -> io::Result<()> {
        linux::advertise(self, name, port, fingerprint)
    }
}
pub fn discover(timeout: Duration) -> Vec<Peer> {
    linux::discover(timeout)
}
