//! Hardware Abstraction Layer (HAL) traits for Coucou Box.
//!
//! Real Pi 3B drivers (`rppal`, `alsa`, `zbus`, `NetworkManager`) and macOS
//! simulator / deterministic unit-test mocks both implement these exact traits.

use coucou_core::{ble::SasColor, protocol::ContactColor};

/// Sub-mode for `LedPattern::SettingsVoice` while a setup/settings announcement plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsVoiceKind {
    BleBlue,
    NfcPairing,
    FactoryReset,
}

/// Semantic LED animations mapped onto the 12× WS2812B SPI ring at 50 Hz
/// with automatic ~250 ms crossfade transitions between states.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LedPattern {
    Off,
    /// Warm golden startup wave when the box boots (`progress_pct`: 0..=100).
    Startup { progress_pct: u8 },
    /// Daytime calm idle: gentle warm-gold firefly ("luciole") wandering organically around the ring.
    IdleOnline,
    /// Nighttime quiet hours sleep: 100 % dark so the child's bedroom stays completely pitch-black.
    IdleSleep,
    /// Offline / Wi-Fi lost: slow soft amber firefly.
    IdleOfflineAmber,
    /// Unread incoming voice: smooth sub-pixel comet (or opposite double-comet for duotone).
    UnreadPulse {
        color: ContactColor,
        secondary: Option<ContactColor>,
    },
    /// Crystalline sparkle burst in sender's color(s) synced with `ChimeIncoming` before `UnreadPulse`.
    IncomingSparkle {
        color: ContactColor,
        secondary: Option<ContactColor>,
        progress_pct: u8,
        level_pct: u8,
    },
    /// NFC card placed / quick-reply halo (`reveal_pct`: 0..=100 radial opening from 12h -> 6h).
    CardSelected {
        color: ContactColor,
        secondary: Option<ContactColor>,
        reveal_pct: u8,
    },
    /// Radial reveal + voice-modulated halo synced with a contact's spoken name or fallback chime.
    SpokenNamePulse {
        color: ContactColor,
        secondary: Option<ContactColor>,
        progress_pct: u8,
        level_pct: u8,
    },
    /// 4-second live uni/duotone color preview from parent app with smooth fade-out (`fade_pct`: 0..=100).
    ColorPreview {
        color: ContactColor,
        secondary: Option<ContactColor>,
        fade_pct: u8,
    },
    /// Active recording (Red button held): living crimson wave (`near_limit` = last 5 s before 60 s cap).
    RecordingRed { near_limit: bool },
    /// Voice sent confirmation: circular prairie-green "flight" wave (`progress_pct`: 0..=100).
    SentConfirm { progress_pct: u8 },
    /// Voice playback: 100 % sender's uni/duotone color(s) modulated live by voice amplitude (`level_pct`: 0..=100).
    PlayingVoice {
        color: ContactColor,
        secondary: Option<ContactColor>,
        level_pct: u8,
    },
    /// Non-punitive warm-white gentle double-beat (legacy / generic soft feedback).
    SoftFeedback { progress_pct: u8 },
    /// Warm-white gentle clockwise invitation sweep synced with `PoseUneCarte`.
    PromptGuideCard { progress_pct: u8, level_pct: u8 },
    /// Gentle warm-white + pearl questioning pendulum synced with `CarteInconnue`.
    PromptUnknownCard { progress_pct: u8, level_pct: u8 },
    /// Soft exhale blending contact color(s) + warm white synced with `PasDeMessage`.
    PromptNoMessage {
        color: ContactColor,
        secondary: Option<ContactColor>,
        progress_pct: u8,
        level_pct: u8,
    },
    /// Calm hourglass/pendulum blending soft amber + contact color(s) synced with `AttendsReponse`.
    PromptWaitReply {
        color: ContactColor,
        secondary: Option<ContactColor>,
        progress_pct: u8,
        level_pct: u8,
    },
    /// Distinct soft coral-amber diagnostic double-pulse synced with `MicroAbsent`.
    PromptMicMissing { progress_pct: u8, level_pct: u8 },
    /// Joyful radial celebration bloom + shimmer synced with `CarteAssociee` / `Connectee`.
    SetupSuccess {
        color: Option<ContactColor>,
        secondary: Option<ContactColor>,
        progress_pct: u8,
        level_pct: u8,
    },
    /// Subtle asynchronous twinkling blue breathing while awaiting BLE connection.
    BleOnboardingBlue,
    /// Visual 2-color SAS confirmation (6 LEDs + 6 LEDs) awaiting physical Green press.
    BleConfirmDuo { left: SasColor, right: SasColor },
    /// NFC card pairing pulse in target contact's uni/duotone color(s).
    NfcPairingPulse {
        color: ContactColor,
        secondary: Option<ContactColor>,
    },
    /// Progressive red warning gauge while holding Red + Green from 6 s to 15 s.
    FactoryResetHold { progress_leds: u8 },
    /// Pulsing red awaiting the exact `Red -> Green -> Green -> Red` sequence (`0..=4` matched).
    FactoryResetConfirm { matched_steps: u8 },
    /// Settings / pairing / reset voice prompt modulation layered over the matching mode pattern.
    SettingsVoice {
        mode: SettingsVoiceKind,
        color: Option<ContactColor>,
        secondary: Option<ContactColor>,
        level_pct: u8,
    },
}

/// Embedded Nintendo DS melodic jingles & pre-recorded French system voice prompts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SystemPrompt {
    ChimeStartup,
    ChimeIncoming,
    ChimeCardTap,
    ChimeSpokenFallback,
    ChimeStartTalk,
    ChimeSent,
    PoseUneCarte,
    CarteInconnue,
    PasDeMessage,
    PasDeNouveauMessage,
    AttendsReponse,
    MicroAbsent,
    ModeReglageActive,
    PoseLaCartePourAssocier,
    CarteAssociee,
    Connectee,
    ModeReinitialisation,
}

/// Abstracts the 12× WS2812B LED ring (SPI0 `GPIO 10` on Pi 3B, SwiftUI canvas on macOS).
pub trait LedRingHal {
    fn show(&mut self, pattern: LedPattern, brightness_pct: u8);
}

/// Abstracts MAX98357A (`I2S` + `GPIO 25 SD` hardware shutdown) and USB/I2S Microphone.
pub trait AudioHal {
    /// Hardware anti-feedback shutdown (`GPIO 25` on Pi 3B).
    /// MUST be called with `true` strictly BEFORE `start_recording()`.
    fn set_amp_shutdown(&mut self, shutdown: bool);

    fn start_recording(&mut self);
    fn stop_recording(&mut self) -> Vec<i16>;

    fn play_prompt(&mut self, prompt: SystemPrompt, volume_pct: u8);
    fn play_spoken_name(&mut self, peer_node_id: &[u8; 32], volume_pct: u8);
    fn play_voice_pcm(&mut self, pcm: &[i16], volume_pct: u8);
    /// Plays pre-mastered jingle / mixed chime+voice PCM without re-applying aggressive vocal EQ.
    fn play_jingle_pcm(&mut self, pcm: &[i16], volume_pct: u8) {
        self.play_voice_pcm(pcm, volume_pct);
    }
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
