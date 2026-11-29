//! "Iniciar com o Windows": valor `mic` em `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.
//! Fica no registro do usuario, entao nao precisa de administrador.

use std::path::Path;

use anyhow::{Context, Result};
use winreg::RegKey;
use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE};

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const VALUE_NAME: &str = "mic";
/// Argumento que faz o micapp abrir direto na bandeja e conectar sozinho.
pub const TRAY_ARG: &str = "--tray";

/// Comando gravado no registro para o executavel informado.
fn command_for(exe: &Path) -> String {
    format!("\"{}\" {TRAY_ARG}", exe.display())
}

/// Verdadeiro se o Windows vai abrir *este* executavel ao entrar.
pub fn is_enabled() -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey_with_flags(RUN_KEY, KEY_READ)
        .and_then(|key| key.get_value::<String, _>(VALUE_NAME))
        .is_ok_and(|cmd| cmd.eq_ignore_ascii_case(&command_for(&exe)))
}

pub fn set_enabled(enabled: bool) -> Result<()> {
    let key = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey_with_flags(RUN_KEY, KEY_SET_VALUE)
        .context("falha ao abrir a chave Run do registro")?;
    if enabled {
        let exe = std::env::current_exe().context("nao foi possivel localizar o executavel")?;
        key.set_value(VALUE_NAME, &command_for(&exe))
            .context("falha ao ativar o inicio com o Windows")?;
    } else {
        match key.delete_value(VALUE_NAME) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e).context("falha ao desativar o inicio com o Windows"),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_quotes_path_and_adds_tray_flag() {
        let cmd = command_for(Path::new(r"C:\Program Files\mic\micapp.exe"));
        assert_eq!(cmd, r#""C:\Program Files\mic\micapp.exe" --tray"#);
    }
}
