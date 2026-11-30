//! Atualizacao: consulta a ultima Release no GitHub, baixa o instalador, confere o SHA-256
//! e abre o instalador em modo de atualizacao (ele fecha o app, atualiza e o reabre).

use std::fs::File;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};

/// Versao deste executavel (do Cargo.toml).
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
const REPO: &str = "thiagoneubern/mic";
const USER_AGENT: &str = concat!("mic-updater/", env!("CARGO_PKG_VERSION"));
/// So baixamos arquivos publicados nas Releases deste repositorio.
const DOWNLOAD_PREFIX: &str = "https://github.com/thiagoneubern/mic/releases/download/";
const PAGE_PREFIX: &str = "https://github.com/thiagoneubern/mic/releases/";
/// Argumento que o instalador entende como "atualizacao automatica" (ver installer/mic.iss).
pub const INSTALLER_ARGS: &str = "/SILENT /SUPPRESSMSGBOXES /NORESTART /AUTOUPDATE";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(pub u32, pub u32, pub u32);

impl Version {
    /// Aceita "0.3.0" ou "v0.3.0".
    pub fn parse(s: &str) -> Option<Self> {
        let mut parts = s.trim().trim_start_matches('v').split('.');
        let mut next = || parts.next()?.parse().ok();
        let v = Version(next()?, next()?, next()?);
        parts.next().is_none().then_some(v)
    }

    pub fn current() -> Self {
        Self::parse(CURRENT).expect("versao do Cargo.toml no formato x.y.z")
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

/// Uma Release publicada, com os enderecos ja conferidos.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: Version,
    /// Pagina da Release (notas).
    pub page_url: String,
    pub setup_url: String,
    pub sha256_url: String,
}

/// Cliente HTTPS usando o SChannel e os certificados do proprio Windows.
fn agent() -> ureq::Agent {
    use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
    ureq::Agent::config_builder()
        .tls_config(
            TlsConfig::builder()
                .provider(TlsProvider::NativeTls)
                .root_certs(RootCerts::PlatformVerifier)
                .build(),
        )
        .timeout_global(Some(Duration::from_secs(120)))
        .user_agent(USER_AGENT)
        .build()
        .into()
}

/// Ultima Release publicada (ignora rascunhos e pre-lancamentos, como a API do GitHub).
pub fn latest() -> Result<Release> {
    let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let json = agent()
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .call()
        .context("não foi possível consultar o GitHub")?
        .body_mut()
        .read_to_string()
        .context("resposta do GitHub incompleta")?;
    parse_release(&json)
}

/// Interpreta o JSON de `GET /repos/{repo}/releases/latest`.
pub fn parse_release(json: &str) -> Result<Release> {
    let v: serde_json::Value = serde_json::from_str(json).context("resposta do GitHub inválida")?;
    let tag = v["tag_name"].as_str().context("release sem tag")?;
    let version = Version::parse(tag).with_context(|| format!("tag fora do padrão: {tag}"))?;
    let page_url = v["html_url"].as_str().unwrap_or_default().to_string();

    let asset = |name: &str| -> Result<String> {
        let url = v["assets"]
            .as_array()
            .and_then(|list| list.iter().find(|a| a["name"] == name))
            .and_then(|a| a["browser_download_url"].as_str())
            .with_context(|| format!("a release {tag} não tem o arquivo {name}"))?;
        if !url.starts_with(DOWNLOAD_PREFIX) {
            bail!("endereço de download inesperado: {url}");
        }
        Ok(url.to_string())
    };
    let setup = format!("mic-setup-{version}.exe");
    Ok(Release {
        version,
        page_url: if page_url.starts_with(PAGE_PREFIX) { page_url } else { format!("{PAGE_PREFIX}latest") },
        setup_url: asset(&setup)?,
        sha256_url: asset(&format!("{setup}.sha256"))?,
    })
}

/// `Some(release)` se houver versao mais nova que esta.
pub fn check() -> Result<Option<Release>> {
    let release = latest()?;
    Ok((release.version > Version::current()).then_some(release))
}

/// Le o hash de um arquivo `.sha256` no formato "hash  nome".
pub fn parse_sha256_file(text: &str) -> Result<[u8; 32]> {
    let hex = text.split_whitespace().next().context("arquivo .sha256 vazio")?;
    if hex.len() != 64 {
        bail!("hash SHA-256 com tamanho inválido");
    }
    let mut out = [0u8; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).context("hash SHA-256 inválido")?;
    }
    Ok(out)
}

/// Baixa o instalador para uma pasta temporaria e confere o SHA-256 publicado.
/// `progress(baixado, total)` e chamado durante o download (`total` = 0 se desconhecido).
pub fn download(release: &Release, mut progress: impl FnMut(u64, u64)) -> Result<PathBuf> {
    let agent = agent();
    let expected = parse_sha256_file(
        &agent
            .get(&release.sha256_url)
            .call()
            .context("falha ao baixar o .sha256")?
            .body_mut()
            .read_to_string()?,
    )?;

    let dir = std::env::temp_dir().join("mic-update");
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(format!("mic-setup-{}.exe", release.version));

    let response = agent.get(&release.setup_url).call().context("falha ao baixar o instalador")?;
    let total = response
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let mut reader = response.into_body().into_with_config().limit(200 * 1024 * 1024).reader();
    let mut file = File::create(&path).with_context(|| format!("falha ao criar {}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut done = 0u64;
    loop {
        let n = reader.read(&mut buf).context("download interrompido")?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        file.write_all(&buf[..n])?;
        done += n as u64;
        progress(done, total);
    }
    file.sync_all()?;
    drop(file);

    if hasher.finalize().as_slice() != expected {
        let _ = std::fs::remove_file(&path);
        bail!("o arquivo baixado não confere com o SHA-256 publicado; a atualização foi cancelada");
    }
    Ok(path)
}

/// Abre o instalador pedindo permissao de administrador (UAC) ao Windows.
#[cfg(windows)]
pub fn launch_installer(path: &std::path::Path) -> Result<()> {
    shell_open(&path.to_string_lossy(), Some(INSTALLER_ARGS))
}

/// Abre a pagina da Release no navegador padrao.
#[cfg(windows)]
pub fn open_page(release: &Release) -> Result<()> {
    shell_open(&release.page_url, None)
}

/// `ShellExecuteW` com o verbo "open": abre URLs no navegador e, para um executavel que exige
/// administrador, mostra o pedido do UAC (o `std::process::Command` falharia com erro 740).
#[cfg(windows)]
fn shell_open(target: &str, args: Option<&str>) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let wide = |s: &str| -> Vec<u16> { std::ffi::OsStr::new(s).encode_wide().chain([0]).collect() };
    let verb = wide("open");
    let file = wide(target);
    let params = args.map(wide);
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            params.as_ref().map_or(std::ptr::null(), |p| p.as_ptr()),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    // Pela documentacao do ShellExecuteW, valores ate 32 indicam erro.
    if result as isize <= 32 {
        bail!("o Windows não conseguiu abrir {target} (código {})", result as isize);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_numerically() {
        assert_eq!(Version::parse("v0.3.0"), Some(Version(0, 3, 0)));
        assert!(Version::parse("0.10.0") > Version::parse("0.9.9"));
        assert!(Version::parse("1.0.0") > Version::parse("0.99.99"));
        assert_eq!(Version::parse("0.3"), None);
        assert_eq!(Version::parse("0.3.0.1"), None);
        assert_eq!(Version::parse("v0.3.x"), None);
        assert_eq!(Version::current().to_string(), CURRENT);
    }

    const SAMPLE: &str = r#"{
        "tag_name": "v0.4.0",
        "html_url": "https://github.com/thiagoneubern/mic/releases/tag/v0.4.0",
        "assets": [
            {"name": "mic-setup-0.4.0.exe", "browser_download_url": "https://github.com/thiagoneubern/mic/releases/download/v0.4.0/mic-setup-0.4.0.exe"},
            {"name": "mic-setup-0.4.0.exe.sha256", "browser_download_url": "https://github.com/thiagoneubern/mic/releases/download/v0.4.0/mic-setup-0.4.0.exe.sha256"}
        ]
    }"#;

    #[test]
    fn parses_github_release() {
        let r = parse_release(SAMPLE).unwrap();
        assert_eq!(r.version, Version(0, 4, 0));
        assert!(r.setup_url.ends_with("/mic-setup-0.4.0.exe"));
        assert!(r.sha256_url.ends_with("/mic-setup-0.4.0.exe.sha256"));
        assert!(r.page_url.ends_with("/tag/v0.4.0"));
    }

    #[test]
    fn rejects_downloads_outside_the_official_repo() {
        let evil = SAMPLE.replace(
            "https://github.com/thiagoneubern/mic/releases/download/v0.4.0/mic-setup-0.4.0.exe\"",
            "https://example.com/mic-setup-0.4.0.exe\"",
        );
        assert!(parse_release(&evil).is_err());
    }

    #[test]
    fn rejects_release_without_installer() {
        let missing = SAMPLE.replace("mic-setup-0.4.0.exe\"", "outro.exe\"");
        assert!(parse_release(&missing).is_err());
    }

    #[test]
    fn reads_sha256_files() {
        let hash = "29b0b7866c80041ab4b1dd1fe4d3961d2f5ae16aa7080d0d8154fa22e37abc2e";
        let parsed = parse_sha256_file(&format!("{hash}  mic-setup-0.4.0.exe\r\n")).unwrap();
        assert_eq!(parsed[0], 0x29);
        assert_eq!(parsed[31], 0x2e);
        assert!(parse_sha256_file("abc  arquivo").is_err());
        assert!(parse_sha256_file("").is_err());
    }
}
