//! "Start with Windows": the `mic` value in `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.
//! It lives in the user's registry, so it needs no administrator rights.

use std::path::Path;

use anyhow::{Context, Result};
use winreg::RegKey;
use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE};

use crate::i18n::t;

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const VALUE_NAME: &str = "mic";
/// Argument that makes micapp open straight into the tray and connect by itself.
pub const TRAY_ARG: &str = "--tray";

/// Command written to the registry for the given executable.
fn command_for(exe: &Path) -> String {
    format!("\"{}\" {TRAY_ARG}", exe.display())
}

/// True if Windows will start *this* executable at sign-in.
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
        .context(t("could not open the Run registry key", "falha ao abrir a chave Run do registro"))?;
    if enabled {
        let exe = std::env::current_exe()
            .context(t("could not locate the executable", "não foi possível localizar o executável"))?;
        key.set_value(VALUE_NAME, &command_for(&exe))
            .context(t("could not turn on Start with Windows", "falha ao ativar o início com o Windows"))?;
    } else {
        match key.delete_value(VALUE_NAME) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(e).context(t(
                    "could not turn off Start with Windows",
                    "falha ao desativar o início com o Windows",
                ));
            }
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
