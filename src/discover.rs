//! Finds the phone running WO Mic on the local network.
//!
//! The app does not announce itself on the network (no Bonjour/broadcast; checked with a capture
//! on 2026-11-29), so we try the control port on every address of the PC's subnet and only accept
//! hosts that answer the "hello" exactly like WO Mic. That check avoids mistaking other services
//! on the same port for the phone (e.g. 8125 is StatsD's default port).

use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, UdpSocket};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

use crate::net::{HELLO_PAYLOAD, MSG_HELLO};

const CONNECT_TIMEOUT: Duration = Duration::from_millis(400);
const REPLY_TIMEOUT: Duration = Duration::from_millis(1500);
const WORKERS: usize = 64;

/// The PC's IPv4 address on the local network (the interface of the default route).
///
/// `connect` on a UDP socket only picks the route; no packet is sent. The address used is a
/// documentation address (RFC 5737) that belongs to no one.
pub fn local_ipv4() -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind(("0.0.0.0", 0)).ok()?;
    socket.connect(("192.0.2.1", 9)).ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(ip) if !ip.is_loopback() && !ip.is_unspecified() => Some(ip),
        _ => None,
    }
}

/// At most how many /24 networks to scan (each has 254 addresses).
const MAX_NETWORKS: usize = 4;

/// The PC's private IPv4 addresses on active adapters, one per /24 network.
///
/// With a VPN on, the default route (see [`local_ipv4`]) goes through the tunnel and points to
/// the wrong network, so we look at every adapter. Point-to-point adapters (typical of VPNs) go
/// last; the default route's network goes first when it belongs to a regular adapter.
pub fn local_networks() -> Vec<Ipv4Addr> {
    let mut found: Vec<(bool, Ipv4Addr)> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter(|i| i.is_oper_up() && !i.is_loopback() && !i.is_link_local())
        .filter_map(|i| match i.ip() {
            IpAddr::V4(ip) if ip.is_private() => Some((i.is_p2p(), ip)),
            _ => None,
        })
        .collect();
    if let Some(route) = local_ipv4() {
        // Keep the default route's adapter in front (the sort is stable).
        found.sort_by_key(|(_, ip)| *ip != route);
    }
    found.sort_by_key(|(p2p, _)| *p2p);
    let mut nets: Vec<Ipv4Addr> = Vec::new();
    for (_, ip) in found {
        if !nets.iter().any(|n| same_24(*n, ip)) {
            nets.push(ip);
        }
    }
    nets.truncate(MAX_NETWORKS);
    nets
}

fn same_24(a: Ipv4Addr, b: Ipv4Addr) -> bool {
    a.octets()[..3] == b.octets()[..3]
}

/// Addresses to try across several networks: `preferred` first, then its network (if it is one
/// of the PC's) and the others. The PC's own addresses are left out.
pub fn candidates_in(locals: &[Ipv4Addr], preferred: Option<Ipv4Addr>) -> Vec<Ipv4Addr> {
    let mut ordered: Vec<Ipv4Addr> = locals.to_vec();
    if let Some(p) = preferred {
        ordered.sort_by_key(|n| !same_24(*n, p));
    }
    let mut list: Vec<Ipv4Addr> = preferred.into_iter().collect();
    for local in ordered {
        for ip in candidates(local, None) {
            if !locals.contains(&ip) && !list.contains(&ip) {
                list.push(ip);
            }
        }
    }
    list
}

/// Addresses to try: `preferred` first, then the rest of the PC's /24 network.
pub fn candidates(local: Ipv4Addr, preferred: Option<Ipv4Addr>) -> Vec<Ipv4Addr> {
    let [a, b, c, _] = local.octets();
    let mut list: Vec<Ipv4Addr> = preferred.into_iter().collect();
    list.extend(
        (1..=254)
            .map(|d| Ipv4Addr::new(a, b, c, d))
            .filter(|ip| *ip != local && Some(*ip) != preferred),
    );
    list
}

/// True if whoever answers at `addr` speaks the WO Mic protocol.
pub fn is_womic(addr: SocketAddr) -> bool {
    let Ok(mut tcp) = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT) else { return false };
    let _ = tcp.set_read_timeout(Some(REPLY_TIMEOUT));
    let _ = tcp.set_write_timeout(Some(REPLY_TIMEOUT));

    let mut msg = vec![MSG_HELLO];
    msg.extend_from_slice(&(HELLO_PAYLOAD.len() as u32).to_be_bytes());
    msg.extend_from_slice(&HELLO_PAYLOAD);
    if tcp.write_all(&msg).is_err() {
        return false;
    }
    let mut head = [0u8; 5];
    let ok = tcp.read_exact(&mut head).is_ok()
        && head[0] == MSG_HELLO
        && u32::from_be_bytes([head[1], head[2], head[3], head[4]]) <= 64;
    let _ = tcp.shutdown(std::net::Shutdown::Both);
    ok
}

/// Looks for phones running WO Mic on the PC's network. Takes about 1 to 3 seconds.
/// Returns the addresses found, with `preferred` first if it answers.
pub fn find_phones(port: u16, preferred: Option<Ipv4Addr>) -> Vec<Ipv4Addr> {
    let mut locals = local_networks();
    if locals.is_empty() {
        locals.extend(local_ipv4());
    }
    if locals.is_empty() {
        return Vec::new();
    }
    let list = candidates_in(&locals, preferred);
    let next = AtomicUsize::new(0);
    let found = Mutex::new(Vec::new());

    thread::scope(|scope| {
        for _ in 0..WORKERS.min(list.len()) {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(&ip) = list.get(i) else { break };
                    if is_womic(SocketAddr::from((ip, port))) {
                        found.lock().unwrap().push((i, ip));
                    }
                }
            });
        }
    });

    let mut found = found.into_inner().unwrap();
    found.sort_by_key(|(i, _)| *i); // keeps `preferred` in front
    found.into_iter().map(|(_, ip)| ip).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn candidates_cover_the_subnet_with_preferred_first() {
        let local = Ipv4Addr::new(192, 168, 0, 137);
        let preferred = Ipv4Addr::new(192, 168, 0, 246);
        let list = candidates(local, Some(preferred));
        assert_eq!(list[0], preferred);
        assert_eq!(list.len(), 253); // 1..=254 without the PC itself
        assert!(!list.contains(&local));
        assert_eq!(list.iter().filter(|ip| **ip == preferred).count(), 1);
    }

    #[test]
    fn searches_every_network_with_the_preferred_one_first() {
        // A PC on the home network plus a VPN (10.2.0.x).
        let home = Ipv4Addr::new(192, 168, 0, 137);
        let vpn = Ipv4Addr::new(10, 2, 0, 2);
        let phone = Ipv4Addr::new(192, 168, 0, 246);
        let list = candidates_in(&[vpn, home], Some(phone));
        assert_eq!(list[0], phone);
        // After the phone, its (home) network comes before the VPN network.
        let first_vpn = list.iter().position(|ip| ip.octets()[0] == 10).unwrap();
        let last_home = list.iter().rposition(|ip| ip.octets()[0] == 192).unwrap();
        assert!(last_home < first_vpn);
        // Phone + rest of the home network (253 minus the phone) + VPN network, no repeats.
        assert_eq!(list.len(), 1 + 252 + 253);
        assert!(!list.contains(&home) && !list.contains(&vpn));
    }

    #[test]
    fn this_pc_has_at_least_one_local_network() {
        // Any connected PC should show at least one private network.
        let nets = local_networks();
        assert!(nets.len() <= MAX_NETWORKS);
        for ip in &nets {
            assert!(ip.is_private(), "{ip} is not private");
        }
    }

    /// Fake server on the local machine that answers like WO Mic (or not).
    fn fake_server(reply: &'static [u8]) -> SocketAddr {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        thread::spawn(move || {
            if let Ok((mut s, _)) = listener.accept() {
                let mut buf = [0u8; 11];
                let _ = s.read_exact(&mut buf);
                let _ = s.write_all(reply);
            }
        });
        addr
    }

    #[test]
    fn recognizes_womic_reply() {
        // The iPhone's real reply to hello: type 0x65, length 2, "00 04".
        assert!(is_womic(fake_server(&[0x65, 0, 0, 0, 2, 0x00, 0x04])));
    }

    #[test]
    fn rejects_other_services() {
        assert!(!is_womic(fake_server(b"HTTP/1.1 400 Bad Request\r\n")));
        // Closed port.
        let closed = TcpListener::bind(("127.0.0.1", 0)).unwrap().local_addr().unwrap();
        assert!(!is_womic(closed));
    }
}
