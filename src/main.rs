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
        Some("find") => find(),
        Some("check-update") => check_update(args.iter().any(|a| a == "--download")),
        Some("tone") => {
            let secs = arg(1).and_then(|s| s.parse().ok()).unwrap_or(5);
            let speed = flag(&args, "--speed").map(|s| s.parse()).transpose()?.unwrap_or(1.0);
            let max_ms = flag(&args, "--max-buffer").map(|s| s.parse()).transpose()?.unwrap_or(200);
            let out = flag(&args, "--out").unwrap_or("CABLE Input");
            tone(out, secs, speed, max_ms)
        }
        Some("replay") => {
            let file = arg(1).context("informe o arquivo de pacotes (.txt do tshark)")?;
            let device = arg(2).filter(|a| !a.starts_with("--")).unwrap_or("CABLE Input");
            let enhance = args.iter().any(|a| a == "--enhance");
            let noise = flag(&args, "--noise").map(parse_noise).transpose()?.unwrap_or_default();
            replay(file, device, enhance.then_some(noise))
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
            eprintln!("  mic find                         procura o celular com o WO Mic na rede");
            eprintln!("  mic check-update [--download]    consulta a ultima versao no GitHub (e baixa/confere)");
            eprintln!("  mic list                         lista os dispositivos de saida");
            eprintln!("  mic tone [segundos] [--speed F] [--max-buffer MS] [--out NOME]");
            eprintln!("                                   toca 440 Hz; --speed simula o relogio do celular");
            eprintln!("                                   (1.004 = 0,4% mais rapido) e mostra o buffer");
            eprintln!("  mic replay <pacotes.txt> [saida] [--enhance [--noise leve|medio|forte]]");
            eprintln!("                                   decodifica e toca uma captura do WO Mic");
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
            "--enhance" => {
                cfg.enhance_voice = match value.as_str() {
                    "on" => true,
                    "off" => false,
                    _ => bail!("--enhance aceita on ou off"),
                }
            }
            "--noise" => cfg.noise_reduction = parse_noise(value)?,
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

    // Confere a saida ja na partida (erro claro se o VB-CABLE nao existir); durante o uso ela so
    // fica aberta enquanto o celular esta conectado.
    let device = audio::find_output_device(&cfg.output)?;
    println!("Saida: {}", audio::device_name(&device));
    if cfg.gain_db != 0.0 {
        println!("Ganho: {:+.1} dB", cfg.gain_db);
    }
    let settings = net::Settings {
        phone,
        control_port: cfg.control_port,
        udp_port: cfg.udp_port,
        max_buffer_ms: cfg.max_buffer_ms,
        controls: {
            let c = net::Controls::new(cfg.gain_db, false);
            c.set_enhance(cfg.enhance_voice);
            c.set_noise_reduction(cfg.noise_reduction);
            if cfg.enhance_voice {
                println!("Melhorar voz: ligado (reducao de ruido {})", cfg.noise_reduction.label());
            }
            Arc::new(c)
        },
    };
    let mut opener = net::DeviceOpener::new(&cfg.output);
    net::run(&settings, &mut opener, &stop, &|event| {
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

/// Diagnostico da atualizacao: consulta o GitHub e, com `download`, baixa e confere o SHA-256
/// do instalador da ultima versao (sem instalar).
fn check_update(download: bool) -> Result<()> {
    use mic::update;
    println!("Versao deste programa: {}", update::CURRENT);
    let release = update::latest()?;
    println!("Ultima versao publicada: {}", release.version);
    println!("  pagina:     {}", release.page_url);
    println!("  instalador: {}", release.setup_url);
    if release.version > update::Version::current() {
        println!("Ha uma versao mais nova.");
    } else {
        println!("Este programa ja esta na versao mais recente.");
    }
    if download {
        let start = Instant::now();
        let path = update::download(&release, |_, _| {})?;
        println!(
            "Baixado e conferido (SHA-256 confere) em {:.1} s: {}",
            start.elapsed().as_secs_f64(),
            path.display()
        );
    }
    Ok(())
}

fn find() -> Result<()> {
    let cfg = Config::load_or_create(&Config::default_path()?)?;
    let local = mic::discover::local_ipv4().context("nao foi possivel descobrir o IP do PC na rede")?;
    let preferred = cfg.phone_ip.parse().ok();
    let nets: Vec<String> = mic::discover::local_networks().iter().map(|ip| format!("{ip}/24")).collect();
    println!(
        "PC em {local} (rota padrao). Procurando o WO Mic na porta {} nas redes: {}",
        cfg.control_port,
        nets.join(", ")
    );
    let start = Instant::now();
    let mut found = mic::discover::find_phones(cfg.control_port, preferred);
    let default_port = Config::default().control_port;
    if found.is_empty() && cfg.control_port != default_port {
        println!("Nada na porta {}. Tentando a porta padrao {default_port}...", cfg.control_port);
        found = mic::discover::find_phones(default_port, preferred);
        if !found.is_empty() {
            println!("Celular na porta {default_port}: ajuste control_port no mic.toml (ou em Avancado).");
        }
    }
    println!("Busca levou {:.1} s.", start.elapsed().as_secs_f64());
    if found.is_empty() {
        println!("Nenhum celular encontrado. O WO Mic esta em Start, no Wi-Fi da mesma rede?");
        println!("Confira tambem se a porta de controle ({}) e a mesma do app.", cfg.control_port);
    }
    for ip in found {
        println!("  WO Mic encontrado em {ip}");
    }
    Ok(())
}

/// Valor de uma opcao `--nome valor` em qualquer posicao.
fn flag<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).map(String::as_str)
}

/// Como os blocos sao entregues ao buffer em `pace`.
struct Pacing {
    /// 1.0 = ritmo exato de 20 ms; 1.004 = celular 0,4% mais rapido.
    speed: f64,
    /// Limite do buffer, igual ao do cliente de rede (descarta o bloco acima dele).
    max_buffer_ms: Option<u32>,
    /// Mostrar o estado do buffer a cada segundo.
    report: bool,
}

impl Pacing {
    const PLAIN: Pacing = Pacing { speed: 1.0, max_buffer_ms: None, report: false };
}

/// Envia os blocos no ritmo de 20 ms, como a rede faria, e espera o buffer esvaziar.
fn pace(out: &audio::Output, prod: &mut HeapProd<f32>, blocks: impl Iterator<Item = Vec<f32>>, p: &Pacing) {
    let interval_us = 20_000.0 / p.speed;
    let max_buffer = p.max_buffer_ms.map(|ms| (audio::SOURCE_RATE * ms / 1000) as usize);
    let ms = |samples: usize| samples as f64 * 1000.0 / audio::SOURCE_RATE as f64;
    let start = Instant::now();
    let mut sent = 0u64;
    let mut dropped = 0u64;
    for block in blocks {
        if max_buffer.is_some_and(|max| prod.occupied_len() + block.len() > max) {
            dropped += 1;
        } else {
            prod.push_slice(&block);
        }
        sent += 1;
        if p.report && sent.is_multiple_of(50) {
            println!(
                "  {:4.0} s | buffer {:5.1} ms | descartados {:3} | underruns {:3} | correcao {:+6} ppm",
                start.elapsed().as_secs_f64(),
                ms(prod.occupied_len()),
                dropped,
                out.stats.underruns.load(Ordering::Relaxed),
                out.stats.correction_ppm.load(Ordering::Relaxed),
            );
        }
        // Agenda pelo relogio absoluto pra nao acumular atraso.
        let due = start + Duration::from_micros((interval_us * sent as f64) as u64);
        if let Some(wait) = due.checked_duration_since(Instant::now()) {
            std::thread::sleep(wait);
        }
    }
    std::thread::sleep(Duration::from_millis(PREFILL_MS as u64 + 50));
    println!(
        "Fim. Blocos: {sent}, descartados: {dropped}, underruns: {}, sobra no buffer: {} amostras",
        out.stats.underruns.load(Ordering::Relaxed),
        prod.occupied_len()
    );
}

fn tone(device_name: &str, secs: u64, speed: f64, max_buffer_ms: u32) -> Result<()> {
    let (out, mut prod) = open_output(device_name)?;
    println!("Tocando 440 Hz por {secs} s (velocidade do celular simulada: {speed})...");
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
    pace(&out, &mut prod, blocks, &Pacing { speed, max_buffer_ms: Some(max_buffer_ms), report: true });
    Ok(())
}

/// Le os datagramas UDP exportados pelo tshark (`-e data.data`), decodifica o Opus e toca.
fn parse_noise(value: &str) -> Result<mic::dsp::NoiseReduction> {
    use mic::dsp::NoiseReduction::{Forte, Leve, Medio};
    Ok(match value {
        "leve" => Leve,
        "medio" => Medio,
        "forte" => Forte,
        _ => bail!("--noise aceita leve, medio ou forte"),
    })
}

/// `enhance`: `Some(nivel)` aplica o Melhorar voz com essa reducao de ruido.
fn replay(file: &str, device_name: &str, enhance: Option<mic::dsp::NoiseReduction>) -> Result<()> {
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
    if let Some(noise) = enhance {
        println!("Melhorar voz: ligado (reducao de ruido {})", noise.label());
        let mut enhancer = mic::dsp::VoiceEnhancer::new();
        enhancer.set_noise_reduction(noise);
        let mut out = Vec::new();
        for block in &blocks {
            enhancer.process(block, &mut out);
        }
        blocks = out.chunks(BLOCK).map(<[f32]>::to_vec).collect();
    }
    println!(
        "{} pacotes decodificados ({} perdidos), {:.2} s de audio",
        blocks.len(),
        lost,
        blocks.iter().map(Vec::len).sum::<usize>() as f64 / audio::SOURCE_RATE as f64
    );

    let (out, mut prod) = open_output(device_name)?;
    pace(&out, &mut prod, blocks.into_iter(), &Pacing::PLAIN);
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
