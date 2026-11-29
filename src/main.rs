//! `mic`: versao de terminal. Sem argumentos, conecta usando o `mic.toml`.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use ringbuf::traits::{Observer, Producer, Split};
use ringbuf::{HeapProd, HeapRb};

use mic::config::Config;
use mic::{PREFILL_MS, audio, net, protocol};

const DEFAULT_PROBE: &str = "CABLE Output";
/// 20 ms a 48 kHz: a cadencia dos pacotes do WO Mic.
const BLOCK: usize = 960;

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let arg = |i: usize| args.get(i).map(String::as_str);
    match arg(0) {
        None => connect(&[]),
        Some("connect") => connect(&args[1..]),
        Some("list") => audio::list_output_devices(),
        Some("tone") => {
            let secs = arg(1).and_then(|s| s.parse().ok()).unwrap_or(5);
            tone(arg(2).unwrap_or("CABLE Input"), secs)
        }
        Some("replay") => {
            let file = arg(1).context("informe o arquivo de pacotes (.txt do tshark)")?;
            replay(file, arg(2).unwrap_or("CABLE Input"))
        }
        Some("probe") => {
            let secs = arg(1).and_then(|s| s.parse().ok()).unwrap_or(5);
            audio::probe_input(arg(2).unwrap_or(DEFAULT_PROBE), secs)
        }
        _ => {
            eprintln!("uso:");
            eprintln!("  mic                              conecta usando o mic.toml (ao lado do mic.exe)");
            eprintln!("  mic connect [ip] [--port N] [--udp N] [--out NOME] [--max-buffer MS] [--gain DB]");
            eprintln!("                                   igual, mas sobrescreve valores do mic.toml");
            eprintln!("  mic list                         lista os dispositivos de saida");
            eprintln!("  mic tone [segundos] [saida]      toca 440 Hz");
            eprintln!("  mic replay <pacotes.txt> [saida] decodifica e toca uma captura do WO Mic");
            eprintln!("  mic probe [segundos] [entrada]   mede o nivel de uma entrada (padrao: {DEFAULT_PROBE})");
            bail!("comando invalido")
        }
    }
}

fn connect(args: &[String]) -> Result<()> {
    let path = Config::default_path()?;
    let mut cfg = Config::load_or_create(&path)?;

    let mut rest = args.iter().peekable();
    if let Some(ip) = rest.next_if(|a| !a.starts_with("--")) {
        cfg.phone_ip = ip.clone();
    }
    while let Some(flag) = rest.next() {
        let value = rest.next().with_context(|| format!("faltou o valor de {flag}"))?;
        match flag.as_str() {
            "--port" => cfg.control_port = value.parse().context("--port invalido")?,
            "--udp" => cfg.udp_port = value.parse().context("--udp invalido")?,
            "--max-buffer" => cfg.max_buffer_ms = value.parse().context("--max-buffer invalido")?,
            "--gain" => cfg.gain_db = value.parse().context("--gain invalido")?,
            "--out" => cfg.output = value.clone(),
            other => bail!("opcao desconhecida: {other}"),
        }
    }
    let phone = cfg
        .validate()
        .with_context(|| format!("configuracao em {}", path.display()))?;

    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    ctrlc::set_handler(move || {
        println!("Ctrl+C: encerrando...");
        flag.store(true, Ordering::Relaxed);
    })?;

    let (out, mut prod) = open_output(&cfg.output)?;
    if cfg.gain_db != 0.0 {
        println!("Ganho: {:+.1} dB", cfg.gain_db);
    }
    let settings = net::Settings {
        phone,
        control_port: cfg.control_port,
        udp_port: cfg.udp_port,
        max_buffer_ms: cfg.max_buffer_ms,
        controls: Arc::new(net::Controls::new(cfg.gain_db, false)),
    };
    let mut sinks = net::Sinks { mic: &mut prod, monitor: None };
    net::run(&settings, &out, &mut sinks, &stop, &|event| {
        if let net::Event::Log(line) = event {
            println!("{line}");
        }
    })
}

/// Abre a saida e devolve o produtor onde os blocos de audio devem ser escritos.
fn open_output(device_name: &str) -> Result<(audio::Output, HeapProd<f32>)> {
    let device = audio::find_output_device(device_name)?;
    let (prod, cons) = HeapRb::<f32>::new(audio::SOURCE_RATE as usize).split(); // 1 s de folga
    let out = audio::start(&device, cons, PREFILL_MS)?;
    println!(
        "Saida: {} ({} Hz, {} canal(is))",
        audio::device_name(&device),
        out.device_rate,
        out.device_channels
    );
    Ok((out, prod))
}

/// Envia os blocos no ritmo de 20 ms, como a rede faria, e espera o buffer esvaziar.
fn pace(out: &audio::Output, prod: &mut HeapProd<f32>, blocks: impl Iterator<Item = Vec<f32>>) {
    let start = Instant::now();
    let mut sent = 0u64;
    for block in blocks {
        prod.push_slice(&block);
        sent += 1;
        // Agenda pelo relogio absoluto pra nao acumular atraso.
        let due = start + Duration::from_millis(20 * sent);
        if let Some(wait) = due.checked_duration_since(Instant::now()) {
            std::thread::sleep(wait);
        }
    }
    std::thread::sleep(Duration::from_millis(PREFILL_MS as u64 + 50));
    println!(
        "Fim. Blocos: {sent}, underruns: {}, sobra no buffer: {} amostras",
        out.stats.underruns.load(Ordering::Relaxed),
        prod.occupied_len()
    );
}

fn tone(device_name: &str, secs: u64) -> Result<()> {
    let (out, mut prod) = open_output(device_name)?;
    println!("Tocando 440 Hz por {secs} s...");
    let mut n = 0u64;
    let blocks = (0..secs * 50).map(|_| {
        (0..BLOCK)
            .map(|_| {
                let s = 0.3 * (2.0 * std::f32::consts::PI * 440.0 * n as f32 / 48_000.0).sin();
                n = (n + 1) % 48_000;
                s
            })
            .collect()
    });
    pace(&out, &mut prod, blocks);
    Ok(())
}

/// Le os datagramas UDP exportados pelo tshark (`-e data.data`), decodifica o Opus e toca.
fn replay(file: &str, device_name: &str) -> Result<()> {
    let text = std::fs::read_to_string(file).with_context(|| format!("falha ao ler {file}"))?;
    let datagrams: Vec<Vec<u8>> = text.lines().filter_map(|l| hex_decode(l.trim())).collect();

    let mut decoder = opus::Decoder::new(audio::SOURCE_RATE, opus::Channels::Mono)?;
    let mut blocks = Vec::new();
    let mut last_seq: Option<u16> = None;
    let mut lost = 0u32;
    for d in &datagrams {
        let Some(pkt) = protocol::parse_audio(d) else { continue };
        if let Some(prev) = last_seq {
            // Pacotes faltando: o proprio Opus "inventa" o trecho (packet loss concealment).
            for _ in 1..pkt.seq.wrapping_sub(prev) {
                let mut pcm = vec![0f32; BLOCK];
                let n = decoder.decode_float(&[], &mut pcm, false)?;
                pcm.truncate(n);
                blocks.push(pcm);
                lost += 1;
            }
        }
        last_seq = Some(pkt.seq);
        let mut pcm = vec![0f32; BLOCK * 6]; // espaco para ate 120 ms
        let n = decoder.decode_float(pkt.opus, &mut pcm, false)?;
        pcm.truncate(n);
        blocks.push(pcm);
    }
    if blocks.is_empty() {
        bail!("nenhum pacote de audio do WO Mic em {file}");
    }
    println!(
        "{} pacotes decodificados ({} perdidos), {:.2} s de audio",
        blocks.len(),
        lost,
        blocks.iter().map(Vec::len).sum::<usize>() as f64 / audio::SOURCE_RATE as f64
    );

    let (out, mut prod) = open_output(device_name)?;
    pace(&out, &mut prod, blocks.into_iter());
    Ok(())
}

fn hex_decode(s: &str) -> Option<Vec<u8>> {
    if s.is_empty() || !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
        .collect()
}
