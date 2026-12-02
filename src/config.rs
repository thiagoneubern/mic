//! Configuracao em `mic.toml`, na mesma pasta do executavel.

use std::net::IpAddr;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use crate::PREFILL_MS;
use crate::dsp::NoiseReduction;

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
    /// Ultima verificacao automatica de atualizacao (segundos desde 1970).
    #[serde(default)]
    pub last_update_check: u64,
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
        }
    }
}

impl Config {
    /// `%APPDATA%\mic\mic.toml` (pasta padrao do Windows para configuracoes do usuario).
    ///
    /// Assim a configuracao sobrevive a `cargo clean` e a reinstalacoes. Na primeira vez, copia o
    /// `mic.toml` antigo que ficava ao lado do executavel, se existir.
    pub fn default_path() -> Result<PathBuf> {
        let appdata = std::env::var_os("APPDATA").context("variavel APPDATA nao definida")?;
        let dir = PathBuf::from(appdata).join("mic");
        std::fs::create_dir_all(&dir)
            .with_context(|| format!("falha ao criar {}", dir.display()))?;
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

    /// Le o arquivo; se ele nao existir, cria um modelo comentado.
    /// Nao valida: use [`Config::validate`] depois de aplicar sobrescritas da linha de comando.
    pub fn load_or_create(path: &Path) -> Result<Self> {
        if !path.exists() {
            Config::default().save(path)?;
        }
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("falha ao ler {}", path.display()))?;
        // Editores do Windows as vezes gravam um BOM no inicio.
        let text = text.trim_start_matches('\u{feff}');
        toml::from_str(text).with_context(|| format!("erro em {}", path.display()))
    }

    /// Como [`Config::load_or_create`], mas nunca falha: se o arquivo tiver erro, ele e guardado
    /// como `mic.toml.erro` (para nao se perder no proximo salvamento) e volta o padrao.
    /// Devolve tambem um aviso para mostrar ao usuario, quando algo foi corrigido.
    pub fn load_or_recover(path: &Path) -> (Self, Option<String>) {
        match Self::load_or_create(path) {
            Ok(cfg) => {
                let fixed = cfg.clone().sanitized();
                let warning = (fixed != cfg).then(|| {
                    "Alguns valores do mic.toml estavam fora da faixa válida e foram ajustados.".to_string()
                });
                (fixed, warning)
            }
            Err(e) => {
                let backup = path.with_extension("toml.erro");
                let kept = std::fs::copy(path, &backup).is_ok();
                let warning = if kept {
                    format!(
                        "O mic.toml tinha um erro e foi guardado como {}. As configurações voltaram ao padrão. ({e:#})",
                        backup.display()
                    )
                } else {
                    format!("Não foi possível ler o mic.toml; as configurações voltaram ao padrão. ({e:#})")
                };
                (Config::default(), Some(warning))
            }
        }
    }

    /// Leva valores editados a mao para a faixa que o app aceita.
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

    /// Grava o arquivo com comentarios explicando cada opcao.
    pub fn save(&self, path: &Path) -> Result<()> {
        std::fs::write(path, self.to_toml())
            .with_context(|| format!("falha ao gravar {}", path.display()))
    }

    fn to_toml(&self) -> String {
        format!(
            r#"# Configuracao do mic (cliente do WO Mic). Fica em %APPDATA%\mic\mic.toml.
# A janela do micapp atualiza este arquivo sozinha. Se editar a mao, reabra o programa.

# IP que o app WO Mic mostra no celular ao tocar em Start (ex.: "192.168.0.246").
phone_ip = {phone_ip}

# Porta de controle configurada no app ("control port").
control_port = {control_port}

# Porta UDP do PC onde o audio chega.
udp_port = {udp_port}

# Dispositivo de saida (basta um trecho do nome). Use "mic list" para ver os nomes.
output = {output}

# Latencia maxima em ms. Acima disso o audio atrasado e descartado.
max_buffer_ms = {max_buffer_ms}

# Ganho do microfone em dB (0 = original, 6 = dobro da amplitude, -6 = metade).
gain_db = {gain_db:?}

# Tambem tocar o audio nos alto-falantes (para se ouvir).
monitor = {monitor}

# Melhorar voz: corta graves (80 Hz), reduz ruido de fundo e nivela o volume.
enhance_voice = {enhance_voice}

# Intensidade da reducao de ruido: "leve" (ate 10 dB), "medio" (ate 18 dB) ou "forte" (sem limite).
noise_reduction = "{noise_reduction}"

# Verificar uma vez por dia se ha versao nova no GitHub.
check_updates = {check_updates}

# Uso interno: ultima verificacao automatica (segundos desde 1970).
last_update_check = {last_update_check}
"#,
            phone_ip = quote(&self.phone_ip),
            control_port = self.control_port,
            udp_port = self.udp_port,
            output = quote(&self.output),
            max_buffer_ms = self.max_buffer_ms,
            gain_db = self.gain_db,
            monitor = self.monitor,
            enhance_voice = self.enhance_voice,
            noise_reduction = match self.noise_reduction {
                NoiseReduction::Leve => "leve",
                NoiseReduction::Medio => "medio",
                NoiseReduction::Forte => "forte",
            },
            check_updates = self.check_updates,
            last_update_check = self.last_update_check,
        )
    }

    pub fn validate(&self) -> Result<IpAddr> {
        if self.phone_ip.trim().is_empty() {
            bail!("preencha phone_ip no mic.toml com o IP que o WO Mic mostra no celular");
        }
        let ip = self
            .phone_ip
            .trim()
            .parse()
            .with_context(|| format!("phone_ip invalido: \"{}\"", self.phone_ip))?;
        if self.max_buffer_ms < PREFILL_MS + 40 {
            bail!("max_buffer_ms precisa ser pelo menos {}", PREFILL_MS + 40);
        }
        if !(-30.0..=30.0).contains(&self.gain_db) {
            bail!("gain_db precisa estar entre -30 e 30");
        }
        Ok(ip)
    }
}

/// String TOML basica entre aspas.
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
        assert!(cfg.check_updates, "verificar atualizacoes vem ligado");
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn minimal_file_uses_defaults() {
        let cfg: Config = toml::from_str(r#"phone_ip = "192.168.0.246""#).unwrap();
        assert_eq!(cfg.output, "CABLE Input");
        // Arquivos de versoes antigas (sem o campo) passam a verificar atualizacoes.
        assert!(cfg.check_updates);
        assert_eq!(cfg.validate().unwrap().to_string(), "192.168.0.246");
    }

    #[test]
    fn rejects_typos() {
        assert!(toml::from_str::<Config>("phone_ip = \"1.2.3.4\"\ngain = 3").is_err());
    }

    #[test]
    fn save_roundtrip() {
        let cfg = Config {
            phone_ip: "10.0.0.7".into(),
            output: "Saida \"estranha\" \\ x".into(),
            gain_db: -4.5,
            monitor: true,
            enhance_voice: true,
            noise_reduction: NoiseReduction::Medio,
            check_updates: false,
            last_update_check: 1_800_000_000,
            ..Config::default()
        };
        let back: Config = toml::from_str(&cfg.to_toml()).unwrap();
        assert!(back.enhance_voice);
        assert_eq!(back.noise_reduction, NoiseReduction::Medio);
        assert!(!back.check_updates);
        assert_eq!(back.last_update_check, 1_800_000_000);
        assert_eq!(back.phone_ip, "10.0.0.7");
        assert_eq!(back.output, cfg.output);
        assert_eq!(back.gain_db, -4.5);
        assert!(back.monitor);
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
        let path = temp_file("quebrado", "phone_ip = \"192.168.0.246\"\nvolume = 3\n"); // campo inexistente
        let (cfg, warning) = Config::load_or_recover(&path);
        assert_eq!(cfg, Config::default());
        assert!(warning.unwrap().contains("mic.toml.erro"));
        let backup = path.with_extension("toml.erro");
        assert!(std::fs::read_to_string(&backup).unwrap().contains("192.168.0.246"), "copia guardada");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn out_of_range_values_are_fixed_with_a_warning() {
        let path = temp_file("faixa", "phone_ip = \"192.168.0.246\"\nmax_buffer_ms = 5\ngain_db = 80.0\n");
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
