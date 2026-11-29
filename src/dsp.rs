//! "Melhorar voz": tratamento do audio do celular antes de ir para o microfone virtual.
//!
//!   filtro de graves (80 Hz) -> reducao de ruido (RNNoise) -> nivelador de loudness
//!   (depois do volume do usuario, o `PeakLimiter` segura os picos)
//!
//! Tudo em 48 kHz mono, a taxa do WO Mic. A reducao de ruido usa o `nnnoiseless`, traducao
//! para Rust do RNNoise da Xiph (https://gitlab.xiph.org/xiph/rnnoise), que tambem informa a
//! probabilidade de haver voz em cada bloco; o nivelador so se ajusta quando ha voz, para nao
//! aumentar o ruido nas pausas. O nivelador mede o volume como o ouvido percebe, pela
//! ponderacao K da ITU-R BS.1770.

use nnnoiseless::DenoiseState;

use crate::audio::SOURCE_RATE;

/// Tamanho do bloco do RNNoise: 480 amostras = 10 ms a 48 kHz.
pub const FRAME: usize = DenoiseState::FRAME_SIZE;

/// Filtro IIR de 2a ordem (forma direta II transposta), coeficientes normalizados (a0 = 1).
#[derive(Clone)]
struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
}

impl Biquad {
    const fn new(b0: f64, b1: f64, b2: f64, a1: f64, a2: f64) -> Self {
        Self { b0, b1, b2, a1, a2, z1: 0.0, z2: 0.0 }
    }

    fn step(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
}

/// Filtro passa-altas de 2a ordem (formulas do "Audio EQ Cookbook" de R. Bristow-Johnson).
pub struct HighPass(Biquad);

impl HighPass {
    pub fn new(cutoff_hz: f32, sample_rate: f32) -> Self {
        let w0 = 2.0 * std::f64::consts::PI * f64::from(cutoff_hz) / f64::from(sample_rate);
        let (sin, cos) = w0.sin_cos();
        let alpha = sin / (2.0 * std::f64::consts::FRAC_1_SQRT_2); // Q = 0,707 (Butterworth)
        let a0 = 1.0 + alpha;
        Self(Biquad::new(
            (1.0 + cos) / 2.0 / a0,
            -(1.0 + cos) / a0,
            (1.0 + cos) / 2.0 / a0,
            -2.0 * cos / a0,
            (1.0 - alpha) / a0,
        ))
    }

    pub fn process(&mut self, samples: &mut [f32]) {
        for x in samples {
            *x = self.0.step(f64::from(*x)) as f32;
        }
    }
}

/// Ponderacao K da ITU-R BS.1770 (Anexo 1, coeficientes para 48 kHz): filtro de prateleira que
/// modela a cabeca, seguido do passa-altas "RLB".
#[derive(Clone)]
pub struct KWeighting {
    shelf: Biquad,
    rlb: Biquad,
}

impl KWeighting {
    pub fn new() -> Self {
        Self {
            shelf: Biquad::new(
                1.535_124_859_586_97,
                -2.691_696_189_406_38,
                1.198_392_810_852_85,
                -1.690_659_293_182_41,
                0.732_480_774_215_85,
            ),
            rlb: Biquad::new(1.0, -2.0, 1.0, -1.990_047_454_833_98, 0.990_072_250_366_21),
        }
    }

    /// Media quadratica do bloco depois da ponderacao K.
    pub fn mean_square(&mut self, block: &[f32]) -> f64 {
        let sum: f64 = block
            .iter()
            .map(|&x| {
                let y = self.rlb.step(self.shelf.step(f64::from(x)));
                y * y
            })
            .sum();
        sum / block.len().max(1) as f64
    }

    /// Loudness em LKFS (= LUFS) de uma media quadratica ponderada, canal mono.
    pub fn loudness(mean_square: f64) -> f64 {
        -0.691 + 10.0 * (mean_square + 1e-12).log10()
    }
}

impl Default for KWeighting {
    fn default() -> Self {
        Self::new()
    }
}

/// Nivelador automatico: leva a voz a uma loudness constante (ITU-R BS.1770).
pub struct Leveler {
    gain: f32,
    k: KWeighting,
    /// Media quadratica ponderada da voz, suavizada em ~400 ms (janela "momentary" da norma).
    smoothed_ms: Option<f64>,
}

impl Leveler {
    /// Loudness alvo da voz, em LUFS.
    const TARGET_LUFS: f64 = -20.0;
    /// Constante de tempo da medicao, em blocos de 10 ms (400 ms).
    const WINDOW_BLOCKS: f64 = 40.0;
    /// Limites do ajuste: -12 dB (voz forte ou celular perto da boca) a +12 dB.
    const MIN_GAIN: f32 = 0.25;
    const MAX_GAIN: f32 = 4.0;
    /// Velocidade por bloco de 10 ms: abaixa rapido (evita estourar), sobe devagar.
    const ATTACK: f32 = 0.3;
    const RELEASE: f32 = 0.03;
    /// Probabilidade minima de voz para ajustar o ganho.
    const VOICE: f32 = 0.6;

    pub fn new() -> Self {
        Self { gain: 1.0, k: KWeighting::new(), smoothed_ms: None }
    }

    pub fn gain(&self) -> f32 {
        self.gain
    }

    /// Ajusta um bloco. `voice` e a probabilidade de haver voz (0 a 1).
    pub fn process(&mut self, block: &mut [f32], voice: f32) {
        // O filtro K roda sempre, para o estado dele acompanhar o sinal.
        let ms = self.k.mean_square(block);
        if voice >= Self::VOICE && ms > 1e-9 {
            let smoothed = match self.smoothed_ms {
                Some(s) => s + (ms - s) / Self::WINDOW_BLOCKS,
                None => ms, // primeira voz: reage na hora
            };
            self.smoothed_ms = Some(smoothed);
            let loudness = KWeighting::loudness(smoothed);
            let wanted = (10f64.powf((Self::TARGET_LUFS - loudness) / 20.0) as f32)
                .clamp(Self::MIN_GAIN, Self::MAX_GAIN);
            let speed = if wanted < self.gain { Self::ATTACK } else { Self::RELEASE };
            self.gain += (wanted - self.gain) * speed;
        }
        block.iter_mut().for_each(|x| *x *= self.gain);
    }
}

/// Limitador de picos com antecipacao: nenhum valor passa de `CEILING`.
///
/// O sinal sai atrasado `LOOKAHEAD` amostras (1,5 ms); nesse intervalo o limitador ja ve o pico
/// que vem e abaixa o ganho antes dele, sem distorcer. Depois o ganho volta suavemente
/// (~50 ms). O teto de -1 dBFS e por amostra: a norma BS.1770 mede picos "reais" entre
/// amostras com sobreamostragem; -1 dBFS deixa uma folga para isso.
pub struct PeakLimiter {
    delay: [f32; Self::LOOKAHEAD],
    /// Ganho que cada amostra no atraso precisa (1 = nada a fazer).
    need: [f32; Self::LOOKAHEAD],
    pos: usize,
    gain: f32,
}

impl PeakLimiter {
    pub const LOOKAHEAD: usize = 72; // 1,5 ms a 48 kHz
    /// -1 dBFS.
    pub const CEILING: f32 = 0.891_250_9;
    /// Retorno do ganho por amostra (constante de tempo de 50 ms).
    const RELEASE: f32 = 1.0 / (0.050 * 48_000.0);

    pub fn new() -> Self {
        Self { delay: [0.0; Self::LOOKAHEAD], need: [1.0; Self::LOOKAHEAD], pos: 0, gain: 1.0 }
    }

    pub fn process(&mut self, samples: &mut [f32]) {
        for x in samples {
            let peak = x.abs();
            let needed = if peak > Self::CEILING { Self::CEILING / peak } else { 1.0 };
            let out = self.delay[self.pos];
            let out_need = self.need[self.pos];
            self.delay[self.pos] = *x;
            self.need[self.pos] = needed;
            self.pos = (self.pos + 1) % Self::LOOKAHEAD;

            // O menor ganho exigido pela amostra que sai agora e por todas que estao por vir.
            let target = self.need.iter().copied().fold(out_need, f32::min);
            if target < self.gain {
                self.gain = target;
            } else {
                self.gain += (target - self.gain) * Self::RELEASE;
            }
            *x = out * self.gain;
        }
    }
}

impl Default for PeakLimiter {
    fn default() -> Self {
        Self::new()
    }
}

impl Default for Leveler {
    fn default() -> Self {
        Self::new()
    }
}

/// Intensidade da reducao de ruido.
///
/// Remover todo o ruido distorce a voz; a literatura de supressao de ruido limita a atenuacao
/// (tipicamente 12 a 20 dB) para equilibrar ruido residual e distorcao. Fazemos isso misturando
/// de volta uma fracao do sinal original: com o ruido removido pelo RNNoise, sobra no maximo
/// essa fracao dele, ou seja, a atenuacao fica limitada a -20*log10(fracao) dB.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NoiseReduction {
    /// Ate 10 dB: voz mais natural, sobra um pouco de ruido.
    Leve,
    /// Ate 18 dB.
    Medio,
    /// Sem limite (RNNoise puro).
    #[default]
    Forte,
}

impl NoiseReduction {
    pub const ALL: [NoiseReduction; 3] = [Self::Leve, Self::Medio, Self::Forte];

    /// Atenuacao maxima do ruido, em dB (`None` = sem limite).
    pub fn limit_db(self) -> Option<f32> {
        match self {
            Self::Leve => Some(10.0),
            Self::Medio => Some(18.0),
            Self::Forte => None,
        }
    }

    /// Fracao do sinal original misturada de volta.
    pub fn dry_mix(self) -> f32 {
        self.limit_db().map_or(0.0, |db| 10f32.powf(-db / 20.0))
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Leve => "Leve",
            Self::Medio => "Médio",
            Self::Forte => "Forte",
        }
    }

    pub fn index(self) -> usize {
        Self::ALL.iter().position(|n| *n == self).unwrap_or(2)
    }

    pub fn from_index(i: usize) -> Self {
        Self::ALL.get(i).copied().unwrap_or_default()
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
    /// Bloco anterior (ja filtrado): o RNNoise atrasa exatamente 1 bloco (medido: 479 amostras
    /// na gravacao real), entao o original alinhado com a saida atual e o bloco anterior.
    previous_in: [f32; FRAME],
    dry_mix: f32,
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
            previous_in: [0.0; FRAME],
            dry_mix: NoiseReduction::default().dry_mix(),
        }
    }

    pub fn set_noise_reduction(&mut self, level: NoiseReduction) {
        self.dry_mix = level.dry_mix();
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
            if self.dry_mix > 0.0 {
                // saida = processado + fracao * (original alinhado - processado)
                for (wet, dry) in self.frame_out.iter_mut().zip(&self.previous_in) {
                    *wet += self.dry_mix * (dry - *wet);
                }
            }
            self.previous_in = self.frame_in;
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
    fn k_weighting_matches_the_standard_reference() {
        // BS.1770: um seno de 997 Hz em 0 dBFS num canal mede -3,01 LKFS.
        let tone = sine(997.0, 1.0, 48_000 * 3);
        let mut k = KWeighting::new();
        let _ = k.mean_square(&tone[..48_000]); // estabiliza o filtro
        let l = KWeighting::loudness(k.mean_square(&tone[48_000..]));
        assert!((l + 3.01).abs() < 0.05, "loudness {l:.3} LKFS");
    }

    #[test]
    fn k_weighting_boosts_highs_and_cuts_lows() {
        let level = |freq: f32| {
            let tone = sine(freq, 0.5, 48_000 * 2);
            let mut k = KWeighting::new();
            let _ = k.mean_square(&tone[..48_000]);
            KWeighting::loudness(k.mean_square(&tone[48_000..]))
        };
        let (low, mid, high) = (level(40.0), level(1000.0), level(4000.0));
        assert!(low < mid - 3.0, "40 Hz {low:.1} vs 1 kHz {mid:.1}");
        assert!(high > mid + 2.0, "4 kHz {high:.1} vs 1 kHz {mid:.1}");
    }

    #[test]
    fn limiter_never_exceeds_the_ceiling() {
        let mut x = sine(200.0, 0.3, 48_000);
        // Picos de 2x o fundo de escala no meio.
        for v in &mut x[20_000..21_000] {
            *v *= 6.0;
        }
        let mut lim = PeakLimiter::new();
        lim.process(&mut x);
        let peak = x.iter().fold(0f32, |m, v| m.max(v.abs()));
        assert!(peak <= PeakLimiter::CEILING + 1e-6, "pico {peak}");
    }

    #[test]
    fn limiter_leaves_normal_audio_untouched() {
        let input = sine(200.0, 0.3, 10_000);
        let mut x = input.clone();
        PeakLimiter::new().process(&mut x);
        let lag = PeakLimiter::LOOKAHEAD;
        let max_diff = (lag..x.len()).map(|i| (x[i] - input[i - lag]).abs()).fold(0f32, f32::max);
        assert!(max_diff < 1e-6, "alterou o sinal: {max_diff}");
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

    fn white_noise(len: usize) -> Vec<f32> {
        let mut seed = 12345u32;
        (0..len)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (seed as f32 / u32::MAX as f32 - 0.5) * 0.08
            })
            .collect()
    }

    fn enhance(input: &[f32], level: NoiseReduction) -> Vec<f32> {
        let mut enh = VoiceEnhancer::new();
        enh.set_noise_reduction(level);
        let mut out = Vec::new();
        for chunk in input.chunks(960) {
            enh.process(chunk, &mut out);
        }
        out
    }

    #[test]
    fn noise_reduction_levels_limit_attenuation() {
        let noise = white_noise(48_000 * 3);
        let reference = rms(&noise[48_000..]);
        let change = |level| db(rms(&enhance(&noise, level)[48_000..]) / reference);
        let (leve, medio, forte) =
            (change(NoiseReduction::Leve), change(NoiseReduction::Medio), change(NoiseReduction::Forte));
        println!("ruido: leve {leve:.1} dB | medio {medio:.1} dB | forte {forte:.1} dB");
        // O limite e um teto de atenuacao: a mistura soma em amplitude com o que o RNNoise deixou,
        // entao a atenuacao real fica entre 0 e o limite.
        assert!((-10.5..=-3.0).contains(&leve), "leve: {leve:.1} dB");
        assert!((-18.5..=-8.0).contains(&medio), "medio: {medio:.1} dB");
        assert!(forte < medio && medio < leve, "ordem: {forte:.1} < {medio:.1} < {leve:.1}");
    }

    #[test]
    fn original_signal_is_mixed_back_aligned() {
        // Com mistura total, a saida deve ser exatamente o original atrasado em 1 bloco:
        // se o atraso estivesse errado, a voz ganharia o efeito metalico de filtro em pente.
        let input = sine(1000.0, 0.3, 48_000);
        let mut enh = VoiceEnhancer::new();
        enh.dry_mix = 1.0;
        let mut out = Vec::new();
        for chunk in input.chunks(960) {
            enh.process(chunk, &mut out);
        }
        let range = 24_000..47_000;
        let corr = |lag: usize| {
            let num: f32 = range.clone().map(|i| out[i] * input[i - lag]).sum();
            let den = (range.clone().map(|i| out[i] * out[i]).sum::<f32>()
                * range.clone().map(|i| input[i - lag] * input[i - lag]).sum::<f32>())
            .sqrt();
            num / den
        };
        assert!(corr(FRAME) > 0.99, "correlacao no atraso de 1 bloco: {}", corr(FRAME));
    }

    #[test]
    fn noise_reduction_index_roundtrip() {
        for level in NoiseReduction::ALL {
            assert_eq!(NoiseReduction::from_index(level.index()), level);
        }
        assert_eq!(NoiseReduction::default(), NoiseReduction::Forte);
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

#[cfg(test)]
mod delay_probe {
    //! Experimento: mede o atraso do RNNoise por correlacao cruzada com a gravacao real.
    use super::*;

    #[test]
    #[ignore = "experimento manual; precisa de captures/womic_wifi_01_udp.txt"]
    fn measure_rnnoise_delay() {
        let text = std::fs::read_to_string("captures/womic_wifi_01_udp.txt").unwrap();
        let mut dec = opus::Decoder::new(48_000, opus::Channels::Mono).unwrap();
        let mut input = Vec::new();
        for line in text.lines() {
            let bytes: Vec<u8> = (0..line.trim().len()).step_by(2)
                .filter_map(|i| u8::from_str_radix(&line.trim()[i..i + 2], 16).ok()).collect();
            if let Some(p) = crate::protocol::parse_audio(&bytes) {
                let mut pcm = vec![0f32; 5760];
                let n = dec.decode_float(p.opus, &mut pcm, false).unwrap();
                input.extend_from_slice(&pcm[..n]);
            }
        }
        // So o RNNoise (sem filtro de graves e sem nivelador), para medir so o atraso dele.
        let mut den = DenoiseState::new();
        let mut out = Vec::new();
        let (mut fi, mut fo) = ([0f32; FRAME], [0f32; FRAME]);
        for chunk in input.as_chunks::<FRAME>().0 {
            for (d, s) in fi.iter_mut().zip(chunk) { *d = s * 32768.0; }
            den.process_frame(&mut fo, &fi);
            out.extend(fo.iter().map(|x| x / 32768.0));
        }
        // Trecho com voz (2 a 10 s).
        let (a, b) = (48_000 * 2, 48_000 * 10);
        let mut best = (0usize, f64::MIN);
        for lag in 0..2000 {
            let c: f64 = (a..b).map(|i| input[i] as f64 * out[i + lag] as f64).sum();
            if c > best.1 { best = (lag, c); }
        }
        println!("ATRASO_MEDIDO = {} amostras ({:.2} ms)", best.0, best.0 as f64 / 48.0);
    }

    #[test]
    #[ignore = "experimento manual; precisa de captures/womic_wifi_01_udp.txt"]
    fn measure_levels_on_recording() {
        let text = std::fs::read_to_string("captures/womic_wifi_01_udp.txt").unwrap();
        let mut dec = opus::Decoder::new(48_000, opus::Channels::Mono).unwrap();
        let mut input = Vec::new();
        for line in text.lines() {
            let bytes: Vec<u8> = (0..line.trim().len()).step_by(2)
                .filter_map(|i| u8::from_str_radix(&line.trim()[i..i + 2], 16).ok()).collect();
            if let Some(p) = crate::protocol::parse_audio(&bytes) {
                let mut pcm = vec![0f32; 5760];
                let n = dec.decode_float(p.opus, &mut pcm, false).unwrap();
                input.extend_from_slice(&pcm[..n]);
            }
        }
        // Variacao da loudness entre as palavras: desvio padrao da loudness de janelas de 400 ms
        // com voz (quanto menor, mais constante o volume).
        let spread = |x: &[f32]| {
            let mut k = KWeighting::new();
            let values: Vec<f64> = x[48_000 * 2..48_000 * 11]
                .chunks(19_200)
                .map(|w| KWeighting::loudness(k.mean_square(w)))
                .filter(|l| *l > -40.0)
                .collect();
            let mean = values.iter().sum::<f64>() / values.len() as f64;
            (values.iter().map(|l| (l - mean).powi(2)).sum::<f64>() / values.len() as f64).sqrt()
        };
        println!("variacao da loudness da voz (desvio): sem {:.1} LU", spread(&input));
        let voice_lufs = |x: &[f32]| {
            let mut k = KWeighting::new();
            KWeighting::loudness(k.mean_square(&x[48_000 * 2..48_000 * 11]))
        };
        println!("loudness da voz: sem tratamento {:.1} LUFS", voice_lufs(&input));
        let db = |x: &[f32]| 10.0 * ((x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32) + 1e-12).log10();
        let silence = 48_000 * 14..48_000 * 18; // so ruido de fundo
        let voice = 48_000 * 2..48_000 * 11; // contagem de 1 a 10
        println!("SEM TRATAMENTO | ruido {:6.1} dB | voz {:6.1} dB", db(&input[silence.clone()]), db(&input[voice.clone()]));
        for level in NoiseReduction::ALL {
            let mut enh = VoiceEnhancer::new();
            enh.set_noise_reduction(level);
            let mut out = Vec::new();
            for chunk in input.chunks(960) {
                enh.process(chunk, &mut out);
            }
            println!(
                "{:<14} | ruido {:6.1} dB | voz {:6.1} dB ({:.1} LUFS) | variacao da voz {:.1} LU | ganho final {:.2}",
                level.label(),
                db(&out[silence.clone()]),
                db(&out[voice.clone()]),
                voice_lufs(&out),
                spread(&out),
                enh.leveler_gain()
            );
        }
    }
}