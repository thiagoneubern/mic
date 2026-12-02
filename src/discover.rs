//! Procura o celular com o WO Mic na rede local.
//!
//! O app nao se anuncia na rede (sem Bonjour/broadcast; conferido por captura em 29/11/2026),
//! entao testamos a porta de controle em cada endereco da sub-rede do PC e so aceitamos quem
//! responde ao "hello" exatamente como o WO Mic. A conferencia evita confundir com outros
//! servicos na mesma porta (ex.: 8125 e a porta padrao do StatsD).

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

/// IPv4 do PC na rede local (a interface da rota padrao).
///
/// `connect` num socket UDP so escolhe a rota; nenhum pacote e enviado. O endereco usado e
/// de documentacao (RFC 5737), nao pertence a ninguem.
pub fn local_ipv4() -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind(("0.0.0.0", 0)).ok()?;
    socket.connect(("192.0.2.1", 9)).ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(ip) if !ip.is_loopback() && !ip.is_unspecified() => Some(ip),
        _ => None,
    }
}

/// No maximo quantas redes /24 vasculhar (cada uma tem 254 enderecos).
const MAX_NETWORKS: usize = 4;

/// IPv4 privados do PC em placas ativas, uma por rede /24.
///
/// Com VPN ligado, a rota padrao (ver [`local_ipv4`]) passa pelo tunel e aponta para a rede
/// errada; por isso olhamos todas as placas. Placas ponto a ponto (tipicas de VPN) vao por
/// ultimo, a rede da rota padrao vai primeiro se for de uma placa comum.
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
        // Mantem a placa da rota padrao na frente (o sort e estavel).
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

/// Enderecos a testar em varias redes: `preferred` primeiro, depois a rede dele (se for uma das
/// do PC) e as demais. Os proprios IPs do PC ficam de fora.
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

/// Enderecos a testar: `preferred` primeiro, depois os demais da mesma rede /24 do PC.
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

/// Verdadeiro se quem responde em `addr` fala o protocolo do WO Mic.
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

/// Procura celulares com o WO Mic na rede do PC. Leva cerca de 1 a 3 segundos.
/// Devolve os IPs encontrados, com `preferred` primeiro se ele responder.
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
    found.sort_by_key(|(i, _)| *i); // mantem `preferred` na frente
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
        assert_eq!(list.len(), 253); // 1..=254 sem o proprio PC
        assert!(!list.contains(&local));
        assert_eq!(list.iter().filter(|ip| **ip == preferred).count(), 1);
    }

    #[test]
    fn searches_every_network_with_the_preferred_one_first() {
        // PC com a rede de casa e um VPN (10.2.0.x).
        let home = Ipv4Addr::new(192, 168, 0, 137);
        let vpn = Ipv4Addr::new(10, 2, 0, 2);
        let phone = Ipv4Addr::new(192, 168, 0, 246);
        let list = candidates_in(&[vpn, home], Some(phone));
        assert_eq!(list[0], phone);
        // Depois do celular, a rede dele (de casa) vem antes da rede do VPN.
        let first_vpn = list.iter().position(|ip| ip.octets()[0] == 10).unwrap();
        let last_home = list.iter().rposition(|ip| ip.octets()[0] == 192).unwrap();
        assert!(last_home < first_vpn);
        // Celular + resto da rede de casa (253 menos o celular) + rede do VPN, sem repetir.
        assert_eq!(list.len(), 1 + 252 + 253);
        assert!(!list.contains(&home) && !list.contains(&vpn));
    }

    #[test]
    fn this_pc_has_at_least_one_local_network() {
        // Em qualquer PC conectado deve aparecer ao menos uma rede privada.
        let nets = local_networks();
        assert!(nets.len() <= MAX_NETWORKS);
        for ip in &nets {
            assert!(ip.is_private(), "{ip} nao e privado");
        }
    }

    /// Servidor falso na maquina local que responde como o WO Mic (ou nao).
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
        // Resposta real do iPhone ao hello: tipo 0x65, tamanho 2, "00 04".
        assert!(is_womic(fake_server(&[0x65, 0, 0, 0, 2, 0x00, 0x04])));
    }

    #[test]
    fn rejects_other_services() {
        assert!(!is_womic(fake_server(b"HTTP/1.1 400 Bad Request\r\n")));
        // Porta fechada.
        let closed = TcpListener::bind(("127.0.0.1", 0)).unwrap().local_addr().unwrap();
        assert!(!is_womic(closed));
    }
}
