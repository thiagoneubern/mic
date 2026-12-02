//! Saida de audio: toca amostras mono 48 kHz (f32) num dispositivo do Windows via cpal/WASAPI.
//!
//! A rede (ou um gerador de teste) escreve no `Producer` de um ring buffer; o callback de
//! audio le do `Consumer`. Um jitter buffer simples segura o inicio da reproducao ate haver
//! `prefill_ms` de audio acumulado e volta a acumular quando o buffer esvazia (underrun).

use std::sync::Arc;
use std::sync::atomic::{AtomicI32, AtomicU64, Ordering};

use anyhow::{Context, Result, anyhow};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, FromSample, OutputCallbackInfo, SampleFormat, SizedSample, StreamConfig};
use ringbuf::HeapCons;
use ringbuf::traits::{Consumer, Observer};

/// Taxa do audio que chega do WO Mic (Opus 48 kHz mono).
pub const SOURCE_RATE: u32 = 48_000;

/// Contadores lidos pela thread principal enquanto o audio toca.
#[derive(Default)]
pub struct Stats {
    pub underruns: AtomicU64,
    pub frames_played: AtomicU64,
    /// Ajuste de velocidade atual em partes por milhao (+ = tocando mais rapido).
    pub correction_ppm: AtomicI32,
    /// O stream morreu (dispositivo removido, desativado ou invalidado); precisa ser recriado.
    failure: std::sync::Mutex<Option<String>>,
}

impl Stats {
    /// Erros graves do cpal marcam a saida como falha. `Xrun` (engasgo), `DeviceChanged`
    /// (rota padrao mudou, o stream segue) e `RealtimeDenied` (sem prioridade de tempo real)
    /// nao interrompem o audio (documentacao de `cpal::ErrorKind`).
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
    /// `Some(motivo)` se a saida parou de funcionar e precisa ser reaberta.
    pub fn failure(&self) -> Option<String> {
        self.stats.failure.lock().ok().and_then(|f| f.clone())
    }
}

/// Mantem o stream vivo; ao ser descartado, o audio para.
pub struct Output {
    _stream: cpal::Stream,
    pub stats: Arc<Stats>,
    pub device_rate: u32,
    pub device_channels: u16,
}

/// Lista os dispositivos de saida (nome e configuracao padrao).
pub fn list_output_devices() -> Result<()> {
    let host = cpal::default_host();
    println!("Host: {}", host.id().name());
    let default_id = host.default_output_device().and_then(|d| d.id().ok());
    for device in host.output_devices()? {
        let mut name = device_name(&device);
        if default_id.is_some() && device.id().ok() == default_id {
            name.push_str("   <== saida padrao do Windows");
        }
        match device.default_output_config() {
            Ok(cfg) => println!(
                "  - {name}\n      {} Hz, {} canal(is), {:?}",
                cfg.sample_rate(),
                cfg.channels(),
                cfg.sample_format()
            ),
            Err(e) => println!("  - {name}\n      (sem config padrao: {e})"),
        }
    }
    Ok(())
}

/// Nomes de todos os dispositivos de saida, na ordem do Windows.
pub fn output_device_names() -> Vec<String> {
    cpal::default_host()
        .output_devices()
        .map(|devices| devices.map(|d| device_name(&d)).collect())
        .unwrap_or_default()
}

/// Saida padrao do Windows (normalmente os alto-falantes ou fones).
pub fn default_output_device() -> Option<Device> {
    cpal::default_host().default_output_device()
}

/// Procura um dispositivo de saida cujo nome contenha `needle` (sem diferenciar maiusculas).
pub fn find_output_device(needle: &str) -> Result<Device> {
    let host = cpal::default_host();
    let needle = needle.to_lowercase();
    host.output_devices()?
        .find(|d| device_name(d).to_lowercase().contains(&needle))
        .ok_or_else(|| anyhow!("dispositivo de saida contendo \"{needle}\" nao encontrado"))
}

/// Diagnostico: grava `secs` segundos de um dispositivo de entrada (ex.: "CABLE Output")
/// e imprime o nivel em dB a cada 0,5 s.
pub fn probe_input(needle: &str, secs: u64) -> Result<()> {
    use std::sync::Mutex;

    let host = cpal::default_host();
    let lower = needle.to_lowercase();
    let device = host
        .input_devices()?
        .find(|d| device_name(d).to_lowercase().contains(&lower))
        .ok_or_else(|| anyhow!("dispositivo de entrada contendo \"{needle}\" nao encontrado"))?;
    let supported = device.default_input_config()?;
    if supported.sample_format() != SampleFormat::F32 {
        return Err(anyhow!("probe so suporta entrada F32"));
    }
    let config: StreamConfig = supported.into();
    let channels = config.channels as usize;
    let window = config.sample_rate as usize / 2;
    println!("Entrada: {} ({} Hz)", device_name(&device), config.sample_rate);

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
        |err| eprintln!("erro na entrada: {err}"),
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
        .unwrap_or_else(|_| "<sem nome>".into())
}

/// Inicia a reproducao no `device`, consumindo amostras mono 48 kHz de `source`.
pub fn start(device: &Device, source: HeapCons<f32>, prefill_ms: u32) -> Result<Output> {
    let supported = device
        .default_output_config()
        .context("falha ao obter a configuracao padrao do dispositivo")?;
    let format = supported.sample_format();
    let config: StreamConfig = supported.into();
    let stats = Arc::new(Stats::default());

    let stream = match format {
        SampleFormat::F32 => build::<f32>(device, &config, source, prefill_ms, stats.clone()),
        SampleFormat::I16 => build::<i16>(device, &config, source, prefill_ms, stats.clone()),
        SampleFormat::I32 => build::<i32>(device, &config, source, prefill_ms, stats.clone()),
        other => Err(anyhow!("formato de amostra nao suportado: {other}")),
    }?;
    stream.play().context("falha ao iniciar o stream")?;

    Ok(Output {
        _stream: stream,
        stats,
        device_rate: config.sample_rate,
        device_channels: config.channels,
    })
}

/// Compensa a diferenca entre o relogio do celular e o da placa de som.
///
/// Controle proporcional-integral sobre o nivel do buffer (em ms): acima do alvo, toca um
/// pouco mais rapido; abaixo, um pouco mais devagar. Assim a latencia fica estavel sem
/// descartar audio (estalo) nem esvaziar o buffer (soluco). A variacao maxima, 0,5%, nao e
/// perceptivel na voz.
struct DriftControl {
    target_ms: f64,
    /// Nivel suavizado: os pacotes chegam a cada 20 ms, entao o nivel bruto oscila.
    smoothed_ms: f64,
    /// Parte integral: aprende a diferenca constante entre os relogios.
    integral: f64,
}

impl DriftControl {
    /// Correcao por ms de erro (200 ppm/ms: 20 ms acima do alvo = +0,4%).
    const KP: f64 = 200e-6;
    /// Integracao do erro (20 ppm por ms de erro a cada segundo).
    const KI: f64 = 20e-6;
    const MAX: f64 = 0.005;
    /// Constante de tempo da suavizacao do nivel, em segundos.
    const SMOOTHING_S: f64 = 1.0;

    fn new(target_ms: f64) -> Self {
        Self { target_ms, smoothed_ms: target_ms, integral: 0.0 }
    }

    /// Depois de reencher o buffer: recomeca a media, mas mantem o que ja aprendeu da deriva.
    fn restart(&mut self) {
        self.smoothed_ms = self.target_ms;
    }

    /// Recebe o nivel atual e o tempo desde a ultima chamada; devolve a correcao (ex.: 0.002).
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
    // Reamostragem linear: converte 48 kHz para a taxa do dispositivo e, com a correcao de
    // deriva, toca um pouco mais rapido ou mais devagar.
    let base_step = SOURCE_RATE as f64 / device_rate;
    let mut drift = DriftControl::new(prefill_ms as f64 + 10.0);

    let mut buffering = true;
    let mut phase = 0.0f64; // posicao fracionaria entre `prev` e `next`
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
                            // Acabou o audio: silencio e volta a acumular.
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
                eprintln!("erro no stream de audio: {err}");
                error_stats.record_error(&err);
            },
            None,
        )
        .context("falha ao criar o stream de saida")
}

#[cfg(test)]
mod tests {
    use super::DriftControl;

    /// Simula `secs` segundos com o celular `speed` vezes mais rapido que a placa de som.
    /// Devolve o nivel final do buffer (ms) e a correcao final.
    fn simulate(speed: f64, secs: f64) -> (f64, f64) {
        let dt = 0.01; // callbacks de 10 ms
        let mut ctl = DriftControl::new(70.0);
        let mut buffered_ms = 70.0;
        let mut correction = 0.0;
        let mut t = 0.0;
        while t < secs {
            correction = ctl.update(buffered_ms, dt);
            // Entra `speed` ms de audio por ms real; sai (1 + correcao).
            buffered_ms += 1000.0 * dt * (speed - (1.0 + correction));
            assert!(buffered_ms > 20.0 && buffered_ms < 150.0, "buffer saiu da faixa: {buffered_ms} ms em {t} s");
            t += dt;
        }
        (buffered_ms, correction)
    }

    #[test]
    fn converges_with_fast_phone() {
        let (ms, corr) = simulate(1.004, 120.0);
        assert!((ms - 70.0).abs() < 3.0, "nivel {ms}");
        assert!((corr - 0.004).abs() < 0.0003, "correcao {corr}");
    }

    #[test]
    fn converges_with_slow_phone() {
        let (ms, corr) = simulate(0.996, 120.0);
        assert!((ms - 70.0).abs() < 3.0, "nivel {ms}");
        assert!((corr + 0.004).abs() < 0.0003, "correcao {corr}");
    }

    #[test]
    fn stays_put_with_matching_clocks() {
        let (ms, corr) = simulate(1.0, 60.0);
        assert!((ms - 70.0).abs() < 0.5);
        assert!(corr.abs() < 1e-5);
    }
}