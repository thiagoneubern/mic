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
    let Some(local) = local_ipv4() else { return Vec::new() };
    let list = candidates(local, preferred);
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
