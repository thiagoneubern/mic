//! PC client for the WO Mic app: receives the phone's audio and plays it into a virtual microphone.

pub mod audio;
#[cfg(windows)]
pub mod autostart;
pub mod config;
pub mod discover;
pub mod dsp;
pub mod i18n;
pub mod net;
pub mod protocol;
pub mod update;

/// Minimum amount of buffered audio before playback starts.
pub const PREFILL_MS: u32 = 60;
