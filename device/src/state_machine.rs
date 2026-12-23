//! Forgiving child-facing state machine for Coucou Box.
//!
//! Locked UX rules from `PRODUCT.md` & `ARCHITECTURE.md`:
//! - NFC card active while present + 20 s grace period after removal.
//! - Card removal/bump during **Parler** never interrupts recording.
//! - 15 s quick-reply window after **Écouter**.
//! - 0.8 s minimum hold (ignores accidental taps), 60 s max recording duration.
//! - Hardware anti-feedback invariant: `set_amp_shutdown(true)` strictly precedes `start_recording()`.
//! - Physical BLE maintenance trigger: hold Red + Green together for 5 s (180 s timeout).

use coucou_core::{
    audio::{
        MAX_VOICE_DURATION_MS, MIN_VOICE_DURATION_MS, decode_audio_pcm_v1, encode_audio_pcm_v1,
        extract_waveform_peaks, normalize_pcm_i16,
    },
    crypto::{DeviceIdentity, VoiceEnvelope, VoicePayload},
    protocol::{BoxSettings, ContactColor},
    storage::CoucouStore,
};
use uuid::Uuid;

use crate::hal::{AudioHal, BleHal, ClockHal, LedPattern, LedRingHal, SystemPrompt};

pub const NFC_GRACE_MS: u64 = 20_000;
pub const QUICK_REPLY_MS: u64 = 15_000;
pub const BLE_COMBO_HOLD_MS: u64 = 5_000;
pub const BLE_TIMEOUT_MS: u64 = 180_000;
pub const NFC_PAIRING_TIMEOUT_MS: u64 = 30_000;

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
    AdminStartNfcPairing { peer_node_id: [u8; 32], color: ContactColor },
    AdminCancelNfcPairing,
    WifiStatusChanged { online: bool },
}

/// High-level observable state of the Coucou box.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BoxState {
    Idle,
    BleOnboarding { started_at_ms: u64 },
    CardSelected {
        peer_node_id: [u8; 32],
        color: ContactColor,
        card_present: bool,
        removed_at_ms: Option<u64>,
    },
    UnknownCard {
        uid: String,
    },
    Recording {
        target_peer_id: [u8; 32],
        color: ContactColor,
        started_at_ms: u64,
    },
    QuickReplyWindow {
        reply_peer_id: [u8; 32],
        color: ContactColor,
        started_at_ms: u64,
    },
    NfcPairingMode {
        peer_node_id: [u8; 32],
        color: ContactColor,
        started_at_ms: u64,
    },
}

/// Side effect produced by the state machine for the network layer to dispatch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BoxAction {
    OutboxEnqueued { msg_id: Uuid, recipient_id: [u8; 32] },
    MessagePlayed { msg_id: Uuid, sender_id: [u8; 32] },
    NfcCardPaired { card_uid: String, peer_node_id: [u8; 32] },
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
}

impl<L: LedRingHal, A: AudioHal, B: BleHal, C: ClockHal> CoucouBoxController<L, A, B, C> {
    pub fn new(
        identity: DeviceIdentity,
        store: CoucouStore,
        mut leds: L,
        audio: A,
        mut ble: B,
        clock: C,
    ) -> coucou_core::Result<Self> {
        let has_admin = store.has_any_admin()?;
        let now = clock.now_ms();
        let state = if has_admin {
            BoxState::Idle
        } else {
            ble.start_advertising(BLE_TIMEOUT_MS / 1000);
            leds.show(LedPattern::BleOnboardingBlue, 35);
            BoxState::BleOnboarding { started_at_ms: now }
        };

        let mut ctrl = Self {
            identity,
            store,
            leds,
            audio,
            ble,
            clock,
            state,
            wifi_online: true,
            red_down: false,
            green_down: false,
            combo_started_at_ms: None,
        };
        ctrl.refresh_idle_leds();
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

    /// Exits BLE onboarding cleanly once an Admin has been enrolled.
    pub fn finish_ble_onboarding(&mut self) {
        self.ble.stop_advertising();
        if matches!(self.state, BoxState::BleOnboarding { .. }) {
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

    /// Processes a single event and returns any resulting side effects.
    pub fn handle(&mut self, event: BoxEvent) -> coucou_core::Result<Vec<BoxAction>> {
        let mut actions = Vec::new();
        let now = self.clock.now_ms();
        let settings = self.store.get_settings().unwrap_or_default();
        let brightness = self.effective_led_brightness(&settings);
        let is_quiet = settings.is_quiet_at(self.clock.local_minutes_since_midnight());

        match event {
            BoxEvent::WifiStatusChanged { online } => {
                self.wifi_online = online;
                self.refresh_idle_leds();
            }

            BoxEvent::IncomingVoiceArrived { .. } => {
                if !is_quiet && matches!(self.state, BoxState::Idle) {
                    self.audio.play_prompt(SystemPrompt::ChimeIncoming, settings.max_volume_pct);
                }
                if matches!(self.state, BoxState::Idle) {
                    self.refresh_idle_leds();
                }
            }

            BoxEvent::AdminStartNfcPairing { peer_node_id, color } => {
                self.state = BoxState::NfcPairingMode {
                    peer_node_id,
                    color,
                    started_at_ms: now,
                };
                self.leds.show(LedPattern::NfcPairingPulse { color }, brightness);
                self.audio
                    .play_prompt(SystemPrompt::PoseLaCartePourAssocier, settings.max_volume_pct);
            }

            BoxEvent::AdminCancelNfcPairing => {
                if matches!(self.state, BoxState::NfcPairingMode { .. }) {
                    self.state = BoxState::Idle;
                    self.refresh_idle_leds();
                }
            }

            BoxEvent::NfcCardPresent { uid } => {
                // NFC pairing mode captures the card UID and binds it 1-to-1.
                if let BoxState::NfcPairingMode {
                    peer_node_id,
                    color,
                    ..
                } = self.state
                {
                    self.store
                        .assign_nfc_card(&uid, &peer_node_id, self.clock.now_utc_secs())?;
                    self.leds.show(LedPattern::CardSelected { color }, brightness);
                    self.audio
                        .play_prompt(SystemPrompt::CarteAssociee, settings.max_volume_pct);
                    self.audio
                        .play_spoken_name(&peer_node_id, settings.max_volume_pct);
                    self.state = BoxState::Idle;
                    self.refresh_idle_leds();
                    actions.push(BoxAction::NfcCardPaired {
                        card_uid: uid,
                        peer_node_id,
                    });
                    return Ok(actions);
                }

                // Never interrupt an ongoing voice recording if card is bumped/re-detected!
                if matches!(self.state, BoxState::Recording { .. } | BoxState::BleOnboarding { .. }) {
                    return Ok(actions);
                }

                if let Some(peer) = self.store.resolve_nfc_card(&uid)? {
                    let already_selected = matches!(
                        self.state,
                        BoxState::CardSelected { peer_node_id, .. } if peer_node_id == peer.node_id
                    );
                    self.state = BoxState::CardSelected {
                        peer_node_id: peer.node_id,
                        color: peer.color,
                        card_present: true,
                        removed_at_ms: None,
                    };
                    self.leds
                        .show(LedPattern::CardSelected { color: peer.color }, brightness);
                    if !already_selected {
                        if let Ok(Some(raw)) = self.store.read_spoken_label(&peer.node_id)
                            && let Some(pcm) = decode_audio_pcm_v1(&raw)
                            && !pcm.is_empty()
                        {
                            self.audio.play_voice_pcm(&pcm, settings.max_volume_pct);
                        } else {
                            self.audio
                                .play_spoken_name(&peer.node_id, settings.max_volume_pct);
                        }
                    }
                } else {
                    // Unassigned / blank NFC card: gentle amber glow + "unknown card" chime once,
                    // blocking accidental playback/recording for another contact until lifted.
                    let already_unknown = matches!(
                        &self.state,
                        BoxState::UnknownCard { uid: prev } if prev == &uid
                    );
                    if !already_unknown {
                        self.state = BoxState::UnknownCard { uid };
                        self.leds.show(LedPattern::IdleOfflineAmber, brightness);
                        self.audio
                            .play_prompt(SystemPrompt::PoseUneCarte, settings.max_volume_pct);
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
                        self.refresh_idle_leds();
                    }
                    _ => {}
                }
            }

            BoxEvent::RedPressed => {
                self.red_down = true;
                self.update_combo_timer(now);
                if self.green_down {
                    return Ok(actions);
                }

                match self.state {
                    BoxState::CardSelected {
                        peer_node_id,
                        color,
                        ..
                    }
                    | BoxState::QuickReplyWindow {
                        reply_peer_id: peer_node_id,
                        color,
                        ..
                    } => {
                        self.begin_recording(peer_node_id, color, now, &settings, brightness);
                    }
                    BoxState::Idle | BoxState::UnknownCard { .. } => {
                        self.audio
                            .play_prompt(SystemPrompt::PoseUneCarte, settings.max_volume_pct);
                    }
                    _ => {}
                }
            }

            BoxEvent::RedReleased => {
                self.red_down = false;
                self.combo_started_at_ms = None;

                if let BoxState::Recording {
                    target_peer_id,
                    color,
                    started_at_ms,
                } = self.state
                {
                    let elapsed_ms = now.saturating_sub(started_at_ms);
                    if let Some(action) = self.finish_recording(
                        target_peer_id,
                        color,
                        elapsed_ms,
                        &settings,
                        brightness,
                    )? {
                        actions.push(action);
                    }
                }
            }

            BoxEvent::GreenPressed => {
                self.green_down = true;
                self.update_combo_timer(now);
                if self.red_down {
                    return Ok(actions);
                }

                if matches!(self.state, BoxState::UnknownCard { .. }) {
                    self.audio
                        .play_prompt(SystemPrompt::PoseUneCarte, settings.max_volume_pct);
                    return Ok(actions);
                }

                let peer_filter = match self.state {
                    BoxState::CardSelected { peer_node_id, .. } => Some(peer_node_id),
                    _ => None,
                };
                if matches!(
                    self.state,
                    BoxState::Idle | BoxState::CardSelected { .. } | BoxState::QuickReplyWindow { .. }
                ) && let Some(action) =
                    self.play_next_or_latest(peer_filter, now, &settings, brightness)?
                {
                    actions.push(action);
                }
            }

            BoxEvent::GreenReleased => {
                self.green_down = false;
                self.combo_started_at_ms = None;
            }

            BoxEvent::Tick => {
                // 1. Check 5-second Red + Green physical BLE onboarding trigger.
                if let Some(combo_start) = self.combo_started_at_ms
                    && self.red_down
                    && self.green_down
                    && now.saturating_sub(combo_start) >= BLE_COMBO_HOLD_MS
                    && !matches!(self.state, BoxState::BleOnboarding { .. })
                {
                    self.audio.stop_playback();
                    self.ble.start_advertising(BLE_TIMEOUT_MS / 1000);
                    self.leds.show(LedPattern::BleOnboardingBlue, brightness);
                    self.audio
                        .play_prompt(SystemPrompt::ModeReglageActive, settings.max_volume_pct);
                    self.state = BoxState::BleOnboarding { started_at_ms: now };
                    self.combo_started_at_ms = None;
                    return Ok(actions);
                }

                // 2. Enforce timers per active state.
                match self.state {
                    BoxState::Recording {
                        target_peer_id,
                        color,
                        started_at_ms,
                    } => {
                        let elapsed = now.saturating_sub(started_at_ms);
                        if elapsed >= u64::from(MAX_VOICE_DURATION_MS)
                            && let Some(action) = self.finish_recording(
                                target_peer_id,
                                color,
                                elapsed,
                                &settings,
                                brightness,
                            )?
                        {
                            actions.push(action);
                        } else {
                            self.leds.show(LedPattern::RecordingRed, brightness);
                        }
                    }
                    BoxState::CardSelected {
                        card_present: false,
                        removed_at_ms: Some(t_rem),
                        ..
                    } if now.saturating_sub(t_rem) >= NFC_GRACE_MS => {
                        self.state = BoxState::Idle;
                        self.refresh_idle_leds();
                    }
                    BoxState::QuickReplyWindow { started_at_ms, .. }
                        if now.saturating_sub(started_at_ms) >= QUICK_REPLY_MS =>
                    {
                        self.state = BoxState::Idle;
                        self.refresh_idle_leds();
                    }
                    BoxState::BleOnboarding { started_at_ms }
                        if now.saturating_sub(started_at_ms) >= BLE_TIMEOUT_MS
                            && self.store.has_any_admin().unwrap_or(false) =>
                    {
                        self.ble.stop_advertising();
                        self.state = BoxState::Idle;
                        self.refresh_idle_leds();
                    }
                    BoxState::NfcPairingMode { started_at_ms, color, .. } => {
                        if now.saturating_sub(started_at_ms) >= NFC_PAIRING_TIMEOUT_MS {
                            self.state = BoxState::Idle;
                            self.refresh_idle_leds();
                        } else {
                            self.leds.show(LedPattern::NfcPairingPulse { color }, brightness);
                        }
                    }
                    BoxState::Idle => {
                        self.refresh_idle_leds();
                    }
                    _ => {}
                }
            }
        }

        Ok(actions)
    }

    fn update_combo_timer(&mut self, now_ms: u64) {
        if self.red_down && self.green_down && self.combo_started_at_ms.is_none() {
            self.combo_started_at_ms = Some(now_ms);
        }
    }

    fn begin_recording(
        &mut self,
        target_peer_id: [u8; 32],
        color: ContactColor,
        now_ms: u64,
        settings: &BoxSettings,
        brightness: u8,
    ) {
        self.audio.stop_playback();
        self.audio
            .play_prompt(SystemPrompt::ChimeStartTalk, settings.max_volume_pct);
        // CRITICAL SECURITY & HARDWARE INVARIANT (SEC-10):
        // Hardware speaker shutdown MUST happen strictly BEFORE starting microphone capture.
        self.audio.set_amp_shutdown(true);
        self.audio.start_recording();
        self.leds.show(LedPattern::RecordingRed, brightness);
        self.state = BoxState::Recording {
            target_peer_id,
            color,
            started_at_ms: now_ms,
        };
    }

    fn finish_recording(
        &mut self,
        target_peer_id: [u8; 32],
        color: ContactColor,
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
            card_present: false,
            removed_at_ms: Some(now_ms),
        };

        // Ignore accidental taps shorter than 800 ms.
        if elapsed_ms < u64::from(MIN_VOICE_DURATION_MS) {
            self.leds.show(LedPattern::CardSelected { color }, brightness);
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

        self.leds.show(LedPattern::SentConfirm, brightness);
        self.audio
            .play_prompt(SystemPrompt::ChimeSent, settings.max_volume_pct);

        Ok(Some(BoxAction::OutboxEnqueued {
            msg_id,
            recipient_id: peer.node_id,
        }))
    }

    fn play_next_or_latest(
        &mut self,
        peer_filter: Option<[u8; 32]>,
        now_ms: u64,
        settings: &BoxSettings,
        brightness: u8,
    ) -> coucou_core::Result<Option<BoxAction>> {
        let filter_ref = peer_filter.as_ref();
        let unread = self.store.list_unread_inbox(filter_ref)?;
        let candidate = if let Some(first) = unread.into_iter().next() {
            Some(first)
        } else {
            self.store.latest_inbox_message(filter_ref)?
        };

        let Some(msg) = candidate else {
            self.audio
                .play_prompt(SystemPrompt::PasDeMessage, settings.max_volume_pct);
            return Ok(None);
        };

        let color = self
            .store
            .get_peer(&msg.peer_node_id)?
            .map(|p| p.color)
            .unwrap_or(ContactColor::Prairie);

        let is_quiet = settings.is_quiet_at(self.clock.local_minutes_since_midnight());
        let volume = if is_quiet {
            settings.max_volume_pct.min(45)
        } else {
            settings.max_volume_pct
        };

        self.leds.show(LedPattern::PlayingGreen { color }, brightness);
        self.audio.set_amp_shutdown(false);
        let raw_audio = self.store.read_inbox_audio(msg.msg_id)?;
        let msg_pcm = decode_audio_pcm_v1(&raw_audio).unwrap_or_default();

        // Announce who sent the message ONLY when listening without a card placed
        // (when the contact's card was just placed, its name was already spoken on card tap).
        let should_announce_sender = peer_filter.is_none();
        if should_announce_sender {
            if let Ok(Some(label_raw)) = self.store.read_spoken_label(&msg.peer_node_id)
                && let Some(label_pcm) = decode_audio_pcm_v1(&label_raw)
                && !label_pcm.is_empty()
            {
                // Seamless single PCM stream: [spoken_name] + [250 ms pause] + [voice message]
                let pause_samples = (coucou_core::audio::SAMPLE_RATE_HZ as usize) / 4;
                let mut combined =
                    Vec::with_capacity(label_pcm.len() + pause_samples + msg_pcm.len());
                combined.extend_from_slice(&label_pcm);
                combined.resize(label_pcm.len() + pause_samples, 0);
                combined.extend_from_slice(&msg_pcm);
                self.audio.play_voice_pcm(&combined, volume);
            } else {
                // No custom spoken label yet: play spoken-name hook (mock/chime) then voice PCM.
                self.audio.play_spoken_name(&msg.peer_node_id, volume);
                self.audio.play_voice_pcm(&msg_pcm, volume);
            }
        } else {
            self.audio.play_voice_pcm(&msg_pcm, volume);
        }

        self.store
            .mark_inbox_played(msg.msg_id, self.clock.now_utc_secs())?;

        // Open 15-second quick-reply window unless a card is explicitly sitting on the box.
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
                started_at_ms: now_ms,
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

    fn refresh_idle_leds(&mut self) {
        if !matches!(self.state, BoxState::Idle) {
            return;
        }
        let settings = self.store.get_settings().unwrap_or_default();
        let brightness = self.effective_led_brightness(&settings);
        if !self.wifi_online {
            self.leds.show(LedPattern::IdleOfflineAmber, brightness);
            return;
        }
        if let Ok(unread) = self.store.list_unread_inbox(None)
            && let Some(first) = unread.first()
        {
            let color = self
                .store
                .get_peer(&first.peer_node_id)
                .ok()
                .flatten()
                .map(|p| p.color)
                .unwrap_or(ContactColor::Prairie);
            self.leds.show(LedPattern::UnreadPulse { color }, brightness);
            return;
        }
        self.leds.show(LedPattern::IdleOnline, brightness);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use coucou_core::{
        crypto::DeviceKind,
        protocol::PeerRole,
    };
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
        fake_pcm: Vec<i16>,
    }
    impl Default for MockAudio {
        fn default() -> Self {
            Self {
                calls: Vec::new(),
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
        fn play_prompt(&mut self, prompt: SystemPrompt, _volume_pct: u8) {
            self.calls.push(AudioCall::Prompt(prompt));
        }
        fn play_spoken_name(&mut self, peer_node_id: &[u8; 32], _volume_pct: u8) {
            self.calls.push(AudioCall::SpokenName(*peer_node_id));
        }
        fn play_voice_pcm(&mut self, pcm: &[i16], _volume_pct: u8) {
            self.calls.push(AudioCall::PlayVoice(pcm.len()));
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
            ContactColor::Lavande,
            100,
        )?;
        store.assign_nfc_card("04AABBCC112233", &mamie.node_id(), 100)?;
        let ctrl = CoucouBoxController::new(
            box_id,
            store,
            MockLeds::default(),
            MockAudio::default(),
            MockBle::default(),
            MockClock::new(14 * 60), // 14:00 daytime
        )?;
        Ok((dir, ctrl, mamie.node_id()))
    }

    #[test]
    fn accidental_short_tap_is_ignored_and_valid_hold_sends_even_if_card_removed()
    -> coucou_core::Result<()> {
        let (_dir, mut ctrl, mamie_id) = setup_provisioned_box()?;

        // Place Mamie card -> selected
        ctrl.handle(BoxEvent::NfcCardPresent {
            uid: "04AABBCC112233".into(),
        })?;
        assert!(matches!(ctrl.state(), BoxState::CardSelected { .. }));

        // Accidental 300ms bump -> ignored
        ctrl.handle(BoxEvent::RedPressed)?;
        ctrl.clock_mut().advance_ms(300);
        let actions = ctrl.handle(BoxEvent::RedReleased)?;
        assert!(actions.is_empty());

        // Real 2.5s voice recording, AND card is bumped/removed mid-sentence -> MUST still send!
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

        // Verify SEC-10 hardware anti-feedback invariant: AmpShutdown(true) strictly before StartRecording.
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

        // 1. NFC grace period lasts 20 seconds after removal.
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

        // 2. Receiving & playing a message opens 15s quick-reply window.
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

        // Holding Red inside the 15s quick-reply window records straight back to Mamie!
        ctrl.clock_mut().advance_ms(5_000);
        ctrl.handle(BoxEvent::RedPressed)?;
        assert!(matches!(
            ctrl.state(),
            BoxState::Recording { target_peer_id, .. } if *target_peer_id == mamie_id
        ));
        ctrl.clock_mut().advance_ms(1_500);
        let reply_actions = ctrl.handle(BoxEvent::RedReleased)?;
        assert_eq!(reply_actions.len(), 1);

        // 3. Holding Red + Green for 5s activates BLE onboarding.
        ctrl.handle(BoxEvent::RedPressed)?;
        ctrl.handle(BoxEvent::GreenPressed)?;
        ctrl.clock_mut().advance_ms(5_100);
        ctrl.handle(BoxEvent::Tick)?;
        assert!(matches!(ctrl.state(), BoxState::BleOnboarding { .. }));
        assert!(ctrl.ble().is_advertising());
        Ok(())
    }

    #[test]
    fn unknown_nfc_card_blocks_playback_and_spoken_name_only_plays_without_card()
    -> coucou_core::Result<()> {
        let (_dir, mut ctrl, mamie_id) = setup_provisioned_box()?;

        // Save a custom parent-recorded spoken name for Mamie (400 samples)
        let label_pcm = vec![2_000i16; 400];
        ctrl.store_mut()
            .save_spoken_label(&mamie_id, &encode_audio_pcm_v1(&label_pcm))?;

        // Store one unread voice message from Mamie (100 samples)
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

        // 1. Place an unassigned NFC card -> enters UnknownCard, blocks Green & Red!
        ctrl.handle(BoxEvent::NfcCardPresent {
            uid: "04UNKNOWN999999".into(),
        })?;
        assert!(matches!(ctrl.state(), BoxState::UnknownCard { .. }));
        let green_blocked = ctrl.handle(BoxEvent::GreenPressed)?;
        assert!(green_blocked.is_empty());
        ctrl.handle(BoxEvent::GreenReleased)?;

        // 2. Lift unknown card -> returns to Idle, Green plays [spoken_name + 250ms pause + msg]!
        ctrl.handle(BoxEvent::NfcCardRemoved)?;
        assert_eq!(*ctrl.state(), BoxState::Idle);
        let played = ctrl.handle(BoxEvent::GreenPressed)?;
        assert_eq!(played.len(), 1);
        ctrl.handle(BoxEvent::GreenReleased)?;
        let expected_combined_len = label_pcm.len() + 6_000 + msg_pcm.len();
        assert_eq!(
            ctrl.audio().calls.last(),
            Some(&AudioCall::PlayVoice(expected_combined_len))
        );

        // 3. Place Mamie's real card (speaks name on card tap), then press Green -> plays ONLY msg_pcm!
        ctrl.handle(BoxEvent::NfcCardPresent {
            uid: "04AABBCC112233".into(),
        })?;
        assert_eq!(
            ctrl.audio().calls.last(),
            Some(&AudioCall::PlayVoice(label_pcm.len()))
        );
        let played_with_card = ctrl.handle(BoxEvent::GreenPressed)?;
        assert_eq!(played_with_card.len(), 1);
        assert_eq!(
            ctrl.audio().calls.last(),
            Some(&AudioCall::PlayVoice(msg_pcm.len()))
        );
        Ok(())
    }
}
