//! Cliente de PC para o app WO Mic: recebe o audio do iPhone e toca num microfone virtual.

pub mod audio;
#[cfg(windows)]
pub mod autostart;
pub mod config;
pub mod discover;
pub mod dsp;
pub mod net;
pub mod protocol;
pub mod update;

/// Tempo minimo de audio acumulado antes de comecar a tocar.
pub const PREFILL_MS: u32 = 60;
