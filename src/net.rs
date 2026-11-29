//! Cliente de rede do WO Mic: handshake TCP, keepalive e recepcao do audio por UDP.
//! Especificacao em `docs/protocolo-womic.md`.

use std::io::{Read, Write};
use std::net::{IpAddr, Shutdown, SocketAddr, TcpStream, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use ringbuf::HeapProd;
use ringbuf::traits::{Observer, Producer};

use crate::audio::{self, SOURCE_RATE};
use crate::protocol;

const MSG_HELLO: u8 = 0x65;
const MSG_MEDIA: u8 = 0x66;
const MSG_START: u8 = 0x67;
const MSG_KEEPALIVE: u8 = 0x69;
/// Payload do hello copiado do cliente oficial (parece a versao 4.6.4).
const HELLO_PAYLOAD: [u8; 6] = [0x04, 0x06, 0x04, 0x00, 0x00, 0x00];

const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const REPLY_TIMEOUT: Duration = Duration::from_secs(3);
const KEEPALIVE_EVERY: Duration = Duration::from_millis(500);
/// Sem audio por este tempo = conexao perdida.
const AUDIO_TIMEOUT: Duration = Duration::from_secs(3);
const RECONNECT_DELAY: Duration = Duration::from_secs(2);
const STATS_EVERY: Duration = Duration::from_secs(5);
/// Lacunas maiores que isso nao sao "inventadas" pelo Opus; so ressincroniza.
const MAX_CONCEALED: u16 = 5;
const BLOCK: usize = 960; // 20 ms

pub struct Settings {
    pub phone: IpAddr,
    pub control_port: u16,
    pub udp_port: u16,
    /// Acima disso o audio atrasado e descartado pra latencia nao crescer.
    pub max_buffer_ms: u32,
    pub gain_db: f32,
}

/// O que o cliente reporta para a interface (terminal ou bandeja).
#[derive(Debug, Clone)]
pub enum Event {
    Log(String),
    Connecting,
    Connected,
    Disconnected(String),
}

/// Conecta e reconecta ate `stop` virar `true`. Ao parar, fecha a conexao com o iPhone.
pub fn run(
    s: &Settings,
    out: &audio::Output,
    prod: &mut HeapProd<f32>,
    stop: &AtomicBool,
    emit: &dyn Fn(Event),
) -> Result<()> {
    let udp = UdpSocket::bind(("0.0.0.0", s.udp_port)).with_context(|| {
        format!("falha ao abrir a porta UDP {} (o cliente oficial do WO Mic ou outro mic esta aberto?)", s.udp_port)
    })?;
    udp.set_read_timeout(Some(Duration::from_millis(200)))?;

    while !stop.load(Ordering::Relaxed) {
        emit(Event::Connecting);
        let reason = match session(s, &udp, out, prod, stop, emit) {
            Ok(()) if stop.load(Ordering::Relaxed) => break,
            Ok(()) => "conexao encerrada pelo iPhone".to_string(),
            Err(e) => format!("{e:#}"),
        };
        emit(Event::Disconnected(reason.clone()));
        emit(Event::Log(format!("Conexao perdida: {reason}. Tentando de novo em {} s...", RECONNECT_DELAY.as_secs())));
        sleep_unless_stopped(RECONNECT_DELAY, stop);
    }
    emit(Event::Log("Encerrado.".into()));
    Ok(())
}

fn sleep_unless_stopped(total: Duration, stop: &AtomicBool) {
    let until = Instant::now() + total;
    while Instant::now() < until && !stop.load(Ordering::Relaxed) {
        thread::sleep(Duration::from_millis(50));
    }
}

fn session(
    s: &Settings,
    udp: &UdpSocket,
    out: &audio::Output,
    prod: &mut HeapProd<f32>,
    stop: &AtomicBool,
    emit: &dyn Fn(Event),
) -> Result<()> {
    let addr = SocketAddr::new(s.phone, s.control_port);
    emit(Event::Log(format!("Conectando em {addr}...")));
    let mut tcp = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT)
        .with_context(|| format!("sem resposta em {addr} (o app esta em Start no iPhone?)"))?;
    tcp.set_nodelay(true)?;
    tcp.set_read_timeout(Some(REPLY_TIMEOUT))?;

    let reply = request(&mut tcp, MSG_HELLO, &HELLO_PAYLOAD)?;
    emit(Event::Log(format!("  hello ok (resposta {reply:02x?})")));

    let mut media = vec![0x02, 0x02];
    media.extend_from_slice(&(s.udp_port as u32).to_be_bytes());
    expect_ok(MSG_MEDIA, &request(&mut tcp, MSG_MEDIA, &media)?)?;

    drain(udp);
    expect_ok(MSG_START, &request(&mut tcp, MSG_START, &[])?)?;
    emit(Event::Log(format!("Conectado (audio na porta UDP {}).", s.udp_port)));
    emit(Event::Connected);

    // Daqui em diante o iPhone nao responde mais nada no TCP; a leitura so detecta o fechamento.
    tcp.set_read_timeout(None)?;
    let alive = Arc::new(AtomicBool::new(true));
    let keepalive = spawn_keepalive(tcp.try_clone()?, alive.clone());
    let watcher = spawn_close_watcher(tcp.try_clone()?, alive.clone());

    let result = receive(s, udp, out, prod, &alive, stop, emit);

    alive.store(false, Ordering::Relaxed);
    let _ = tcp.shutdown(Shutdown::Both); // envia FIN, como o cliente oficial
    let _ = keepalive.join();
    let _ = watcher.join();
    result
}

/// Envia `[tipo][tamanho u32 BE][payload]` e le a resposta do mesmo tipo.
fn request(tcp: &mut TcpStream, kind: u8, payload: &[u8]) -> Result<Vec<u8>> {
    let mut msg = Vec::with_capacity(5 + payload.len());
    msg.push(kind);
    msg.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    msg.extend_from_slice(payload);
    tcp.write_all(&msg)?;

    let mut head = [0u8; 5];
    tcp.read_exact(&mut head)
        .with_context(|| format!("sem resposta para a mensagem {kind:#04x}"))?;
    let len = u32::from_be_bytes([head[1], head[2], head[3], head[4]]) as usize;
    if head[0] != kind || len > 1024 {
        bail!("resposta inesperada para {kind:#04x}: tipo {:#04x}, tamanho {len}", head[0]);
    }
    let mut body = vec![0u8; len];
    tcp.read_exact(&mut body)?;
    Ok(body)
}

fn expect_ok(kind: u8, reply: &[u8]) -> Result<()> {
    if reply != [0x00] {
        bail!("iPhone recusou a mensagem {kind:#04x}: {reply:02x?}");
    }
    Ok(())
}

fn spawn_keepalive(mut tcp: TcpStream, alive: Arc<AtomicBool>) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let msg = [MSG_KEEPALIVE, 0, 0, 0, 0];
        while alive.load(Ordering::Relaxed) {
            if tcp.write_all(&msg).is_err() {
                alive.store(false, Ordering::Relaxed);
                break;
            }
            thread::sleep(KEEPALIVE_EVERY);
        }
    })
}

fn spawn_close_watcher(mut tcp: TcpStream, alive: Arc<AtomicBool>) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let mut buf = [0u8; 256];
        // Termina quando o iPhone fecha (0 bytes), da erro, ou quando fazemos shutdown.
        while let Ok(n) = tcp.read(&mut buf) {
            if n == 0 {
                break;
            }
        }
        alive.store(false, Ordering::Relaxed);
    })
}

/// Descarta datagramas antigos que tenham ficado na fila do socket.
fn drain(udp: &UdpSocket) {
    let mut buf = [0u8; 2048];
    let _ = udp.set_nonblocking(true);
    while udp.recv_from(&mut buf).is_ok() {}
    let _ = udp.set_nonblocking(false);
}

#[derive(Default)]
struct Counters {
    packets: u64,
    concealed: u64,
    late: u64,
    dropped_for_latency: u64,
}

fn receive(
    s: &Settings,
    udp: &UdpSocket,
    out: &audio::Output,
    prod: &mut HeapProd<f32>,
    alive: &AtomicBool,
    stop: &AtomicBool,
    emit: &dyn Fn(Event),
) -> Result<()> {
    let mut decoder = opus::Decoder::new(SOURCE_RATE, opus::Channels::Mono)?;
    let mut clip = opus::SoftClip::new(opus::Channels::Mono);
    let gain = 10f32.powf(s.gain_db / 20.0);
    let max_buffer = (SOURCE_RATE * s.max_buffer_ms / 1000) as usize;
    let mut buf = [0u8; 2048];
    let mut pcm = vec![0f32; BLOCK * 6]; // ate 120 ms por pacote
    let mut last_seq: Option<u16> = None;
    let mut last_packet = Instant::now();
    let mut c = Counters::default();
    let mut last_stats = Instant::now();
    let underruns_at_start = out.stats.underruns.load(Ordering::Relaxed);

    let mut deliver = |pcm: &mut [f32], c: &mut Counters| {
        if gain != 1.0 {
            pcm.iter_mut().for_each(|x| *x *= gain);
            clip.apply(pcm); // evita distorcao dura quando o ganho estoura 1.0
        }
        // O relogio do iPhone pode andar um pouco mais rapido que o do PC.
        if prod.occupied_len() + pcm.len() > max_buffer {
            c.dropped_for_latency += 1;
        } else {
            prod.push_slice(pcm);
        }
    };

    while alive.load(Ordering::Relaxed) && !stop.load(Ordering::Relaxed) {
        if last_packet.elapsed() > AUDIO_TIMEOUT {
            bail!("nenhum audio ha {} s", AUDIO_TIMEOUT.as_secs());
        }
        if last_stats.elapsed() >= STATS_EVERY {
            let underruns = out.stats.underruns.load(Ordering::Relaxed) - underruns_at_start;
            emit(Event::Log(format!(
                "  pacotes {:6} | perdidos {:3} | atrasados {:3} | descartados {:3} | underruns {:3}",
                c.packets, c.concealed, c.late, c.dropped_for_latency, underruns
            )));
            last_stats = Instant::now();
        }

        let (n, from) = match udp.recv_from(&mut buf) {
            Ok(r) => r,
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => continue,
            Err(e) => return Err(e.into()),
        };
        if from.ip() != s.phone {
            continue;
        }
        let Some(pkt) = protocol::parse_audio(&buf[..n]) else { continue };
        last_packet = Instant::now();

        if let Some(prev) = last_seq {
            let gap = pkt.seq.wrapping_sub(prev);
            if gap == 0 || gap > 0x8000 {
                c.late += 1; // repetido ou chegou depois do seguinte: ja passou da hora
                continue;
            }
            if gap > 1 && gap - 1 <= MAX_CONCEALED {
                for _ in 1..gap {
                    let samples = decoder.decode_float(&[], &mut pcm, false)?;
                    deliver(&mut pcm[..samples], &mut c);
                    c.concealed += 1;
                }
            }
        }
        last_seq = Some(pkt.seq);
        c.packets += 1;

        let samples = decoder.decode_float(pkt.opus, &mut pcm, false)?;
        deliver(&mut pcm[..samples], &mut c);
    }
    Ok(())
}
