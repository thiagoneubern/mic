//! Cliente de rede do WO Mic: handshake TCP, keepalive e recepcao do audio por UDP.
//! Especificacao em `docs/protocolo-womic.md`.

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
use crate::protocol;

pub(crate) const MSG_HELLO: u8 = 0x65;
const MSG_MEDIA: u8 = 0x66;
const MSG_START: u8 = 0x67;
const MSG_KEEPALIVE: u8 = 0x69;
/// Payload do hello copiado do cliente oficial (parece a versao 4.6.4).
pub(crate) const HELLO_PAYLOAD: [u8; 6] = [0x04, 0x06, 0x04, 0x00, 0x00, 0x00];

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
    pub controls: Arc<Controls>,
}

/// Valores que a interface muda ou le enquanto o audio esta rodando.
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
    /// Copiar o audio tambem para os alto-falantes.
    pub fn set_monitor(&self, on: bool) {
        self.monitor.store(on, Ordering::Relaxed);
    }
    pub fn monitor(&self) -> bool {
        self.monitor.load(Ordering::Relaxed)
    }
    /// "Melhorar voz": filtro de graves, reducao de ruido e nivelador (ver `dsp`).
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
    /// Nivel RMS (0..1) do ultimo pacote, ja com o ganho aplicado.
    pub fn level_rms(&self) -> f32 {
        f32::from_bits(self.level_rms.load(Ordering::Relaxed))
    }
    fn set_level_rms(&self, v: f32) {
        self.level_rms.store(v.to_bits(), Ordering::Relaxed);
    }
}

/// A saida de audio (ex.: CABLE Input) parou de funcionar; quem chamou `run` deve reabri-la.
#[derive(Debug)]
pub struct OutputFailed(pub String);

impl std::fmt::Display for OutputFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl OutputFailed {
    /// O stream da saida morreu (dispositivo removido, desativado ou invalidado).
    pub fn stopped(reason: &str) -> Self {
        Self(format!("a saída de áudio parou de funcionar ({reason})"))
    }
}

impl std::error::Error for OutputFailed {}

/// O que o cliente reporta para a interface (terminal ou bandeja).
#[derive(Debug, Clone)]
pub enum Event {
    Log(String),
    Connecting,
    Connected,
    Disconnected(String),
}

/// Uma saida de audio aberta: o stream e o lado de escrita do ring buffer dela.
pub struct OpenOutput {
    pub out: audio::Output,
    pub prod: HeapProd<f32>,
}

/// Abre as saidas de audio so durante a conexao.
///
/// Um stream de audio aberto impede o Windows de suspender o PC ("Um fluxo de audio esta em uso"
/// em `powercfg /requests`). Abrindo so enquanto o celular esta conectado, o PC pode dormir
/// quando o app fica na bandeja tentando reconectar.
pub trait AudioOpener {
    /// Confere, sem abrir o audio, se o microfone virtual existe. Chamado antes de cada
    /// conexao: sem ele, nem adianta conectar no celular (evita conectar e desconectar em loop).
    fn check_mic(&mut self) -> Result<()> {
        Ok(())
    }
    /// Microfone virtual (ex.: CABLE Input). Em caso de erro, devolva [`OutputFailed`].
    fn open_mic(&mut self) -> Result<OpenOutput>;
    /// Alto-falantes para o "Ouvir no alto-falante"; `None` se nao houver.
    fn open_monitor(&mut self) -> Option<OpenOutput>;
}

/// [`AudioOpener`] para os dispositivos do Windows: o microfone virtual pelo nome (ex.:
/// "CABLE Input") e a saida padrao do Windows para o "Ouvir no alto-falante".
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
            OutputFailed(format!("saída \"{output}\" não encontrada. O VB-CABLE está instalado e ativado?")).into()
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
        let (prod, cons) = ringbuf::HeapRb::<f32>::new(SOURCE_RATE as usize).split(); // 1 s de folga
        let out = audio::start(&device, cons, crate::PREFILL_MS)
            .map_err(|e| OutputFailed::stopped(&format!("{e:#}")))?;
        Ok(OpenOutput { out, prod })
    }

    fn open_monitor(&mut self) -> Option<OpenOutput> {
        // A saida padrao, se nao for o proprio cabo (evitaria eco).
        let device = audio::default_output_device().filter(|d| audio::device_name(d) != self.mic_name)?;
        let (prod, cons) = ringbuf::HeapRb::<f32>::new(SOURCE_RATE as usize).split();
        let out = audio::start(&device, cons, crate::PREFILL_MS).ok()?;
        Some(OpenOutput { out, prod })
    }
}

/// Conecta e reconecta ate `stop` virar `true`; ao parar, fecha a conexao com o celular.
/// Se a saida de audio falhar, devolve [`OutputFailed`] para quem chamou tentar de novo.
pub fn run(s: &Settings, opener: &mut dyn AudioOpener, stop: &AtomicBool, emit: &dyn Fn(Event)) -> Result<()> {
    let udp = UdpSocket::bind(("0.0.0.0", s.udp_port)).with_context(|| {
        format!("a porta {} já está em uso. Feche o WO Mic oficial ou outra cópia deste programa", s.udp_port)
    })?;
    udp.set_read_timeout(Some(Duration::from_millis(200)))?;

    while !stop.load(Ordering::Relaxed) {
        opener.check_mic()?;
        emit(Event::Connecting);
        let (short, full) = match session(s, &udp, opener, stop, emit) {
            Ok(()) if stop.load(Ordering::Relaxed) => break,
            Ok(()) => ("o celular encerrou a conexão".to_string(), String::new()),
            // Sem saida de audio nao adianta reconectar: devolve para reabrir o dispositivo.
            Err(e) if e.is::<OutputFailed>() => return Err(e),
            Err(e) => (format!("{e}"), format!("{e:#}")),
        };
        s.controls.set_level_rms(0.0);
        emit(Event::Disconnected(short.clone()));
        let detail = if full.is_empty() { short } else { full };
        emit(Event::Log(format!("Conexao perdida: {detail}. Tentando de novo em {} s...", RECONNECT_DELAY.as_secs())));
        sleep_unless_stopped(RECONNECT_DELAY, stop);
    }
    s.controls.set_level_rms(0.0);
    emit(Event::Log("Encerrado.".into()));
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
    emit(Event::Log(format!("Conectando em {addr}...")));
    let mut tcp = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT)
        .with_context(|| format!("o celular não respondeu em {addr}. O WO Mic está em Start?"))?;
    tcp.set_nodelay(true)?;
    tcp.set_read_timeout(Some(REPLY_TIMEOUT))?;

    let reply = request(&mut tcp, MSG_HELLO, &HELLO_PAYLOAD)?;
    emit(Event::Log(format!("  hello ok (resposta {reply:02x?})")));

    let mut media = vec![0x02, 0x02];
    media.extend_from_slice(&(s.udp_port as u32).to_be_bytes());
    expect_ok(MSG_MEDIA, &request(&mut tcp, MSG_MEDIA, &media)?)?;

    // A saida de audio so abre agora que o celular respondeu (ver `AudioOpener`). O primeiro
    // pacote chega ~250 ms depois do START, tempo de sobra para o stream iniciar.
    let mut mic = opener.open_mic()?;
    drain(udp);
    expect_ok(MSG_START, &request(&mut tcp, MSG_START, &[])?)?;
    emit(Event::Log(format!("Conectado (audio na porta UDP {}).", s.udp_port)));
    emit(Event::Connected);

    // Daqui em diante o iPhone nao responde mais nada no TCP; a leitura so detecta o fechamento.
    tcp.set_read_timeout(None)?;
    let alive = Arc::new(AtomicBool::new(true));
    let keepalive = spawn_keepalive(tcp.try_clone()?, alive.clone());
    let watcher = spawn_close_watcher(tcp.try_clone()?, alive.clone());

    let result = receive(s, udp, &mut mic, opener, &alive, stop, emit);
    drop(mic); // fecha a saida: sem conexao, o PC pode suspender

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
    corrupt: u64,
    late: u64,
    dropped_for_latency: u64,
}

/// O que aconteceu com um pacote entregue ao [`PacketDecoder`].
#[derive(Debug, Default, PartialEq, Eq)]
struct PushResult {
    /// Repetido ou chegou depois do seguinte: descartado.
    late: bool,
    /// O Opus nao conseguiu decodificar: tratado como perdido.
    corrupt: bool,
    /// Blocos recriados pelo Opus (pacotes perdidos ou corrompidos).
    concealed: u32,
}

/// Decodifica os pacotes em ordem e recria os que faltam.
///
/// Para recriar um pacote perdido (PLC), a libopus pede exatamente a duracao do audio que
/// faltou (documentacao de `opus_decode`); por isso usamos a duracao do ultimo pacote, e nao o
/// tamanho do buffer (que recriaria 120 ms por pacote perdido).
struct PacketDecoder {
    decoder: opus::Decoder,
    pcm: Vec<f32>,
    last_seq: Option<u16>,
    /// Amostras por pacote, aprendida do ultimo pacote decodificado (20 ms = 960 no WO Mic).
    frame: usize,
}

impl PacketDecoder {
    /// Maior pacote Opus: 120 ms.
    const MAX_FRAME: usize = BLOCK * 6;

    fn new() -> Result<Self> {
        Ok(Self {
            decoder: opus::Decoder::new(SOURCE_RATE, opus::Channels::Mono)?,
            pcm: vec![0.0; Self::MAX_FRAME],
            last_seq: None,
            frame: BLOCK,
        })
    }

    /// Entrega o pacote `seq` e chama `out` com cada bloco de audio pronto, em ordem.
    fn push(&mut self, seq: u16, opus: &[u8], mut out: impl FnMut(&mut [f32])) -> PushResult {
        let mut result = PushResult::default();
        if let Some(prev) = self.last_seq {
            let gap = seq.wrapping_sub(prev);
            if gap == 0 || gap > 0x8000 {
                result.late = true;
                return result;
            }
            // Lacunas grandes nao sao recriadas: so ressincroniza.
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

/// Erros de leitura UDP que nao devem derrubar a conexao.
fn is_transient_recv_error(e: &std::io::Error) -> bool {
    use std::io::ErrorKind::{ConnectionReset, TimedOut, WouldBlock};
    // 10040 (WSAEMSGSIZE): no Windows, um datagrama maior que o buffer vira erro. Qualquer
    // aparelho da rede pode mandar um, entao so ignoramos.
    const WSAEMSGSIZE: i32 = 10040;
    matches!(e.kind(), WouldBlock | TimedOut | ConnectionReset) || e.raw_os_error() == Some(WSAEMSGSIZE)
}

/// Tratamento do audio decodificado ate a saida: Melhorar voz, volume e limitador.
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
        // Lidos a cada pacote para que as opcoes mudem ao vivo.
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
            // Depois do volume do usuario: segura os picos em -1 dBFS sem distorcer.
            self.limiter.process(pcm);
        }
        if gain != 1.0 || enhancing {
            self.clip.apply(pcm); // ultima protecao contra distorcao dura acima de 1.0
        }
        let rms = (pcm.iter().map(|x| x * x).sum::<f32>() / pcm.len().max(1) as f32).sqrt();
        controls.set_level_rms(rms);

        // O relogio do celular pode andar um pouco mais rapido que o do PC.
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
    // Alto-falantes: abertos so enquanto "Ouvir no alto-falante" estiver ligado.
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
                // O celular aceitou a conexao, mas nada chegou: quase sempre e o firewall.
                bail!(
                    "o celular conectou, mas o áudio não chegou. Verifique se a rede está como \
                     Privada no Windows e se o Firewall permite o mic"
                );
            }
            bail!("o áudio parou de chegar há {} s", AUDIO_TIMEOUT.as_secs());
        }
        if last_stats.elapsed() >= STATS_EVERY {
            let underruns = mic.out.stats.underruns.load(Ordering::Relaxed) - underruns_at_start;
            emit(Event::Log(format!(
                "  pacotes {:6} | perdidos {:3} | corrompidos {:3} | atrasados {:3} | descartados {:3} | underruns {:3}",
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

    /// Pacotes Opus reais de 20 ms (mesmo formato do WO Mic: 48 kHz, mono).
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

    /// Entrega `(seq, pacote)` em ordem e devolve (amostras produzidas por bloco, resultados).
    fn run(input: &[(u16, &[u8])]) -> (Vec<usize>, Vec<PushResult>) {
        let mut dec = PacketDecoder::new().unwrap();
        let mut blocks = Vec::new();
        let results = input.iter().map(|(seq, pkt)| dec.push(*seq, pkt, |pcm| blocks.push(pcm.len()))).collect();
        (blocks, results)
    }

    #[test]
    fn lost_packets_are_concealed_with_20_ms_each() {
        let p = opus_packets(2);
        // seq 1 e 2 se perderam.
        let (blocks, results) = run(&[(0, &p[0]), (3, &p[1])]);
        assert_eq!(blocks, vec![BLOCK; 4], "cada bloco deve ter 20 ms, inclusive os recriados");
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
        let gap = MAX_CONCEALED + 2; // lacuna maior que o limite
        let (blocks, results) = run(&[(0, &p[0]), (gap + 1, &p[1])]);
        assert_eq!(blocks.len(), 2);
        assert_eq!(results[1].concealed, 0);
    }

    #[test]
    fn oversized_udp_datagram_does_not_end_the_session() {
        // Reproduz o ataque: datagrama maior que o buffer de leitura.
        let rx = UdpSocket::bind("127.0.0.1:0").unwrap();
        let tx = UdpSocket::bind("127.0.0.1:0").unwrap();
        tx.send_to(&[0u8; 3000], rx.local_addr().unwrap()).unwrap();
        let mut buf = [0u8; 2048];
        match rx.recv_from(&mut buf) {
            Ok(_) => {} // outras plataformas truncam sem erro
            Err(e) => assert!(is_transient_recv_error(&e), "erro tratado como fatal: {e}"),
        }
    }

    #[test]
    fn real_socket_errors_are_still_fatal() {
        let e = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        assert!(!is_transient_recv_error(&e));
    }
}