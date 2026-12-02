//! "Enhance voice": processing of the phone's audio before it reaches the virtual microphone.
//!
//!   low-cut filter (80 Hz) -> noise reduction (RNNoise) -> loudness leveler
//!   (after the user's volume, `PeakLimiter` catches the peaks)
//!
//! Everything runs at 48 kHz mono, WO Mic's rate. Noise reduction uses `nnnoiseless`, a Rust
//! port of Xiph's RNNoise (https://gitlab.xiph.org/xiph/rnnoise), which also reports the
//! probability of voice in each block; the leveler only adapts while there is voice, so it does
//! not pump up the noise during pauses. The leveler measures loudness the way the ear perceives
//! it, with the K-weighting of ITU-R BS.1770.

use nnnoiseless::DenoiseState;

use crate::audio::SOURCE_RATE;

/// RNNoise block size: 480 samples = 10 ms at 48 kHz.
pub const FRAME: usize = DenoiseState::FRAME_SIZE;

/// Second-order IIR filter (transposed direct form II), normalized coefficients (a0 = 1).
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

/// Second-order high-pass filter (formulas from R. Bristow-Johnson's "Audio EQ Cookbook").
pub struct HighPass(Biquad);

impl HighPass {
    pub fn new(cutoff_hz: f32, sample_rate: f32) -> Self {
        let w0 = 2.0 * std::f64::consts::PI * f64::from(cutoff_hz) / f64::from(sample_rate);
        let (sin, cos) = w0.sin_cos();
        let alpha = sin / (2.0 * std::f64::consts::FRAC_1_SQRT_2); // Q = 0.707 (Butterworth)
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

/// ITU-R BS.1770 K-weighting (Annex 1, coefficients for 48 kHz): a shelving filter that models
/// the head, followed by the "RLB" high-pass.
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

    /// Mean square of the block after K-weighting.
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

    /// Loudness in LKFS (= LUFS) of a weighted mean square, mono channel.
    pub fn loudness(mean_square: f64) -> f64 {
        -0.691 + 10.0 * (mean_square + 1e-12).log10()
    }
}

impl Default for KWeighting {
    fn default() -> Self {
        Self::new()
    }
}

/// Automatic leveler: brings the voice to a constant loudness (ITU-R BS.1770).
pub struct Leveler {
    gain: f32,
    k: KWeighting,
    /// Weighted mean square of the voice, smoothed over ~400 ms (the standard's "momentary" window).
    smoothed_ms: Option<f64>,
}

impl Leveler {
    /// Target voice loudness, in LUFS.
    const TARGET_LUFS: f64 = -20.0;
    /// Measurement time constant, in 10 ms blocks (400 ms).
    const WINDOW_BLOCKS: f64 = 40.0;
    /// Adjustment range: -12 dB (loud voice or phone close to the mouth) to +12 dB.
    const MIN_GAIN: f32 = 0.25;
    const MAX_GAIN: f32 = 4.0;
    /// Speed per 10 ms block: goes down fast (avoids clipping), goes up slowly.
    const ATTACK: f32 = 0.3;
    const RELEASE: f32 = 0.03;
    /// Minimum voice probability to adjust the gain.
    const VOICE: f32 = 0.6;

    pub fn new() -> Self {
        Self { gain: 1.0, k: KWeighting::new(), smoothed_ms: None }
    }

    pub fn gain(&self) -> f32 {
        self.gain
    }

    /// Adjusts one block. `voice` is the probability of voice (0 to 1).
    pub fn process(&mut self, block: &mut [f32], voice: f32) {
        // The K filter always runs, so its state follows the signal.
        let ms = self.k.mean_square(block);
        if voice >= Self::VOICE && ms > 1e-9 {
            let smoothed = match self.smoothed_ms {
                Some(s) => s + (ms - s) / Self::WINDOW_BLOCKS,
                None => ms, // first voice: react right away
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

/// Look-ahead peak limiter: no value goes above `CEILING`.
///
/// The signal comes out `LOOKAHEAD` samples late (1.5 ms); in that window the limiter already
/// sees the coming peak and lowers the gain before it, without distortion. The gain then
/// recovers smoothly (~50 ms). The -1 dBFS ceiling is per sample: BS.1770 measures "true" peaks
/// between samples with oversampling; -1 dBFS leaves headroom for that.
pub struct PeakLimiter {
    delay: [f32; Self::LOOKAHEAD],
    /// Gain each delayed sample needs (1 = nothing to do).
    need: [f32; Self::LOOKAHEAD],
    pos: usize,
    gain: f32,
}

impl PeakLimiter {
    pub const LOOKAHEAD: usize = 72; // 1.5 ms at 48 kHz
    /// -1 dBFS.
    pub const CEILING: f32 = 0.891_250_9;
    /// Per-sample gain recovery (50 ms time constant).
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

            // The lowest gain required by the sample leaving now and by all that are coming.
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

/// Noise reduction strength.
///
/// Removing all the noise distorts the voice; the noise-suppression literature limits the
/// attenuation (typically 12 to 20 dB) to balance residual noise and distortion. We do that by
/// mixing back a fraction of the original signal: with the noise removed by RNNoise, at most that
/// fraction of it remains, so the attenuation is limited to -20*log10(fraction) dB.
///
/// `mic.toml` files from versions up to 0.4 used the Portuguese names ("leve", "medio",
/// "forte"); they are still accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NoiseReduction {
    /// Up to 10 dB: more natural voice, a little noise remains.
    #[serde(alias = "leve")]
    Light,
    /// Up to 18 dB.
    #[serde(alias = "medio")]
    Medium,
    /// No limit (plain RNNoise).
    #[default]
    #[serde(alias = "forte")]
    Strong,
}

impl NoiseReduction {
    pub const ALL: [NoiseReduction; 3] = [Self::Light, Self::Medium, Self::Strong];

    /// Maximum noise attenuation, in dB (`None` = no limit).
    pub fn limit_db(self) -> Option<f32> {
        match self {
            Self::Light => Some(10.0),
            Self::Medium => Some(18.0),
            Self::Strong => None,
        }
    }

    /// Fraction of the original signal mixed back.
    pub fn dry_mix(self) -> f32 {
        self.limit_db().map_or(0.0, |db| 10f32.powf(-db / 20.0))
    }

    /// Name used in `mic.toml` and on the command line.
    pub fn name(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Medium => "medium",
            Self::Strong => "strong",
        }
    }

    /// Accepts the English names and the old Portuguese ones.
    pub fn from_name(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "light" | "leve" => Some(Self::Light),
            "medium" | "medio" => Some(Self::Medium),
            "strong" | "forte" => Some(Self::Strong),
            _ => None,
        }
    }

    pub fn index(self) -> usize {
        Self::ALL.iter().position(|n| *n == self).unwrap_or(2)
    }

    pub fn from_index(i: usize) -> Self {
        Self::ALL.get(i).copied().unwrap_or_default()
    }
}

/// Full chain. Takes blocks of any size and returns the processed audio in 10 ms blocks (may lag
/// up to 10 ms while it fills a block).
pub struct VoiceEnhancer {
    high_pass: HighPass,
    denoise: Box<DenoiseState<'static>>,
    leveler: Leveler,
    pending: Vec<f32>,
    frame_in: [f32; FRAME],
    frame_out: [f32; FRAME],
    /// Previous (already filtered) block: RNNoise lags exactly 1 block (measured: 479 samples on
    /// the real recording), so the original aligned with the current output is the previous block.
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

    /// Processes `input` (scale -1..1) and appends the result to `output`.
    pub fn process(&mut self, input: &[f32], output: &mut Vec<f32>) {
        self.pending.extend_from_slice(input);
        let mut used = 0;
        while self.pending.len() - used >= FRAME {
            let block = &self.pending[used..used + FRAME];
            // RNNoise works on the 16-bit scale.
            for (dst, src) in self.frame_in.iter_mut().zip(block) {
                *dst = src * 32768.0;
            }
            self.high_pass.process(&mut self.frame_in);
            let voice = self.denoise.process_frame(&mut self.frame_out, &self.frame_in);
            if self.dry_mix > 0.0 {
                // output = processed + fraction * (aligned original - processed)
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

    /// Current leveler gain (for diagnostics).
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
        // BS.1770: a 997 Hz sine at 0 dBFS on one channel measures -3.01 LKFS.
        let tone = sine(997.0, 1.0, 48_000 * 3);
        let mut k = KWeighting::new();
        let _ = k.mean_square(&tone[..48_000]); // let the filter settle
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
        // Peaks at 2x full scale in the middle.
        for v in &mut x[20_000..21_000] {
            *v *= 6.0;
        }
        let mut lim = PeakLimiter::new();
        lim.process(&mut x);
        let peak = x.iter().fold(0f32, |m, v| m.max(v.abs()));
        assert!(peak <= PeakLimiter::CEILING + 1e-6, "peak {peak}");
    }

    #[test]
    fn limiter_leaves_normal_audio_untouched() {
        let input = sine(200.0, 0.3, 10_000);
        let mut x = input.clone();
        PeakLimiter::new().process(&mut x);
        let lag = PeakLimiter::LOOKAHEAD;
        let max_diff = (lag..x.len()).map(|i| (x[i] - input[i - lag]).abs()).fold(0f32, f32::max);
        assert!(max_diff < 1e-6, "signal changed: {max_diff}");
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
            let mut block = sine(300.0, 0.02, FRAME); // quiet voice (~-37 dBFS)
            lv.process(&mut block, 0.9);
        }
        assert!((lv.gain() - Leveler::MAX_GAIN).abs() < 0.01, "gain {}", lv.gain());

        let mut lv = Leveler::new();
        for _ in 0..300 {
            let mut block = sine(300.0, 0.02, FRAME);
            lv.process(&mut block, 0.1); // no voice: leave it alone
        }
        assert_eq!(lv.gain(), 1.0);
    }

    #[test]
    fn leveler_lowers_loud_voice_quickly() {
        let mut lv = Leveler::new();
        for _ in 0..20 {
            let mut block = sine(300.0, 0.9, FRAME); // very loud
            lv.process(&mut block, 0.9);
        }
        assert!(lv.gain() < 0.6, "gain {}", lv.gain());
    }

    #[test]
    fn denoise_reduces_steady_noise() {
        // Deterministic white noise (linear congruential generator), ~-32 dBFS.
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
        assert!(change < -10.0, "only {change:.1} dB of reduction");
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
        let (light, medium, strong) =
            (change(NoiseReduction::Light), change(NoiseReduction::Medium), change(NoiseReduction::Strong));
        println!("noise: light {light:.1} dB | medium {medium:.1} dB | strong {strong:.1} dB");
        // The limit is an attenuation ceiling: the mix adds in amplitude to what RNNoise left,
        // so the real attenuation lies between 0 and the limit.
        assert!((-10.5..=-3.0).contains(&light), "light: {light:.1} dB");
        assert!((-18.5..=-8.0).contains(&medium), "medium: {medium:.1} dB");
        assert!(strong < medium && medium < light, "order: {strong:.1} < {medium:.1} < {light:.1}");
    }

    #[test]
    fn original_signal_is_mixed_back_aligned() {
        // With a full mix, the output must be exactly the original delayed by 1 block:
        // with the wrong delay, the voice would get the metallic sound of a comb filter.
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
        assert!(corr(FRAME) > 0.99, "correlation at 1 block of delay: {}", corr(FRAME));
    }

    #[test]
    fn noise_reduction_index_roundtrip() {
        for level in NoiseReduction::ALL {
            assert_eq!(NoiseReduction::from_index(level.index()), level);
            assert_eq!(NoiseReduction::from_name(level.name()), Some(level));
        }
        assert_eq!(NoiseReduction::default(), NoiseReduction::Strong);
        assert_eq!(NoiseReduction::from_name("Medio"), Some(NoiseReduction::Medium));
        assert_eq!(NoiseReduction::from_name("loud"), None);
    }

    #[test]
    fn keeps_sample_count() {
        let mut out = Vec::new();
        let mut enh = VoiceEnhancer::new();
        enh.process(&[0.0; 960], &mut out);
        assert_eq!(out.len(), 960);
        enh.process(&[0.0; 700], &mut out); // 700 + 0 pending -> 1 block, 220 left
        assert_eq!(out.len(), 960 + 480);
        enh.process(&[0.0; 260], &mut out); // 220 + 260 = 480 -> 1 more block
        assert_eq!(out.len(), 960 + 960);
    }
}

#[cfg(test)]
mod delay_probe {
    //! Experiment: measures the RNNoise delay by cross-correlation with the real recording.
    use super::*;

    #[test]
    #[ignore = "manual experiment; needs captures/womic_wifi_01_udp.txt"]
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
        // RNNoise only (no low-cut, no leveler), to measure its delay alone.
        let mut den = DenoiseState::new();
        let mut out = Vec::new();
        let (mut fi, mut fo) = ([0f32; FRAME], [0f32; FRAME]);
        for chunk in input.as_chunks::<FRAME>().0 {
            for (d, s) in fi.iter_mut().zip(chunk) { *d = s * 32768.0; }
            den.process_frame(&mut fo, &fi);
            out.extend(fo.iter().map(|x| x / 32768.0));
        }
        // Stretch with voice (2 to 10 s).
        let (a, b) = (48_000 * 2, 48_000 * 10);
        let mut best = (0usize, f64::MIN);
        for lag in 0..2000 {
            let c: f64 = (a..b).map(|i| input[i] as f64 * out[i + lag] as f64).sum();
            if c > best.1 { best = (lag, c); }
        }
        println!("MEASURED_DELAY = {} samples ({:.2} ms)", best.0, best.0 as f64 / 48.0);
    }

    #[test]
    #[ignore = "manual experiment; needs captures/womic_wifi_01_udp.txt"]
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
        // Loudness variation between words: standard deviation of the loudness of 400 ms windows
        // with voice (the lower, the steadier the volume).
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
        println!("voice loudness variation (std dev): unprocessed {:.1} LU", spread(&input));
        let voice_lufs = |x: &[f32]| {
            let mut k = KWeighting::new();
            KWeighting::loudness(k.mean_square(&x[48_000 * 2..48_000 * 11]))
        };
        println!("voice loudness: unprocessed {:.1} LUFS", voice_lufs(&input));
        let db = |x: &[f32]| 10.0 * ((x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32) + 1e-12).log10();
        let silence = 48_000 * 14..48_000 * 18; // background noise only
        let voice = 48_000 * 2..48_000 * 11; // counting from 1 to 10
        println!("UNPROCESSED    | noise {:6.1} dB | voice {:6.1} dB", db(&input[silence.clone()]), db(&input[voice.clone()]));
        for level in NoiseReduction::ALL {
            let mut enh = VoiceEnhancer::new();
            enh.set_noise_reduction(level);
            let mut out = Vec::new();
            for chunk in input.chunks(960) {
                enh.process(chunk, &mut out);
            }
            println!(
                "{:<14} | noise {:6.1} dB | voice {:6.1} dB ({:.1} LUFS) | voice variation {:.1} LU | final gain {:.2}",
                level.name(),
                db(&out[silence.clone()]),
                db(&out[voice.clone()]),
                voice_lufs(&out),
                spread(&out),
                enh.leveler_gain()
            );
        }
    }
}
