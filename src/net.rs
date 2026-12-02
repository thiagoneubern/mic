//! WO Mic network client: TCP handshake, keepalive and audio reception over UDP.
//! Specification in `docs/womic-protocol.md`.

use std::io::{Read, Write};
use std::net::{IpAddr, Shutdown, SocketAddr, TcpStream, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use ringbuf::HeapProd;
use ringbuf::traits::{Observer, Producer, Split};

use crate::audio::{self, SOURCE_RATE};
use crate::dsp;
use crate::i18n::{pick, t};
use crate::protocol;

pub(crate) const MSG_HELLO: u8 = 0x65;
const MSG_MEDIA: u8 = 0x66;
const MSG_START: u8 = 0x67;
const MSG_KEEPALIVE: u8 = 0x69;
/// Hello payload copied from the official client (looks like version 4.6.4).
pub(crate) const HELLO_PAYLOAD: [u8; 6] = [0x04, 0x06, 0x04, 0x00, 0x00, 0x00];

const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const REPLY_TIMEOUT: Duration = Duration::from_secs(3);
const KEEPALIVE_EVERY: Duration = Duration::from_millis(500);
/// No audio for this long = connection lost.
const AUDIO_TIMEOUT: Duration = Duration::from_secs(3);
const RECONNECT_DELAY: Duration = Duration::from_secs(2);
const STATS_EVERY: Duration = Duration::from_secs(5);
/// Gaps larger than this are not "invented" by Opus; we just resync.
const MAX_CONCEALED: u16 = 5;
const BLOCK: usize = 960; // 20 ms

pub struct Settings {
    pub phone: IpAddr,
    pub control_port: u16,
    pub udp_port: u16,
    /// Above this, late audio is dropped so latency does not grow.
    pub max_buffer_ms: u32,
    pub controls: Arc<Controls>,
}

/// Values the interface changes or reads while audio is running.
#[derive(Default)]
pub struct Controls {
    gain_db: AtomicU32,
    monitor: AtomicBool,
    enhance: AtomicBool,
    noise_reduction: AtomicU8,
    level_rms: AtomicU32,
}

impl Controls {
    pub fn new(gain_db: f32, monitor: bool) -> Self {
        let c = Self::default();
        c.set_gain_db(gain_db);
        c.set_monitor(monitor);
        c.set_noise_reduction(dsp::NoiseReduction::default());
        c
    }
    pub fn set_gain_db(&self, db: f32) {
        self.gain_db.store(db.to_bits(), Ordering::Relaxed);
    }
    pub fn gain_db(&self) -> f32 {
        f32::from_bits(self.gain_db.load(Ordering::Relaxed))
    }
    /// Also copy the audio to the speakers.
    pub fn set_monitor(&self, on: bool) {
        self.monitor.store(on, Ordering::Relaxed);
    }
    pub fn monitor(&self) -> bool {
        self.monitor.load(Ordering::Relaxed)
    }
    /// "Enhance voice": low-cut filter, noise reduction and leveler (see `dsp`).
    pub fn set_enhance(&self, on: bool) {
        self.enhance.store(on, Ordering::Relaxed);
    }
    pub fn enhance(&self) -> bool {
        self.enhance.load(Ordering::Relaxed)
    }
    pub fn set_noise_reduction(&self, level: dsp::NoiseReduction) {
        self.noise_reduction.store(level.index() as u8, Ordering::Relaxed);
    }
    pub fn noise_reduction(&self) -> dsp::NoiseReduction {
        dsp::NoiseReduction::from_index(self.noise_reduction.load(Ordering::Relaxed).into())
    }
    /// RMS level (0..1) of the last packet, with the gain already applied.
    pub fn level_rms(&self) -> f32 {
        f32::from_bits(self.level_rms.load(Ordering::Relaxed))
    }
    fn set_level_rms(&self, v: f32) {
        self.level_rms.store(v.to_bits(), Ordering::Relaxed);
    }
}

/// The audio output (e.g. CABLE Input) stopped working; the caller of `run` should reopen it.
#[derive(Debug)]
pub struct OutputFailed(pub String);

impl std::fmt::Display for OutputFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl OutputFailed {
    /// The output stream died (device removed, disabled or invalidated).
    pub fn stopped(reason: &str) -> Self {
        Self(pick(
            format!("the audio output stopped working ({reason})"),
            format!("a saída de áudio parou de funcionar ({reason})"),
        ))
    }
}

impl std::error::Error for OutputFailed {}

/// What the client reports to the interface (terminal or tray).
#[derive(Debug, Clone)]
pub enum Event {
    Log(String),
    Connecting,
    Connected,
    Disconnected(String),
}

/// An open audio output: the stream and the write side of its ring buffer.
pub struct OpenOutput {
    pub out: audio::Output,
    pub prod: HeapProd<f32>,
}

/// Opens the audio outputs only while connected.
///
/// An open audio stream keeps Windows from putting the PC to sleep ("An audio stream is in use"
/// in `powercfg /requests`). By opening them only while the phone is connected, the PC can sleep
/// while the app sits in the tray trying to reconnect.
pub trait AudioOpener {
    /// Checks, without opening the audio, that the virtual microphone exists. Called before each
    /// connection: without it there is no point connecting to the phone (avoids a
    /// connect/disconnect loop).
    fn check_mic(&mut self) -> Result<()> {
        Ok(())
    }
    /// Virtual microphone (e.g. CABLE Input). On error, return [`OutputFailed`].
    fn open_mic(&mut self) -> Result<OpenOutput>;
    /// Speakers for "Hear on speakers"; `None` if there are none.
    fn open_monitor(&mut self) -> Option<OpenOutput>;
}

/// [`AudioOpener`] for Windows devices: the virtual microphone by name (e.g. "CABLE Input") and
/// Windows' default output for "Hear on speakers".
pub struct DeviceOpener {
    output: String,
    mic_name: String,
}

impl DeviceOpener {
    pub fn new(output: &str) -> Self {
        Self { output: output.to_string(), mic_name: String::new() }
    }
}

impl DeviceOpener {
    fn find(&self) -> Result<cpal::Device> {
        let output = &self.output;
        audio::find_output_device(output).map_err(|_| {
            OutputFailed(pick(
                format!("output \"{output}\" not found. Is VB-CABLE installed and enabled?"),
                format!("saída \"{output}\" não encontrada. O VB-CABLE está instalado e ativado?"),
            ))
            .into()
        })
    }
}

impl AudioOpener for DeviceOpener {
    fn check_mic(&mut self) -> Result<()> {
        self.find().map(|_| ())
    }

    fn open_mic(&mut self) -> Result<OpenOutput> {
        let device = self.find()?;
        self.mic_name = audio::device_name(&device);
        let (prod, cons) = ringbuf::HeapRb::<f32>::new(SOURCE_RATE as usize).split(); // 1 s of headroom
        let out = audio::start(&device, cons, crate::PREFILL_MS)
            .map_err(|e| OutputFailed::stopped(&format!("{e:#}")))?;
        Ok(OpenOutput { out, prod })
    }

    fn open_monitor(&mut self) -> Option<OpenOutput> {
        // The default output, unless it is the cable itself (that would echo).
        let device = audio::default_output_device().filter(|d| audio::device_name(d) != self.mic_name)?;
        let (prod, cons) = ringbuf::HeapRb::<f32>::new(SOURCE_RATE as usize).split();
        let out = audio::start(&device, cons, crate::PREFILL_MS).ok()?;
        Some(OpenOutput { out, prod })
    }
}

/// Connects and reconnects until `stop` becomes `true`; when stopping, closes the connection to
/// the phone. If the audio output fails, returns [`OutputFailed`] so the caller can retry.
pub fn run(s: &Settings, opener: &mut dyn AudioOpener, stop: &AtomicBool, emit: &dyn Fn(Event)) -> Result<()> {
    let port = s.udp_port;
    let udp = UdpSocket::bind(("0.0.0.0", port)).with_context(|| {
        pick(
            format!("port {port} is already in use. Close the official WO Mic client or another copy of this program"),
            format!("a porta {port} já está em uso. Feche o WO Mic oficial ou outra cópia deste programa"),
        )
    })?;
    udp.set_read_timeout(Some(Duration::from_millis(200)))?;

    while !stop.load(Ordering::Relaxed) {
        opener.check_mic()?;
        emit(Event::Connecting);
        let (short, full) = match session(s, &udp, opener, stop, emit) {
            Ok(()) if stop.load(Ordering::Relaxed) => break,
            Ok(()) => (t("the phone closed the connection", "o celular encerrou a conexão").to_string(), String::new()),
            // Without an audio output there is no point reconnecting: return so it is reopened.
            Err(e) if e.is::<OutputFailed>() => return Err(e),
            Err(e) => (format!("{e}"), format!("{e:#}")),
        };
        s.controls.set_level_rms(0.0);
        emit(Event::Disconnected(short.clone()));
        let detail = if full.is_empty() { short } else { full };
        let secs = RECONNECT_DELAY.as_secs();
        emit(Event::Log(pick(
            format!("Connection lost: {detail}. Trying again in {secs} s..."),
            format!("Conexão perdida: {detail}. Tentando de novo em {secs} s..."),
        )));
        sleep_unless_stopped(RECONNECT_DELAY, stop);
    }
    s.controls.set_level_rms(0.0);
    emit(Event::Log(t("Stopped.", "Encerrado.").into()));
    Ok(())
}

pub fn sleep_unless_stopped(total: Duration, stop: &AtomicBool) {
    let until = Instant::now() + total;
    while Instant::now() < until && !stop.load(Ordering::Relaxed) {
        thread::sleep(Duration::from_millis(50));
    }
}

fn session(
    s: &Settings,
    udp: &UdpSocket,
    opener: &mut dyn AudioOpener,
    stop: &AtomicBool,
    emit: &dyn Fn(Event),
) -> Result<()> {
    let addr = SocketAddr::new(s.phone, s.control_port);
    emit(Event::Log(pick(format!("Connecting to {addr}..."), format!("Conectando em {addr}..."))));
    let mut tcp = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT).with_context(|| {
        pick(
            format!("the phone did not answer at {addr}. Is WO Mic started?"),
            format!("o celular não respondeu em {addr}. O WO Mic está em Start?"),
        )
    })?;
    tcp.set_nodelay(true)?;
    tcp.set_read_timeout(Some(REPLY_TIMEOUT))?;

    let reply = request(&mut tcp, MSG_HELLO, &HELLO_PAYLOAD)?;
    emit(Event::Log(format!("  hello ok ({reply:02x?})")));

    let mut media = vec![0x02, 0x02];
    media.extend_from_slice(&(s.udp_port as u32).to_be_bytes());
    expect_ok(MSG_MEDIA, &request(&mut tcp, MSG_MEDIA, &media)?)?;

    // The audio output only opens now that the phone has answered (see `AudioOpener`). The first
    // packet arrives ~250 ms after START, plenty of time for the stream to start.
    let mut mic = opener.open_mic()?;
    drain(udp);
    expect_ok(MSG_START, &request(&mut tcp, MSG_START, &[])?)?;
    let port = s.udp_port;
    emit(Event::Log(pick(
        format!("Connected (audio on UDP port {port})."),
        format!("Conectado (áudio na porta UDP {port})."),
    )));
    emit(Event::Connected);

    // From here on the phone sends nothing else over TCP; reading only detects the close.
    tcp.set_read_timeout(None)?;
    let alive = Arc::new(AtomicBool::new(true));
    let keepalive = spawn_keepalive(tcp.try_clone()?, alive.clone());
    let watcher = spawn_close_watcher(tcp.try_clone()?, alive.clone());

    let result = receive(s, udp, &mut mic, opener, &alive, stop, emit);
    drop(mic); // close the output: with no connection the PC can sleep

    alive.store(false, Ordering::Relaxed);
    let _ = tcp.shutdown(Shutdown::Both); // sends FIN, like the official client
    let _ = keepalive.join();
    let _ = watcher.join();
    result
}

/// Sends `[type][u32 BE length][payload]` and reads the reply of the same type.
fn request(tcp: &mut TcpStream, kind: u8, payload: &[u8]) -> Result<Vec<u8>> {
    let mut msg = Vec::with_capacity(5 + payload.len());
    msg.push(kind);
    msg.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    msg.extend_from_slice(payload);
    tcp.write_all(&msg)?;

    let mut head = [0u8; 5];
    tcp.read_exact(&mut head).with_context(|| {
        pick(format!("no reply to message {kind:#04x}"), format!("sem resposta para a mensagem {kind:#04x}"))
    })?;
    let len = u32::from_be_bytes([head[1], head[2], head[3], head[4]]) as usize;
    let got = head[0];
    if got != kind || len > 1024 {
        bail!(pick(
            format!("unexpected reply to {kind:#04x}: type {got:#04x}, length {len}"),
            format!("resposta inesperada para {kind:#04x}: tipo {got:#04x}, tamanho {len}"),
        ));
    }
    let mut body = vec![0u8; len];
    tcp.read_exact(&mut body)?;
    Ok(body)
}

fn expect_ok(kind: u8, reply: &[u8]) -> Result<()> {
    if reply != [0x00] {
        bail!(pick(
            format!("the phone refused message {kind:#04x}: {reply:02x?}"),
            format!("o celular recusou a mensagem {kind:#04x}: {reply:02x?}"),
        ));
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
        // Ends when the phone closes (0 bytes), on error, or when we shut down.
        while let Ok(n) = tcp.read(&mut buf) {
            if n == 0 {
                break;
            }
        }
        alive.store(false, Ordering::Relaxed);
    })
}

/// Drops old datagrams left in the socket queue.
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
    corrupt: u64,
    late: u64,
    dropped_for_latency: u64,
}

/// What happened to a packet handed to the [`PacketDecoder`].
#[derive(Debug, Default, PartialEq, Eq)]
struct PushResult {
    /// Duplicate, or arrived after the next one: dropped.
    late: bool,
    /// Opus could not decode it: treated as lost.
    corrupt: bool,
    /// Blocks recreated by Opus (lost or corrupt packets).
    concealed: u32,
}

/// Decodes packets in order and recreates the missing ones.
///
/// To recreate a lost packet (PLC), libopus wants exactly the duration of the missing audio
/// (`opus_decode` documentation); so we use the duration of the last packet, not the buffer size
/// (which would recreate 120 ms per lost packet).
struct PacketDecoder {
    decoder: opus::Decoder,
    pcm: Vec<f32>,
    last_seq: Option<u16>,
    /// Samples per packet, learned from the last decoded packet (20 ms = 960 for WO Mic).
    frame: usize,
}

impl PacketDecoder {
    /// Largest Opus packet: 120 ms.
    const MAX_FRAME: usize = BLOCK * 6;

    fn new() -> Result<Self> {
        Ok(Self {
            decoder: opus::Decoder::new(SOURCE_RATE, opus::Channels::Mono)?,
            pcm: vec![0.0; Self::MAX_FRAME],
            last_seq: None,
            frame: BLOCK,
        })
    }

    /// Hands over packet `seq` and calls `out` with each finished audio block, in order.
    fn push(&mut self, seq: u16, opus: &[u8], mut out: impl FnMut(&mut [f32])) -> PushResult {
        let mut result = PushResult::default();
        if let Some(prev) = self.last_seq {
            let gap = seq.wrapping_sub(prev);
            if gap == 0 || gap > 0x8000 {
                result.late = true;
                return result;
            }
            // Large gaps are not recreated: just resync.
            if gap > 1 && gap - 1 <= MAX_CONCEALED {
                result.concealed += self.conceal(u32::from(gap - 1), &mut out);
            }
        }
        self.last_seq = Some(seq);

        match self.decoder.decode_float(opus, &mut self.pcm, false) {
            Ok(n) if n > 0 => {
                self.frame = n;
                out(&mut self.pcm[..n]);
            }
            _ => {
                result.corrupt = true;
                result.concealed += self.conceal(1, &mut out);
            }
        }
        result
    }

    fn conceal(&mut self, count: u32, out: &mut impl FnMut(&mut [f32])) -> u32 {
        let mut done = 0;
        for _ in 0..count {
            if let Ok(n) = self.decoder.decode_float(&[], &mut self.pcm[..self.frame], false)
                && n > 0
            {
                out(&mut self.pcm[..n]);
                done += 1;
            }
        }
        done
    }
}

/// UDP read errors that must not drop the connection.
fn is_transient_recv_error(e: &std::io::Error) -> bool {
    use std::io::ErrorKind::{ConnectionReset, TimedOut, WouldBlock};
    // 10040 (WSAEMSGSIZE): on Windows, a datagram larger than the buffer becomes an error. Any
    // device on the network can send one, so we just ignore it.
    const WSAEMSGSIZE: i32 = 10040;
    matches!(e.kind(), WouldBlock | TimedOut | ConnectionReset) || e.raw_os_error() == Some(WSAEMSGSIZE)
}

/// Processing of the decoded audio on its way out: Enhance voice, volume and limiter.
struct Pipeline {
    controls: Arc<Controls>,
    enhancer: dsp::VoiceEnhancer,
    limiter: dsp::PeakLimiter,
    clip: opus::SoftClip,
    enhanced: Vec<f32>,
    max_buffer: usize,
}

impl Pipeline {
    fn new(s: &Settings) -> Self {
        Self {
            controls: s.controls.clone(),
            enhancer: dsp::VoiceEnhancer::new(),
            limiter: dsp::PeakLimiter::new(),
            clip: opus::SoftClip::new(opus::Channels::Mono),
            enhanced: Vec::with_capacity(BLOCK * 7),
            max_buffer: (SOURCE_RATE * s.max_buffer_ms / 1000) as usize,
        }
    }

    fn deliver(
        &mut self,
        pcm: &mut [f32],
        c: &mut Counters,
        mic: &mut HeapProd<f32>,
        monitor: Option<&mut HeapProd<f32>>,
    ) {
        // Read on every packet so the options change live.
        let controls = &self.controls;
        let enhancing = controls.enhance();
        let pcm: &mut [f32] = if enhancing {
            self.enhancer.set_noise_reduction(controls.noise_reduction());
            self.enhanced.clear();
            self.enhancer.process(pcm, &mut self.enhanced);
            &mut self.enhanced
        } else {
            pcm
        };
        if pcm.is_empty() {
            return;
        }
        let gain = 10f32.powf(controls.gain_db() / 20.0);
        if gain != 1.0 {
            pcm.iter_mut().for_each(|x| *x *= gain);
        }
        if enhancing {
            // After the user's volume: holds peaks at -1 dBFS without distortion.
            self.limiter.process(pcm);
        }
        if gain != 1.0 || enhancing {
            self.clip.apply(pcm); // last guard against hard clipping above 1.0
        }
        let rms = (pcm.iter().map(|x| x * x).sum::<f32>() / pcm.len().max(1) as f32).sqrt();
        controls.set_level_rms(rms);

        // The phone's clock may run a little faster than the PC's.
        if mic.occupied_len() + pcm.len() > self.max_buffer {
            c.dropped_for_latency += 1;
        } else {
            mic.push_slice(pcm);
        }
        if let Some(monitor) = monitor
            && monitor.occupied_len() + pcm.len() <= self.max_buffer
        {
            monitor.push_slice(pcm);
        }
    }
}

fn receive(
    s: &Settings,
    udp: &UdpSocket,
    mic: &mut OpenOutput,
    opener: &mut dyn AudioOpener,
    alive: &AtomicBool,
    stop: &AtomicBool,
    emit: &dyn Fn(Event),
) -> Result<()> {
    let mut decoder = PacketDecoder::new()?;
    let mut pipeline = Pipeline::new(s);
    let mut buf = [0u8; 2048];
    let mut last_packet = Instant::now();
    let mut c = Counters::default();
    let mut last_stats = Instant::now();
    let underruns_at_start = mic.out.stats.underruns.load(Ordering::Relaxed);
    // Speakers: open only while "Hear on speakers" is on.
    let mut monitor: Option<OpenOutput> = None;

    while alive.load(Ordering::Relaxed) && !stop.load(Ordering::Relaxed) {
        if let Some(why) = mic.out.failure() {
            return Err(OutputFailed::stopped(&why).into());
        }
        match (s.controls.monitor(), monitor.is_some()) {
            (true, false) => monitor = opener.open_monitor(),
            (false, true) => monitor = None,
            _ => {}
        }
        if last_packet.elapsed() > AUDIO_TIMEOUT {
            if c.packets == 0 {
                // The phone accepted the connection but nothing arrived: almost always the firewall.
                bail!(t(
                    "the phone connected, but no audio arrived. Check that the network is set to \
                     Private in Windows and that the Firewall allows mic",
                    "o celular conectou, mas o áudio não chegou. Verifique se a rede está como \
                     Privada no Windows e se o Firewall permite o mic"
                ));
            }
            let secs = AUDIO_TIMEOUT.as_secs();
            bail!(pick(
                format!("audio stopped arriving {secs} s ago"),
                format!("o áudio parou de chegar há {secs} s")
            ));
        }
        if last_stats.elapsed() >= STATS_EVERY {
            let underruns = mic.out.stats.underruns.load(Ordering::Relaxed) - underruns_at_start;
            emit(Event::Log(format!(
                "  packets {:6} | lost {:3} | corrupt {:3} | late {:3} | dropped {:3} | underruns {:3}",
                c.packets, c.concealed, c.corrupt, c.late, c.dropped_for_latency, underruns
            )));
            last_stats = Instant::now();
        }

        let (n, from) = match udp.recv_from(&mut buf) {
            Ok(r) => r,
            Err(e) if is_transient_recv_error(&e) => continue,
            Err(e) => return Err(e.into()),
        };
        if from.ip() != s.phone {
            continue;
        }
        let Some(pkt) = protocol::parse_audio(&buf[..n]) else { continue };
        last_packet = Instant::now();

        let result = decoder.push(pkt.seq, pkt.opus, |pcm| {
            pipeline.deliver(pcm, &mut c, &mut mic.prod, monitor.as_mut().map(|m| &mut m.prod));
        });
        if result.late {
            c.late += 1;
            continue;
        }
        c.packets += 1;
        c.concealed += u64::from(result.concealed);
        c.corrupt += u64::from(result.corrupt);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Real 20 ms Opus packets (same format as WO Mic: 48 kHz, mono).
    fn opus_packets(count: usize) -> Vec<Vec<u8>> {
        let mut enc = opus::Encoder::new(SOURCE_RATE, opus::Channels::Mono, opus::Application::Audio).unwrap();
        let tone: Vec<f32> = (0..BLOCK).map(|n| 0.2 * (n as f32 * 0.05).sin()).collect();
        (0..count)
            .map(|_| {
                let mut out = vec![0u8; 1500];
                let len = enc.encode_float(&tone, &mut out).unwrap();
                out.truncate(len);
                out
            })
            .collect()
    }

    /// Hands over `(seq, packet)` in order and returns (samples produced per block, results).
    fn run(input: &[(u16, &[u8])]) -> (Vec<usize>, Vec<PushResult>) {
        let mut dec = PacketDecoder::new().unwrap();
        let mut blocks = Vec::new();
        let results = input.iter().map(|(seq, pkt)| dec.push(*seq, pkt, |pcm| blocks.push(pcm.len()))).collect();
        (blocks, results)
    }

    #[test]
    fn lost_packets_are_concealed_with_20_ms_each() {
        let p = opus_packets(2);
        // seq 1 and 2 were lost.
        let (blocks, results) = run(&[(0, &p[0]), (3, &p[1])]);
        assert_eq!(blocks, vec![BLOCK; 4], "every block must be 20 ms, recreated ones included");
        assert_eq!(results[1].concealed, 2);
    }

    #[test]
    fn corrupt_packet_is_concealed_instead_of_failing() {
        let p = opus_packets(2);
        let corrupt: &[u8] = &[0xff, 0xff, 0xff];
        let (blocks, results) = run(&[(0, &p[0]), (1, corrupt), (2, &p[1])]);
        assert_eq!(blocks, vec![BLOCK; 3]);
        assert!(results[1].corrupt);
        assert_eq!(results[1].concealed, 1);
        assert!(!results[2].corrupt);
    }

    #[test]
    fn late_and_duplicate_packets_are_dropped() {
        let p = opus_packets(3);
        let (blocks, results) = run(&[(5, &p[0]), (6, &p[1]), (5, &p[2]), (6, &p[2])]);
        assert_eq!(blocks.len(), 2);
        assert!(results[2].late && results[3].late);
    }

    #[test]
    fn big_gaps_resync_without_inventing_audio() {
        let p = opus_packets(2);
        let gap = MAX_CONCEALED + 2; // gap larger than the limit
        let (blocks, results) = run(&[(0, &p[0]), (gap + 1, &p[1])]);
        assert_eq!(blocks.len(), 2);
        assert_eq!(results[1].concealed, 0);
    }

    #[test]
    fn oversized_udp_datagram_does_not_end_the_session() {
        // Reproduces the attack: a datagram larger than the read buffer.
        let rx = UdpSocket::bind("127.0.0.1:0").unwrap();
        let tx = UdpSocket::bind("127.0.0.1:0").unwrap();
        tx.send_to(&[0u8; 3000], rx.local_addr().unwrap()).unwrap();
        let mut buf = [0u8; 2048];
        match rx.recv_from(&mut buf) {
            Ok(_) => {} // other platforms truncate without an error
            Err(e) => assert!(is_transient_recv_error(&e), "error treated as fatal: {e}"),
        }
    }

    #[test]
    fn real_socket_errors_are_still_fatal() {
        let e = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        assert!(!is_transient_recv_error(&e));
    }
}
