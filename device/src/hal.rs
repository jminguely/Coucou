//! Hardware Abstraction Layer (HAL) traits for Coucou Box.
//!
//! Real Pi 3B drivers (`rppal`, `alsa`, `bluer`, `NetworkManager`) and macOS
//! simulator / deterministic unit-test mocks both implement these exact traits.

use coucou_core::protocol::ContactColor;

/// Semantic LED animations mapped onto the 12× WS2812B SPI ring.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LedPattern {
    Off,
    IdleOnline,
    IdleOfflineAmber,
    UnreadPulse { color: ContactColor },
    CardSelected { color: ContactColor },
    RecordingRed,
    SentConfirm,
    PlayingGreen { color: ContactColor },
    BleOnboardingBlue,
    NfcPairingPulse { color: ContactColor },
}

/// Pre-recorded French system voice prompts (zero robotic TTS).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemPrompt {
    PoseUneCarte,
    ModeReglageActive,
    PoseLaCartePourAssocier,
    CarteAssociee,
    Connectee,
    PasDeMessage,
    ChimeIncoming,
    ChimeStartTalk,
    ChimeSent,
}

/// Abstracts the 12× WS2812B LED ring (SPI0 `GPIO 10` on Pi 3B, SwiftUI canvas on macOS).
pub trait LedRingHal {
    fn show(&mut self, pattern: LedPattern, brightness_pct: u8);
}

/// Abstracts MAX98357A (`I2S` + `GPIO 25 SD` hardware shutdown) and USB UAC1 Microphone.
pub trait AudioHal {
    /// Hardware anti-feedback shutdown (`GPIO 25` LOW on Pi 3B).
    /// MUST be called with `true` strictly BEFORE `start_recording()`.
    fn set_amp_shutdown(&mut self, shutdown: bool);

    fn start_recording(&mut self);
    fn stop_recording(&mut self) -> Vec<i16>;

    fn play_prompt(&mut self, prompt: SystemPrompt, volume_pct: u8);
    fn play_spoken_name(&mut self, peer_node_id: &[u8; 32], volume_pct: u8);
    fn play_voice_pcm(&mut self, pcm: &[i16], volume_pct: u8);
    fn stop_playback(&mut self);
}

/// Abstracts BLE peripheral advertising (BlueZ on Pi 3B, Bonjour/TCP loopback on Simulator).
pub trait BleHal {
    fn start_advertising(&mut self, timeout_secs: u64);
    fn stop_advertising(&mut self);
    fn is_advertising(&self) -> bool;
}

/// Monotonic + wall-clock abstraction for deterministic testing of all child timers.
pub trait ClockHal {
    fn now_ms(&self) -> u64;
    fn now_utc_secs(&self) -> i64;
    fn local_minutes_since_midnight(&self) -> u16;
}
