//! Configuracao em `mic.toml`, na mesma pasta do executavel.

use std::net::IpAddr;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use crate::PREFILL_MS;

const TEMPLATE: &str = r#"# Configuracao do mic (cliente do WO Mic).
# Depois de editar, feche e abra o programa de novo.

# IP que o app WO Mic mostra no iPhone ao tocar em Start (ex.: "192.168.0.246").
phone_ip = ""

# Porta de controle configurada no app ("control port").
control_port = 8125

# Porta UDP do PC onde o audio chega.
udp_port = 60000

# Dispositivo de saida (basta um trecho do nome). Use "mic list" para ver os nomes.
output = "CABLE Input"

# Latencia maxima em ms. Acima disso o audio atrasado e descartado.
max_buffer_ms = 200

# Ganho do microfone em dB (0 = original, 6 = dobro da amplitude, -6 = metade).
gain_db = 0.0
"#;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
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

impl Config {
    /// `mic.toml` ao lado do executavel.
    pub fn default_path() -> Result<PathBuf> {
        let exe = std::env::current_exe().context("nao foi possivel localizar o executavel")?;
        Ok(exe.with_file_name("mic.toml"))
    }

    /// Le o arquivo; se ele nao existir, cria um modelo comentado.
    /// Nao valida: use [`Config::validate`] depois de aplicar sobrescritas da linha de comando.
    pub fn load_or_create(path: &Path) -> Result<Self> {
        if !path.exists() {
            std::fs::write(path, TEMPLATE)
                .with_context(|| format!("falha ao criar {}", path.display()))?;
        }
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("falha ao ler {}", path.display()))?;
        toml::from_str(&text).with_context(|| format!("erro em {}", path.display()))
    }

    pub fn validate(&self) -> Result<IpAddr> {
        if self.phone_ip.trim().is_empty() {
            bail!("preencha phone_ip no mic.toml com o IP que o WO Mic mostra no iPhone");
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_parses_and_requires_ip() {
        let cfg: Config = toml::from_str(TEMPLATE).unwrap();
        assert_eq!(cfg.control_port, 8125);
        assert_eq!(cfg.udp_port, 60000);
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn minimal_file_uses_defaults() {
        let cfg: Config = toml::from_str(r#"phone_ip = "192.168.0.246""#).unwrap();
        assert_eq!(cfg.output, "CABLE Input");
        assert_eq!(cfg.validate().unwrap().to_string(), "192.168.0.246");
    }

    #[test]
    fn rejects_typos() {
        assert!(toml::from_str::<Config>("phone_ip = \"1.2.3.4\"\ngain = 3").is_err());
    }
}
