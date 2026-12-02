//! Settings in `mic.toml` (`%APPDATA%\mic\mic.toml`).

use std::net::IpAddr;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use crate::PREFILL_MS;
use crate::dsp::NoiseReduction;
use crate::i18n::{LanguageSetting, pick, t};

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    pub phone_ip: String,
    #[serde(default = "d_control_port")]
    pub control_port: u16,
    #[serde(default = "d_udp_port")]
    pub udp_port: u16,
    #[serde(default = "d_output")]
    pub output: String,
    #[serde(default = "d_max_buffer_ms")]
    pub max_buffer_ms: u32,
    #[serde(default)]
    pub gain_db: f32,
    #[serde(default)]
    pub monitor: bool,
    #[serde(default)]
    pub enhance_voice: bool,
    #[serde(default)]
    pub noise_reduction: NoiseReduction,
    #[serde(default = "d_true")]
    pub check_updates: bool,
    /// Last automatic update check (seconds since 1970).
    #[serde(default)]
    pub last_update_check: u64,
    /// Interface language.
    #[serde(default)]
    pub language: LanguageSetting,
}

fn d_true() -> bool {
    true
}

fn d_control_port() -> u16 {
    8125
}
fn d_udp_port() -> u16 {
    60000
}
fn d_output() -> String {
    "CABLE Input".into()
}
fn d_max_buffer_ms() -> u32 {
    200
}

impl Default for Config {
    fn default() -> Self {
        Self {
            phone_ip: String::new(),
            control_port: d_control_port(),
            udp_port: d_udp_port(),
            output: d_output(),
            max_buffer_ms: d_max_buffer_ms(),
            gain_db: 0.0,
            monitor: false,
            enhance_voice: false,
            noise_reduction: NoiseReduction::default(),
            check_updates: true,
            last_update_check: 0,
            language: LanguageSetting::default(),
        }
    }
}

impl Config {
    /// `%APPDATA%\mic\mic.toml` (the standard Windows folder for per-user settings).
    ///
    /// This way the settings survive `cargo clean` and reinstalls. The first time, it copies the
    /// old `mic.toml` that used to sit next to the executable, if there is one.
    pub fn default_path() -> Result<PathBuf> {
        let appdata = std::env::var_os("APPDATA").context("APPDATA is not set")?;
        let dir = PathBuf::from(appdata).join("mic");
        std::fs::create_dir_all(&dir)
            .with_context(|| format!("could not create {}", dir.display()))?;
        let path = dir.join("mic.toml");

        if !path.exists()
            && let Ok(exe) = std::env::current_exe()
        {
            let legacy = exe.with_file_name("mic.toml");
            if legacy.exists() {
                let _ = std::fs::copy(&legacy, &path);
            }
        }
        Ok(path)
    }

    /// Reads the file; if it does not exist, creates a commented template.
    /// Does not validate: call [`Config::validate`] after applying command-line overrides.
    pub fn load_or_create(path: &Path) -> Result<Self> {
        if !path.exists() {
            Config::default().save(path)?;
        }
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("could not read {}", path.display()))?;
        // Windows editors sometimes write a BOM at the start.
        let text = text.trim_start_matches('\u{feff}');
        toml::from_str(text).with_context(|| format!("error in {}", path.display()))
    }

    /// Like [`Config::load_or_create`], but never fails: if the file has an error, it is kept as
    /// `mic.toml.erro` (so it is not lost on the next save) and the defaults come back.
    /// Also returns a warning to show the user when something was fixed.
    pub fn load_or_recover(path: &Path) -> (Self, Option<String>) {
        match Self::load_or_create(path) {
            Ok(cfg) => {
                let fixed = cfg.clone().sanitized();
                let warning = (fixed != cfg).then(|| {
                    t(
                        "Some values in mic.toml were out of range and have been adjusted.",
                        "Alguns valores do mic.toml estavam fora da faixa válida e foram ajustados.",
                    )
                    .to_string()
                });
                (fixed, warning)
            }
            Err(e) => {
                // The backup keeps its old name so earlier versions and the docs still match.
                let backup = path.with_extension("toml.erro");
                let kept = std::fs::copy(path, &backup).is_ok();
                let warning = if kept {
                    pick(
                        format!(
                            "mic.toml had an error and was saved as {}. Settings are back to the defaults. ({e:#})",
                            backup.display()
                        ),
                        format!(
                            "O mic.toml tinha um erro e foi guardado como {}. As configurações voltaram ao padrão. ({e:#})",
                            backup.display()
                        ),
                    )
                } else {
                    pick(
                        format!("Could not read mic.toml; settings are back to the defaults. ({e:#})"),
                        format!("Não foi possível ler o mic.toml; as configurações voltaram ao padrão. ({e:#})"),
                    )
                };
                (Config::default(), Some(warning))
            }
        }
    }

    /// Brings hand-edited values into the range the app accepts.
    pub fn sanitized(mut self) -> Self {
        let d = Config::default();
        if self.control_port == 0 {
            self.control_port = d.control_port;
        }
        if self.udp_port == 0 {
            self.udp_port = d.udp_port;
        }
        self.max_buffer_ms = self.max_buffer_ms.clamp(PREFILL_MS + 40, 1000);
        self.gain_db = if self.gain_db.is_finite() { self.gain_db.clamp(-30.0, 30.0) } else { 0.0 };
        if self.output.trim().is_empty() {
            self.output = d.output;
        }
        self
    }

    /// Writes the file with comments explaining each option.
    pub fn save(&self, path: &Path) -> Result<()> {
        std::fs::write(path, self.to_toml())
            .with_context(|| format!("could not write {}", path.display()))
    }

    fn to_toml(&self) -> String {
        format!(
            r#"# Settings for mic (WO Mic client). Stored in %APPDATA%\mic\mic.toml.
# The micapp window updates this file by itself. If you edit it by hand, reopen the program.

# IP address the WO Mic app shows on the phone after tapping Start (e.g. "192.168.0.246").
phone_ip = {phone_ip}

# Control port set in the app ("control port").
control_port = {control_port}

# UDP port on the PC where the audio arrives.
udp_port = {udp_port}

# Output device (part of the name is enough). Run "mic list" to see the names.
output = {output}

# Maximum latency in ms. Audio that arrives later than this is dropped.
max_buffer_ms = {max_buffer_ms}

# Microphone gain in dB (0 = original, 6 = double the amplitude, -6 = half).
gain_db = {gain_db:?}

# Also play the audio on the speakers (to hear yourself).
monitor = {monitor}

# Enhance voice: cuts low rumble (80 Hz), reduces background noise and levels the volume.
enhance_voice = {enhance_voice}

# Noise reduction strength: "light" (up to 10 dB), "medium" (up to 18 dB) or "strong" (no limit).
noise_reduction = "{noise_reduction}"

# Check GitHub once a day for a new version.
check_updates = {check_updates}

# Internal: last automatic check (seconds since 1970).
last_update_check = {last_update_check}

# Interface language: "auto" (follows Windows), "en" (English) or "pt" (Português).
language = "{language}"
"#,
            phone_ip = quote(&self.phone_ip),
            control_port = self.control_port,
            udp_port = self.udp_port,
            output = quote(&self.output),
            max_buffer_ms = self.max_buffer_ms,
            gain_db = self.gain_db,
            monitor = self.monitor,
            enhance_voice = self.enhance_voice,
            noise_reduction = self.noise_reduction.name(),
            check_updates = self.check_updates,
            last_update_check = self.last_update_check,
            language = self.language.name(),
        )
    }

    /// Checks what the command line needs (the window has its own checks).
    pub fn validate(&self) -> Result<IpAddr> {
        if self.phone_ip.trim().is_empty() {
            bail!("set phone_ip in mic.toml to the IP address the WO Mic app shows on the phone");
        }
        let ip = self
            .phone_ip
            .trim()
            .parse()
            .with_context(|| format!("invalid phone_ip: \"{}\"", self.phone_ip))?;
        if self.max_buffer_ms < PREFILL_MS + 40 {
            bail!("max_buffer_ms must be at least {}", PREFILL_MS + 40);
        }
        if !(-30.0..=30.0).contains(&self.gain_db) {
            bail!("gain_db must be between -30 and 30");
        }
        Ok(ip)
    }
}

/// Basic quoted TOML string.
fn quote(s: &str) -> String {
    let escaped: String = s
        .chars()
        .flat_map(|c| match c {
            '"' => vec!['\\', '"'],
            '\\' => vec!['\\', '\\'],
            c if c.is_control() => vec![],
            c => vec![c],
        })
        .collect();
    format!("\"{escaped}\"")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_file_parses_and_requires_ip() {
        let cfg: Config = toml::from_str(&Config::default().to_toml()).unwrap();
        assert_eq!(cfg.control_port, 8125);
        assert_eq!(cfg.udp_port, 60000);
        assert!(!cfg.monitor);
        assert!(cfg.check_updates, "update checks are on by default");
        assert_eq!(cfg.language, LanguageSetting::Auto);
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn minimal_file_uses_defaults() {
        let cfg: Config = toml::from_str(r#"phone_ip = "192.168.0.246""#).unwrap();
        assert_eq!(cfg.output, "CABLE Input");
        // Files from older versions (without the field) start checking for updates.
        assert!(cfg.check_updates);
        assert_eq!(cfg.validate().unwrap().to_string(), "192.168.0.246");
    }

    #[test]
    fn old_portuguese_noise_names_still_load() {
        for (name, level) in
            [("leve", NoiseReduction::Light), ("medio", NoiseReduction::Medium), ("forte", NoiseReduction::Strong)]
        {
            let cfg: Config = toml::from_str(&format!("noise_reduction = \"{name}\"")).unwrap();
            assert_eq!(cfg.noise_reduction, level);
        }
    }

    #[test]
    fn rejects_typos() {
        assert!(toml::from_str::<Config>("phone_ip = \"1.2.3.4\"\ngain = 3").is_err());
    }

    #[test]
    fn save_roundtrip() {
        let cfg = Config {
            phone_ip: "10.0.0.7".into(),
            output: "Odd \"output\" \\ x".into(),
            gain_db: -4.5,
            monitor: true,
            enhance_voice: true,
            noise_reduction: NoiseReduction::Medium,
            check_updates: false,
            last_update_check: 1_800_000_000,
            language: LanguageSetting::Pt,
            ..Config::default()
        };
        let back: Config = toml::from_str(&cfg.to_toml()).unwrap();
        assert_eq!(back, cfg);
    }

    fn temp_file(name: &str, contents: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mic-config-test-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("mic.toml");
        std::fs::write(&path, contents).unwrap();
        path
    }

    #[test]
    fn broken_file_is_kept_and_defaults_are_used() {
        let path = temp_file("broken", "phone_ip = \"192.168.0.246\"\nvolume = 3\n"); // unknown field
        let (cfg, warning) = Config::load_or_recover(&path);
        assert_eq!(cfg, Config::default());
        assert!(warning.unwrap().contains("mic.toml.erro"));
        let backup = path.with_extension("toml.erro");
        assert!(std::fs::read_to_string(&backup).unwrap().contains("192.168.0.246"), "backup kept");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn out_of_range_values_are_fixed_with_a_warning() {
        let path = temp_file("range", "phone_ip = \"192.168.0.246\"\nmax_buffer_ms = 5\ngain_db = 80.0\n");
        let (cfg, warning) = Config::load_or_recover(&path);
        assert_eq!(cfg.max_buffer_ms, PREFILL_MS + 40);
        assert_eq!(cfg.gain_db, 30.0);
        assert_eq!(cfg.phone_ip, "192.168.0.246");
        assert!(warning.is_some());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn valid_file_loads_without_warning() {
        let path = temp_file("ok", "phone_ip = \"192.168.0.246\"\n");
        let (cfg, warning) = Config::load_or_recover(&path);
        assert_eq!(cfg.phone_ip, "192.168.0.246");
        assert!(warning.is_none());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn whole_number_gain_is_still_a_float() {
        let cfg = Config { gain_db: 3.0, ..Config::default() };
        let back: Config = toml::from_str(&cfg.to_toml()).unwrap();
        assert_eq!(back.gain_db, 3.0);
    }
}
