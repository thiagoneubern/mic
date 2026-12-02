//! `mic`: command-line version. With no arguments, connects using `mic.toml`.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use ringbuf::traits::{Observer, Producer, Split};
use ringbuf::{HeapProd, HeapRb};

use mic::config::Config;
use mic::{PREFILL_MS, audio, net, protocol};

const DEFAULT_PROBE: &str = "CABLE Output";
/// 20 ms at 48 kHz: the cadence of WO Mic packets.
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
            let file = arg(1).context("give the packet file (tshark .txt)")?;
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
            eprintln!("usage:");
            eprintln!("  mic                              connect using mic.toml (%APPDATA%\\mic\\mic.toml)");
            eprintln!("  mic connect [ip] [--port N] [--udp N] [--out NAME] [--max-buffer MS] [--gain DB]");
            eprintln!("              [--enhance on|off] [--noise light|medium|strong]");
            eprintln!("                                   same, overriding values from mic.toml");
            eprintln!("  mic find                         look for the phone running WO Mic on the network");
            eprintln!("  mic check-update [--download]    check the latest version on GitHub (and download/verify it)");
            eprintln!("  mic list                         list the output devices");
            eprintln!("  mic tone [seconds] [--speed F] [--max-buffer MS] [--out NAME]");
            eprintln!("                                   play 440 Hz; --speed simulates the phone's clock");
            eprintln!("                                   (1.004 = 0.4% faster) and shows the buffer");
            eprintln!("  mic replay <packets.txt> [output] [--enhance [--noise light|medium|strong]]");
            eprintln!("                                   decode and play a WO Mic capture");
            eprintln!("  mic probe [seconds] [input]      measure the level of an input (default: {DEFAULT_PROBE})");
            bail!("invalid command")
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
        let value = rest.next().with_context(|| format!("missing value for {flag}"))?;
        match flag.as_str() {
            "--port" => cfg.control_port = value.parse().context("invalid --port")?,
            "--udp" => cfg.udp_port = value.parse().context("invalid --udp")?,
            "--max-buffer" => cfg.max_buffer_ms = value.parse().context("invalid --max-buffer")?,
            "--gain" => cfg.gain_db = value.parse().context("invalid --gain")?,
            "--enhance" => {
                cfg.enhance_voice = match value.as_str() {
                    "on" => true,
                    "off" => false,
                    _ => bail!("--enhance takes on or off"),
                }
            }
            "--noise" => cfg.noise_reduction = parse_noise(value)?,
            "--out" => cfg.output = value.clone(),
            other => bail!("unknown option: {other}"),
        }
    }
    let phone = cfg
        .validate()
        .with_context(|| format!("settings in {}", path.display()))?;

    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    ctrlc::set_handler(move || {
        println!("Ctrl+C: stopping...");
        flag.store(true, Ordering::Relaxed);
    })?;

    // Check the output right at startup (clear error if VB-CABLE is missing); during use it is
    // only open while the phone is connected.
    let device = audio::find_output_device(&cfg.output)?;
    println!("Output: {}", audio::device_name(&device));
    if cfg.gain_db != 0.0 {
        println!("Gain: {:+.1} dB", cfg.gain_db);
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
                println!("Enhance voice: on (noise reduction {})", cfg.noise_reduction.name());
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

/// Opens the output and returns the producer the audio blocks should be written to.
fn open_output(device_name: &str) -> Result<(audio::Output, HeapProd<f32>)> {
    let device = audio::find_output_device(device_name)?;
    let (prod, cons) = HeapRb::<f32>::new(audio::SOURCE_RATE as usize).split(); // 1 s of headroom
    let out = audio::start(&device, cons, PREFILL_MS)?;
    println!(
        "Output: {} ({} Hz, {} channel(s))",
        audio::device_name(&device),
        out.device_rate,
        out.device_channels
    );
    Ok((out, prod))
}

/// Update diagnostics: asks GitHub and, with `download`, downloads the latest installer and
/// checks its SHA-256 (without installing).
fn check_update(download: bool) -> Result<()> {
    use mic::update;
    println!("This program's version: {}", update::CURRENT);
    let release = update::latest()?;
    println!("Latest published version: {}", release.version);
    println!("  page:      {}", release.page_url);
    println!("  installer: {}", release.setup_url);
    if release.version > update::Version::current() {
        println!("A newer version is available.");
    } else {
        println!("This program is already up to date.");
    }
    if download {
        let start = Instant::now();
        let path = update::download(&release, |_, _| {})?;
        println!(
            "Downloaded and verified (SHA-256 matches) in {:.1} s: {}",
            start.elapsed().as_secs_f64(),
            path.display()
        );
    }
    Ok(())
}

fn find() -> Result<()> {
    let cfg = Config::load_or_create(&Config::default_path()?)?;
    let local = mic::discover::local_ipv4().context("could not find the PC's IP address on the network")?;
    let preferred = cfg.phone_ip.parse().ok();
    let nets: Vec<String> = mic::discover::local_networks().iter().map(|ip| format!("{ip}/24")).collect();
    println!(
        "PC at {local} (default route). Looking for WO Mic on port {} in the networks: {}",
        cfg.control_port,
        nets.join(", ")
    );
    let start = Instant::now();
    let mut found = mic::discover::find_phones(cfg.control_port, preferred);
    let default_port = Config::default().control_port;
    if found.is_empty() && cfg.control_port != default_port {
        println!("Nothing on port {}. Trying the default port {default_port}...", cfg.control_port);
        found = mic::discover::find_phones(default_port, preferred);
        if !found.is_empty() {
            println!("Phone on port {default_port}: set control_port in mic.toml (or in Advanced).");
        }
    }
    println!("Search took {:.1} s.", start.elapsed().as_secs_f64());
    if found.is_empty() {
        println!("No phone found. Is WO Mic started, on the Wi-Fi of the same network?");
        println!("Also check that the control port ({}) matches the app's.", cfg.control_port);
    }
    for ip in found {
        println!("  WO Mic found at {ip}");
    }
    Ok(())
}

/// Value of a `--name value` option at any position.
fn flag<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).map(String::as_str)
}

/// How blocks are handed to the buffer in `pace`.
struct Pacing {
    /// 1.0 = exact 20 ms rhythm; 1.004 = phone 0.4% faster.
    speed: f64,
    /// Buffer limit, same as the network client's (drops the block above it).
    max_buffer_ms: Option<u32>,
    /// Show the buffer state every second.
    report: bool,
}

impl Pacing {
    const PLAIN: Pacing = Pacing { speed: 1.0, max_buffer_ms: None, report: false };
}

/// Sends the blocks every 20 ms, as the network would, and waits for the buffer to drain.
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
                "  {:4.0} s | buffer {:5.1} ms | dropped {:3} | underruns {:3} | correction {:+6} ppm",
                start.elapsed().as_secs_f64(),
                ms(prod.occupied_len()),
                dropped,
                out.stats.underruns.load(Ordering::Relaxed),
                out.stats.correction_ppm.load(Ordering::Relaxed),
            );
        }
        // Schedule on the absolute clock so delays do not add up.
        let due = start + Duration::from_micros((interval_us * sent as f64) as u64);
        if let Some(wait) = due.checked_duration_since(Instant::now()) {
            std::thread::sleep(wait);
        }
    }
    std::thread::sleep(Duration::from_millis(PREFILL_MS as u64 + 50));
    println!(
        "Done. Blocks: {sent}, dropped: {dropped}, underruns: {}, left in the buffer: {} samples",
        out.stats.underruns.load(Ordering::Relaxed),
        prod.occupied_len()
    );
}

fn tone(device_name: &str, secs: u64, speed: f64, max_buffer_ms: u32) -> Result<()> {
    let (out, mut prod) = open_output(device_name)?;
    println!("Playing 440 Hz for {secs} s (simulated phone speed: {speed})...");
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

/// `--noise` value: light, medium or strong (the old Portuguese names also work).
fn parse_noise(value: &str) -> Result<mic::dsp::NoiseReduction> {
    mic::dsp::NoiseReduction::from_name(value).context("--noise takes light, medium or strong")
}

/// Reads the UDP datagrams exported by tshark (`-e data.data`), decodes the Opus and plays it.
/// `enhance`: `Some(level)` applies Enhance voice with that noise reduction.
fn replay(file: &str, device_name: &str, enhance: Option<mic::dsp::NoiseReduction>) -> Result<()> {
    let text = std::fs::read_to_string(file).with_context(|| format!("could not read {file}"))?;
    let datagrams: Vec<Vec<u8>> = text.lines().filter_map(|l| hex_decode(l.trim())).collect();

    let mut decoder = opus::Decoder::new(audio::SOURCE_RATE, opus::Channels::Mono)?;
    let mut blocks = Vec::new();
    let mut last_seq: Option<u16> = None;
    let mut lost = 0u32;
    for d in &datagrams {
        let Some(pkt) = protocol::parse_audio(d) else { continue };
        if let Some(prev) = last_seq {
            // Missing packets: Opus itself "invents" the stretch (packet loss concealment).
            for _ in 1..pkt.seq.wrapping_sub(prev) {
                let mut pcm = vec![0f32; BLOCK];
                let n = decoder.decode_float(&[], &mut pcm, false)?;
                pcm.truncate(n);
                blocks.push(pcm);
                lost += 1;
            }
        }
        last_seq = Some(pkt.seq);
        let mut pcm = vec![0f32; BLOCK * 6]; // room for up to 120 ms
        let n = decoder.decode_float(pkt.opus, &mut pcm, false)?;
        pcm.truncate(n);
        blocks.push(pcm);
    }
    if blocks.is_empty() {
        bail!("no WO Mic audio packets in {file}");
    }
    if let Some(noise) = enhance {
        println!("Enhance voice: on (noise reduction {})", noise.name());
        let mut enhancer = mic::dsp::VoiceEnhancer::new();
        enhancer.set_noise_reduction(noise);
        let mut out = Vec::new();
        for block in &blocks {
            enhancer.process(block, &mut out);
        }
        blocks = out.chunks(BLOCK).map(<[f32]>::to_vec).collect();
    }
    println!(
        "{} packets decoded ({} lost), {:.2} s of audio",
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
