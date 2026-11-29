//! "Melhorar voz": tratamento do audio do celular antes de ir para o microfone virtual.
//!
//!   filtro de graves (80 Hz) -> reducao de ruido (RNNoise) -> nivelador de volume
//!
//! Tudo em 48 kHz mono, a taxa do WO Mic. A reducao de ruido usa o `nnnoiseless`, traducao
//! para Rust do RNNoise da Xiph (https://gitlab.xiph.org/xiph/rnnoise), que tambem informa a
//! probabilidade de haver voz em cada bloco; o nivelador so se ajusta quando ha voz, para nao
//! aumentar o ruido nas pausas.

use nnnoiseless::DenoiseState;

use crate::audio::SOURCE_RATE;

/// Tamanho do bloco do RNNoise: 480 amostras = 10 ms a 48 kHz.
pub const FRAME: usize = DenoiseState::FRAME_SIZE;

/// Filtro passa-altas de 2a ordem (biquad, formulas do "Audio EQ Cookbook" de R. Bristow-Johnson).
pub struct HighPass {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: f32,
    z2: f32,
}

impl HighPass {
    pub fn new(cutoff_hz: f32, sample_rate: f32) -> Self {
        let w0 = 2.0 * std::f32::consts::PI * cutoff_hz / sample_rate;
        let (sin, cos) = w0.sin_cos();
        let alpha = sin / (2.0 * std::f32::consts::FRAC_1_SQRT_2); // Q = 0,707 (Butterworth)
        let a0 = 1.0 + alpha;
        Self {
            b0: (1.0 + cos) / 2.0 / a0,
            b1: -(1.0 + cos) / a0,
            b2: (1.0 + cos) / 2.0 / a0,
            a1: -2.0 * cos / a0,
            a2: (1.0 - alpha) / a0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    pub fn process(&mut self, samples: &mut [f32]) {
        // Forma direta II transposta.
        for x in samples {
            let y = self.b0 * *x + self.z1;
            self.z1 = self.b1 * *x - self.a1 * y + self.z2;
            self.z2 = self.b2 * *x - self.a2 * y;
            *x = y;
        }
    }
}

/// Nivelador automatico de volume: leva a voz para um nivel constante.
pub struct Leveler {
    gain: f32,
}

impl Leveler {
    /// Nivel alvo da voz: -20 dBFS (RMS).
    const TARGET_RMS: f32 = 0.1;
    /// Limites do ajuste: -6 dB a +12 dB.
    const MIN_GAIN: f32 = 0.5;
    const MAX_GAIN: f32 = 4.0;
    /// Velocidade por bloco de 10 ms: abaixa rapido (evita estourar), sobe devagar.
    const ATTACK: f32 = 0.3;
    const RELEASE: f32 = 0.03;
    /// Probabilidade minima de voz para ajustar o ganho.
    const VOICE: f32 = 0.6;

    pub fn new() -> Self {
        Self { gain: 1.0 }
    }

    pub fn gain(&self) -> f32 {
        self.gain
    }

    /// Ajusta um bloco. `voice` e a probabilidade de haver voz (0 a 1).
    pub fn process(&mut self, block: &mut [f32], voice: f32) {
        let rms = (block.iter().map(|x| x * x).sum::<f32>() / block.len().max(1) as f32).sqrt();
        if voice >= Self::VOICE && rms > 1e-4 {
            let wanted = (Self::TARGET_RMS / rms).clamp(Self::MIN_GAIN, Self::MAX_GAIN);
            let speed = if wanted < self.gain { Self::ATTACK } else { Self::RELEASE };
            self.gain += (wanted - self.gain) * speed;
        }
        block.iter_mut().for_each(|x| *x *= self.gain);
    }
}

impl Default for Leveler {
    fn default() -> Self {
        Self::new()
    }
}

/// Cadeia completa. Recebe blocos de qualquer tamanho e devolve o audio tratado em blocos de
/// 10 ms (pode atrasar ate 10 ms enquanto completa um bloco).
pub struct VoiceEnhancer {
    high_pass: HighPass,
    denoise: Box<DenoiseState<'static>>,
    leveler: Leveler,
    pending: Vec<f32>,
    frame_in: [f32; FRAME],
    frame_out: [f32; FRAME],
}

impl VoiceEnhancer {
    pub fn new() -> Self {
        Self {
            high_pass: HighPass::new(80.0, SOURCE_RATE as f32),
            denoise: DenoiseState::new(),
            leveler: Leveler::new(),
            pending: Vec::with_capacity(FRAME * 4),
            frame_in: [0.0; FRAME],
            frame_out: [0.0; FRAME],
        }
    }

    /// Trata `input` (escala -1..1) e acrescenta o resultado em `output`.
    pub fn process(&mut self, input: &[f32], output: &mut Vec<f32>) {
        self.pending.extend_from_slice(input);
        let mut used = 0;
        while self.pending.len() - used >= FRAME {
            let block = &self.pending[used..used + FRAME];
            // O RNNoise trabalha na escala de 16 bits.
            for (dst, src) in self.frame_in.iter_mut().zip(block) {
                *dst = src * 32768.0;
            }
            self.high_pass.process(&mut self.frame_in);
            let voice = self.denoise.process_frame(&mut self.frame_out, &self.frame_in);
            self.frame_out.iter_mut().for_each(|x| *x /= 32768.0);
            self.leveler.process(&mut self.frame_out, voice);
            output.extend_from_slice(&self.frame_out);
            used += FRAME;
        }
        self.pending.drain(..used);
    }

    /// Ganho atual do nivelador (para diagnostico).
    pub fn leveler_gain(&self) -> f32 {
        self.leveler.gain()
    }
}

impl Default for VoiceEnhancer {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(freq: f32, amp: f32, len: usize) -> Vec<f32> {
        (0..len)
            .map(|n| amp * (2.0 * std::f32::consts::PI * freq * n as f32 / 48_000.0).sin())
            .collect()
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt()
    }

    fn db(ratio: f32) -> f32 {
        20.0 * ratio.log10()
    }

    #[test]
    fn high_pass_cuts_rumble_and_keeps_voice() {
        for (freq, min_db, max_db) in [(30.0, -40.0, -12.0), (1000.0, -0.5, 0.5)] {
            let mut x = sine(freq, 0.5, 48_000);
            let before = rms(&x[24_000..]);
            HighPass::new(80.0, 48_000.0).process(&mut x);
            let change = db(rms(&x[24_000..]) / before);
            assert!((min_db..=max_db).contains(&change), "{freq} Hz: {change:.1} dB");
        }
    }

    #[test]
    fn leveler_raises_quiet_voice_and_ignores_silence() {
        let mut lv = Leveler::new();
        for _ in 0..300 {
            let mut block = sine(300.0, 0.02, FRAME); // voz baixa (~-37 dBFS)
            lv.process(&mut block, 0.9);
        }
        assert!((lv.gain() - Leveler::MAX_GAIN).abs() < 0.01, "ganho {}", lv.gain());

        let mut lv = Leveler::new();
        for _ in 0..300 {
            let mut block = sine(300.0, 0.02, FRAME);
            lv.process(&mut block, 0.1); // sem voz: nao mexe
        }
        assert_eq!(lv.gain(), 1.0);
    }

    #[test]
    fn leveler_lowers_loud_voice_quickly() {
        let mut lv = Leveler::new();
        for _ in 0..20 {
            let mut block = sine(300.0, 0.9, FRAME); // muito alto
            lv.process(&mut block, 0.9);
        }
        assert!(lv.gain() < 0.6, "ganho {}", lv.gain());
    }

    #[test]
    fn denoise_reduces_steady_noise() {
        // Ruido branco deterministico (gerador congruencial), ~-32 dBFS.
        let mut seed = 12345u32;
        let noise: Vec<f32> = (0..48_000 * 3)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (seed as f32 / u32::MAX as f32 - 0.5) * 0.08
            })
            .collect();
        let mut out = Vec::new();
        let mut enh = VoiceEnhancer::new();
        for chunk in noise.chunks(960) {
            enh.process(chunk, &mut out);
        }
        let change = db(rms(&out[48_000..]) / rms(&noise[48_000..]));
        assert!(change < -10.0, "reducao de so {change:.1} dB");
    }

    #[test]
    fn keeps_sample_count() {
        let mut out = Vec::new();
        let mut enh = VoiceEnhancer::new();
        enh.process(&[0.0; 960], &mut out);
        assert_eq!(out.len(), 960);
        enh.process(&[0.0; 700], &mut out); // 700 + 0 pendentes -> 1 bloco, sobra 220
        assert_eq!(out.len(), 960 + 480);
        enh.process(&[0.0; 260], &mut out); // 220 + 260 = 480 -> mais 1 bloco
        assert_eq!(out.len(), 960 + 960);
    }
}
