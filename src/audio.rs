//! Audio output: plays 48 kHz mono samples (f32) on a Windows device through cpal/WASAPI.
//!
//! The network (or a test generator) writes into the `Producer` of a ring buffer; the audio
//! callback reads from the `Consumer`. A simple jitter buffer holds playback back until
//! `prefill_ms` of audio has built up, and builds up again when the buffer runs dry (underrun).

use std::sync::Arc;
use std::sync::atomic::{AtomicI32, AtomicU64, Ordering};

use anyhow::{Context, Result, anyhow};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, FromSample, OutputCallbackInfo, SampleFormat, SizedSample, StreamConfig};
use ringbuf::HeapCons;
use ringbuf::traits::{Consumer, Observer};

use crate::i18n::{pick, t};

/// Rate of the audio coming from WO Mic (Opus 48 kHz mono).
pub const SOURCE_RATE: u32 = 48_000;

/// Counters read by the main thread while audio plays.
#[derive(Default)]
pub struct Stats {
    pub underruns: AtomicU64,
    pub frames_played: AtomicU64,
    /// Current speed adjustment in parts per million (+ = playing faster).
    pub correction_ppm: AtomicI32,
    /// The stream died (device removed, disabled or invalidated); it must be recreated.
    failure: std::sync::Mutex<Option<String>>,
}

impl Stats {
    /// Serious cpal errors mark the output as failed. `Xrun` (glitch), `DeviceChanged` (the
    /// default route changed, the stream goes on) and `RealtimeDenied` (no real-time priority)
    /// do not stop the audio (see the `cpal::ErrorKind` documentation).
    fn record_error(&self, err: &cpal::Error) {
        use cpal::ErrorKind::{DeviceChanged, RealtimeDenied, Xrun};
        if matches!(err.kind(), Xrun | DeviceChanged | RealtimeDenied) {
            return;
        }
        if let Ok(mut f) = self.failure.lock()
            && f.is_none()
        {
            *f = Some(err.to_string());
        }
    }
}

impl Output {
    /// `Some(reason)` if the output stopped working and must be reopened.
    pub fn failure(&self) -> Option<String> {
        self.stats.failure.lock().ok().and_then(|f| f.clone())
    }
}

/// Keeps the stream alive; when dropped, the audio stops.
pub struct Output {
    _stream: cpal::Stream,
    pub stats: Arc<Stats>,
    pub device_rate: u32,
    pub device_channels: u16,
}

/// Lists the output devices (name and default configuration).
pub fn list_output_devices() -> Result<()> {
    let host = cpal::default_host();
    println!("Host: {}", host.id().name());
    let default_id = host.default_output_device().and_then(|d| d.id().ok());
    for device in host.output_devices()? {
        let mut name = device_name(&device);
        if default_id.is_some() && device.id().ok() == default_id {
            name.push_str("   <== Windows default output");
        }
        match device.default_output_config() {
            Ok(cfg) => println!(
                "  - {name}\n      {} Hz, {} channel(s), {:?}",
                cfg.sample_rate(),
                cfg.channels(),
                cfg.sample_format()
            ),
            Err(e) => println!("  - {name}\n      (no default config: {e})"),
        }
    }
    Ok(())
}

/// Names of all output devices, in Windows' order.
pub fn output_device_names() -> Vec<String> {
    cpal::default_host()
        .output_devices()
        .map(|devices| devices.map(|d| device_name(&d)).collect())
        .unwrap_or_default()
}

/// Windows' default output (usually the speakers or headphones).
pub fn default_output_device() -> Option<Device> {
    cpal::default_host().default_output_device()
}

/// Finds an output device whose name contains `needle` (case-insensitive).
pub fn find_output_device(needle: &str) -> Result<Device> {
    let host = cpal::default_host();
    let lower = needle.to_lowercase();
    host.output_devices()?
        .find(|d| device_name(d).to_lowercase().contains(&lower))
        .ok_or_else(|| {
            anyhow!(pick(
                format!("no output device containing \"{needle}\" was found"),
                format!("dispositivo de saída contendo \"{needle}\" não encontrado")
            ))
        })
}

/// Diagnostics: records `secs` seconds from an input device (e.g. "CABLE Output") and prints
/// the level in dB every 0.5 s.
pub fn probe_input(needle: &str, secs: u64) -> Result<()> {
    use std::sync::Mutex;

    let host = cpal::default_host();
    let lower = needle.to_lowercase();
    let device = host
        .input_devices()?
        .find(|d| device_name(d).to_lowercase().contains(&lower))
        .ok_or_else(|| anyhow!("no input device containing \"{needle}\" was found"))?;
    let supported = device.default_input_config()?;
    if supported.sample_format() != SampleFormat::F32 {
        return Err(anyhow!("probe only supports F32 input"));
    }
    let config: StreamConfig = supported.into();
    let channels = config.channels as usize;
    let window = config.sample_rate as usize / 2;
    println!("Input: {} ({} Hz)", device_name(&device), config.sample_rate);

    let levels = Arc::new(Mutex::new(Vec::<f32>::new()));
    let sink = levels.clone();
    let (mut acc, mut count) = (0f64, 0usize);
    let stream = device.build_input_stream(
        config,
        move |data: &[f32], _: &cpal::InputCallbackInfo| {
            for frame in data.chunks(channels) {
                acc += (frame[0] as f64).powi(2);
                count += 1;
                if count == window {
                    let db = 10.0 * (acc / count as f64 + 1e-12).log10();
                    sink.lock().unwrap().push(db as f32);
                    (acc, count) = (0.0, 0);
                }
            }
        },
        |err| eprintln!("input error: {err}"),
        None,
    )?;
    stream.play()?;
    std::thread::sleep(std::time::Duration::from_secs(secs));
    drop(stream);

    for (i, db) in levels.lock().unwrap().iter().enumerate() {
        let bar = "#".repeat(((db + 80.0) / 2.0).max(0.0) as usize);
        println!("{:5.1}s {:7.1} dB {bar}", i as f32 * 0.5, db);
    }
    Ok(())
}

pub fn device_name(device: &Device) -> String {
    device
        .description()
        .map(|d| d.to_string())
        .unwrap_or_else(|_| "<no name>".into())
}

/// Starts playback on `device`, consuming 48 kHz mono samples from `source`.
pub fn start(device: &Device, source: HeapCons<f32>, prefill_ms: u32) -> Result<Output> {
    let supported = device.default_output_config().context(t(
        "could not get the device's default configuration",
        "falha ao obter a configuração padrão do dispositivo",
    ))?;
    let format = supported.sample_format();
    let config: StreamConfig = supported.into();
    let stats = Arc::new(Stats::default());

    let stream = match format {
        SampleFormat::F32 => build::<f32>(device, &config, source, prefill_ms, stats.clone()),
        SampleFormat::I16 => build::<i16>(device, &config, source, prefill_ms, stats.clone()),
        SampleFormat::I32 => build::<i32>(device, &config, source, prefill_ms, stats.clone()),
        other => Err(anyhow!(pick(
            format!("unsupported sample format: {other}"),
            format!("formato de amostra não suportado: {other}")
        ))),
    }?;
    stream.play().context(t("could not start the audio stream", "falha ao iniciar o stream de áudio"))?;

    Ok(Output {
        _stream: stream,
        stats,
        device_rate: config.sample_rate,
        device_channels: config.channels,
    })
}

/// Compensates for the difference between the phone's clock and the sound card's.
///
/// Proportional-integral control over the buffer level (in ms): above the target it plays a
/// little faster; below it, a little slower. That keeps latency steady without dropping audio
/// (a click) or draining the buffer (a hiccup). The maximum change, 0.5%, is not noticeable in
/// speech.
struct DriftControl {
    target_ms: f64,
    /// Smoothed level: packets arrive every 20 ms, so the raw level oscillates.
    smoothed_ms: f64,
    /// Integral part: learns the constant difference between the clocks.
    integral: f64,
}

impl DriftControl {
    /// Correction per ms of error (200 ppm/ms: 20 ms above the target = +0.4%).
    const KP: f64 = 200e-6;
    /// Error integration (20 ppm per ms of error every second).
    const KI: f64 = 20e-6;
    const MAX: f64 = 0.005;
    /// Time constant of the level smoothing, in seconds.
    const SMOOTHING_S: f64 = 1.0;

    fn new(target_ms: f64) -> Self {
        Self { target_ms, smoothed_ms: target_ms, integral: 0.0 }
    }

    /// After refilling the buffer: restarts the average but keeps what it learned about the drift.
    fn restart(&mut self) {
        self.smoothed_ms = self.target_ms;
    }

    /// Takes the current level and the time since the last call; returns the correction (e.g. 0.002).
    fn update(&mut self, buffered_ms: f64, dt_s: f64) -> f64 {
        let alpha = (dt_s / Self::SMOOTHING_S).min(1.0);
        self.smoothed_ms += alpha * (buffered_ms - self.smoothed_ms);
        let error = self.smoothed_ms - self.target_ms;
        self.integral = (self.integral + Self::KI * error * dt_s).clamp(-Self::MAX, Self::MAX);
        (Self::KP * error + self.integral).clamp(-Self::MAX, Self::MAX)
    }
}

fn build<T>(
    device: &Device,
    config: &StreamConfig,
    mut source: HeapCons<f32>,
    prefill_ms: u32,
    stats: Arc<Stats>,
) -> Result<cpal::Stream>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = config.channels as usize;
    let device_rate = config.sample_rate as f64;
    let prefill = (SOURCE_RATE as usize * prefill_ms as usize) / 1000;
    // Linear resampling: converts 48 kHz to the device rate and, with the drift correction,
    // plays a little faster or slower.
    let base_step = SOURCE_RATE as f64 / device_rate;
    let mut drift = DriftControl::new(prefill_ms as f64 + 10.0);

    let mut buffering = true;
    let mut phase = 0.0f64; // fractional position between `prev` and `next`
    let mut prev = 0.0f32;
    let mut next = 0.0f32;

    let error_stats = stats.clone();
    let callback = move |data: &mut [T], _: &OutputCallbackInfo| {
        if buffering && source.occupied_len() >= prefill.max(1) {
            buffering = false;
            drift.restart();
        }
        let frames = data.len() / channels;
        let step = if buffering {
            base_step
        } else {
            let buffered_ms = source.occupied_len() as f64 * 1000.0 / SOURCE_RATE as f64;
            let correction = drift.update(buffered_ms, frames as f64 / device_rate);
            stats.correction_ppm.store((correction * 1e6) as i32, Ordering::Relaxed);
            base_step * (1.0 + correction)
        };
        for frame in data.chunks_mut(channels) {
            let value = if buffering {
                0.0
            } else {
                phase += step;
                while phase >= 1.0 {
                    phase -= 1.0;
                    prev = next;
                    match source.try_pop() {
                        Some(s) => next = s,
                        None => {
                            // Out of audio: silence, and build up again.
                            buffering = true;
                            stats.underruns.fetch_add(1, Ordering::Relaxed);
                            prev = 0.0;
                            next = 0.0;
                            phase = 0.0;
                            break;
                        }
                    }
                }
                prev + (next - prev) * phase as f32
            };
            let sample = T::from_sample(value);
            frame.iter_mut().for_each(|s| *s = sample);
        }
        stats.frames_played.fetch_add(frames as u64, Ordering::Relaxed);
    };

    device
        .build_output_stream(
            *config,
            callback,
            move |err| {
                eprintln!("audio stream error: {err}");
                error_stats.record_error(&err);
            },
            None,
        )
        .context(t("could not create the output stream", "falha ao criar o stream de saída"))
}

#[cfg(test)]
mod tests {
    use super::DriftControl;

    /// Simulates `secs` seconds with the phone `speed` times faster than the sound card.
    /// Returns the final buffer level (ms) and the final correction.
    fn simulate(speed: f64, secs: f64) -> (f64, f64) {
        let dt = 0.01; // 10 ms callbacks
        let mut ctl = DriftControl::new(70.0);
        let mut buffered_ms = 70.0;
        let mut correction = 0.0;
        let mut t = 0.0;
        while t < secs {
            correction = ctl.update(buffered_ms, dt);
            // `speed` ms of audio comes in per real ms; (1 + correction) goes out.
            buffered_ms += 1000.0 * dt * (speed - (1.0 + correction));
            assert!(buffered_ms > 20.0 && buffered_ms < 150.0, "buffer out of range: {buffered_ms} ms at {t} s");
            t += dt;
        }
        (buffered_ms, correction)
    }

    #[test]
    fn converges_with_fast_phone() {
        let (ms, corr) = simulate(1.004, 120.0);
        assert!((ms - 70.0).abs() < 3.0, "level {ms}");
        assert!((corr - 0.004).abs() < 0.0003, "correction {corr}");
    }

    #[test]
    fn converges_with_slow_phone() {
        let (ms, corr) = simulate(0.996, 120.0);
        assert!((ms - 70.0).abs() < 3.0, "level {ms}");
        assert!((corr + 0.004).abs() < 0.0003, "correction {corr}");
    }

    #[test]
    fn stays_put_with_matching_clocks() {
        let (ms, corr) = simulate(1.0, 60.0);
        assert!((ms - 70.0).abs() < 0.5);
        assert!(corr.abs() < 1e-5);
    }
}
