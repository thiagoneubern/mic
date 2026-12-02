//! Interface language: English (the default) or Portuguese.
//!
//! Texts in the `.slint` files are translated by Slint (`@tr` + `ui/translations/pt/...po`).
//! Messages produced in Rust and shown in the window use [`t`] / [`pick`], with both languages
//! side by side at the call site. The command line (`mic.exe`) stays in English.

use std::sync::atomic::{AtomicU8, Ordering};

use serde::{Deserialize, Serialize};

/// Language actually in use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    En,
    Pt,
}

impl Language {
    /// Locale code used by Slint's bundled translations ("" or "en" = the default texts).
    pub fn code(self) -> &'static str {
        match self {
            Language::En => "en",
            Language::Pt => "pt",
        }
    }
}

/// What the user chose in Advanced (`language` in `mic.toml`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LanguageSetting {
    /// Follow the Windows display language.
    #[default]
    Auto,
    En,
    Pt,
}

impl LanguageSetting {
    pub const ALL: [LanguageSetting; 3] = [Self::Auto, Self::En, Self::Pt];

    pub fn resolve(self) -> Language {
        match self {
            Self::Auto => system_language(),
            Self::En => Language::En,
            Self::Pt => Language::Pt,
        }
    }

    /// Value written to `mic.toml`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::En => "en",
            Self::Pt => "pt",
        }
    }

    pub fn index(self) -> usize {
        Self::ALL.iter().position(|l| *l == self).unwrap_or(0)
    }

    pub fn from_index(i: usize) -> Self {
        Self::ALL.get(i).copied().unwrap_or_default()
    }
}

/// Portuguese when the Windows display language is Portuguese (any country), English otherwise.
pub fn system_language() -> Language {
    #[cfg(windows)]
    {
        // GetUserDefaultUILanguage returns a LANGID; the low 10 bits are the primary language.
        const LANG_PORTUGUESE: u16 = 0x16;
        let langid = unsafe { windows_sys::Win32::Globalization::GetUserDefaultUILanguage() };
        if langid & 0x3ff == LANG_PORTUGUESE {
            return Language::Pt;
        }
    }
    Language::En
}

static CURRENT: AtomicU8 = AtomicU8::new(0);

pub fn set(language: Language) {
    CURRENT.store(matches!(language, Language::Pt) as u8, Ordering::Relaxed);
}

pub fn current() -> Language {
    if CURRENT.load(Ordering::Relaxed) == 1 { Language::Pt } else { Language::En }
}

/// Picks the text for the current language.
pub fn t(en: &'static str, pt: &'static str) -> &'static str {
    match current() {
        Language::En => en,
        Language::Pt => pt,
    }
}

/// Like [`t`], for texts built with `format!`.
pub fn pick(en: String, pt: String) -> String {
    match current() {
        Language::En => en,
        Language::Pt => pt,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_current_language() {
        set(Language::Pt);
        assert_eq!(t("Connected", "Conectado"), "Conectado");
        set(Language::En);
        assert_eq!(t("Connected", "Conectado"), "Connected");
        assert_eq!(pick("a".into(), "b".into()), "a");
    }

    #[test]
    fn setting_roundtrip() {
        for s in LanguageSetting::ALL {
            assert_eq!(LanguageSetting::from_index(s.index()), s);
        }
        assert_eq!(LanguageSetting::Pt.resolve(), Language::Pt);
        assert_eq!(LanguageSetting::En.resolve().code(), "en");
    }
}
