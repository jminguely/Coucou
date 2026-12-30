//! Forgiving child-facing state machine for Coucou Box.
//!
//! Locked UX & Security rules:
//! - NFC card active while present + 20 s grace period after removal.
//! - Card removal/bump during **Parler** never interrupts recording.
//! - 15 s quick-reply window after **Écouter**.
//! - 0.8 s minimum hold (ignores accidental taps), 60 s max recording duration.
//! - Hardware anti-feedback invariant: `set_amp_shutdown(true)` strictly precedes `start_recording()`.
//! - BLE is ALWAYS OFF by default (even on first boot). Hold Red + Green 5 s -> 180 s BLE window.
//! - Zero-QR BLE authentication: 2-color SAS on the 12-LED ring + physical Green button confirm (30 s).
//! - Child-proof physical factory reset: hold Red + Green 15 s, release, then `Red -> Green -> Green -> Red`.
//! - Live parent color preview lasts 4.0 s (2.5 s solid + 1.5 s smooth cosine fade-out).

use coucou_core::{
    audio::{
        MAX_VOICE_DURATION_MS, MIN_VOICE_DURATION_MS, SAMPLE_RATE_HZ, decode_audio_pcm_v1,
        encode_audio_pcm_v1, extract_waveform_peaks, normalize_pcm_i16,
    },
    ble::SasColor,
    crypto::{DeviceIdentity, VoiceEnvelope, VoicePayload},
    protocol::{BoxSettings, ContactColor},
    storage::CoucouStore,
};
use uuid::Uuid;

use crate::hal::{
    AudioHal, BleHal, ClockHal, LedPattern, LedRingHal, SettingsVoiceKind, SystemPrompt,
};
use crate::sound_pack::{
    card_signature_pcm, prompt_duration_ms, prompt_pcm, prompt_waveform_peaks,
};

pub const NFC_GRACE_MS: u64 = 20_000;
pub const QUICK_REPLY_MS: u64 = 15_000;
pub const BLE_COMBO_HOLD_MS: u64 = 5_000;
pub const BLE_TIMEOUT_MS: u64 = 180_000;
pub const BLE_CONFIRM_TIMEOUT_MS: u64 = 30_000;
pub const NFC_PAIRING_TIMEOUT_MS: u64 = 30_000;
pub const COLOR_PREVIEW_SOLID_MS: u64 = 2_500;
pub const COLOR_PREVIEW_TOTAL_MS: u64 = 4_000;
pub const RECORDING_NEAR_LIMIT_WINDOW_MS: u64 = 5_000;
pub const FACTORY_RESET_GAUGE_START_MS: u64 = 6_000;
pub const FACTORY_RESET_HOLD_MS: u64 = 15_000;
pub const FACTORY_RESET_CONFIRM_TIMEOUT_MS: u64 = 15_000;
/// Maximum audio volume cap during configured quiet hours (for messages, jingles, and prompts).
pub const QUIET_MAX_VOLUME_PCT: u8 = 45;

/// Exact 4-press sequence after the 15 s Red+Green hold (`true` = Red, `false` = Green).
const FACTORY_RESET_SEQUENCE_IS_RED: [bool; 4] = [true, false, false, true];

/// Events delivered to the Coucou box state machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BoxEvent {
    Tick,
    NfcCardPresent { uid: String },
    NfcCardRemoved,
    RedPressed,
    RedReleased,
    GreenPressed,
    GreenReleased,
    IncomingVoiceArrived { sender_id: [u8; 32], color: ContactColor },
    AdminStartNfcPairing {
        peer_node_id: [u8; 32],
        color: ContactColor,
        secondary_color: Option<ContactColor>,
    },
    AdminCancelNfcPairing,
    AdminPreviewColor {
        color: ContactColor,
        secondary_color: Option<ContactColor>,
    },
    BlePairingRequested { left: SasColor, right: SasColor },
    WifiStatusChanged { online: bool },
}

/// High-level observable state of the Coucou box.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BoxState {
    Idle,
    BleOnboarding {
        started_at_ms: u64,
    },
    BleAwaitingConfirm {
        started_at_ms: u64,
        ble_started_at_ms: u64,
        left: SasColor,
        right: SasColor,
    },
    CardSelected {
        peer_node_id: [u8; 32],
        color: ContactColor,
        secondary_color: Option<ContactColor>,
        card_present: bool,
        removed_at_ms: Option<u64>,
    },
    UnknownCard {
        uid: String,
    },
    Recording {
        target_peer_id: [u8; 32],
        color: ContactColor,
        secondary_color: Option<ContactColor>,
        started_at_ms: u64,
    },
    QuickReplyWindow {
        reply_peer_id: [u8; 32],
        color: ContactColor,
        secondary_color: Option<ContactColor>,
        started_at_ms: u64,
    },
    NfcPairingMode {
        peer_node_id: [u8; 32],
        color: ContactColor,
        secondary_color: Option<ContactColor>,
        started_at_ms: u64,
    },
    FactoryResetConfirm {
        started_at_ms: u64,
        step: u8,
        awaiting_release: bool,
    },
}

/// Side effect produced by the state machine for the network/daemon layer to dispatch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BoxAction {
    OutboxEnqueued { msg_id: Uuid, recipient_id: [u8; 32] },
    MessagePlayed { msg_id: Uuid, sender_id: [u8; 32] },
    NfcCardPaired { card_uid: String, peer_node_id: [u8; 32] },
    BlePairingConfirmed,
    BlePairingRejected,
    FactoryResetTriggered,
}

struct ActivePlayback {
    started_at_ms: u64,
    duration_ms: u64,
    color: ContactColor,
    secondary: Option<ContactColor>,
    peaks: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PromptAnimKind {
    Startup,
    IncomingSparkle {
        color: ContactColor,
        secondary: Option<ContactColor>,
    },
    SpokenNamePulse {
        color: ContactColor,
        secondary: Option<ContactColor>,
    },
    SentConfirm,
    PromptGuideCard,
    PromptUnknownCard,
    PromptNoMessage {
        color: ContactColor,
        secondary: Option<ContactColor>,
    },
    PromptWaitReply {
        color: ContactColor,
        secondary: Option<ContactColor>,
    },
    PromptMicMissing,
    SetupSuccess {
        color: Option<ContactColor>,
        secondary: Option<ContactColor>,
    },
    SettingsVoice {
        mode: SettingsVoiceKind,
        color: Option<ContactColor>,
        secondary: Option<ContactColor>,
    },
}

impl PromptAnimKind {
    fn to_pattern(self, progress_pct: u8, level_pct: u8) -> LedPattern {
        match self {
            Self::Startup => LedPattern::Startup { progress_pct },
            Self::IncomingSparkle { color, secondary } => LedPattern::IncomingSparkle {
                color,
                secondary,
                progress_pct,
                level_pct,
            },
            Self::SpokenNamePulse { color, secondary } => LedPattern::SpokenNamePulse {
                color,
                secondary,
                progress_pct,
                level_pct,
            },
            Self::SentConfirm => LedPattern::SentConfirm { progress_pct },
            Self::PromptGuideCard => LedPattern::PromptGuideCard {
                progress_pct,
                level_pct,
            },
            Self::PromptUnknownCard => LedPattern::PromptUnknownCard {
                progress_pct,
                level_pct,
            },
            Self::PromptNoMessage { color, secondary } => LedPattern::PromptNoMessage {
                color,
                secondary,
                progress_pct,
                level_pct,
            },
            Self::PromptWaitReply { color, secondary } => LedPattern::PromptWaitReply {
                color,
                secondary,
                progress_pct,
                level_pct,
            },
            Self::PromptMicMissing => LedPattern::PromptMicMissing {
                progress_pct,
                level_pct,
            },
            Self::SetupSuccess { color, secondary } => LedPattern::SetupSuccess {
                color,
                secondary,
                progress_pct,
                level_pct,
            },
            Self::SettingsVoice {
                mode,
                color,
                secondary,
            } => LedPattern::SettingsVoice {
                mode,
                color,
                secondary,
                level_pct,
            },
        }
    }
}

struct ActivePromptAnim {
    kind: PromptAnimKind,
    started_at_ms: u64,
    duration_ms: u64,
    peaks: Vec<u8>,
}

impl ActivePromptAnim {
    fn level_at(&self, elapsed_ms: u64) -> u8 {
        if self.peaks.is_empty() {
            return 75;
        }
        let idx = ((elapsed_ms as usize) * self.peaks.len()) / (self.duration_ms.max(1) as usize);
        let peak = self.peaks[idx.min(self.peaks.len() - 1)];
        ((u16::from(peak) * 100) / 255) as u8
    }

    fn pattern_at(&self, elapsed_ms: u64) -> LedPattern {
        let progress_pct = ((elapsed_ms * 100) / self.duration_ms.max(1)).min(100) as u8;
        let level_pct = self.level_at(elapsed_ms);
        self.kind.to_pattern(progress_pct, level_pct)
    }
}

pub struct CoucouBoxController<L, A, B, C> {
    identity: DeviceIdentity,
    store: CoucouStore,
    leds: L,
    audio: A,
    ble: B,
    clock: C,
    state: BoxState,
    wifi_online: bool,
    red_down: bool,
    green_down: bool,
    combo_started_at_ms: Option<u64>,
    ble_triggered_in_combo: bool,
    color_preview: Option<(ContactColor, Option<ContactColor>, u64)>,
    active_prompt_anim: Option<ActivePromptAnim>,
    active_playback: Option<ActivePlayback>,
    /// Live unread sender colors for idle unread indicator.
    cached_unread_colors: Option<(ContactColor, Option<ContactColor>)>,
    last_unread_check_ms: u64,
    /// Instant dialogue notification triggered by an incoming reply arriving mid-session.
    live_unread_alert: Option<([u8; 32], ContactColor, Option<ContactColor>)>,
    /// Deferred chime when a reply arrives while recording or playing another message.
    pending_live_chime: bool,
    /// In-memory cache of `BoxSettings` (avoids 100 SQLite queries/sec on the 50 Hz LED loop!).
    cached_settings: BoxSettings,
    last_settings_refresh_ms: u64,
}

impl<L: LedRingHal, A: AudioHal, B: BleHal, C: ClockHal> CoucouBoxController<L, A, B, C> {
    /// Boots the box cleanly into `BoxState::Idle` with BLE strictly OFF (even before first setup).
    /// Plays the warm Nintendo DS startup chime + golden wave during daytime (silent & pitch-dark at night!).
    pub fn new(
        identity: DeviceIdentity,
        store: CoucouStore,
        leds: L,
        audio: A,
        ble: B,
        clock: C,
    ) -> coucou_core::Result<Self> {
        let boot_ms = clock.now_ms();
        let settings = store.get_settings().unwrap_or_default();
        let is_quiet = settings.is_quiet_at(clock.local_minutes_since_midnight());
        let mut ctrl = Self {
            identity,
            store,
            leds,
            audio,
            ble,
            clock,
            state: BoxState::Idle,
            wifi_online: true,
            red_down: false,
            green_down: false,
            combo_started_at_ms: None,
            ble_triggered_in_combo: false,
            color_preview: None,
            active_prompt_anim: None,
            active_playback: None,
            cached_unread_colors: None,
            last_unread_check_ms: 0,
            live_unread_alert: None,
            pending_live_chime: false,
            cached_settings: settings.clone(),
            last_settings_refresh_ms: boot_ms,
        };
        ctrl.refresh_unread_cache(boot_ms);
        if is_quiet {
            ctrl.leds.show(LedPattern::IdleSleep, 0);
        } else {
            let brightness = ctrl.effective_led_brightness(&settings);
            ctrl.trigger_prompt_with_anim(
                SystemPrompt::ChimeStartup,
                PromptAnimKind::Startup,
                boot_ms,
                &settings,
                brightness,
            );
        }
        Ok(ctrl)
    }

    pub fn state(&self) -> &BoxState {
        &self.state
    }

    pub fn store(&self) -> &CoucouStore {
        &self.store
    }

    pub fn store_mut(&mut self) -> &mut CoucouStore {
        &mut self.store
    }

    pub fn audio(&self) -> &A {
        &self.audio
    }

    pub fn audio_mut(&mut self) -> &mut A {
        &mut self.audio
    }

    /// Exits BLE onboarding cleanly once setup/Wi-Fi configuration has finished.
    pub fn finish_ble_onboarding(&mut self) {
        self.ble.stop_advertising();
        if matches!(
            self.state,
            BoxState::BleOnboarding { .. } | BoxState::BleAwaitingConfirm { .. }
        ) {
            self.state = BoxState::Idle;
            self.refresh_idle_leds();
        }
    }

    pub fn leds(&self) -> &L {
        &self.leds
    }

    pub fn leds_mut(&mut self) -> &mut L {
        &mut self.leds
    }

    pub fn ble(&self) -> &B {
        &self.ble
    }

    pub fn clock_mut(&mut self) -> &mut C {
        &mut self.clock
    }

    /// Forces an immediate refresh of cached `BoxSettings` (e.g., right after `AdminCommand::SetSettings`).
    pub fn invalidate_settings_cache(&mut self) {
        if let Ok(s) = self.store.get_settings() {
            self.cached_settings = s;
            self.last_settings_refresh_ms = self.clock.now_ms();
        }
        self.refresh_idle_leds();
    }

    fn settings_snapshot(&mut self, now_ms: u64) -> BoxSettings {
        if now_ms.saturating_sub(self.last_settings_refresh_ms) >= 2_000 {
            if let Ok(s) = self.store.get_settings() {
                self.cached_settings = s;
            }
            self.last_settings_refresh_ms = now_ms;
        }
        self.cached_settings.clone()
    }

    fn abort_active_recording_if_any(&mut self) {
        if matches!(self.state, BoxState::Recording { .. }) {
            let _ = self.audio.stop_recording();
            self.audio.set_amp_shutdown(false);
        }
    }

    /// Processes a single event and returns any resulting side effects.
    pub fn handle(&mut self, event: BoxEvent) -> coucou_core::Result<Vec<BoxAction>> {
        let mut actions = Vec::new();
        let now = self.clock.now_ms();
        let settings = self.settings_snapshot(now);
        let brightness = self.effective_led_brightness(&settings);
        let is_quiet = settings.is_quiet_at(self.clock.local_minutes_since_midnight());

        match event {
            BoxEvent::WifiStatusChanged { online } => {
                self.wifi_online = online;
                self.refresh_idle_leds();
            }

            BoxEvent::IncomingVoiceArrived { sender_id, color } => {
                let secondary = self
                    .store
                    .get_peer(&sender_id)
                    .ok()
                    .flatten()
                    .and_then(|p| p.secondary_color);
                self.cached_unread_colors = Some((color, secondary));
                self.last_unread_check_ms = now;

                // True live dialogue mode: notify immediately in Idle, CardSelected, AND QuickReplyWindow!
                // If a reply arrives while recording or listening, defer the chime until it finishes.
                // Never interrupt BLE setup, NFC pairing, or factory reset.
                match self.state {
                    BoxState::Idle | BoxState::CardSelected { .. } | BoxState::QuickReplyWindow { .. } => {
                        if self.active_playback.is_none() {
                            self.live_unread_alert = Some((sender_id, color, secondary));
                            self.pending_live_chime = false;
                            if !is_quiet {
                                self.trigger_prompt_with_anim(
                                    SystemPrompt::ChimeIncoming,
                                    PromptAnimKind::IncomingSparkle { color, secondary },
                                    now,
                                    &settings,
                                    brightness,
                                );
                            } else if matches!(self.state, BoxState::Idle)
                                && self.active_prompt_anim.is_none()
                            {
                                self.leds.show(LedPattern::IdleSleep, 0);
                            }
                        } else {
                            self.live_unread_alert = Some((sender_id, color, secondary));
                            self.pending_live_chime = true;
                        }
                    }
                    BoxState::Recording { .. } => {
                        self.live_unread_alert = Some((sender_id, color, secondary));
                        self.pending_live_chime = true;
                    }
                    _ => {}
                }
            }

            BoxEvent::AdminPreviewColor {
                color,
                secondary_color,
            } => {
                self.active_prompt_anim = None;
                if matches!(self.state, BoxState::Idle | BoxState::CardSelected { .. }) {
                    let sec = secondary_color.filter(|&c| c != color);
                    self.color_preview = Some((color, sec, now));
                    self.leds.show(
                        LedPattern::ColorPreview {
                            color,
                            secondary: sec,
                            fade_pct: 100,
                        },
                        brightness,
                    );
                }
            }

            BoxEvent::BlePairingRequested { left, right } => {
                if let BoxState::BleOnboarding { started_at_ms } = self.state {
                    self.color_preview = None;
                    self.active_prompt_anim = None;
                    self.state = BoxState::BleAwaitingConfirm {
                        started_at_ms: now,
                        ble_started_at_ms: started_at_ms,
                        left,
                        right,
                    };
                    let vol = self.effective_prompt_volume(&settings);
                    self.leds
                        .show(LedPattern::BleConfirmDuo { left, right }, brightness);
                    self.audio.play_prompt(SystemPrompt::ChimeIncoming, vol);
                }
            }

            BoxEvent::AdminStartNfcPairing {
                peer_node_id,
                color,
                secondary_color,
            } => {
                let sec = secondary_color.filter(|&c| c != color);
                self.color_preview = None;
                self.state = BoxState::NfcPairingMode {
                    peer_node_id,
                    color,
                    secondary_color: sec,
                    started_at_ms: now,
                };
                self.trigger_prompt_with_anim(
                    SystemPrompt::PoseLaCartePourAssocier,
                    PromptAnimKind::SettingsVoice {
                        mode: SettingsVoiceKind::NfcPairing,
                        color: Some(color),
                        secondary: sec,
                    },
                    now,
                    &settings,
                    brightness,
                );
            }

            BoxEvent::AdminCancelNfcPairing => {
                if matches!(self.state, BoxState::NfcPairingMode { .. }) {
                    self.active_prompt_anim = None;
                    self.state = BoxState::Idle;
                    self.refresh_idle_leds();
                }
            }

            BoxEvent::NfcCardPresent { uid } => {
                self.color_preview = None;

                // NFC pairing mode captures the card UID and binds it 1-to-1.
                if let BoxState::NfcPairingMode {
                    peer_node_id,
                    color,
                    secondary_color,
                    ..
                } = self.state
                {
                    self.store
                        .assign_nfc_card(&uid, &peer_node_id, self.clock.now_utc_secs())?;
                    let vol = self.effective_prompt_volume(&settings);
                    let kind = PromptAnimKind::SetupSuccess {
                        color: Some(color),
                        secondary: secondary_color,
                    };
                    if let Ok(Some(raw)) = self.store.read_spoken_label(&peer_node_id)
                        && let Some(label_pcm) = decode_audio_pcm_v1(&raw)
                        && !label_pcm.is_empty()
                    {
                        let base = prompt_pcm(SystemPrompt::CarteAssociee);
                        let pause_samples = (SAMPLE_RATE_HZ as usize * 180) / 1000;
                        let mut combined =
                            Vec::with_capacity(base.len() + pause_samples + label_pcm.len());
                        combined.extend_from_slice(base);
                        combined.resize(base.len() + pause_samples, 0);
                        combined.extend_from_slice(&label_pcm);
                        self.audio.play_voice_pcm(&combined, vol);
                        self.start_custom_prompt_anim(kind, &combined, now, brightness);
                    } else {
                        self.trigger_prompt_with_anim(
                            SystemPrompt::CarteAssociee,
                            kind,
                            now,
                            &settings,
                            brightness,
                        );
                    }
                    self.state = BoxState::Idle;
                    actions.push(BoxAction::NfcCardPaired {
                        card_uid: uid,
                        peer_node_id,
                    });
                    return Ok(actions);
                }

                // Never interrupt recording, BLE pairing, or factory reset confirmation!
                if matches!(
                    self.state,
                    BoxState::Recording { .. }
                        | BoxState::BleOnboarding { .. }
                        | BoxState::BleAwaitingConfirm { .. }
                        | BoxState::FactoryResetConfirm { .. }
                ) {
                    return Ok(actions);
                }

                if let Some(peer) = self.store.resolve_nfc_card(&uid)? {
                    let already_selected = matches!(
                        self.state,
                        BoxState::CardSelected { peer_node_id, .. } if peer_node_id == peer.node_id
                    );
                    self.active_playback = None;
                    self.live_unread_alert = None;
                    self.pending_live_chime = false;
                    self.state = BoxState::CardSelected {
                        peer_node_id: peer.node_id,
                        color: peer.color,
                        secondary_color: peer.secondary_color,
                        card_present: true,
                        removed_at_ms: None,
                    };
                    if !already_selected {
                        let vol = self.effective_prompt_volume(&settings);
                        let kind = PromptAnimKind::SpokenNamePulse {
                            color: peer.color,
                            secondary: peer.secondary_color,
                        };
                        let sig = card_signature_pcm(peer.color, peer.secondary_color);
                        if let Ok(Some(raw)) = self.store.read_spoken_label(&peer.node_id)
                            && let Some(mut label_pcm) = decode_audio_pcm_v1(&raw)
                            && !label_pcm.is_empty()
                        {
                            // Keep full musical reverb/delay on the color signature and apply
                            // speech-clarity EQ strictly to the parent's spoken name.
                            coucou_core::audio::apply_voice_clarity_eq_i16(&mut label_pcm);
                            let pause_samples = (SAMPLE_RATE_HZ as usize * 60) / 1000;
                            let mut combined =
                                Vec::with_capacity(sig.len() + pause_samples + label_pcm.len());
                            combined.extend_from_slice(&sig);
                            combined.resize(sig.len() + pause_samples, 0);
                            combined.extend_from_slice(&label_pcm);
                            self.audio.play_jingle_pcm(&combined, vol);
                            self.start_custom_prompt_anim(kind, &combined, now, brightness);
                        } else {
                            self.audio.play_jingle_pcm(&sig, vol);
                            self.start_custom_prompt_anim(kind, &sig, now, brightness);
                        }
                    } else {
                        self.active_prompt_anim = None;
                        self.leds.show(
                            LedPattern::CardSelected {
                                color: peer.color,
                                secondary: peer.secondary_color,
                                reveal_pct: 100,
                            },
                            brightness,
                        );
                    }
                } else {
                    // Unassigned / blank NFC card: questioning pearl/white sway + FR prompt once.
                    let already_unknown = matches!(
                        &self.state,
                        BoxState::UnknownCard { uid: prev } if prev == &uid
                    );
                    if !already_unknown {
                        self.state = BoxState::UnknownCard { uid };
                        self.trigger_prompt_with_anim(
                            SystemPrompt::CarteInconnue,
                            PromptAnimKind::PromptUnknownCard,
                            now,
                            &settings,
                            brightness,
                        );
                    }
                }
            }

            BoxEvent::NfcCardRemoved => {
                // Never cancel active recording when the card slides or is removed!
                match &mut self.state {
                    BoxState::CardSelected {
                        card_present,
                        removed_at_ms,
                        ..
                    } => {
                        *card_present = false;
                        *removed_at_ms = Some(now);
                    }
                    BoxState::UnknownCard { .. } => {
                        self.state = BoxState::Idle;
                        self.active_prompt_anim = None;
                        self.refresh_idle_leds();
                    }
                    _ => {}
                }
            }

            BoxEvent::RedPressed => {
                self.color_preview = None;
                self.red_down = true;

                // Factory-reset confirmation sequence (`R -> G -> G -> R`).
                if let BoxState::FactoryResetConfirm {
                    step,
                    awaiting_release,
                    ..
                } = self.state
                {
                    if !awaiting_release {
                        self.handle_factory_reset_press(
                            true,
                            step,
                            &settings,
                            brightness,
                            &mut actions,
                        );
                    }
                    return Ok(actions);
                }

                self.update_combo_timer(now);
                if self.green_down {
                    return Ok(actions);
                }

                // Red button explicitly rejects a pending BLE pairing challenge!
                if let BoxState::BleAwaitingConfirm {
                    ble_started_at_ms, ..
                } = self.state
                {
                    self.active_prompt_anim = None;
                    self.state = BoxState::BleOnboarding {
                        started_at_ms: ble_started_at_ms,
                    };
                    self.leds.show(LedPattern::BleOnboardingBlue, brightness);
                    actions.push(BoxAction::BlePairingRejected);
                    return Ok(actions);
                }

                match self.state {
                    BoxState::CardSelected {
                        peer_node_id,
                        color,
                        secondary_color,
                        ..
                    }
                    | BoxState::QuickReplyWindow {
                        reply_peer_id: peer_node_id,
                        color,
                        secondary_color,
                        ..
                    } => {
                        if settings.wait_for_reply_before_next
                            && self.store.has_unanswered_outgoing(&peer_node_id)?
                        {
                            self.active_playback = None;
                            self.audio.stop_playback();
                            self.trigger_prompt_with_anim(
                                SystemPrompt::AttendsReponse,
                                PromptAnimKind::PromptWaitReply {
                                    color,
                                    secondary: secondary_color,
                                },
                                now,
                                &settings,
                                brightness,
                            );
                        } else {
                            self.begin_recording(
                                peer_node_id,
                                color,
                                secondary_color,
                                now,
                                &settings,
                                brightness,
                            );
                        }
                    }
                    BoxState::Idle => {
                        self.trigger_prompt_with_anim(
                            SystemPrompt::PoseUneCarte,
                            PromptAnimKind::PromptGuideCard,
                            now,
                            &settings,
                            brightness,
                        );
                    }
                    BoxState::UnknownCard { .. } => {
                        self.trigger_prompt_with_anim(
                            SystemPrompt::CarteInconnue,
                            PromptAnimKind::PromptUnknownCard,
                            now,
                            &settings,
                            brightness,
                        );
                    }
                    _ => {}
                }
            }

            BoxEvent::RedReleased => {
                self.red_down = false;
                self.reset_combo_hold();
                self.check_factory_reset_release();

                if let BoxState::Recording {
                    target_peer_id,
                    color,
                    secondary_color,
                    started_at_ms,
                } = self.state
                {
                    let elapsed_ms = now.saturating_sub(started_at_ms);
                    if let Some(action) = self.finish_recording(
                        target_peer_id,
                        color,
                        secondary_color,
                        elapsed_ms,
                        &settings,
                        brightness,
                    )? {
                        actions.push(action);
                    }
                }
            }

            BoxEvent::GreenPressed => {
                self.color_preview = None;
                self.green_down = true;

                // Factory-reset confirmation sequence (`R -> G -> G -> R`).
                if let BoxState::FactoryResetConfirm {
                    step,
                    awaiting_release,
                    ..
                } = self.state
                {
                    if !awaiting_release {
                        self.handle_factory_reset_press(
                            false,
                            step,
                            &settings,
                            brightness,
                            &mut actions,
                        );
                    }
                    return Ok(actions);
                }

                self.update_combo_timer(now);
                if self.red_down {
                    return Ok(actions);
                }

                // Green button physically confirms the 2-color BLE SAS!
                if let BoxState::BleAwaitingConfirm {
                    ble_started_at_ms, ..
                } = self.state
                {
                    self.state = BoxState::BleOnboarding {
                        started_at_ms: ble_started_at_ms,
                    };
                    self.trigger_prompt_with_anim(
                        SystemPrompt::Connectee,
                        PromptAnimKind::SetupSuccess {
                            color: None,
                            secondary: None,
                        },
                        now,
                        &settings,
                        brightness,
                    );
                    actions.push(BoxAction::BlePairingConfirmed);
                    return Ok(actions);
                }

                if matches!(self.state, BoxState::UnknownCard { .. }) {
                    self.trigger_prompt_with_anim(
                        SystemPrompt::CarteInconnue,
                        PromptAnimKind::PromptUnknownCard,
                        now,
                        &settings,
                        brightness,
                    );
                    return Ok(actions);
                }

                match self.state {
                    BoxState::Idle => {
                        // Without a card placed: play next unread message, or play a gentle
                        // voice reminder ("Pas de nouveau message. Pose une carte pour réécouter.").
                        let peer_filter = self.live_unread_alert.map(|(sender, _, _)| sender);
                        if let Some(action) =
                            self.play_unread_only(peer_filter, now, &settings, brightness)?
                        {
                            actions.push(action);
                        }
                    }
                    BoxState::QuickReplyWindow { reply_peer_id, .. } => {
                        // Quick-reply window (15 s): play unread first (live alert or any unread),
                        // else allow replaying the message that was just listened to.
                        let unread_filter = self.live_unread_alert.map(|(sender, _, _)| sender);
                        if let Some(action) = self.play_unread_or_replay(
                            unread_filter,
                            Some(reply_peer_id),
                            None,
                            now,
                            &settings,
                            brightness,
                        )? {
                            actions.push(action);
                        }
                    }
                    BoxState::CardSelected {
                        peer_node_id,
                        color,
                        secondary_color,
                        ..
                    } => {
                        let peer_filter = self
                            .live_unread_alert
                            .map(|(sender, _, _)| sender)
                            .unwrap_or(peer_node_id);
                        if let Some(action) = self.play_unread_or_replay(
                            Some(peer_filter),
                            Some(peer_node_id),
                            Some((color, secondary_color)),
                            now,
                            &settings,
                            brightness,
                        )? {
                            actions.push(action);
                        }
                    }
                    _ => {}
                }
            }

            BoxEvent::GreenReleased => {
                self.green_down = false;
                self.reset_combo_hold();
                self.check_factory_reset_release();
            }

            BoxEvent::Tick => {
                // 1. Check Red + Green combo hold:
                //    - >= 5 s : open 3-min BLE onboarding window
                //    - 6 s..15 s : fill red warning gauge (1..12 LEDs)
                //    - >= 15 s : enter child-proof factory-reset sequence (R -> G -> G -> R)
                if let Some(combo_start) = self.combo_started_at_ms
                    && self.red_down
                    && self.green_down
                {
                    let held_ms = now.saturating_sub(combo_start);
                    if held_ms >= FACTORY_RESET_HOLD_MS
                        && !matches!(self.state, BoxState::FactoryResetConfirm { .. })
                    {
                        self.abort_active_recording_if_any();
                        self.ble.stop_advertising();
                        self.audio.stop_playback();
                        self.color_preview = None;
                        self.state = BoxState::FactoryResetConfirm {
                            started_at_ms: now,
                            step: 0,
                            awaiting_release: true,
                        };
                        self.combo_started_at_ms = None;
                        self.ble_triggered_in_combo = false;
                        self.trigger_prompt_with_anim(
                            SystemPrompt::ModeReinitialisation,
                            PromptAnimKind::SettingsVoice {
                                mode: SettingsVoiceKind::FactoryReset,
                                color: None,
                                secondary: None,
                            },
                            now,
                            &settings,
                            brightness,
                        );
                        return Ok(actions);
                    } else if held_ms >= FACTORY_RESET_GAUGE_START_MS {
                        self.active_prompt_anim = None;
                        let span = FACTORY_RESET_HOLD_MS - FACTORY_RESET_GAUGE_START_MS;
                        let prog = held_ms.saturating_sub(FACTORY_RESET_GAUGE_START_MS);
                        let leds_lit = (((prog * 12) / span) as u8).clamp(1, 12);
                        self.leds.show(
                            LedPattern::FactoryResetHold {
                                progress_leds: leds_lit,
                            },
                            brightness,
                        );
                        return Ok(actions);
                    } else if held_ms >= BLE_COMBO_HOLD_MS && !self.ble_triggered_in_combo {
                        self.abort_active_recording_if_any();
                        self.ble_triggered_in_combo = true;
                        self.color_preview = None;
                        self.audio.stop_playback();
                        self.ble.start_advertising(BLE_TIMEOUT_MS / 1000);
                        self.state = BoxState::BleOnboarding { started_at_ms: now };
                        self.trigger_prompt_with_anim(
                            SystemPrompt::ModeReglageActive,
                            PromptAnimKind::SettingsVoice {
                                mode: SettingsVoiceKind::BleBlue,
                                color: None,
                                secondary: None,
                            },
                            now,
                            &settings,
                            brightness,
                        );
                        return Ok(actions);
                    }
                }

                // 2. Smooth 4-second live color preview (2.5 s solid + 1.5 s cosine fade-out)
                if let Some((preview_color, preview_secondary, started_at)) = self.color_preview {
                    let elapsed = now.saturating_sub(started_at);
                    if elapsed >= COLOR_PREVIEW_TOTAL_MS {
                        self.color_preview = None;
                        if matches!(self.state, BoxState::Idle) {
                            self.refresh_idle_leds();
                        } else if let BoxState::CardSelected {
                            color,
                            secondary_color,
                            ..
                        } = self.state
                        {
                            self.leds.show(
                                LedPattern::CardSelected {
                                    color,
                                    secondary: secondary_color,
                                    reveal_pct: 100,
                                },
                                brightness,
                            );
                        }
                    } else {
                        let fade_pct = if elapsed <= COLOR_PREVIEW_SOLID_MS {
                            100
                        } else {
                            let fade_elapsed = elapsed - COLOR_PREVIEW_SOLID_MS;
                            let fade_span = COLOR_PREVIEW_TOTAL_MS - COLOR_PREVIEW_SOLID_MS;
                            let t = (fade_elapsed as f64) / (fade_span as f64);
                            let curve = 0.5 * (1.0 + (t * std::f64::consts::PI).cos());
                            (curve * 100.0).round().clamp(0.0, 100.0) as u8
                        };
                        self.leds.show(
                            LedPattern::ColorPreview {
                                color: preview_color,
                                secondary: preview_secondary,
                                fade_pct,
                            },
                            brightness,
                        );
                        return Ok(actions);
                    }
                }

                // 2b. Audio-synced LED animations for all jingles & French voice announcements.
                if let Some(ref anim) = self.active_prompt_anim {
                    let elapsed = now.saturating_sub(anim.started_at_ms);
                    if elapsed >= anim.duration_ms {
                        self.active_prompt_anim = None;
                    } else {
                        let pat = anim.pattern_at(elapsed);
                        self.leds.show(pat, brightness);
                        return Ok(actions);
                    }
                }

                // 2c. Active voice playback: 100 % sender's uni/duotone colors modulated by real waveform peaks!
                if let Some(ref pb) = self.active_playback {
                    let elapsed = now.saturating_sub(pb.started_at_ms);
                    if elapsed < pb.duration_ms {
                        let level_pct = if pb.peaks.is_empty() {
                            70
                        } else {
                            let idx = ((elapsed as usize) * pb.peaks.len())
                                / (pb.duration_ms.max(1) as usize);
                            let peak = pb.peaks[idx.min(pb.peaks.len() - 1)];
                            ((u16::from(peak) * 100) / 255) as u8
                        };
                        self.leds.show(
                            LedPattern::PlayingVoice {
                                color: pb.color,
                                secondary: pb.secondary,
                                level_pct,
                            },
                            brightness,
                        );
                        return Ok(actions);
                    } else {
                        self.active_playback = None;
                    }
                }

                // Refresh cached unread indicator at most every 500 ms (avoids 50 Hz SQLite polling).
                if now.saturating_sub(self.last_unread_check_ms) >= 500 {
                    self.refresh_unread_cache(now);
                }

                // Deliver deferred live-dialogue chime once playback / prompt / recording ends.
                if self.pending_live_chime
                    && let Some((_, u_col, u_sec)) = self.live_unread_alert
                    && self.active_playback.is_none()
                    && self.active_prompt_anim.is_none()
                    && !matches!(self.state, BoxState::Recording { .. })
                {
                    self.pending_live_chime = false;
                    if !is_quiet {
                        self.trigger_prompt_with_anim(
                            SystemPrompt::ChimeIncoming,
                            PromptAnimKind::IncomingSparkle {
                                color: u_col,
                                secondary: u_sec,
                            },
                            now,
                            &settings,
                            brightness,
                        );
                        return Ok(actions);
                    }
                }

                // 3. Enforce timers & drive smooth 50 Hz LED animations per active state.
                match self.state {
                    BoxState::Idle => {
                        self.live_unread_alert = None;
                        self.refresh_idle_leds();
                    }
                    BoxState::Recording {
                        target_peer_id,
                        color,
                        secondary_color,
                        started_at_ms,
                    } => {
                        let elapsed = now.saturating_sub(started_at_ms);
                        if elapsed >= u64::from(MAX_VOICE_DURATION_MS)
                            && let Some(action) = self.finish_recording(
                                target_peer_id,
                                color,
                                secondary_color,
                                elapsed,
                                &settings,
                                brightness,
                            )?
                        {
                            actions.push(action);
                        } else {
                            let near_limit = elapsed
                                >= u64::from(MAX_VOICE_DURATION_MS)
                                    .saturating_sub(RECORDING_NEAR_LIMIT_WINDOW_MS);
                            self.leds
                                .show(LedPattern::RecordingRed { near_limit }, brightness);
                        }
                    }
                    BoxState::CardSelected {
                        card_present: false,
                        removed_at_ms: Some(t_rem),
                        ..
                    } if now.saturating_sub(t_rem) >= NFC_GRACE_MS => {
                        self.live_unread_alert = None;
                        self.state = BoxState::Idle;
                        self.refresh_idle_leds();
                    }
                    BoxState::CardSelected {
                        color,
                        secondary_color,
                        ..
                    } => {
                        // Dialogue mode: if a brand-new reply arrived during this session,
                        // pulse the unread comet so the child never misses an instant reply!
                        if let Some((_, u_col, u_sec)) = self.live_unread_alert
                            && !is_quiet
                        {
                            self.leds.show(
                                LedPattern::UnreadPulse {
                                    color: u_col,
                                    secondary: u_sec,
                                },
                                brightness,
                            );
                        } else {
                            self.leds.show(
                                LedPattern::CardSelected {
                                    color,
                                    secondary: secondary_color,
                                    reveal_pct: 100,
                                },
                                brightness,
                            );
                        }
                    }
                    BoxState::QuickReplyWindow { started_at_ms, .. }
                        if now.saturating_sub(started_at_ms) >= QUICK_REPLY_MS =>
                    {
                        self.live_unread_alert = None;
                        self.state = BoxState::Idle;
                        self.refresh_idle_leds();
                    }
                    BoxState::QuickReplyWindow {
                        color,
                        secondary_color,
                        ..
                    } => {
                        if let Some((_, u_col, u_sec)) = self.live_unread_alert
                            && !is_quiet
                        {
                            self.leds.show(
                                LedPattern::UnreadPulse {
                                    color: u_col,
                                    secondary: u_sec,
                                },
                                brightness,
                            );
                        } else {
                            // Calm breathing halo in the sender's colors ("ready to press Red to reply")
                            self.leds.show(
                                LedPattern::CardSelected {
                                    color,
                                    secondary: secondary_color,
                                    reveal_pct: 100,
                                },
                                brightness,
                            );
                        }
                    }
                    BoxState::BleAwaitingConfirm {
                        started_at_ms,
                        ble_started_at_ms,
                        left,
                        right,
                    } => {
                        if now.saturating_sub(started_at_ms) >= BLE_CONFIRM_TIMEOUT_MS {
                            self.state = BoxState::BleOnboarding {
                                started_at_ms: ble_started_at_ms,
                            };
                            self.leds.show(LedPattern::BleOnboardingBlue, brightness);
                            actions.push(BoxAction::BlePairingRejected);
                        } else {
                            self.leds
                                .show(LedPattern::BleConfirmDuo { left, right }, brightness);
                        }
                    }
                    BoxState::BleOnboarding { started_at_ms } => {
                        if now.saturating_sub(started_at_ms) >= BLE_TIMEOUT_MS {
                            self.ble.stop_advertising();
                            self.state = BoxState::Idle;
                            self.refresh_idle_leds();
                        } else {
                            self.leds.show(LedPattern::BleOnboardingBlue, brightness);
                        }
                    }
                    BoxState::NfcPairingMode {
                        started_at_ms,
                        color,
                        secondary_color,
                        ..
                    } => {
                        if now.saturating_sub(started_at_ms) >= NFC_PAIRING_TIMEOUT_MS {
                            self.state = BoxState::Idle;
                            self.refresh_idle_leds();
                        } else {
                            self.leds.show(
                                LedPattern::NfcPairingPulse {
                                    color,
                                    secondary: secondary_color,
                                },
                                brightness,
                            );
                        }
                    }
                    BoxState::FactoryResetConfirm {
                        started_at_ms,
                        step,
                        ..
                    } => {
                        if now.saturating_sub(started_at_ms) >= FACTORY_RESET_CONFIRM_TIMEOUT_MS {
                            self.state = BoxState::Idle;
                            self.refresh_idle_leds();
                        } else {
                            self.leds.show(
                                LedPattern::FactoryResetConfirm {
                                    matched_steps: step,
                                },
                                brightness,
                            );
                        }
                    }
                    BoxState::UnknownCard { .. } => {
                        if is_quiet {
                            self.leds.show(LedPattern::IdleSleep, 0);
                        } else {
                            self.refresh_idle_leds();
                        }
                    }
                }
            }
        }

        Ok(actions)
    }

    fn update_combo_timer(&mut self, now_ms: u64) {
        if self.red_down && self.green_down && self.combo_started_at_ms.is_none() {
            self.combo_started_at_ms = Some(now_ms);
            self.ble_triggered_in_combo = false;
        }
    }

    fn reset_combo_hold(&mut self) {
        self.combo_started_at_ms = None;
        self.ble_triggered_in_combo = false;
    }

    fn check_factory_reset_release(&mut self) {
        if !self.red_down
            && !self.green_down
            && let BoxState::FactoryResetConfirm {
                awaiting_release, ..
            } = &mut self.state
        {
            *awaiting_release = false;
        }
    }

    fn handle_factory_reset_press(
        &mut self,
        is_red: bool,
        step: u8,
        settings: &BoxSettings,
        brightness: u8,
        actions: &mut Vec<BoxAction>,
    ) {
        let idx = usize::from(step);
        if idx < FACTORY_RESET_SEQUENCE_IS_RED.len() && FACTORY_RESET_SEQUENCE_IS_RED[idx] == is_red {
            let next_step = step + 1;
            if usize::from(next_step) == FACTORY_RESET_SEQUENCE_IS_RED.len() {
                self.leds.show(
                    LedPattern::FactoryResetConfirm { matched_steps: 4 },
                    brightness,
                );
                let vol = self.effective_prompt_volume(settings);
                self.audio.play_prompt(SystemPrompt::ChimeSent, vol);
                self.state = BoxState::Idle;
                actions.push(BoxAction::FactoryResetTriggered);
            } else {
                if let BoxState::FactoryResetConfirm {
                    step: s,
                    started_at_ms,
                    ..
                } = &mut self.state
                {
                    *s = next_step;
                    *started_at_ms = self.clock.now_ms();
                }
                self.leds.show(
                    LedPattern::FactoryResetConfirm {
                        matched_steps: next_step,
                    },
                    brightness,
                );
            }
        } else {
            // Any wrong button immediately cancels factory reset with zero data touched!
            self.state = BoxState::Idle;
            self.refresh_idle_leds();
        }
    }

    fn effective_prompt_volume(&self, settings: &BoxSettings) -> u8 {
        if settings.is_quiet_at(self.clock.local_minutes_since_midnight()) {
            settings.max_volume_pct.min(QUIET_MAX_VOLUME_PCT)
        } else {
            settings.max_volume_pct
        }
    }

    fn start_prompt_anim_from_asset(
        &mut self,
        prompt: SystemPrompt,
        kind: PromptAnimKind,
        now_ms: u64,
        brightness: u8,
    ) {
        let duration_ms = prompt_duration_ms(prompt);
        let peaks = prompt_waveform_peaks(prompt).to_vec();
        let anim = ActivePromptAnim {
            kind,
            started_at_ms: now_ms,
            duration_ms,
            peaks,
        };
        self.leds.show(anim.pattern_at(0), brightness);
        self.active_prompt_anim = Some(anim);
    }

    fn start_custom_prompt_anim(
        &mut self,
        kind: PromptAnimKind,
        pcm: &[i16],
        now_ms: u64,
        brightness: u8,
    ) {
        let duration_ms = ((pcm.len() as u64) * 1000 / u64::from(SAMPLE_RATE_HZ)).max(100);
        let bar_count = (duration_ms / 25).clamp(8, 200) as usize;
        let peaks = extract_waveform_peaks(pcm, bar_count);
        let anim = ActivePromptAnim {
            kind,
            started_at_ms: now_ms,
            duration_ms,
            peaks,
        };
        self.leds.show(anim.pattern_at(0), brightness);
        self.active_prompt_anim = Some(anim);
    }

    fn trigger_prompt_with_anim(
        &mut self,
        prompt: SystemPrompt,
        kind: PromptAnimKind,
        now_ms: u64,
        settings: &BoxSettings,
        brightness: u8,
    ) {
        let vol = self.effective_prompt_volume(settings);
        self.audio.play_prompt(prompt, vol);
        self.start_prompt_anim_from_asset(prompt, kind, now_ms, brightness);
    }

    fn begin_recording(
        &mut self,
        target_peer_id: [u8; 32],
        color: ContactColor,
        secondary_color: Option<ContactColor>,
        now_ms: u64,
        settings: &BoxSettings,
        brightness: u8,
    ) {
        self.active_playback = None;
        self.active_prompt_anim = None;
        self.live_unread_alert = None;
        self.pending_live_chime = false;
        self.audio.stop_playback();
        let vol = self.effective_prompt_volume(settings);
        self.audio.play_prompt(SystemPrompt::ChimeStartTalk, vol);
        // CRITICAL SECURITY & HARDWARE INVARIANT (SEC-10):
        // Hardware speaker shutdown MUST happen strictly BEFORE starting microphone capture.
        self.audio.set_amp_shutdown(true);
        self.audio.start_recording();
        self.leds
            .show(LedPattern::RecordingRed { near_limit: false }, brightness);
        self.state = BoxState::Recording {
            target_peer_id,
            color,
            secondary_color,
            started_at_ms: now_ms,
        };
    }

    fn finish_recording(
        &mut self,
        target_peer_id: [u8; 32],
        color: ContactColor,
        secondary_color: Option<ContactColor>,
        elapsed_ms: u64,
        settings: &BoxSettings,
        brightness: u8,
    ) -> coucou_core::Result<Option<BoxAction>> {
        let mut pcm = self.audio.stop_recording();
        // Re-enable speaker amplifier after microphone capture stops.
        self.audio.set_amp_shutdown(false);

        let now_ms = self.clock.now_ms();
        self.state = BoxState::CardSelected {
            peer_node_id: target_peer_id,
            color,
            secondary_color,
            card_present: false,
            removed_at_ms: Some(now_ms),
        };

        // Ignore accidental taps shorter than 800 ms (silent — avoids chattering on bumps).
        if elapsed_ms < u64::from(MIN_VOICE_DURATION_MS) {
            self.leds.show(
                LedPattern::CardSelected {
                    color,
                    secondary: secondary_color,
                    reveal_pct: 100,
                },
                brightness,
            );
            return Ok(None);
        }

        // Never send a silent/fake message if the microphone is unplugged or failed capture!
        if pcm.is_empty() {
            self.trigger_prompt_with_anim(
                SystemPrompt::MicroAbsent,
                PromptAnimKind::PromptMicMissing,
                now_ms,
                settings,
                brightness,
            );
            return Ok(None);
        }

        let Some(peer) = self.store.get_peer(&target_peer_id)? else {
            self.state = BoxState::Idle;
            self.refresh_idle_leds();
            return Ok(None);
        };

        normalize_pcm_i16(&mut pcm);
        let waveform = extract_waveform_peaks(&pcm, 32);
        let encoded_audio = encode_audio_pcm_v1(&pcm);
        let duration_ms = elapsed_ms.min(u64::from(MAX_VOICE_DURATION_MS)) as u32;
        let msg_id = Uuid::now_v7();
        let now_utc = self.clock.now_utc_secs();

        let payload = VoicePayload {
            format_version: 1,
            duration_ms,
            waveform_peaks: waveform.clone(),
            audio_bytes: encoded_audio,
        };
        let envelope = VoiceEnvelope::seal(
            &self.identity,
            peer.node_id,
            peer.x25519_pk,
            msg_id,
            now_utc,
            &payload,
        )?;
        self.store.enqueue_outbox(&envelope, &waveform)?;

        self.trigger_prompt_with_anim(
            SystemPrompt::ChimeSent,
            PromptAnimKind::SentConfirm,
            now_ms,
            settings,
            brightness,
        );

        Ok(Some(BoxAction::OutboxEnqueued {
            msg_id,
            recipient_id: peer.node_id,
        }))
    }

    fn play_unread_only(
        &mut self,
        peer_filter: Option<[u8; 32]>,
        now_ms: u64,
        settings: &BoxSettings,
        brightness: u8,
    ) -> coucou_core::Result<Option<BoxAction>> {
        let unread = self.store.list_unread_inbox(peer_filter.as_ref())?;
        let Some(msg) = unread.into_iter().next() else {
            // No card placed and no unread message: gentle voice reminder + warm-white exhale
            // (never replays an old read message).
            self.trigger_prompt_with_anim(
                SystemPrompt::PasDeNouveauMessage,
                PromptAnimKind::PromptNoMessage {
                    color: ContactColor::Neige,
                    secondary: None,
                },
                now_ms,
                settings,
                brightness,
            );
            return Ok(None);
        };
        self.play_message(msg, peer_filter.is_none(), now_ms, settings, brightness)
    }

    fn play_unread_or_replay(
        &mut self,
        unread_filter: Option<[u8; 32]>,
        replay_filter: Option<[u8; 32]>,
        empty_prompt_colors: Option<(ContactColor, Option<ContactColor>)>,
        now_ms: u64,
        settings: &BoxSettings,
        brightness: u8,
    ) -> coucou_core::Result<Option<BoxAction>> {
        let unread = self.store.list_unread_inbox(unread_filter.as_ref())?;
        let candidate = if let Some(first) = unread.into_iter().next() {
            Some(first)
        } else if let Some(replay_peer) = replay_filter {
            self.store.latest_inbox_message(Some(&replay_peer))?
        } else {
            None
        };

        let Some(msg) = candidate else {
            if let Some((color, secondary)) = empty_prompt_colors {
                self.trigger_prompt_with_anim(
                    SystemPrompt::PasDeMessage,
                    PromptAnimKind::PromptNoMessage { color, secondary },
                    now_ms,
                    settings,
                    brightness,
                );
            }
            return Ok(None);
        };

        // Announce sender name when listening without a card placed on the box.
        let announce_sender = !matches!(self.state, BoxState::CardSelected { .. });
        self.play_message(msg, announce_sender, now_ms, settings, brightness)
    }

    fn play_message(
        &mut self,
        msg: coucou_core::storage::StoredMessage,
        should_announce_sender: bool,
        now_ms: u64,
        settings: &BoxSettings,
        brightness: u8,
    ) -> coucou_core::Result<Option<BoxAction>> {
        let (color, secondary_color) = self
            .store
            .get_peer(&msg.peer_node_id)?
            .map(|p| (p.color, p.secondary_color))
            .unwrap_or((ContactColor::Prairie, None));

        let volume = self.effective_prompt_volume(settings);

        let playback_dur_ms = u64::from(msg.duration_ms).max(1_000);
        let initial_level = msg
            .waveform_peaks
            .first()
            .map(|&p| ((u16::from(p) * 100) / 255) as u8)
            .unwrap_or(70);
        self.active_prompt_anim = None;
        self.active_playback = Some(ActivePlayback {
            started_at_ms: now_ms,
            duration_ms: playback_dur_ms,
            color,
            secondary: secondary_color,
            peaks: msg.waveform_peaks.clone(),
        });
        self.leds.show(
            LedPattern::PlayingVoice {
                color,
                secondary: secondary_color,
                level_pct: initial_level,
            },
            brightness,
        );
        self.audio.set_amp_shutdown(false);
        let raw_audio = self.store.read_inbox_audio(msg.msg_id)?;
        let msg_pcm = decode_audio_pcm_v1(&raw_audio).unwrap_or_default();

        if should_announce_sender {
            if let Ok(Some(label_raw)) = self.store.read_spoken_label(&msg.peer_node_id)
                && let Some(label_pcm) = decode_audio_pcm_v1(&label_raw)
                && !label_pcm.is_empty()
            {
                // Seamless single PCM stream: [spoken_name] + [250 ms pause] + [voice message]
                let pause_samples = (SAMPLE_RATE_HZ as usize) / 4;
                let mut combined =
                    Vec::with_capacity(label_pcm.len() + pause_samples + msg_pcm.len());
                combined.extend_from_slice(&label_pcm);
                combined.resize(label_pcm.len() + pause_samples, 0);
                combined.extend_from_slice(&msg_pcm);
                self.audio.play_voice_pcm(&combined, volume);
            } else {
                // No custom spoken label yet: play spoken-name hook (chime) then voice PCM.
                self.audio.play_spoken_name(&msg.peer_node_id, volume);
                self.audio.play_voice_pcm(&msg_pcm, volume);
            }
        } else {
            self.audio.play_voice_pcm(&msg_pcm, volume);
        }

        self.store
            .mark_inbox_played(msg.msg_id, self.clock.now_utc_secs())?;
        self.live_unread_alert = None;
        self.pending_live_chime = false;
        self.refresh_unread_cache(now_ms);

        // Open 15-second quick-reply window (starting AFTER voice playback ends)
        // unless a card is explicitly sitting on the box.
        if !matches!(
            self.state,
            BoxState::CardSelected {
                card_present: true,
                ..
            }
        ) {
            self.state = BoxState::QuickReplyWindow {
                reply_peer_id: msg.peer_node_id,
                color,
                secondary_color,
                started_at_ms: now_ms + playback_dur_ms,
            };
        }

        Ok(Some(BoxAction::MessagePlayed {
            msg_id: msg.msg_id,
            sender_id: msg.peer_node_id,
        }))
    }

    fn effective_led_brightness(&self, settings: &BoxSettings) -> u8 {
        if settings.is_quiet_at(self.clock.local_minutes_since_midnight()) {
            settings.quiet_led_pct.min(15)
        } else {
            settings.active_led_pct.min(40)
        }
    }

    fn refresh_unread_cache(&mut self, now_ms: u64) {
        self.last_unread_check_ms = now_ms;
        self.cached_unread_colors = self
            .store
            .list_unread_inbox(None)
            .ok()
            .and_then(|list| list.into_iter().next())
            .map(|first| {
                self.store
                    .get_peer(&first.peer_node_id)
                    .ok()
                    .flatten()
                    .map(|p| (p.color, p.secondary_color))
                    .unwrap_or((ContactColor::Prairie, None))
            });
    }

    fn refresh_idle_leds(&mut self) {
        if !matches!(self.state, BoxState::Idle)
            || self.color_preview.is_some()
            || self.active_prompt_anim.is_some()
        {
            return;
        }
        let settings = self.cached_settings.clone();
        // Nighttime quiet hours: completely pitch-dark in Idle so the child sleeps undisturbed!
        if settings.is_quiet_at(self.clock.local_minutes_since_midnight()) {
            self.leds.show(LedPattern::IdleSleep, 0);
            return;
        }
        let brightness = self.effective_led_brightness(&settings);
        if !self.wifi_online {
            self.leds.show(LedPattern::IdleOfflineAmber, brightness);
            return;
        }
        if let Some((color, secondary)) = self.cached_unread_colors {
            self.leds
                .show(LedPattern::UnreadPulse { color, secondary }, brightness);
            return;
        }
        self.leds.show(LedPattern::IdleOnline, brightness);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use coucou_core::{crypto::DeviceKind, protocol::PeerRole};
    use tempfile::TempDir;

    #[derive(Default)]
    struct MockLeds {
        history: Vec<(LedPattern, u8)>,
    }
    impl LedRingHal for MockLeds {
        fn show(&mut self, pattern: LedPattern, brightness_pct: u8) {
            self.history.push((pattern, brightness_pct));
        }
    }

    #[derive(Debug, PartialEq, Eq)]
    enum AudioCall {
        AmpShutdown(bool),
        StartRecording,
        StopRecording,
        Prompt(SystemPrompt),
        SpokenName([u8; 32]),
        PlayVoice(usize),
        StopPlayback,
    }

    struct MockAudio {
        calls: Vec<AudioCall>,
        volumes: Vec<u8>,
        fake_pcm: Vec<i16>,
    }
    impl Default for MockAudio {
        fn default() -> Self {
            Self {
                calls: Vec::new(),
                volumes: Vec::new(),
                fake_pcm: vec![1_000, -1_000, 3_000, -3_000, 2_000, -2_000],
            }
        }
    }
    impl AudioHal for MockAudio {
        fn set_amp_shutdown(&mut self, shutdown: bool) {
            self.calls.push(AudioCall::AmpShutdown(shutdown));
        }
        fn start_recording(&mut self) {
            self.calls.push(AudioCall::StartRecording);
        }
        fn stop_recording(&mut self) -> Vec<i16> {
            self.calls.push(AudioCall::StopRecording);
            self.fake_pcm.clone()
        }
        fn play_prompt(&mut self, prompt: SystemPrompt, volume_pct: u8) {
            self.calls.push(AudioCall::Prompt(prompt));
            self.volumes.push(volume_pct);
        }
        fn play_spoken_name(&mut self, peer_node_id: &[u8; 32], volume_pct: u8) {
            self.calls.push(AudioCall::SpokenName(*peer_node_id));
            self.volumes.push(volume_pct);
        }
        fn play_voice_pcm(&mut self, pcm: &[i16], volume_pct: u8) {
            self.calls.push(AudioCall::PlayVoice(pcm.len()));
            self.volumes.push(volume_pct);
        }
        fn stop_playback(&mut self) {
            self.calls.push(AudioCall::StopPlayback);
        }
    }

    #[derive(Default)]
    struct MockBle {
        advertising: bool,
    }
    impl BleHal for MockBle {
        fn start_advertising(&mut self, _timeout_secs: u64) {
            self.advertising = true;
        }
        fn stop_advertising(&mut self) {
            self.advertising = false;
        }
        fn is_advertising(&self) -> bool {
            self.advertising
        }
    }

    struct MockClock {
        ms: u64,
        utc: i64,
        local_min: u16,
    }
    impl MockClock {
        fn new(local_min: u16) -> Self {
            Self {
                ms: 1_000,
                utc: 1_700_000_000,
                local_min,
            }
        }
        fn advance_ms(&mut self, delta: u64) {
            self.ms += delta;
            self.utc += (delta / 1000) as i64;
        }
    }
    impl ClockHal for MockClock {
        fn now_ms(&self) -> u64 {
            self.ms
        }
        fn now_utc_secs(&self) -> i64 {
            self.utc
        }
        fn local_minutes_since_midnight(&self) -> u16 {
            self.local_min
        }
    }

    type TestBoxController = CoucouBoxController<MockLeds, MockAudio, MockBle, MockClock>;

    fn setup_provisioned_box() -> coucou_core::Result<(TempDir, TestBoxController, [u8; 32])> {
        let dir = TempDir::new()?;
        let (store, box_id) = CoucouStore::open(dir.path(), "pi3b-sim-01", None)?;
        let parent = DeviceIdentity::generate();
        let mamie = DeviceIdentity::generate();
        store.upsert_peer(
            &parent.signed_card("Maman", DeviceKind::Phone),
            PeerRole::Admin,
            ContactColor::Coquelicot,
            100,
        )?;
        store.upsert_peer(
            &mamie.signed_card("Mamie", DeviceKind::Phone),
            PeerRole::Contact,
            ContactColor::Neige,
            100,
        )?;
        store.assign_nfc_card("04AABBCC112233", &mamie.node_id(), 100)?;
        let ctrl = CoucouBoxController::new(
            box_id,
            store,
            MockLeds::default(),
            MockAudio::default(),
            MockBle::default(),
            MockClock::new(14 * 60),
        )?;
        Ok((dir, ctrl, mamie.node_id()))
    }

    #[test]
    fn accidental_short_tap_is_ignored_and_valid_hold_sends_even_if_card_removed()
    -> coucou_core::Result<()> {
        let (_dir, mut ctrl, mamie_id) = setup_provisioned_box()?;

        ctrl.handle(BoxEvent::NfcCardPresent {
            uid: "04AABBCC112233".into(),
        })?;
        assert!(matches!(ctrl.state(), BoxState::CardSelected { .. }));

        ctrl.handle(BoxEvent::RedPressed)?;
        ctrl.clock_mut().advance_ms(300);
        let actions = ctrl.handle(BoxEvent::RedReleased)?;
        assert!(actions.is_empty());

        ctrl.handle(BoxEvent::RedPressed)?;
        ctrl.clock_mut().advance_ms(500);
        ctrl.handle(BoxEvent::NfcCardRemoved)?;
        assert!(matches!(ctrl.state(), BoxState::Recording { .. }));
        ctrl.clock_mut().advance_ms(2_000);
        let actions = ctrl.handle(BoxEvent::RedReleased)?;
        assert_eq!(actions.len(), 1);
        assert!(matches!(
            actions[0],
            BoxAction::OutboxEnqueued { recipient_id, .. } if recipient_id == mamie_id
        ));

        let calls = &ctrl.audio().calls;
        let rec_idx = calls
            .iter()
            .position(|c| *c == AudioCall::StartRecording)
            .unwrap_or(0);
        assert!(rec_idx > 0);
        assert_eq!(calls[rec_idx - 1], AudioCall::AmpShutdown(true));
        Ok(())
    }

    #[test]
    fn nfc_grace_20s_and_quick_reply_15s_and_ble_5s_combo() -> coucou_core::Result<()> {
        let (_dir, mut ctrl, mamie_id) = setup_provisioned_box()?;

        ctrl.handle(BoxEvent::NfcCardPresent {
            uid: "04AABBCC112233".into(),
        })?;
        ctrl.handle(BoxEvent::NfcCardRemoved)?;
        ctrl.clock_mut().advance_ms(19_000);
        ctrl.handle(BoxEvent::Tick)?;
        assert!(matches!(ctrl.state(), BoxState::CardSelected { .. }));
        ctrl.clock_mut().advance_ms(1_500);
        ctrl.handle(BoxEvent::Tick)?;
        assert_eq!(*ctrl.state(), BoxState::Idle);

        let msg_id = Uuid::now_v7();
        ctrl.store_mut().store_inbox_message(
            msg_id,
            &mamie_id,
            2_500,
            &[20, 40],
            &encode_audio_pcm_v1(&[100, -100]),
            1_700_000_000,
        )?;
        let actions = ctrl.handle(BoxEvent::GreenPressed)?;
        assert_eq!(actions.len(), 1);
        ctrl.handle(BoxEvent::GreenReleased)?;
        assert!(matches!(
            ctrl.state(),
            BoxState::QuickReplyWindow { reply_peer_id, .. } if *reply_peer_id == mamie_id
        ));

        ctrl.clock_mut().advance_ms(5_000);
        ctrl.handle(BoxEvent::RedPressed)?;
        assert!(matches!(
            ctrl.state(),
            BoxState::Recording { target_peer_id, .. } if *target_peer_id == mamie_id
        ));
        ctrl.clock_mut().advance_ms(1_500);
        let reply_actions = ctrl.handle(BoxEvent::RedReleased)?;
        assert_eq!(reply_actions.len(), 1);

        // Holding Red + Green for 5 s activates BLE onboarding.
        ctrl.handle(BoxEvent::RedPressed)?;
        ctrl.handle(BoxEvent::GreenPressed)?;
        ctrl.clock_mut().advance_ms(5_100);
        ctrl.handle(BoxEvent::Tick)?;
        assert!(matches!(ctrl.state(), BoxState::BleOnboarding { .. }));
        assert!(ctrl.ble().is_advertising());
        Ok(())
    }

    #[test]
    fn ble_off_on_first_boot_sas_confirm_and_factory_reset_sequence() -> coucou_core::Result<()> {
        // Fresh unprovisioned box MUST boot with BLE strictly OFF!
        let dir = TempDir::new()?;
        let (store, box_id) = CoucouStore::open(dir.path(), "pi3b-fresh", None)?;
        let mut ctrl = CoucouBoxController::new(
            box_id,
            store,
            MockLeds::default(),
            MockAudio::default(),
            MockBle::default(),
            MockClock::new(14 * 60),
        )?;
        assert_eq!(*ctrl.state(), BoxState::Idle);
        assert!(!ctrl.ble().is_advertising());

        // 1. Hold Red + Green 5 s -> BLE activates, then release.
        ctrl.handle(BoxEvent::RedPressed)?;
        ctrl.handle(BoxEvent::GreenPressed)?;
        ctrl.clock_mut().advance_ms(5_100);
        ctrl.handle(BoxEvent::Tick)?;
        assert!(matches!(ctrl.state(), BoxState::BleOnboarding { .. }));
        ctrl.handle(BoxEvent::RedReleased)?;
        ctrl.handle(BoxEvent::GreenReleased)?;

        // 2. Incoming BLE handshake -> BleAwaitingConfirm -> Green confirms, Red rejects!
        ctrl.handle(BoxEvent::BlePairingRequested {
            left: SasColor::Blue,
            right: SasColor::Yellow,
        })?;
        assert!(matches!(ctrl.state(), BoxState::BleAwaitingConfirm { .. }));
        let rej = ctrl.handle(BoxEvent::RedPressed)?;
        assert_eq!(rej, vec![BoxAction::BlePairingRejected]);
        ctrl.handle(BoxEvent::RedReleased)?;

        ctrl.handle(BoxEvent::BlePairingRequested {
            left: SasColor::Green,
            right: SasColor::Purple,
        })?;
        let conf = ctrl.handle(BoxEvent::GreenPressed)?;
        assert_eq!(conf, vec![BoxAction::BlePairingConfirmed]);
        ctrl.handle(BoxEvent::GreenReleased)?;
        ctrl.finish_ble_onboarding();
        assert_eq!(*ctrl.state(), BoxState::Idle);

        // 3. Hold Red + Green 15 s -> FactoryResetConfirm -> wrong sequence cancels!
        ctrl.handle(BoxEvent::RedPressed)?;
        ctrl.handle(BoxEvent::GreenPressed)?;
        ctrl.clock_mut().advance_ms(15_100);
        ctrl.handle(BoxEvent::Tick)?;
        assert!(matches!(ctrl.state(), BoxState::FactoryResetConfirm { .. }));
        ctrl.handle(BoxEvent::RedReleased)?;
        ctrl.handle(BoxEvent::GreenReleased)?;
        // Wrong first press (Green instead of Red) cancels cleanly
        let none = ctrl.handle(BoxEvent::GreenPressed)?;
        assert!(none.is_empty());
        assert_eq!(*ctrl.state(), BoxState::Idle);
        ctrl.handle(BoxEvent::GreenReleased)?;

        // 4. Repeat 15 s hold + exact `Red -> Green -> Green -> Red` triggers FactoryResetTriggered!
        ctrl.handle(BoxEvent::RedPressed)?;
        ctrl.handle(BoxEvent::GreenPressed)?;
        ctrl.clock_mut().advance_ms(15_100);
        ctrl.handle(BoxEvent::Tick)?;
        ctrl.handle(BoxEvent::RedReleased)?;
        ctrl.handle(BoxEvent::GreenReleased)?;

        for is_red in [true, false, false] {
            let ev = if is_red { BoxEvent::RedPressed } else { BoxEvent::GreenPressed };
            let rel = if is_red { BoxEvent::RedReleased } else { BoxEvent::GreenReleased };
            assert!(ctrl.handle(ev)?.is_empty());
            ctrl.handle(rel)?;
        }
        let triggered = ctrl.handle(BoxEvent::RedPressed)?;
        assert_eq!(triggered, vec![BoxAction::FactoryResetTriggered]);
        Ok(())
    }

    #[test]
    fn color_preview_lasts_4s_with_smooth_fade() -> coucou_core::Result<()> {
        let (_dir, mut ctrl, _) = setup_provisioned_box()?;
        ctrl.handle(BoxEvent::AdminPreviewColor {
            color: ContactColor::Neige,
            secondary_color: Some(ContactColor::Ciel),
        })?;
        assert_eq!(
            ctrl.leds().history.last().map(|(p, _)| *p),
            Some(LedPattern::ColorPreview {
                color: ContactColor::Neige,
                secondary: Some(ContactColor::Ciel),
                fade_pct: 100
            })
        );
        // At 2.0 s: still 100% solid
        ctrl.clock_mut().advance_ms(2_000);
        ctrl.handle(BoxEvent::Tick)?;
        assert_eq!(
            ctrl.leds().history.last().map(|(p, _)| *p),
            Some(LedPattern::ColorPreview {
                color: ContactColor::Neige,
                secondary: Some(ContactColor::Ciel),
                fade_pct: 100
            })
        );
        // At 3.25 s (mid fade): smooth intermediate value between 1..99
        ctrl.clock_mut().advance_ms(1_250);
        ctrl.handle(BoxEvent::Tick)?;
        assert!(matches!(
            ctrl.leds().history.last().map(|(p, _)| *p),
            Some(LedPattern::ColorPreview {
                color: ContactColor::Neige,
                secondary: Some(ContactColor::Ciel),
                fade_pct
            }) if (1..99).contains(&fade_pct)
        ));
        // At 4.1 s: back to IdleOnline
        ctrl.clock_mut().advance_ms(900);
        ctrl.handle(BoxEvent::Tick)?;
        assert_eq!(
            ctrl.leds().history.last().map(|(p, _)| *p),
            Some(LedPattern::IdleOnline)
        );
        Ok(())
    }

    #[test]
    fn unknown_nfc_card_blocks_playback_and_spoken_name_only_plays_without_card()
    -> coucou_core::Result<()> {
        let (_dir, mut ctrl, mamie_id) = setup_provisioned_box()?;

        let label_pcm = vec![2_000i16; 400];
        ctrl.store_mut()
            .save_spoken_label(&mamie_id, &encode_audio_pcm_v1(&label_pcm))?;

        let msg_pcm = vec![-1_500i16; 100];
        let msg_id = Uuid::now_v7();
        ctrl.store_mut().store_inbox_message(
            msg_id,
            &mamie_id,
            1_500,
            &[30, 60],
            &encode_audio_pcm_v1(&msg_pcm),
            1_700_000_000,
        )?;

        ctrl.handle(BoxEvent::NfcCardPresent {
            uid: "04UNKNOWN999999".into(),
        })?;
        assert!(matches!(ctrl.state(), BoxState::UnknownCard { .. }));
        let green_blocked = ctrl.handle(BoxEvent::GreenPressed)?;
        assert!(green_blocked.is_empty());
        ctrl.handle(BoxEvent::GreenReleased)?;

        ctrl.handle(BoxEvent::NfcCardRemoved)?;
        assert_eq!(*ctrl.state(), BoxState::Idle);
        let played = ctrl.handle(BoxEvent::GreenPressed)?;
        assert_eq!(played.len(), 1);
        ctrl.handle(BoxEvent::GreenReleased)?;
        let label_decoded_len = decode_audio_pcm_v1(&encode_audio_pcm_v1(&label_pcm))
            .unwrap_or_default()
            .len();
        let msg_decoded_len = decode_audio_pcm_v1(&encode_audio_pcm_v1(&msg_pcm))
            .unwrap_or_default()
            .len();
        let expected_combined_len = label_decoded_len + 6_000 + msg_decoded_len;
        assert_eq!(
            ctrl.audio().calls.last(),
            Some(&AudioCall::PlayVoice(expected_combined_len))
        );

        // Card tap plays [card_signature_pcm(Neige, None)] + [60 ms silence] + [spoken label]
        ctrl.handle(BoxEvent::NfcCardPresent {
            uid: "04AABBCC112233".into(),
        })?;
        let sig_len = card_signature_pcm(ContactColor::Neige, None).len();
        let pause_60ms = (SAMPLE_RATE_HZ as usize * 60) / 1000;
        let expected_tap_len = sig_len + pause_60ms + label_decoded_len;
        assert_eq!(
            ctrl.audio().calls.last(),
            Some(&AudioCall::PlayVoice(expected_tap_len))
        );
        assert!(matches!(
            ctrl.leds().history.last().map(|(p, _)| *p),
            Some(LedPattern::SpokenNamePulse {
                color: ContactColor::Neige,
                ..
            })
        ));
        let played_with_card = ctrl.handle(BoxEvent::GreenPressed)?;
        assert_eq!(played_with_card.len(), 1);
        assert_eq!(
            ctrl.audio().calls.last(),
            Some(&AudioCall::PlayVoice(msg_decoded_len))
        );
        Ok(())
    }

    #[test]
    fn nfc_card_tap_plays_unique_color_and_duotone_signatures() -> coucou_core::Result<()> {
        let (_dir, mut ctrl, mamie_id) = setup_provisioned_box()?;
        let papi = DeviceIdentity::generate();
        ctrl.store_mut().upsert_peer(
            &papi.signed_card("Papi", DeviceKind::Phone),
            PeerRole::Contact,
            ContactColor::Lagon,
            100,
        )?;
        ctrl.store_mut().update_peer_profile(
            &papi.node_id(),
            "Papi",
            ContactColor::Lagon,
            Some(ContactColor::Tournesol),
        )?;
        ctrl.store_mut()
            .assign_nfc_card("04PAPI778899", &papi.node_id(), 100)?;

        // Single-color card (Mamie: Neige, no spoken label -> plays pure color signature)
        let mamie_sig_len = card_signature_pcm(ContactColor::Neige, None).len();
        ctrl.handle(BoxEvent::NfcCardPresent {
            uid: "04AABBCC112233".into(),
        })?;
        assert_eq!(
            ctrl.audio().calls.last(),
            Some(&AudioCall::PlayVoice(mamie_sig_len))
        );
        assert!(matches!(
            ctrl.leds().history.last().map(|(p, _)| *p),
            Some(LedPattern::SpokenNamePulse {
                color: ContactColor::Neige,
                secondary: None,
                ..
            })
        ));

        // Duotone card (Papi: Lagon + Tournesol -> longer layered signature + duotone LED pulse)
        let papi_sig_len =
            card_signature_pcm(ContactColor::Lagon, Some(ContactColor::Tournesol)).len();
        assert!(
            papi_sig_len > mamie_sig_len,
            "duotone signature ({papi_sig_len}) should extend beyond single-color signature ({mamie_sig_len})"
        );
        ctrl.handle(BoxEvent::NfcCardPresent {
            uid: "04PAPI778899".into(),
        })?;
        assert_eq!(
            ctrl.audio().calls.last(),
            Some(&AudioCall::PlayVoice(papi_sig_len))
        );
        assert!(matches!(
            ctrl.leds().history.last().map(|(p, _)| *p),
            Some(LedPattern::SpokenNamePulse {
                color: ContactColor::Lagon,
                secondary: Some(ContactColor::Tournesol),
                ..
            })
        ));

        // Incoming voice from Mamie still plays the standard ChimeIncoming (NOT the card signature)
        ctrl.handle(BoxEvent::NfcCardRemoved)?;
        ctrl.clock_mut().advance_ms(NFC_GRACE_MS + 100);
        ctrl.handle(BoxEvent::Tick)?;
        ctrl.handle(BoxEvent::IncomingVoiceArrived {
            sender_id: mamie_id,
            color: ContactColor::Neige,
        })?;
        assert_eq!(
            ctrl.audio().calls.last(),
            Some(&AudioCall::Prompt(SystemPrompt::ChimeIncoming))
        );
        Ok(())
    }

    #[test]
    fn live_dialogue_notifies_immediately_after_send_and_during_quick_reply()
    -> coucou_core::Result<()> {
        let (_dir, mut ctrl, mamie_id) = setup_provisioned_box()?;

        // 1. Child places Mamie's card, records and sends a voice message -> CardSelected + SentConfirm
        ctrl.handle(BoxEvent::NfcCardPresent {
            uid: "04AABBCC112233".into(),
        })?;
        ctrl.handle(BoxEvent::RedPressed)?;
        ctrl.clock_mut().advance_ms(1_500);
        ctrl.handle(BoxEvent::RedReleased)?;
        assert!(matches!(ctrl.state(), BoxState::CardSelected { .. }));

        // 2. Mamie replies immediately (only 500 ms after send, still in CardSelected + SentConfirm!)
        ctrl.clock_mut().advance_ms(500);
        let reply_id = Uuid::now_v7();
        ctrl.store_mut().store_inbox_message(
            reply_id,
            &mamie_id,
            2_000,
            &[40, 200, 120, 60],
            &encode_audio_pcm_v1(&[500, -500]),
            1_700_000_010,
        )?;
        ctrl.handle(BoxEvent::IncomingVoiceArrived {
            sender_id: mamie_id,
            color: ContactColor::Neige,
        })?;
        assert_eq!(
            ctrl.audio().calls.last(),
            Some(&AudioCall::Prompt(SystemPrompt::ChimeIncoming))
        );
        assert!(matches!(
            ctrl.leds().history.last().map(|(p, _)| *p),
            Some(LedPattern::IncomingSparkle {
                color: ContactColor::Neige,
                secondary: None,
                ..
            })
        ));

        // 3. After ChimeIncoming finishes, transitions into UnreadPulse comet!
        ctrl.clock_mut().advance_ms(prompt_duration_ms(SystemPrompt::ChimeIncoming) + 50);
        ctrl.handle(BoxEvent::Tick)?;
        ctrl.handle(BoxEvent::Tick)?;
        assert_eq!(
            ctrl.leds().history.last().map(|(p, _)| *p),
            Some(LedPattern::UnreadPulse {
                color: ContactColor::Neige,
                secondary: None,
            })
        );

        // 4. Child presses Green -> plays Mamie's reply with PlayingVoice (pure sender color!)
        let played = ctrl.handle(BoxEvent::GreenPressed)?;
        assert_eq!(played.len(), 1);
        assert!(matches!(
            ctrl.leds().history.last().map(|(p, _)| *p),
            Some(LedPattern::PlayingVoice {
                color: ContactColor::Neige,
                secondary: None,
                ..
            })
        ));
        ctrl.handle(BoxEvent::GreenReleased)?;

        // 5. After playback duration (2 000 ms), transitions smoothly into calm CardSelected halo
        ctrl.clock_mut().advance_ms(2_100);
        ctrl.handle(BoxEvent::Tick)?;
        assert_eq!(
            ctrl.leds().history.last().map(|(p, _)| *p),
            Some(LedPattern::CardSelected {
                color: ContactColor::Neige,
                secondary: None,
                reveal_pct: 100,
            })
        );

        // 6. Another instant reply arrives during QuickReplyWindow -> chimes & sparkles immediately!
        let reply2_id = Uuid::now_v7();
        ctrl.store_mut().store_inbox_message(
            reply2_id,
            &mamie_id,
            1_500,
            &[80, 160],
            &encode_audio_pcm_v1(&[400, -400]),
            1_700_000_020,
        )?;
        ctrl.handle(BoxEvent::IncomingVoiceArrived {
            sender_id: mamie_id,
            color: ContactColor::Neige,
        })?;
        assert_eq!(
            ctrl.audio().calls.last(),
            Some(&AudioCall::Prompt(SystemPrompt::ChimeIncoming))
        );
        assert!(matches!(
            ctrl.leds().history.last().map(|(p, _)| *p),
            Some(LedPattern::IncomingSparkle {
                color: ContactColor::Neige,
                secondary: None,
                ..
            })
        ));
        Ok(())
    }

    #[test]
    fn nighttime_quiet_hours_boot_and_unread_stay_pitch_dark() -> coucou_core::Result<()> {
        let dir = TempDir::new()?;
        let (store, box_id) = CoucouStore::open(dir.path(), "pi3b-night", None)?;
        let mamie = DeviceIdentity::generate();
        store.upsert_peer(
            &mamie.signed_card("Mamie", DeviceKind::Phone),
            PeerRole::Contact,
            ContactColor::Ciel,
            100,
        )?;
        // Default quiet hours are 20:00..07:30 -> 22:30 (1350 min) is nighttime!
        let mut ctrl = CoucouBoxController::new(
            box_id,
            store,
            MockLeds::default(),
            MockAudio::default(),
            MockBle::default(),
            MockClock::new(22 * 60 + 30),
        )?;
        // Booted pitch-dark (no startup wave or chime at night!)
        assert_eq!(ctrl.leds().history.last(), Some(&(LedPattern::IdleSleep, 0)));
        assert!(ctrl.audio().calls.is_empty());

        // Message arrives at 22:30 -> stays silent & pitch-dark!
        ctrl.handle(BoxEvent::IncomingVoiceArrived {
            sender_id: mamie.node_id(),
            color: ContactColor::Ciel,
        })?;
        assert!(ctrl.audio().calls.is_empty());
        assert_eq!(ctrl.leds().history.last(), Some(&(LedPattern::IdleSleep, 0)));

        // Manual Red press at night -> gentle guide at <= 45% volume and quiet_led_pct (8%), then back to IdleSleep!
        ctrl.handle(BoxEvent::RedPressed)?;
        assert_eq!(
            ctrl.audio().calls.last(),
            Some(&AudioCall::Prompt(SystemPrompt::PoseUneCarte))
        );
        assert_eq!(ctrl.audio().volumes.last(), Some(&QUIET_MAX_VOLUME_PCT));
        assert!(matches!(
            ctrl.leds().history.last(),
            Some((LedPattern::PromptGuideCard { .. }, 8))
        ));
        ctrl.handle(BoxEvent::RedReleased)?;
        ctrl.clock_mut().advance_ms(prompt_duration_ms(SystemPrompt::PoseUneCarte) + 50);
        ctrl.handle(BoxEvent::Tick)?;
        ctrl.handle(BoxEvent::Tick)?;
        assert_eq!(ctrl.leds().history.last(), Some(&(LedPattern::IdleSleep, 0)));
        Ok(())
    }

    #[test]
    fn green_without_card_and_no_unread_plays_gentle_prompt() -> coucou_core::Result<()> {
        let (_dir, mut ctrl, mamie_id) = setup_provisioned_box()?;
        // Daytime boot played ChimeStartup
        assert_eq!(
            ctrl.audio().calls.first(),
            Some(&AudioCall::Prompt(SystemPrompt::ChimeStartup))
        );

        // 1. Empty inbox + Idle + Green -> gentle voice prompt + warm-white PromptNoMessage
        assert!(ctrl.handle(BoxEvent::GreenPressed)?.is_empty());
        ctrl.handle(BoxEvent::GreenReleased)?;
        assert_eq!(
            ctrl.audio().calls.last(),
            Some(&AudioCall::Prompt(SystemPrompt::PasDeNouveauMessage))
        );
        assert!(matches!(
            ctrl.leds().history.last().map(|(p, _)| *p),
            Some(LedPattern::PromptNoMessage {
                color: ContactColor::Neige,
                secondary: None,
                ..
            })
        ));

        // 2. Inbox has ONLY already-read message + Idle + Green -> still plays PasDeNouveauMessage (never replays old msg)
        let msg_id = Uuid::now_v7();
        ctrl.store_mut().store_inbox_message(
            msg_id,
            &mamie_id,
            2_000,
            &[10, 20],
            &encode_audio_pcm_v1(&[100, -100]),
            1_700_000_000,
        )?;
        ctrl.store_mut().mark_inbox_played(msg_id, 1_700_000_010)?;
        assert!(ctrl.handle(BoxEvent::GreenPressed)?.is_empty());
        ctrl.handle(BoxEvent::GreenReleased)?;
        assert_eq!(
            ctrl.audio().calls.last(),
            Some(&AudioCall::Prompt(SystemPrompt::PasDeNouveauMessage))
        );
        assert!(matches!(
            ctrl.leds().history.last().map(|(p, _)| *p),
            Some(LedPattern::PromptNoMessage {
                color: ContactColor::Neige,
                secondary: None,
                ..
            })
        ));

        // 3. With a card placed and NO messages for a contact -> plays PasDeMessage + PromptNoMessage
        let papa = DeviceIdentity::generate();
        ctrl.store_mut().upsert_peer(
            &papa.signed_card("Papa", DeviceKind::Phone),
            PeerRole::Contact,
            ContactColor::Prairie,
            200,
        )?;
        ctrl.store_mut()
            .assign_nfc_card("04PAPACARD1111", &papa.node_id(), 200)?;
        ctrl.handle(BoxEvent::NfcCardPresent {
            uid: "04PAPACARD1111".into(),
        })?;
        assert!(ctrl.handle(BoxEvent::GreenPressed)?.is_empty());
        assert_eq!(
            ctrl.audio().calls.last(),
            Some(&AudioCall::Prompt(SystemPrompt::PasDeMessage))
        );
        assert!(matches!(
            ctrl.leds().history.last().map(|(p, _)| *p),
            Some(LedPattern::PromptNoMessage {
                color: ContactColor::Prairie,
                ..
            })
        ));
        Ok(())
    }

    #[test]
    fn quick_reply_window_replays_last_message_when_no_unread() -> coucou_core::Result<()> {
        let (_dir, mut ctrl, mamie_id) = setup_provisioned_box()?;
        let msg_id = Uuid::now_v7();
        ctrl.store_mut().store_inbox_message(
            msg_id,
            &mamie_id,
            1_500,
            &[30, 60],
            &encode_audio_pcm_v1(&[120, -120]),
            1_700_000_000,
        )?;
        // First Green press plays unread and enters QuickReplyWindow
        assert_eq!(ctrl.handle(BoxEvent::GreenPressed)?.len(), 1);
        ctrl.handle(BoxEvent::GreenReleased)?;
        assert!(matches!(ctrl.state(), BoxState::QuickReplyWindow { .. }));

        // Second Green press inside QuickReplyWindow (no unread left) replays the same message!
        let replayed = ctrl.handle(BoxEvent::GreenPressed)?;
        assert_eq!(
            replayed,
            vec![BoxAction::MessagePlayed {
                msg_id,
                sender_id: mamie_id
            }]
        );
        Ok(())
    }

    #[test]
    fn wait_for_reply_blocks_second_send_until_contact_replies_even_for_boxes()
    -> coucou_core::Result<()> {
        let (_dir, mut ctrl, mamie_id) = setup_provisioned_box()?;
        // Enable wait_for_reply_before_next
        let mut s = ctrl.store().get_settings()?;
        s.wait_for_reply_before_next = true;
        ctrl.store_mut().save_settings(&s)?;
        ctrl.invalidate_settings_cache();

        // Also add a second Box peer to verify the rule applies to ALL contacts (Phone + Box)
        let copain_box = DeviceIdentity::generate();
        ctrl.store_mut().upsert_peer(
            &copain_box.signed_card("Boîte d'Émile", DeviceKind::Box),
            PeerRole::Contact,
            ContactColor::Lagon,
            200,
        )?;
        ctrl.store_mut()
            .assign_nfc_card("04EMILEBOX2222", &copain_box.node_id(), 200)?;

        // Send 1st message to Mamie -> succeeds
        ctrl.handle(BoxEvent::NfcCardPresent {
            uid: "04AABBCC112233".into(),
        })?;
        ctrl.handle(BoxEvent::RedPressed)?;
        ctrl.clock_mut().advance_ms(1_500);
        assert_eq!(ctrl.handle(BoxEvent::RedReleased)?.len(), 1);

        // Try 2nd message to Mamie -> BLOCKED with AttendsReponse + PromptWaitReply (no recording!)
        let calls_before = ctrl.audio().calls.len();
        ctrl.handle(BoxEvent::RedPressed)?;
        assert!(!matches!(ctrl.state(), BoxState::Recording { .. }));
        assert_eq!(
            ctrl.audio().calls.last(),
            Some(&AudioCall::Prompt(SystemPrompt::AttendsReponse))
        );
        assert!(matches!(
            ctrl.leds().history.last().map(|(p, _)| *p),
            Some(LedPattern::PromptWaitReply {
                color: ContactColor::Neige,
                ..
            })
        ));
        assert!(ctrl.handle(BoxEvent::RedReleased)?.is_empty());
        assert!(!ctrl.audio().calls[calls_before..].contains(&AudioCall::StartRecording));

        // Sending to a DIFFERENT contact (a Box!) still works
        ctrl.handle(BoxEvent::NfcCardPresent {
            uid: "04EMILEBOX2222".into(),
        })?;
        ctrl.handle(BoxEvent::RedPressed)?;
        assert!(matches!(ctrl.state(), BoxState::Recording { .. }));
        ctrl.clock_mut().advance_ms(1_500);
        assert_eq!(ctrl.handle(BoxEvent::RedReleased)?.len(), 1);

        // 2nd send to the Box is ALSO blocked
        ctrl.handle(BoxEvent::RedPressed)?;
        assert!(!matches!(ctrl.state(), BoxState::Recording { .. }));
        assert_eq!(
            ctrl.audio().calls.last(),
            Some(&AudioCall::Prompt(SystemPrompt::AttendsReponse))
        );
        ctrl.handle(BoxEvent::RedReleased)?;

        // Incoming reply from Mamie (even BEFORE listening!) immediately unlocks Mamie
        let reply_ts = ctrl.clock_mut().now_utc_secs() + 1;
        ctrl.store_mut().store_inbox_message(
            Uuid::now_v7(),
            &mamie_id,
            1_000,
            &[10, 20],
            &encode_audio_pcm_v1(&[100, -100]),
            reply_ts,
        )?;
        ctrl.handle(BoxEvent::NfcCardPresent {
            uid: "04AABBCC112233".into(),
        })?;
        ctrl.handle(BoxEvent::RedPressed)?;
        assert!(matches!(ctrl.state(), BoxState::Recording { .. }));
        Ok(())
    }

    #[test]
    fn unknown_card_micro_missing_setup_success_and_factory_reset_prompts()
    -> coucou_core::Result<()> {
        let (_dir, mut ctrl, mamie_id) = setup_provisioned_box()?;

        // Unknown card -> CarteInconnue + PromptUnknownCard
        ctrl.handle(BoxEvent::NfcCardPresent {
            uid: "04BLANK0000".into(),
        })?;
        assert_eq!(
            ctrl.audio().calls.last(),
            Some(&AudioCall::Prompt(SystemPrompt::CarteInconnue))
        );
        assert!(matches!(
            ctrl.leds().history.last().map(|(p, _)| *p),
            Some(LedPattern::PromptUnknownCard { .. })
        ));
        ctrl.handle(BoxEvent::NfcCardRemoved)?;

        // Empty mic capture -> MicroAbsent + PromptMicMissing
        ctrl.audio_mut().fake_pcm = Vec::new();
        ctrl.handle(BoxEvent::NfcCardPresent {
            uid: "04AABBCC112233".into(),
        })?;
        ctrl.handle(BoxEvent::RedPressed)?;
        ctrl.clock_mut().advance_ms(1_500);
        assert!(ctrl.handle(BoxEvent::RedReleased)?.is_empty());
        assert_eq!(
            ctrl.audio().calls.last(),
            Some(&AudioCall::Prompt(SystemPrompt::MicroAbsent))
        );
        assert!(matches!(
            ctrl.leds().history.last().map(|(p, _)| *p),
            Some(LedPattern::PromptMicMissing { .. })
        ));

        // NFC pairing -> CarteAssociee + SetupSuccess
        ctrl.handle(BoxEvent::AdminStartNfcPairing {
            peer_node_id: mamie_id,
            color: ContactColor::Tournesol,
            secondary_color: None,
        })?;
        assert_eq!(
            ctrl.audio().calls.last(),
            Some(&AudioCall::Prompt(SystemPrompt::PoseLaCartePourAssocier))
        );
        ctrl.handle(BoxEvent::NfcCardPresent {
            uid: "04NEWCARD9999".into(),
        })?;
        assert_eq!(
            ctrl.audio().calls.last(),
            Some(&AudioCall::Prompt(SystemPrompt::CarteAssociee))
        );
        assert!(matches!(
            ctrl.leds().history.last().map(|(p, _)| *p),
            Some(LedPattern::SetupSuccess {
                color: Some(ContactColor::Tournesol),
                ..
            })
        ));

        // 15 s factory reset hold -> ModeReinitialisation + SettingsVoice(FactoryReset)
        ctrl.handle(BoxEvent::RedPressed)?;
        ctrl.handle(BoxEvent::GreenPressed)?;
        ctrl.clock_mut().advance_ms(15_100);
        ctrl.handle(BoxEvent::Tick)?;
        assert_eq!(
            ctrl.audio().calls.last(),
            Some(&AudioCall::Prompt(SystemPrompt::ModeReinitialisation))
        );
        assert!(matches!(
            ctrl.leds().history.last().map(|(p, _)| *p),
            Some(LedPattern::SettingsVoice {
                mode: SettingsVoiceKind::FactoryReset,
                ..
            })
        ));
        Ok(())
    }
}
