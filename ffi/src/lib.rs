//! UniFFI bridge exposing `coucou-core` and `coucou-device` to Swift (iOS Companion App
//! and macOS `CoucouSimulator.app`).

use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use coucou_core::{
    CoucouError,
    audio::{SAMPLE_RATE_HZ, decode_audio_pcm_v1, encode_audio_pcm_v1, extract_waveform_peaks, normalize_pcm_i16},
    ble::{
        BLE_CONFIRM_TIMEOUT_SECS, BleClientHandshake, BleCommand, BleHandshakeGate, BleResponse,
        BleSession, SasColor, WifiNetworkInfo,
    },
    crypto::{AckStatus, DeviceIdentity, DeviceKind},
    protocol::{AdminCommand, AdminResult, BoxSettings, ContactColor, InvitePayload, OtaUpdateStatus, PeerRole},
    storage::{CoucouStore, MessageDirection, MessageState, PeerStatus},
    transport::{CoucouNode, TransportMode},
};
use coucou_device::{
    drivers::ws2812_spi::{LedRingAnimator, NUM_LEDS},
    hal::{AudioHal, BleHal, ClockHal, LedPattern, LedRingHal, SettingsVoiceKind, SystemPrompt},
    sound_pack::prompt_pcm,
    state_machine::{BoxEvent, BoxState, CoucouBoxController},
};
use iroh::EndpointAddr;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::runtime::Runtime;
use uuid::Uuid;

uniffi::setup_scaffolding!();

// ---------------------------------------------------------------------------
// FFI Error & Value Types
// ---------------------------------------------------------------------------

#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum FfiError {
    #[error("{message}")]
    Crypto { message: String },
    #[error("{message}")]
    Protocol { message: String },
    #[error("{message}")]
    Unauthorized { message: String },
    #[error("{message}")]
    Forbidden { message: String },
    #[error("Trop d'essais — réessayez dans {retry_after_secs} s.")]
    RateLimited { retry_after_secs: u64 },
    #[error("{message}")]
    Storage { message: String },
    #[error("{message}")]
    Transport { message: String },
    #[error("{message}")]
    Internal { message: String },
}

impl From<CoucouError> for FfiError {
    fn from(err: CoucouError) -> Self {
        match err {
            CoucouError::Crypto(message) => Self::Crypto { message },
            CoucouError::Protocol(message) => Self::Protocol { message },
            CoucouError::Unauthorized(message) => Self::Unauthorized { message },
            CoucouError::Forbidden(message) => Self::Forbidden { message },
            CoucouError::RateLimited { retry_after_secs } => Self::RateLimited { retry_after_secs },
            CoucouError::Storage(message) => Self::Storage { message },
            CoucouError::Io(e) => Self::Storage { message: e.to_string() },
            CoucouError::Sqlite(e) => Self::Storage { message: e.to_string() },
            CoucouError::Transport(message) => Self::Transport { message },
            CoucouError::Ota(message) => Self::Protocol { message },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiPeerRole {
    Admin,
    Contact,
}

impl From<PeerRole> for FfiPeerRole {
    fn from(r: PeerRole) -> Self {
        match r {
            PeerRole::Admin => Self::Admin,
            PeerRole::Contact => Self::Contact,
        }
    }
}

impl From<FfiPeerRole> for PeerRole {
    fn from(r: FfiPeerRole) -> Self {
        match r {
            FfiPeerRole::Admin => Self::Admin,
            FfiPeerRole::Contact => Self::Contact,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiDeviceKind {
    Box,
    Phone,
}

impl From<DeviceKind> for FfiDeviceKind {
    fn from(k: DeviceKind) -> Self {
        match k {
            DeviceKind::Box => Self::Box,
            DeviceKind::Phone => Self::Phone,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiContactColor {
    Coquelicot,
    Mandarine,
    Tournesol,
    Prairie,
    Lagon,
    Ciel,
    Framboise,
    Neige,
}

impl From<ContactColor> for FfiContactColor {
    fn from(c: ContactColor) -> Self {
        match c {
            ContactColor::Coquelicot => Self::Coquelicot,
            ContactColor::Mandarine => Self::Mandarine,
            ContactColor::Tournesol => Self::Tournesol,
            ContactColor::Prairie => Self::Prairie,
            ContactColor::Lagon => Self::Lagon,
            ContactColor::Ciel => Self::Ciel,
            ContactColor::Framboise => Self::Framboise,
            ContactColor::Neige => Self::Neige,
        }
    }
}

impl From<FfiContactColor> for ContactColor {
    fn from(c: FfiContactColor) -> Self {
        match c {
            FfiContactColor::Coquelicot => Self::Coquelicot,
            FfiContactColor::Mandarine => Self::Mandarine,
            FfiContactColor::Tournesol => Self::Tournesol,
            FfiContactColor::Prairie => Self::Prairie,
            FfiContactColor::Lagon => Self::Lagon,
            FfiContactColor::Ciel => Self::Ciel,
            FfiContactColor::Framboise => Self::Framboise,
            FfiContactColor::Neige => Self::Neige,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiPeerSummary {
    pub node_id_hex: String,
    pub display_name: String,
    pub role: FfiPeerRole,
    pub device_kind: FfiDeviceKind,
    pub color: FfiContactColor,
    pub secondary_color: Option<FfiContactColor>,
    pub is_revoked: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiNfcCardSummary {
    pub card_uid: String,
    pub peer_node_id_hex: String,
    pub peer_name: String,
    pub color: FfiContactColor,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiMessageSummary {
    pub msg_id: String,
    pub peer_node_id_hex: String,
    pub is_incoming: bool,
    pub duration_ms: u32,
    pub waveform_peaks: Vec<u8>,
    pub state: String,
    pub created_at_utc: i64,
    pub played_at_utc: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiWifiNetwork {
    pub ssid: String,
    pub rssi_dbm: i8,
    pub secured: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSasColor {
    Red,
    Yellow,
    Green,
    Blue,
    Purple,
    Pink,
    White,
}

impl From<SasColor> for FfiSasColor {
    fn from(c: SasColor) -> Self {
        match c {
            SasColor::Red => Self::Red,
            SasColor::Yellow => Self::Yellow,
            SasColor::Green => Self::Green,
            SasColor::Blue => Self::Blue,
            SasColor::Purple => Self::Purple,
            SasColor::Pink => Self::Pink,
            SasColor::White => Self::White,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiBleHandshakeChallenge {
    pub left_color: FfiSasColor,
    pub right_color: FfiSasColor,
    pub colors_label: String,
    pub box_node_id_hex: String,
    pub box_name: String,
    pub has_existing_admin: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiBleConfirmStatus {
    Pending,
    Accepted,
    Rejected { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiLedVisualState {
    pub pattern_name: String,
    pub color: Option<FfiContactColor>,
    pub secondary_color: Option<FfiContactColor>,
    pub sas_left: Option<FfiSasColor>,
    pub sas_right: Option<FfiSasColor>,
    pub brightness_pct: u8,
    /// Exact 12 RGB LED pixels (`0x00RRGGBB`) rendered by Rust `ws2812_spi::LedRingAnimator`.
    pub pixels_rgb: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiAudioClip {
    pub sample_rate_hz: u32,
    pub pcm_i16: Vec<i16>,
    pub volume_pct: u8,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiPlaybackAudio {
    pub msg_id: String,
    pub speaker_name: String,
    pub sample_rate_hz: u32,
    pub pcm_i16: Vec<i16>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiBoxSnapshot {
    pub box_name: String,
    pub ble_name: String,
    pub node_id_hex: String,
    pub iroh_addr_json: String,
    pub ble_loopback_port: Option<u16>,
    pub sim_http_port: Option<u16>,
    pub state_label: String,
    pub led: FfiLedVisualState,
    pub wifi_online: bool,
    pub wifi_ssid: Option<String>,
    pub ble_advertising: bool,
    pub is_awaiting_ble_confirm: bool,
    pub is_nfc_pairing: bool,
    pub nfc_pairing_peer_name: Option<String>,
    pub amp_shutdown: bool,
    pub is_recording: bool,
    pub wait_for_reply_before_next: bool,
    pub unread_count: u32,
    pub outbox_count: u32,
    pub last_prompt: Option<String>,
    pub peers: Vec<FfiPeerSummary>,
    pub nfc_cards: Vec<FfiNfcCardSummary>,
    pub recent_logs: Vec<String>,
}

// ---------------------------------------------------------------------------
// Simulated Hardware HALs (used inside CoucouBoxSimulator on macOS)
// ---------------------------------------------------------------------------

struct SimLedRing {
    pattern: LedPattern,
    brightness_pct: u8,
    animator: LedRingAnimator,
    last_pixels: [[u8; 3]; NUM_LEDS],
}

impl Default for SimLedRing {
    fn default() -> Self {
        Self {
            pattern: LedPattern::Off,
            brightness_pct: 35,
            animator: LedRingAnimator::new(),
            last_pixels: [[0u8; 3]; NUM_LEDS],
        }
    }
}

impl LedRingHal for SimLedRing {
    fn show(&mut self, pattern: LedPattern, brightness_pct: u8) {
        self.pattern = pattern;
        self.brightness_pct = brightness_pct;
        self.last_pixels = self.animator.render_next(pattern);
    }
}

#[derive(Default)]
struct SimAudio {
    amp_shutdown: bool,
    recording: bool,
    pending_recorded_pcm: Vec<i16>,
    last_played_pcm: Option<Vec<i16>>,
    last_prompt: Option<SystemPrompt>,
    pending_clips: Vec<FfiAudioClip>,
}

impl AudioHal for SimAudio {
    fn set_amp_shutdown(&mut self, shutdown: bool) {
        self.amp_shutdown = shutdown;
    }

    fn start_recording(&mut self) {
        self.recording = true;
    }

    fn stop_recording(&mut self) -> Vec<i16> {
        self.recording = false;
        if self.pending_recorded_pcm.is_empty() {
            // Synthetic 1s gentle tone if microphone wasn't fed
            (0..2400)
                .map(|i| (((i as f64) * 0.08).sin() * 4_000.0) as i16)
                .collect()
        } else {
            std::mem::take(&mut self.pending_recorded_pcm)
        }
    }

    fn play_prompt(&mut self, prompt: SystemPrompt, volume_pct: u8) {
        self.last_prompt = Some(prompt);
        let pcm = prompt_pcm(prompt);
        if !pcm.is_empty() {
            self.pending_clips.push(FfiAudioClip {
                sample_rate_hz: SAMPLE_RATE_HZ,
                pcm_i16: pcm.to_vec(),
                volume_pct,
                label: format!("{prompt:?}"),
            });
        }
    }

    fn play_spoken_name(&mut self, _peer_node_id: &[u8; 32], volume_pct: u8) {
        let pcm = prompt_pcm(SystemPrompt::ChimeSpokenFallback);
        if !pcm.is_empty() {
            self.pending_clips.push(FfiAudioClip {
                sample_rate_hz: SAMPLE_RATE_HZ,
                pcm_i16: pcm.to_vec(),
                volume_pct,
                label: "ChimeSpokenFallback".into(),
            });
        }
    }

    fn play_voice_pcm(&mut self, pcm: &[i16], volume_pct: u8) {
        self.last_played_pcm = Some(pcm.to_vec());
        if !pcm.is_empty() {
            self.pending_clips.push(FfiAudioClip {
                sample_rate_hz: SAMPLE_RATE_HZ,
                pcm_i16: pcm.to_vec(),
                volume_pct,
                label: "VoicePCM".into(),
            });
        }
    }

    fn stop_playback(&mut self) {
        self.pending_clips.clear();
    }
}

#[derive(Default)]
struct SimBle {
    advertising: bool,
}

impl BleHal for SimBle {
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

struct SimClock {
    monotonic_ms: u64,
    local_minutes: u16,
}

impl SimClock {
    fn new() -> Self {
        Self {
            monotonic_ms: 1_000,
            local_minutes: 14 * 60, // 14:00 daytime by default
        }
    }
}

impl ClockHal for SimClock {
    fn now_ms(&self) -> u64 {
        self.monotonic_ms
    }

    fn now_utc_secs(&self) -> i64 {
        now_unix_secs()
    }

    fn local_minutes_since_midnight(&self) -> u16 {
        self.local_minutes
    }
}

type SimController = CoucouBoxController<SimLedRing, SimAudio, SimBle, SimClock>;

#[derive(Debug, Clone, PartialEq, Eq)]
enum SimBleConfirmState {
    None,
    Pending { expires_at_utc: i64 },
    Accepted,
    Rejected { reason: String },
}

struct SimBoxInner {
    data_dir: String,
    hardware_serial: String,
    identity: DeviceIdentity,
    ble_name: String,
    controller: SimController,
    ble_gate: BleHandshakeGate,
    ble_session: Option<BleSession>,
    ble_confirm_state: SimBleConfirmState,
    ble_loopback_port: Option<u16>,
    sim_http_port: Option<u16>,
    last_box_recorded_pcm: Option<Vec<i16>>,
    wifi_online: bool,
    wifi_ssid: Option<String>,
    logs: Vec<String>,
}

impl SimBoxInner {
    fn push_log(&mut self, msg: impl Into<String>) {
        self.logs.insert(0, msg.into());
        self.logs.truncate(60);
    }
}

// ---------------------------------------------------------------------------
// Object 1: CoucouBoxSimulator (macOS Teko 215P.5 hardware shell backend)
// ---------------------------------------------------------------------------

#[derive(uniffi::Object)]
pub struct CoucouBoxSimulator {
    rt: Runtime,
    node: CoucouNode,
    inner: Arc<Mutex<SimBoxInner>>,
}

#[uniffi::export]
impl CoucouBoxSimulator {
    /// Boots a real simulated Coucou box backed by SQLite WAL, real `iroh` P2P,
    /// real Rust state machine (`coucou-device`), and real encrypted BLE GATT.
    #[uniffi::constructor]
    pub fn new(
        data_dir: String,
        hardware_serial: String,
        box_name: String,
        local_only: bool,
    ) -> Result<Arc<Self>, FfiError> {
        let rt = Runtime::new().map_err(|e| FfiError::Internal {
            message: format!("tokio runtime init: {e}"),
        })?;

        let (ctrl_store, identity) = CoucouStore::open(&data_dir, &hardware_serial, None)?;
        let mut settings = ctrl_store.get_settings()?;
        if !box_name.trim().is_empty() && settings.box_name == BoxSettings::default().box_name {
            settings.box_name = box_name.clone();
            ctrl_store.save_settings(&settings)?;
        }

        let (net_store, _) = CoucouStore::open(&data_dir, &hardware_serial, Some(identity.clone()))?;
        let mode = if local_only {
            TransportMode::LocalTest
        } else {
            TransportMode::Internet
        };
        let node = rt.block_on(CoucouNode::start(
            mode,
            identity.clone(),
            settings.box_name.clone(),
            DeviceKind::Box,
            Arc::new(Mutex::new(net_store)),
        ))?;

        let short_id = &identity.node_id_hex()[..4].to_ascii_uppercase();
        let ble_name = format!("Coucou-{short_id}");
        let ble_gate = BleHandshakeGate::new(&identity);

        let controller = CoucouBoxController::new(
            identity.clone(),
            ctrl_store,
            SimLedRing::default(),
            SimAudio::default(),
            SimBle::default(),
            SimClock::new(),
        )?;

        let mut inner = SimBoxInner {
            data_dir,
            hardware_serial,
            identity,
            ble_name,
            controller,
            ble_gate,
            ble_session: None,
            ble_confirm_state: SimBleConfirmState::None,
            ble_loopback_port: None,
            sim_http_port: None,
            last_box_recorded_pcm: None,
            wifi_online: true,
            wifi_ssid: None,
            logs: Vec::new(),
        };
        inner.push_log(format!(
            "Boîte démarrée ({}) — NodeId {}…",
            settings.box_name,
            &inner.identity.node_id_hex()[..8]
        ));

        Ok(Arc::new(Self {
            rt,
            node,
            inner: Arc::new(Mutex::new(inner)),
        }))
    }

    pub fn snapshot(&self) -> Result<FfiBoxSnapshot, FfiError> {
        let guard = lock_inner(&self.inner)?;
        let st = guard.controller.store();
        let settings = st.get_settings()?;
        let peers = st
            .list_active_peers()?
            .into_iter()
            .map(|p| FfiPeerSummary {
                node_id_hex: hex::encode(p.node_id),
                display_name: p.display_name,
                role: p.role.into(),
                device_kind: p.device_kind.into(),
                color: p.color.into(),
                secondary_color: p.secondary_color.map(Into::into),
                is_revoked: p.status != PeerStatus::Active,
            })
            .collect::<Vec<_>>();

        let cards = st
            .list_nfc_cards()?
            .into_iter()
            .filter_map(|(uid, pid)| {
                let p = st.get_peer(&pid).ok()??;
                Some(FfiNfcCardSummary {
                    card_uid: uid,
                    peer_node_id_hex: hex::encode(pid),
                    peer_name: p.display_name,
                    color: p.color.into(),
                })
            })
            .collect();

        let iroh_addr_json = serde_json::to_string(&self.node.addr()).unwrap_or_default();
        let (pattern_name, led_color, led_secondary, sas_left, sas_right) =
            led_pattern_meta(guard.controller.leds().pattern);
        let is_awaiting_ble_confirm =
            matches!(guard.controller.state(), BoxState::BleAwaitingConfirm { .. });
        let (is_nfc_pairing, nfc_pairing_peer_name) = match guard.controller.state() {
            BoxState::NfcPairingMode { peer_node_id, .. } => {
                let name = st
                    .get_peer(peer_node_id)
                    .ok()
                    .flatten()
                    .map(|p| p.display_name);
                (true, name)
            }
            _ => (false, None),
        };

        let pixels_rgb = guard
            .controller
            .leds()
            .last_pixels
            .iter()
            .map(|&[r, g, b]| (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b))
            .collect();

        Ok(FfiBoxSnapshot {
            box_name: settings.box_name,
            ble_name: guard.ble_name.clone(),
            node_id_hex: guard.identity.node_id_hex(),
            iroh_addr_json,
            ble_loopback_port: guard.ble_loopback_port,
            sim_http_port: guard.sim_http_port,
            state_label: state_label(guard.controller.state()),
            led: FfiLedVisualState {
                pattern_name,
                color: led_color.map(Into::into),
                secondary_color: led_secondary.map(Into::into),
                sas_left: sas_left.map(Into::into),
                sas_right: sas_right.map(Into::into),
                brightness_pct: guard.controller.leds().brightness_pct,
                pixels_rgb,
            },
            wifi_online: guard.wifi_online,
            wifi_ssid: guard.wifi_ssid.clone(),
            ble_advertising: guard.controller.ble().is_advertising(),
            is_awaiting_ble_confirm,
            is_nfc_pairing,
            nfc_pairing_peer_name,
            amp_shutdown: guard.controller.audio().amp_shutdown,
            is_recording: guard.controller.audio().recording,
            wait_for_reply_before_next: settings.wait_for_reply_before_next,
            unread_count: st.list_unread_inbox(None)?.len() as u32,
            outbox_count: st.pending_outbox_count()?,
            last_prompt: guard
                .controller
                .audio()
                .last_prompt
                .map(|p| format!("{p:?}")),
            peers,
            nfc_cards: cards,
            recent_logs: guard.logs.clone(),
        })
    }

    /// Drains queued Nintendo DS jingles, French voice prompts, and voice playback clips
    /// generated by the simulated box so `CoucouSimulator.app` plays the exact real audio.
    pub fn drain_pending_audio(&self) -> Result<Vec<FfiAudioClip>, FfiError> {
        let mut guard = lock_inner(&self.inner)?;
        let clips = std::mem::take(&mut guard.controller.audio_mut().pending_clips);
        Ok(clips)
    }

    /// Toggles the `wait_for_reply_before_next` rule directly from the macOS Simulator UI.
    pub fn set_wait_for_reply_before_next(&self, enabled: bool) -> Result<(), FfiError> {
        let mut guard = lock_inner(&self.inner)?;
        let mut s = guard.controller.store().get_settings()?;
        s.wait_for_reply_before_next = enabled;
        guard.controller.store().save_settings(&s)?;
        guard.controller.invalidate_settings_cache();
        guard.push_log(format!(
            "Option « 1 message avant réponse » : {}",
            if enabled { "activée" } else { "désactivée" }
        ));
        Ok(())
    }

    pub fn place_nfc_card(&self, uid: String) -> Result<(), FfiError> {
        let mut guard = lock_inner(&self.inner)?;
        guard.push_log(format!("Carte NFC posée [{uid}]"));
        let actions = guard
            .controller
            .handle(BoxEvent::NfcCardPresent { uid })?;
        for a in actions {
            guard.push_log(format!("Action: {a:?}"));
        }
        Ok(())
    }

    pub fn remove_nfc_card(&self) -> Result<(), FfiError> {
        let mut guard = lock_inner(&self.inner)?;
        guard.push_log("Carte NFC retirée (grâce 20 s)");
        guard.controller.handle(BoxEvent::NfcCardRemoved)?;
        Ok(())
    }

    pub fn press_red(&self) -> Result<(), FfiError> {
        let mut guard = lock_inner(&self.inner)?;
        let actions = guard.controller.handle(BoxEvent::RedPressed)?;
        for a in actions {
            if matches!(a, coucou_device::state_machine::BoxAction::BlePairingRejected) {
                guard.ble_confirm_state = SimBleConfirmState::Rejected {
                    reason: "Appairage refusé via bouton Rouge.".into(),
                };
                guard.ble_gate.record_failure(now_unix_secs());
                guard.push_log("BLE: Appairage refusé sur la boîte (bouton Rouge)");
                return Ok(());
            }
        }
        if guard.controller.audio().recording {
            guard.push_log("Parler maintenu — ampli SD coupé (anti-larsen) + micro ouvert");
        } else {
            guard.push_log("Parler appuyé sans carte : « Pose une carte pour parler ! »");
        }
        Ok(())
    }

    /// Releases the Red button, feeding captured MacBook PCM samples and holding duration.
    pub fn release_red(&self, recorded_pcm_i16: Vec<i16>, held_ms: u64) -> Result<bool, FfiError> {
        let mut guard = lock_inner(&self.inner)?;
        guard.controller.clock_mut().monotonic_ms += held_ms;
        // Inject captured PCM before stopping recording.
        if !recorded_pcm_i16.is_empty() {
            // Safe access via state machine audio buffer
            set_recorded_pcm(&mut guard, recorded_pcm_i16);
        }
        let actions = guard.controller.handle(BoxEvent::RedReleased)?;
        let enqueued = !actions.is_empty();
        if enqueued {
            guard.push_log(format!(
                "Vocal normalisé + scellé E2EE dans outbox ({held_ms} ms)"
            ));
        } else {
            guard.push_log(format!(
                "Appui trop court ignoré ({held_ms} ms < 800 ms)"
            ));
        }
        Ok(enqueued)
    }

    pub fn press_green(&self) -> Result<Option<FfiPlaybackAudio>, FfiError> {
        let mut guard = lock_inner(&self.inner)?;
        let actions = guard.controller.handle(BoxEvent::GreenPressed)?;
        guard.controller.handle(BoxEvent::GreenReleased)?;

        for action in actions {
            match action {
                coucou_device::state_machine::BoxAction::BlePairingConfirmed => {
                    guard.ble_confirm_state = SimBleConfirmState::Accepted;
                    guard.ble_gate.reset_failures();
                    if let Some(sess) = guard.ble_session.as_mut() {
                        sess.mark_confirmed();
                    }
                    guard.push_log("BLE: Bouton Vert pressé — duo de couleurs confirmé !");
                    return Ok(None);
                }
                coucou_device::state_machine::BoxAction::MessagePlayed { msg_id, sender_id } => {
                    let speaker_name = guard
                        .controller
                        .store()
                        .get_peer(&sender_id)?
                        .map(|p| p.display_name)
                        .unwrap_or_else(|| "Contact".into());
                    let raw = guard.controller.store().read_inbox_audio(msg_id)?;
                    let pcm_i16 = decode_audio_pcm_v1(&raw).unwrap_or_default();
                    guard.push_log(format!(
                        "Écouter : lecture du vocal de {speaker_name} (réponse rapide 15 s ouverte)"
                    ));
                    return Ok(Some(FfiPlaybackAudio {
                        msg_id: msg_id.to_string(),
                        speaker_name,
                        sample_rate_hz: SAMPLE_RATE_HZ,
                        pcm_i16,
                    }));
                }
                _ => {}
            }
        }
        guard.push_log("Écouter : aucun message à lire");
        Ok(None)
    }

    pub fn tick(&self, advance_ms: u64) -> Result<(), FfiError> {
        let mut guard = lock_inner(&self.inner)?;
        guard.controller.clock_mut().monotonic_ms += advance_ms;
        guard.controller.handle(BoxEvent::Tick)?;
        Ok(())
    }

    pub fn set_wifi_online(&self, online: bool) -> Result<(), FfiError> {
        let mut guard = lock_inner(&self.inner)?;
        guard.wifi_online = online;
        guard.controller.handle(BoxEvent::WifiStatusChanged { online })?;
        guard.push_log(if online {
            "Wi-Fi rétabli"
        } else {
            "Wi-Fi coupé (simulation panne)"
        });
        Ok(())
    }

    pub fn trigger_ble_setup(&self) -> Result<(), FfiError> {
        let mut guard = lock_inner(&self.inner)?;
        guard.controller.handle(BoxEvent::RedPressed)?;
        guard.controller.handle(BoxEvent::GreenPressed)?;
        guard.controller.clock_mut().monotonic_ms += 5_100;
        guard.controller.handle(BoxEvent::Tick)?;
        guard.controller.handle(BoxEvent::RedReleased)?;
        guard.controller.handle(BoxEvent::GreenReleased)?;
        guard.push_log("Geste Rouge+Vert 5 s — mode BLE activé (timeout 180 s)");
        Ok(())
    }

    /// Simulates an abrupt power unplug by dropping in-memory state and reopening SQLite WAL.
    pub fn simulate_power_cut(&self) -> Result<(), FfiError> {
        let mut guard = lock_inner(&self.inner)?;
        let (store, identity) =
            CoucouStore::open(&guard.data_dir, &guard.hardware_serial, None)?;
        guard.controller = CoucouBoxController::new(
            identity,
            store,
            SimLedRing::default(),
            SimAudio::default(),
            SimBle::default(),
            SimClock::new(),
        )?;
        guard.push_log("⚡ Coupure de courant brutale simulée — reprise SQLite WAL OK");
        Ok(())
    }

    pub fn create_invite_uri(&self, role: FfiPeerRole) -> Result<String, FfiError> {
        let mut guard = lock_inner(&self.inner)?;
        let settings = guard.controller.store().get_settings()?;
        let card = guard
            .identity
            .signed_card(settings.box_name, DeviceKind::Box);
        let invite = InvitePayload::generate(card, role.into(), now_unix_secs());
        guard.controller.store().register_invite(&invite)?;
        let uri = invite.to_uri()?;
        guard.push_log(format!("Invitation unique générée ({role:?})"));
        Ok(uri)
    }

    pub fn assign_nfc_card(&self, uid: String, peer_node_id_hex: String) -> Result<(), FfiError> {
        let peer_id = parse_node_id_hex(&peer_node_id_hex)?;
        let mut guard = lock_inner(&self.inner)?;
        guard
            .controller
            .store()
            .assign_nfc_card(&uid, &peer_id, now_unix_secs())?;
        guard.push_log(format!("Carte NFC [{uid}] associée à {}…", &peer_node_id_hex[..8]));
        Ok(())
    }

    /// Puts the simulated box into `NfcPairingMode` for a given peer (30 s window).
    pub fn start_nfc_pairing_for_peer(
        &self,
        peer_node_id_hex: String,
        color: FfiContactColor,
    ) -> Result<(), FfiError> {
        let peer_id = parse_node_id_hex(&peer_node_id_hex)?;
        let mut guard = lock_inner(&self.inner)?;
        guard.controller.handle(BoxEvent::AdminStartNfcPairing {
            peer_node_id: peer_id,
            color: color.into(),
            secondary_color: None,
        })?;
        guard.push_log("Mode appairage carte NFC activé — posez une carte vierge !");
        Ok(())
    }

    /// Simulates placing a fresh blank NTAG215 card on the PN532 reader while in `NfcPairingMode`.
    /// Returns the newly assigned 7-byte hex UID.
    pub fn tap_blank_nfc_card(&self) -> Result<String, FfiError> {
        let uid_suffix = Uuid::now_v7().simple().to_string();
        let uid = format!("04{}", uid_suffix[..12].to_ascii_uppercase());
        let mut guard = lock_inner(&self.inner)?;
        guard.push_log(format!("Carte vierge NTAG215 posée [{uid}]"));
        let actions = guard
            .controller
            .handle(BoxEvent::NfcCardPresent { uid: uid.clone() })?;
        for a in actions {
            guard.push_log(format!("Carte associée : {a:?}"));
        }
        Ok(uid)
    }

    /// Starts a localhost-only JSON/HTTP simulator bridge (strictly for macOS Simulator <-> iOS Simulator
    /// live testing while `CoucouIOS` runs in `#if DEBUG && targetEnvironment(simulator)`).
    pub fn start_sim_http_bridge(&self, preferred_port: u16) -> Result<u16, FfiError> {
        let listener = self
            .rt
            .block_on(async {
                match TcpListener::bind(("127.0.0.1", preferred_port)).await {
                    Ok(l) => Ok(l),
                    Err(_) => TcpListener::bind(("127.0.0.1", 0)).await,
                }
            })
            .map_err(|e| FfiError::Transport {
                message: format!("sim bridge bind failed: {e}"),
            })?;
        let bound_port = listener
            .local_addr()
            .map_err(|e| FfiError::Transport {
                message: e.to_string(),
            })?
            .port();

        {
            let mut guard = lock_inner(&self.inner)?;
            guard.sim_http_port = Some(bound_port);
            guard.push_log(format!(
                "Pont live iOS Simulator actif sur http://127.0.0.1:{bound_port}"
            ));
        }

        let inner_ref = Arc::clone(&self.inner);
        self.rt.spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let state_ref = Arc::clone(&inner_ref);
                tokio::spawn(async move {
                    let _ = handle_sim_http_conn(&mut stream, &state_ref).await;
                });
            }
        });

        Ok(bound_port)
    }

    pub fn flush_outbox_to(
        &self,
        peer_iroh_addr_json: String,
        peer_node_id_hex: String,
    ) -> Result<u32, FfiError> {
        let addr: EndpointAddr = serde_json::from_str(&peer_iroh_addr_json).map_err(|e| {
            FfiError::Protocol {
                message: format!("invalid iroh addr json: {e}"),
            }
        })?;
        let peer_id = parse_node_id_hex(&peer_node_id_hex)?;
        let delivered = self
            .rt
            .block_on(self.node.flush_outbox(&addr, &peer_id, now_unix_secs()))?;
        if delivered > 0 {
            let mut guard = lock_inner(&self.inner)?;
            guard.push_log(format!("{delivered} message(s) outbox livrés via iroh"));
        }
        Ok(delivered as u32)
    }

    /// Starts a localhost TCP loopback server speaking the exact encrypted BLE GATT protocol,
    /// enabling `CoucouIOS` on Xcode iOS Simulator to execute 100% real QR/BLE/Wi-Fi onboarding.
    pub fn start_ble_loopback_server(&self, port: u16) -> Result<u16, FfiError> {
        let listener = self
            .rt
            .block_on(TcpListener::bind(("127.0.0.1", port)))
            .map_err(|e| FfiError::Transport {
                message: format!("ble loopback bind failed: {e}"),
            })?;
        let bound_port = listener
            .local_addr()
            .map_err(|e| FfiError::Transport {
                message: e.to_string(),
            })?
            .port();

        {
            let mut guard = lock_inner(&self.inner)?;
            guard.ble_loopback_port = Some(bound_port);
            guard.push_log(format!(
                "Pont BLE Simulator écoute sur 127.0.0.1:{bound_port}"
            ));
        }

        let inner_ref = Arc::clone(&self.inner);
        self.rt.spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let state_ref = Arc::clone(&inner_ref);
                tokio::spawn(async move {
                    let mut handshake_done = false;
                    loop {
                        let mut len_buf = [0u8; 2];
                        if stream.read_exact(&mut len_buf).await.is_err() {
                            break;
                        }
                        let len = u16::from_be_bytes(len_buf) as usize;
                        if len == 0 || len > 4096 {
                            break;
                        }
                        let mut payload = vec![0u8; len];
                        if stream.read_exact(&mut payload).await.is_err() {
                            break;
                        }

                        let reply = if !handshake_done {
                            match handle_ble_hello_internal(&state_ref, &payload) {
                                Ok(reply_bytes) => {
                                    handshake_done = true;
                                    reply_bytes
                                }
                                Err(e) => BleHandshakeGate::encode_error_reply(&e),
                            }
                        } else {
                            match handle_ble_cmd_internal(&state_ref, &payload) {
                                Ok(resp) => resp,
                                Err(_) => break,
                            }
                        };

                        let rlen = (reply.len() as u16).to_be_bytes();
                        if stream.write_all(&rlen).await.is_err()
                            || stream.write_all(&reply).await.is_err()
                        {
                            break;
                        }
                    }
                });
            }
        });

        Ok(bound_port)
    }
}

fn set_recorded_pcm(guard: &mut SimBoxInner, pcm: Vec<i16>) {
    guard.last_box_recorded_pcm = Some(pcm.clone());
    guard.controller.audio_mut().pending_recorded_pcm = pcm;
}

// ---------------------------------------------------------------------------
// Localhost Simulator HTTP/JSON Bridge (macOS CoucouSimulator <-> iOS Simulator)
// Strictly simulator-only; never compiled into Raspberry Pi `coucou-device`.
// ---------------------------------------------------------------------------

async fn handle_sim_http_conn(
    stream: &mut tokio::net::TcpStream,
    inner: &Arc<Mutex<SimBoxInner>>,
) -> Result<(), FfiError> {
    let mut buf = vec![0u8; 32 * 1024];
    let mut total = 0usize;
    let header_end;
    loop {
        if total >= buf.len() {
            return Ok(());
        }
        let n = stream.read(&mut buf[total..]).await.unwrap_or(0);
        if n == 0 {
            return Ok(());
        }
        total += n;
        if let Some(pos) = buf[..total].windows(4).position(|w| w == b"\r\n\r\n") {
            header_end = pos + 4;
            break;
        }
    }

    let header_str = String::from_utf8_lossy(&buf[..header_end]);
    let mut lines = header_str.lines();
    let req_line = lines.next().unwrap_or("");
    let mut parts = req_line.split_whitespace();
    let method = parts.next().unwrap_or("GET");
    let path = parts.next().unwrap_or("/");

    let mut content_len = 0usize;
    for line in lines {
        if let Some((k, v)) = line.split_once(':')
            && k.eq_ignore_ascii_case("content-length")
        {
            content_len = v.trim().parse().unwrap_or(0);
        }
    }

    let max_body = 4 * 1024 * 1024; // up to 4 MiB for 60s uncompressed Simulator PCM bridge
    if content_len > max_body {
        write_http_json(stream, 413, r#"{"error":"payload too large"}"#).await;
        return Ok(());
    }

    let mut body = buf[header_end..total].to_vec();
    while body.len() < content_len {
        let mut chunk = vec![0u8; (content_len - body.len()).min(8192)];
        let n = stream.read(&mut chunk).await.unwrap_or(0);
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(content_len);

    let (status, json) = dispatch_sim_http(method, path, &body, inner);
    write_http_json(stream, status, &json).await;
    Ok(())
}

async fn write_http_json(stream: &mut tokio::net::TcpStream, status: u16, json: &str) {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        _ => "Error",
    };
    let resp = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json}",
        json.len()
    );
    let _ = stream.write_all(resp.as_bytes()).await;
}

fn dispatch_sim_http(
    method: &str,
    path: &str,
    body: &[u8],
    inner: &Arc<Mutex<SimBoxInner>>,
) -> (u16, String) {
    use base64::Engine as _;

    match (method, path) {
        ("GET", "/sim/status") => {
            let Ok(guard) = lock_inner(inner) else {
                return (500, r#"{"error":"lock"}"#.into());
            };
            let st = guard.controller.store();
            let settings = st.get_settings().unwrap_or_default();
            let peers = st.list_active_peers().unwrap_or_default();
            let cards = st.list_nfc_cards().unwrap_or_default();
            let peer_json: Vec<serde_json::Value> = peers
                .iter()
                .map(|p| {
                    let card_uid = cards
                        .iter()
                        .find(|(_, pid)| *pid == p.node_id)
                        .map(|(uid, _)| uid.clone());
                    serde_json::json!({
                        "node_id_hex": hex::encode(p.node_id),
                        "display_name": p.display_name,
                        "role": format!("{:?}", p.role),
                        "color": p.color.id(),
                        "card_uid": card_uid,
                    })
                })
                .collect();
            let is_pairing = matches!(guard.controller.state(), BoxState::NfcPairingMode { .. });
            let out = serde_json::json!({
                "box_name": settings.box_name,
                "ble_name": guard.ble_name,
                "box_node_id_hex": guard.identity.node_id_hex(),
                "wifi_online": guard.wifi_online,
                "wifi_ssid": guard.wifi_ssid,
                "ble_advertising": guard.controller.ble().is_advertising(),
                "is_nfc_pairing": is_pairing,
                "peers": peer_json,
            });
            (200, out.to_string())
        }
        ("POST", "/sim/enroll") => {
            #[derive(serde::Deserialize)]
            struct EnrollReq {
                admin_name: String,
                wifi_ssid: String,
                wifi_pass: String,
                box_name: String,
            }
            let Ok(req) = serde_json::from_slice::<EnrollReq>(body) else {
                return (400, r#"{"error":"Requête invalide"}"#.into());
            };
            let Ok(mut guard) = lock_inner(inner) else {
                return (500, r#"{"error":"lock"}"#.into());
            };
            if !guard.controller.ble().is_advertising() {
                guard.push_log("BLE Simulator: rejeté — maintenez Rouge+Vert 5 s d'abord");
                return (
                    401,
                    r#"{"error":"Activez d'abord le mode réglage sur la boîte (Rouge+Vert 5 s)."}"#
                        .into(),
                );
            }
            if req.wifi_pass.len() < 8 {
                guard.push_log("BLE Simulator: mot de passe Wi-Fi trop court (< 8 car.)");
                return (
                    400,
                    r#"{"error":"Mot de passe Wi-Fi incorrect (8 caractères minimum)."}"#.into(),
                );
            }

            let phone_id = DeviceIdentity::generate();
            let phone_card = phone_id.signed_card(&req.admin_name, DeviceKind::Phone);
            let now = now_unix_secs();

            let mut settings = guard.controller.store().get_settings().unwrap_or_default();
            if !req.box_name.trim().is_empty() {
                settings.box_name = req.box_name.clone();
                let _ = guard.controller.store().save_settings(&settings);
            }
            if let Err(e) = guard.controller.store().upsert_peer(
                &phone_card,
                PeerRole::Admin,
                ContactColor::Prairie,
                now,
            ) {
                return (500, serde_json::json!({ "error": e.to_string() }).to_string());
            }
            guard.wifi_ssid = Some(req.wifi_ssid.clone());
            guard.wifi_online = true;
            let _ = guard
                .controller
                .handle(BoxEvent::WifiStatusChanged { online: true });
            guard.controller.finish_ble_onboarding();
            guard.push_log(format!(
                "iPhone Simulator « {} » appairé en Admin (Wi-Fi {}) !",
                req.admin_name, req.wifi_ssid
            ));

            let resp = serde_json::json!({
                "box_node_id_hex": guard.identity.node_id_hex(),
                "peer_node_id_hex": phone_id.node_id_hex(),
                "box_name": settings.box_name,
            });
            (200, resp.to_string())
        }
        ("POST", "/sim/preview-led") => {
            #[derive(serde::Deserialize)]
            struct LedReq {
                color: String,
                #[serde(default)]
                secondary_color: Option<String>,
            }
            let Ok(req) = serde_json::from_slice::<LedReq>(body) else {
                return (400, r#"{"error":"invalid color"}"#.into());
            };
            let color = ContactColor::from_id(&req.color).unwrap_or(ContactColor::Ciel);
            let secondary_color = req
                .secondary_color
                .as_deref()
                .and_then(ContactColor::from_id);
            if let Ok(mut guard) = lock_inner(inner) {
                let _ = guard.controller.handle(BoxEvent::AdminPreviewColor {
                    color,
                    secondary_color,
                });
                guard.push_log(format!(
                    "Aperçu anneau LED 4 s avec fondu progressif : {}",
                    color.id()
                ));
            }
            (200, r#"{"ok":true}"#.into())
        }
        ("POST", "/sim/start-nfc-pairing") => {
            #[derive(serde::Deserialize)]
            struct PairReq {
                peer_node_id_hex: String,
                color: String,
                #[serde(default)]
                secondary_color: Option<String>,
            }
            let Ok(req) = serde_json::from_slice::<PairReq>(body) else {
                return (400, r#"{"error":"invalid pairing request"}"#.into());
            };
            let Ok(peer_id) = parse_node_id_hex(&req.peer_node_id_hex) else {
                return (400, r#"{"error":"invalid peer_node_id_hex"}"#.into());
            };
            let color = ContactColor::from_id(&req.color).unwrap_or(ContactColor::Ciel);
            let secondary_color = req
                .secondary_color
                .as_deref()
                .and_then(ContactColor::from_id);
            let Ok(mut guard) = lock_inner(inner) else {
                return (500, r#"{"error":"lock"}"#.into());
            };
            let _ = guard.controller.store().update_peer_color(&peer_id, color);
            let _ = guard.controller.handle(BoxEvent::AdminStartNfcPairing {
                peer_node_id: peer_id,
                color,
                secondary_color,
            });
            guard.push_log(format!(
                "Appairage carte NFC demandé par l'iPhone ({}) — cliquez « Poser une carte vierge » !",
                color.id()
            ));
            (200, r#"{"ok":true}"#.into())
        }
        ("POST", "/sim/send-voice") => {
            #[derive(serde::Deserialize)]
            struct VoiceReq {
                peer_node_id_hex: String,
                duration_ms: u32,
                #[serde(default)]
                pcm_i16_b64: Option<String>,
            }
            let Ok(req) = serde_json::from_slice::<VoiceReq>(body) else {
                return (400, r#"{"error":"invalid voice request"}"#.into());
            };
            let Ok(peer_id) = parse_node_id_hex(&req.peer_node_id_hex) else {
                return (400, r#"{"error":"invalid peer"}"#.into());
            };
            let Ok(mut guard) = lock_inner(inner) else {
                return (500, r#"{"error":"lock"}"#.into());
            };
            let Some(peer) = guard.controller.store().get_peer(&peer_id).ok().flatten() else {
                return (401, r#"{"error":"peer not authorized"}"#.into());
            };

            let mut pcm: Vec<i16> = if let Some(b64) = req.pcm_i16_b64
                && let Ok(raw_bytes) = base64::engine::general_purpose::STANDARD.decode(&b64)
                && raw_bytes.len() >= 2
            {
                let (chunks, _) = raw_bytes.as_chunks::<2>();
                chunks.iter().map(|c| i16::from_le_bytes(*c)).collect()
            } else {
                // Fallback pleasant chime if caller did not capture mic PCM
                let sample_count = ((req.duration_ms.clamp(800, 10_000) as usize) * 24).min(96_000);
                (0..sample_count)
                    .map(|i| {
                        let t = (i as f64) / 24_000.0;
                        let freq = if t < 0.35 { 523.25 } else { 659.25 };
                        let env = (t * 10.0).min(1.0);
                        ((2.0 * std::f64::consts::PI * freq * t).sin() * 12_000.0 * env) as i16
                    })
                    .collect()
            };

            normalize_pcm_i16(&mut pcm);
            let peaks = extract_waveform_peaks(&pcm, 28);
            let encoded = encode_audio_pcm_v1(&pcm);
            let msg_id = Uuid::now_v7();
            if let Err(e) = guard.controller.store().store_inbox_message(
                msg_id,
                &peer_id,
                req.duration_ms,
                &peaks,
                &encoded,
                now_unix_secs(),
            ) {
                return (500, serde_json::json!({ "error": e.to_string() }).to_string());
            }
            let _ = guard.controller.handle(BoxEvent::IncomingVoiceArrived {
                sender_id: peer_id,
                color: peer.color,
            });
            guard.push_log(format!(
                "Nouveau vocal reçu de {} ({} s, {} éch. PCM)",
                peer.display_name,
                req.duration_ms / 1000,
                pcm.len()
            ));
            (200, serde_json::json!({ "msg_id": msg_id.to_string() }).to_string())
        }
        ("POST", "/sim/pull-outbox") => {
            #[derive(serde::Deserialize)]
            struct PullReq {
                peer_node_id_hex: String,
            }
            let Ok(req) = serde_json::from_slice::<PullReq>(body) else {
                return (400, r#"{"error":"invalid pull request"}"#.into());
            };
            let Ok(peer_id) = parse_node_id_hex(&req.peer_node_id_hex) else {
                return (400, r#"{"error":"invalid peer"}"#.into());
            };
            let Ok(mut guard) = lock_inner(inner) else {
                return (500, r#"{"error":"lock"}"#.into());
            };
            let pending = guard
                .controller
                .store()
                .pending_outbox_for_peer(&peer_id)
                .unwrap_or_default();
            let mut items = Vec::new();
            let now = now_unix_secs();
            for env in pending {
                // Note: in Simulator HTTP bridge, the iPhone does not hold a Rust X25519 key yet,
                // so we return the companion-recorded preview PCM stored alongside the box event if available.
                let pcm_b64 = guard
                    .last_box_recorded_pcm
                    .as_ref()
                    .map(|samples| {
                        let mut raw = Vec::with_capacity(samples.len() * 2);
                        for &s in samples {
                            raw.extend_from_slice(&s.to_le_bytes());
                        }
                        base64::engine::general_purpose::STANDARD.encode(raw)
                    });
                items.push(serde_json::json!({
                    "msg_id": env.msg_id.to_string(),
                    "duration_ms": env.duration_ms,
                    "created_at_utc": env.created_at_utc,
                    "pcm_i16_b64": pcm_b64,
                }));
                let _ = guard.controller.store().apply_delivery_ack(
                    env.msg_id,
                    &env.recipient_id,
                    AckStatus::Received,
                    now,
                );
            }
            if !items.is_empty() {
                guard.push_log(format!(
                    "{} vocal(aux) tiré(s) par l'iPhone Simulator (outbox purgée)",
                    items.len()
                ));
            }
            (200, serde_json::json!({ "messages": items }).to_string())
        }
        ("POST", "/sim/settings") => {
            #[derive(serde::Deserialize)]
            struct SettingsReq {
                max_volume_pct: u8,
                quiet_start_min: u16,
                quiet_end_min: u16,
                #[serde(default)]
                wait_for_reply_before_next: Option<bool>,
            }
            let Ok(req) = serde_json::from_slice::<SettingsReq>(body) else {
                return (400, r#"{"error":"invalid settings"}"#.into());
            };
            if let Ok(mut guard) = lock_inner(inner) {
                let mut s = guard.controller.store().get_settings().unwrap_or_default();
                s.max_volume_pct = req.max_volume_pct;
                s.quiet_start_min = req.quiet_start_min;
                s.quiet_end_min = req.quiet_end_min;
                if let Some(wait) = req.wait_for_reply_before_next {
                    s.wait_for_reply_before_next = wait;
                }
                let _ = guard.controller.store().save_settings(&s);
                guard.controller.invalidate_settings_cache();
                guard.push_log(format!(
                    "Réglages boîte mis à jour : volume max {} %, heures calmes {:02}:{:02}–{:02}:{:02}, 1 msg avant réponse={}",
                    s.max_volume_pct,
                    s.quiet_start_min / 60,
                    s.quiet_start_min % 60,
                    s.quiet_end_min / 60,
                    s.quiet_end_min % 60,
                    s.wait_for_reply_before_next
                ));
            }
            (200, r#"{"ok":true}"#.into())
        }
        _ => (404, r#"{"error":"not found"}"#.into()),
    }
}

fn handle_ble_hello_internal(
    inner: &Arc<Mutex<SimBoxInner>>,
    raw_hello: &[u8],
) -> Result<Vec<u8>, CoucouError> {
    let mut guard = inner
        .lock()
        .map_err(|_| CoucouError::Storage("simulator mutex poisoned".into()))?;
    if !guard.controller.ble().is_advertising() {
        return Err(CoucouError::Unauthorized(
            "BLE désactivé sur la boîte — maintenez Rouge + Vert 5 s.".into(),
        ));
    }
    let box_name = guard
        .controller
        .store()
        .get_settings()
        .map(|s| s.box_name)
        .unwrap_or_else(|_| "Ma boîte Coucou".into());
    let has_existing_admin = guard.controller.store().has_any_admin().unwrap_or(false);
    let now = now_unix_secs();
    let (reply_bytes, session, sas) =
        guard
            .ble_gate
            .accept_hello(raw_hello, &box_name, has_existing_admin, now)?;
    guard.ble_session = Some(session);
    guard.ble_confirm_state = SimBleConfirmState::Pending {
        expires_at_utc: now + BLE_CONFIRM_TIMEOUT_SECS,
    };
    let _ = guard.controller.handle(BoxEvent::BlePairingRequested {
        left: sas.left,
        right: sas.right,
    });
    guard.push_log(format!(
        "BLE: Couleurs de vérification {} — appuyez sur Vert pour confirmer !",
        sas.french_label()
    ));
    Ok(reply_bytes)
}

fn handle_ble_cmd_internal(inner: &Arc<Mutex<SimBoxInner>>, raw_frame: &[u8]) -> Result<Vec<u8>, FfiError> {
    let mut guard = lock_inner(inner)?;
    let now = now_unix_secs();
    let is_accepted = matches!(guard.ble_confirm_state, SimBleConfirmState::Accepted);
    let cmd: BleCommand = {
        let sess = guard
            .ble_session
            .as_mut()
            .ok_or_else(|| FfiError::Unauthorized {
                message: "no active BLE session".into(),
            })?;
        if is_accepted {
            sess.mark_confirmed();
        }
        let c = sess.decrypt_payload(raw_frame)?;
        if let Err(unauth) = sess.ensure_confirmed_for(&c) {
            return Ok(sess.encrypt_payload(&BleResponse::Error(unauth.to_string()))?);
        }
        c
    };

    let mut drop_session = false;
    let response = match cmd {
        BleCommand::CheckConfirmation => match guard.ble_confirm_state.clone() {
            SimBleConfirmState::Accepted => {
                if let Some(sess) = guard.ble_session.as_mut() {
                    sess.mark_confirmed();
                }
                BleResponse::ConfirmationAccepted
            }
            SimBleConfirmState::Pending { expires_at_utc } => {
                if now > expires_at_utc {
                    guard.ble_gate.record_failure(now);
                    guard.ble_confirm_state = SimBleConfirmState::Rejected {
                        reason: "Temps écoulé (30 s).".into(),
                    };
                    drop_session = true;
                    BleResponse::ConfirmationRejected {
                        reason: "Temps écoulé (30 s).".into(),
                    }
                } else {
                    BleResponse::ConfirmationPending
                }
            }
            SimBleConfirmState::Rejected { reason } => {
                drop_session = true;
                BleResponse::ConfirmationRejected { reason }
            }
            SimBleConfirmState::None => {
                drop_session = true;
                BleResponse::ConfirmationRejected {
                    reason: "Session expirée.".into(),
                }
            }
        },
        BleCommand::ScanWifi => {
            guard.push_log("BLE: Scan Wi-Fi 2,4 GHz demandé");
            BleResponse::WifiList {
                current_ssid: guard.wifi_ssid.clone(),
                is_online: guard.wifi_online && guard.wifi_ssid.is_some(),
                networks: vec![
                    WifiNetworkInfo {
                        ssid: "Maison-Famille-2.4G".into(),
                        rssi_dbm: -42,
                        secured: true,
                    },
                    WifiNetworkInfo {
                        ssid: "Livebox-Salon".into(),
                        rssi_dbm: -61,
                        secured: true,
                    },
                ],
            }
        }
        BleCommand::ConfigureWifi { ssid, passphrase } => {
            if passphrase.len() < 8 {
                guard.push_log(format!("BLE: Échec Wi-Fi '{ssid}' (mot de passe trop court)"));
                BleResponse::WifiError {
                    reason: "Mot de passe Wi-Fi incorrect (8 caractères minimum).".into(),
                }
            } else {
                guard.wifi_ssid = Some(ssid.clone());
                guard.wifi_online = true;
                let _ = guard
                    .controller
                    .handle(BoxEvent::WifiStatusChanged { online: true });
                guard.push_log(format!("BLE: Connecté au Wi-Fi 2,4 GHz « {ssid} »"));
                BleResponse::WifiConnected { ssid }
            }
        }
        BleCommand::EnrollAdmin {
            admin_card,
            box_name,
        } => {
            if guard.controller.store().has_any_admin().unwrap_or(false) {
                BleResponse::Error(
                    "Cette boîte appartient déjà à un parent. Seul le Wi-Fi peut être modifié."
                        .into(),
                )
            } else {
                let mut settings = guard.controller.store().get_settings()?;
                if !box_name.trim().is_empty() {
                    settings.box_name = box_name;
                    guard.controller.store().save_settings(&settings)?;
                }
                guard.controller.store().upsert_peer(
                    &admin_card,
                    PeerRole::Admin,
                    ContactColor::Coquelicot,
                    now,
                )?;
                let box_card = guard
                    .identity
                    .signed_card(settings.box_name, DeviceKind::Box);
                guard.push_log(format!(
                    "BLE: Parent Admin « {} » enregistré !",
                    admin_card.display_name
                ));
                BleResponse::AdminEnrolled {
                    box_card,
                    box_iroh_addr_json: String::new(),
                }
            }
        }
        BleCommand::FinishSetup => {
            guard.controller.finish_ble_onboarding();
            guard.push_log("BLE: Configuration terminée — Bluetooth coupé");
            drop_session = true;
            BleResponse::SetupFinished
        }
    };

    let encoded = {
        let sess = guard
            .ble_session
            .as_mut()
            .ok_or_else(|| FfiError::Unauthorized {
                message: "ble session closed".into(),
            })?;
        sess.encrypt_payload(&response)?
    };
    if drop_session {
        guard.ble_session = None;
        guard.ble_confirm_state = SimBleConfirmState::None;
    }
    Ok(encoded)
}

// ---------------------------------------------------------------------------
// Object 2: CoucouCompanionClient (iOS & macOS companion app backend)
// ---------------------------------------------------------------------------

#[derive(uniffi::Object)]
pub struct CoucouCompanionClient {
    rt: Runtime,
    identity: DeviceIdentity,
    display_name: String,
    node: CoucouNode,
    store: Arc<Mutex<CoucouStore>>,
}

#[uniffi::export]
impl CoucouCompanionClient {
    #[uniffi::constructor]
    pub fn new(
        data_dir: String,
        display_name: String,
        local_only: bool,
    ) -> Result<Arc<Self>, FfiError> {
        Self::new_with_secret(data_dir, display_name, "apple-companion".into(), local_only)
    }

    #[uniffi::constructor]
    pub fn new_with_secret(
        data_dir: String,
        display_name: String,
        hardware_secret: String,
        local_only: bool,
    ) -> Result<Arc<Self>, FfiError> {
        let rt = Runtime::new().map_err(|e| FfiError::Internal {
            message: format!("tokio runtime init: {e}"),
        })?;
        let effective_secret = if hardware_secret.trim().is_empty() {
            "apple-companion"
        } else {
            hardware_secret.as_str()
        };
        let (store, identity) = CoucouStore::open(&data_dir, effective_secret, None)?;
        let store = Arc::new(Mutex::new(store));
        let mode = if local_only {
            TransportMode::LocalTest
        } else {
            TransportMode::Internet
        };
        let node = rt.block_on(CoucouNode::start(
            mode,
            identity.clone(),
            display_name.clone(),
            DeviceKind::Phone,
            Arc::clone(&store),
        ))?;

        Ok(Arc::new(Self {
            rt,
            identity,
            display_name,
            node,
            store,
        }))
    }

    pub fn node_id_hex(&self) -> String {
        self.identity.node_id_hex()
    }

    pub fn iroh_addr_json(&self) -> String {
        serde_json::to_string(&self.node.addr()).unwrap_or_default()
    }

    pub fn display_name(&self) -> String {
        self.display_name.clone()
    }

    pub fn list_peers(&self) -> Result<Vec<FfiPeerSummary>, FfiError> {
        let st = lock_store(&self.store)?;
        Ok(st
            .list_active_peers()?
            .into_iter()
            .map(|p| FfiPeerSummary {
                node_id_hex: hex::encode(p.node_id),
                display_name: p.display_name,
                role: p.role.into(),
                device_kind: p.device_kind.into(),
                color: p.color.into(),
                secondary_color: p.secondary_color.map(Into::into),
                is_revoked: p.status != PeerStatus::Active,
            })
            .collect())
    }

    pub fn list_messages(&self, peer_node_id_hex: String) -> Result<Vec<FfiMessageSummary>, FfiError> {
        let peer_id = parse_node_id_hex(&peer_node_id_hex)?;
        let st = lock_store(&self.store)?;
        Ok(st
            .list_messages_for_peer(&peer_id)?
            .into_iter()
            .map(|m| FfiMessageSummary {
                msg_id: m.msg_id.to_string(),
                peer_node_id_hex: hex::encode(m.peer_node_id),
                is_incoming: m.direction == MessageDirection::In,
                duration_ms: m.duration_ms,
                waveform_peaks: m.waveform_peaks,
                state: match m.state {
                    MessageState::Queued => "Queued".into(),
                    MessageState::Sent => "Sent".into(),
                    MessageState::Received => "Received".into(),
                    MessageState::Played => "Played".into(),
                },
                created_at_utc: m.created_at_utc,
                played_at_utc: m.played_at_utc,
            })
            .collect())
    }

    pub fn accept_invite_uri(
        &self,
        inviter_iroh_addr_json: String,
        invite_uri: String,
        color: FfiContactColor,
    ) -> Result<FfiPeerRole, FfiError> {
        let addr: EndpointAddr = serde_json::from_str(&inviter_iroh_addr_json).map_err(|e| {
            FfiError::Protocol {
                message: format!("invalid inviter addr: {e}"),
            }
        })?;
        let invite = InvitePayload::from_uri(&invite_uri)?;
        let role = self.rt.block_on(self.node.accept_invite(
            &addr,
            &invite,
            color.into(),
            now_unix_secs(),
        ))?;
        Ok(role.into())
    }

    pub fn send_voice_pcm(
        &self,
        peer_iroh_addr_json: Option<String>,
        peer_node_id_hex: String,
        mut pcm_i16: Vec<i16>,
        duration_ms: u32,
    ) -> Result<String, FfiError> {
        let peer_id = parse_node_id_hex(&peer_node_id_hex)?;
        let addr = match peer_iroh_addr_json {
            Some(s) if !s.trim().is_empty() => {
                Some(serde_json::from_str::<EndpointAddr>(&s).map_err(|e| FfiError::Protocol {
                    message: format!("invalid peer addr: {e}"),
                })?)
            }
            _ => None,
        };
        normalize_pcm_i16(&mut pcm_i16);
        let peaks = extract_waveform_peaks(&pcm_i16, 32);
        let audio_bytes = encode_audio_pcm_v1(&pcm_i16);
        let (msg_id, _) = self.rt.block_on(self.node.send_voice(
            addr,
            peer_id,
            audio_bytes,
            peaks,
            duration_ms,
            now_unix_secs(),
        ))?;
        Ok(msg_id.to_string())
    }

    pub fn pull_from_box(&self, box_iroh_addr_json: String) -> Result<u32, FfiError> {
        let addr: EndpointAddr = serde_json::from_str(&box_iroh_addr_json).map_err(|e| {
            FfiError::Protocol {
                message: format!("invalid box addr: {e}"),
            }
        })?;
        let count = self
            .rt
            .block_on(self.node.pull_from_peer(&addr, now_unix_secs()))?;
        Ok(count as u32)
    }

    /// Flushes any locally queued E2EE outbox messages to the given box over `iroh`.
    pub fn flush_outbox_to(
        &self,
        box_iroh_addr_json: String,
        peer_node_id_hex: String,
    ) -> Result<u32, FfiError> {
        let addr: EndpointAddr = serde_json::from_str(&box_iroh_addr_json).map_err(|e| {
            FfiError::Protocol {
                message: format!("invalid box addr: {e}"),
            }
        })?;
        let peer_id = parse_node_id_hex(&peer_node_id_hex)?;
        let count = self
            .rt
            .block_on(self.node.flush_outbox(&addr, &peer_id, now_unix_secs()))?;
        Ok(count as u32)
    }

    pub fn read_message_pcm(&self, msg_id: String) -> Result<Vec<i16>, FfiError> {
        let id = Uuid::parse_str(&msg_id).map_err(|e| FfiError::Protocol {
            message: format!("invalid msg_id: {e}"),
        })?;
        let st = lock_store(&self.store)?;
        let raw = st.read_inbox_audio(id)?;
        Ok(decode_audio_pcm_v1(&raw).unwrap_or_default())
    }

    /// Persists an incoming message as played in SQLite so foreground/background sync
    /// never resets it back to unread.
    pub fn mark_message_played(&self, msg_id: String) -> Result<(), FfiError> {
        let id = Uuid::parse_str(&msg_id).map_err(|e| FfiError::Protocol {
            message: format!("invalid msg_id: {e}"),
        })?;
        let st = lock_store(&self.store)?;
        st.mark_inbox_played(id, now_unix_secs())?;
        Ok(())
    }

    /// Runs the full zero-QR encrypted BLE onboarding flow over the simulator localhost TCP loopback
    /// (assuming the physical Green button confirms the 2-color SAS on the simulator).
    pub fn onboard_box_via_loopback(
        &self,
        loopback_port: u16,
        wifi_ssid: String,
        wifi_passphrase: String,
        box_name: String,
    ) -> Result<FfiPeerSummary, FfiError> {
        let (handshake, hello) = BleClientHandshake::start()?;
        let admin_card = self.node.identity_card();

        let box_card = self.rt.block_on(async move {
            let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", loopback_port))
                .await
                .map_err(|e| FfiError::Transport {
                    message: format!("ble loopback connect failed: {e}"),
                })?;

            // 1. Send ephemeral X25519 BleClientHello & verify Ed25519 ServerHello
            write_ble_packet(&mut stream, &hello).await?;
            let hello_reply = read_ble_packet(&mut stream).await?;
            let hs_res = handshake.finish(&hello_reply)?;
            let mut session = hs_res.session;

            // 2. Poll CheckConfirmation until physical Green button is pressed on box (up to 10 s in tests)
            let mut confirmed = false;
            for _ in 0..50 {
                let poll_req = session.encrypt_payload(&BleCommand::CheckConfirmation)?;
                write_ble_packet(&mut stream, &poll_req).await?;
                let poll_resp: BleResponse =
                    session.decrypt_payload(&read_ble_packet(&mut stream).await?)?;
                match poll_resp {
                    BleResponse::ConfirmationAccepted => {
                        confirmed = true;
                        break;
                    }
                    BleResponse::ConfirmationPending => {
                        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                    }
                    BleResponse::ConfirmationRejected { reason } => {
                        return Err(FfiError::Unauthorized { message: reason });
                    }
                    other => {
                        return Err(FfiError::Protocol {
                            message: format!("unexpected confirm response: {other:?}"),
                        });
                    }
                }
            }
            if !confirmed {
                return Err(FfiError::Unauthorized {
                    message: "Bouton Vert non confirmé à temps.".into(),
                });
            }

            // 3. Configure Wi-Fi 2.4 GHz
            let wifi_req = session.encrypt_payload(&BleCommand::ConfigureWifi {
                ssid: wifi_ssid,
                passphrase: wifi_passphrase,
            })?;
            write_ble_packet(&mut stream, &wifi_req).await?;
            let wifi_resp: BleResponse =
                session.decrypt_payload(&read_ble_packet(&mut stream).await?)?;
            if let BleResponse::WifiError { reason } = wifi_resp {
                return Err(FfiError::Protocol { message: reason });
            }

            // 4. Enroll first Parent Admin
            let enroll_req = session.encrypt_payload(&BleCommand::EnrollAdmin {
                admin_card,
                box_name,
            })?;
            write_ble_packet(&mut stream, &enroll_req).await?;
            let enroll_resp: BleResponse =
                session.decrypt_payload(&read_ble_packet(&mut stream).await?)?;
            match enroll_resp {
                BleResponse::AdminEnrolled { box_card, .. } => {
                    let fin_req = session.encrypt_payload(&BleCommand::FinishSetup)?;
                    let _ = write_ble_packet(&mut stream, &fin_req).await;
                    let _ = read_ble_packet(&mut stream).await;
                    Ok(box_card)
                }
                BleResponse::Error(message) => Err(FfiError::Protocol { message }),
                other => Err(FfiError::Protocol {
                    message: format!("unexpected enroll response: {other:?}"),
                }),
            }
        })?;

        box_card.verify()?;
        {
            let st = lock_store(&self.store)?;
            st.upsert_peer(
                &box_card,
                PeerRole::Admin,
                ContactColor::Ciel,
                now_unix_secs(),
            )?;
        }

        Ok(FfiPeerSummary {
            node_id_hex: hex::encode(box_card.node_id),
            display_name: box_card.display_name,
            role: FfiPeerRole::Admin,
            device_kind: FfiDeviceKind::Box,
            color: FfiContactColor::Ciel,
            secondary_color: None,
            is_revoked: false,
        })
    }

    // ---- Real `iroh` Box Administration (Zero-Terminal iPhone -> Pi 3B) ----

    pub fn admin_get_box_state(&self, box_iroh_addr_json: String) -> Result<FfiAdminBoxState, FfiError> {
        let addr: EndpointAddr = serde_json::from_str(&box_iroh_addr_json).map_err(|e| {
            FfiError::Protocol {
                message: format!("invalid box addr: {e}"),
            }
        })?;
        let res = self
            .rt
            .block_on(self.node.send_admin_command(&addr, AdminCommand::GetBoxState))?;
        match res {
            AdminResult::BoxState {
                settings,
                unread_count,
                contacts,
                firmware_version,
                mic_status,
                ..
            } => Ok(FfiAdminBoxState {
                box_name: settings.box_name,
                firmware_version,
                mic_status,
                max_volume_pct: settings.max_volume_pct,
                quiet_start_min: settings.quiet_start_min,
                quiet_end_min: settings.quiet_end_min,
                wait_for_reply_before_next: settings.wait_for_reply_before_next,
                unread_count,
                contacts: contacts
                    .into_iter()
                    .map(|c| FfiAdminContactInfo {
                        node_id_hex: hex::encode(c.node_id),
                        display_name: c.display_name,
                        role: c.role.into(),
                        device_kind: c.device_kind.into(),
                        color: c.color.into(),
                        secondary_color: c.secondary_color.map(Into::into),
                        card_uid: c.card_uid,
                        has_spoken_name: c.has_spoken_name,
                    })
                    .collect(),
            }),
            AdminResult::Error(message) => Err(FfiError::Protocol { message }),
            other => Err(FfiError::Protocol {
                message: format!("unexpected admin response: {other:?}"),
            }),
        }
    }

    pub fn admin_set_settings(
        &self,
        box_iroh_addr_json: String,
        box_name: String,
        max_volume_pct: u8,
        quiet_start_min: u16,
        quiet_end_min: u16,
        wait_for_reply_before_next: bool,
    ) -> Result<(), FfiError> {
        let addr: EndpointAddr = serde_json::from_str(&box_iroh_addr_json).map_err(|e| {
            FfiError::Protocol {
                message: format!("invalid box addr: {e}"),
            }
        })?;
        let settings = BoxSettings {
            box_name,
            max_volume_pct,
            quiet_start_min,
            quiet_end_min,
            wait_for_reply_before_next,
            ..BoxSettings::default()
        }
        .sanitized();
        let res = self
            .rt
            .block_on(self.node.send_admin_command(&addr, AdminCommand::SetSettings(settings)))?;
        match res {
            AdminResult::Ok => Ok(()),
            AdminResult::Error(message) => Err(FfiError::Protocol { message }),
            other => Err(FfiError::Protocol {
                message: format!("unexpected admin response: {other:?}"),
            }),
        }
    }

    /// Syncs the parent's IANA timezone (e.g. `Europe/Zurich`) to `/data/timezone` on the box
    /// so quiet hours always match local wall-clock time + DST even on read-only OverlayFS images.
    pub fn admin_set_timezone(
        &self,
        box_iroh_addr_json: String,
        tz_name: String,
    ) -> Result<(), FfiError> {
        let addr: EndpointAddr = serde_json::from_str(&box_iroh_addr_json).map_err(|e| {
            FfiError::Protocol {
                message: format!("invalid box addr: {e}"),
            }
        })?;
        let res = self.rt.block_on(
            self.node
                .send_admin_command(&addr, AdminCommand::SetTimezone { tz_name }),
        )?;
        match res {
            AdminResult::Ok => Ok(()),
            AdminResult::Error(message) => Err(FfiError::Protocol { message }),
            other => Err(FfiError::Protocol {
                message: format!("unexpected admin response: {other:?}"),
            }),
        }
    }

    pub fn admin_update_contact(
        &self,
        box_iroh_addr_json: String,
        peer_node_id_hex: String,
        display_name: String,
        color: FfiContactColor,
        secondary_color: Option<FfiContactColor>,
        mut spoken_pcm_i16: Vec<i16>,
    ) -> Result<(), FfiError> {
        let addr: EndpointAddr = serde_json::from_str(&box_iroh_addr_json).map_err(|e| {
            FfiError::Protocol {
                message: format!("invalid box addr: {e}"),
            }
        })?;
        let peer_node_id = parse_node_id_hex(&peer_node_id_hex)?;
        let spoken_label_audio = if spoken_pcm_i16.is_empty() {
            None
        } else {
            normalize_pcm_i16(&mut spoken_pcm_i16);
            Some(encode_audio_pcm_v1(&spoken_pcm_i16))
        };
        let res = self.rt.block_on(self.node.send_admin_command(
            &addr,
            AdminCommand::UpdateContact {
                peer_node_id,
                display_name,
                color: color.into(),
                secondary_color: secondary_color.map(Into::into),
                spoken_label_audio,
            },
        ))?;
        match res {
            AdminResult::Ok => Ok(()),
            AdminResult::Error(message) => Err(FfiError::Protocol { message }),
            other => Err(FfiError::Protocol {
                message: format!("unexpected admin response: {other:?}"),
            }),
        }
    }

    pub fn admin_start_nfc_pairing(
        &self,
        box_iroh_addr_json: String,
        peer_node_id_hex: String,
    ) -> Result<(), FfiError> {
        let addr: EndpointAddr = serde_json::from_str(&box_iroh_addr_json).map_err(|e| {
            FfiError::Protocol {
                message: format!("invalid box addr: {e}"),
            }
        })?;
        let peer_node_id = parse_node_id_hex(&peer_node_id_hex)?;
        let res = self.rt.block_on(self.node.send_admin_command(
            &addr,
            AdminCommand::StartNfcPairing {
                peer_node_id,
                timeout_secs: 30,
            },
        ))?;
        match res {
            AdminResult::NfcPairingStarted | AdminResult::Ok => Ok(()),
            AdminResult::Error(message) => Err(FfiError::Protocol { message }),
            other => Err(FfiError::Protocol {
                message: format!("unexpected admin response: {other:?}"),
            }),
        }
    }

    pub fn admin_cancel_nfc_pairing(&self, box_iroh_addr_json: String) -> Result<(), FfiError> {
        let addr: EndpointAddr = serde_json::from_str(&box_iroh_addr_json).map_err(|e| {
            FfiError::Protocol {
                message: format!("invalid box addr: {e}"),
            }
        })?;
        let _ = self
            .rt
            .block_on(self.node.send_admin_command(&addr, AdminCommand::CancelNfcPairing))?;
        Ok(())
    }

    pub fn admin_revoke_peer(
        &self,
        box_iroh_addr_json: String,
        peer_node_id_hex: String,
    ) -> Result<(), FfiError> {
        let addr: EndpointAddr = serde_json::from_str(&box_iroh_addr_json).map_err(|e| {
            FfiError::Protocol {
                message: format!("invalid box addr: {e}"),
            }
        })?;
        let peer_node_id = parse_node_id_hex(&peer_node_id_hex)?;
        let res = self.rt.block_on(
            self.node
                .send_admin_command(&addr, AdminCommand::RevokePeer { peer_node_id }),
        )?;
        match res {
            AdminResult::Ok => Ok(()),
            AdminResult::Error(message) => Err(FfiError::Protocol { message }),
            other => Err(FfiError::Protocol {
                message: format!("unexpected admin response: {other:?}"),
            }),
        }
    }

    pub fn admin_remove_nfc_card(
        &self,
        box_iroh_addr_json: String,
        peer_node_id_hex: String,
    ) -> Result<(), FfiError> {
        let addr: EndpointAddr = serde_json::from_str(&box_iroh_addr_json).map_err(|e| {
            FfiError::Protocol {
                message: format!("invalid box addr: {e}"),
            }
        })?;
        let peer_node_id = parse_node_id_hex(&peer_node_id_hex)?;
        let res = self.rt.block_on(
            self.node
                .send_admin_command(&addr, AdminCommand::RemoveNfcCard { peer_node_id }),
        )?;
        match res {
            AdminResult::Ok => Ok(()),
            AdminResult::Error(message) => Err(FfiError::Protocol { message }),
            other => Err(FfiError::Protocol {
                message: format!("unexpected admin response: {other:?}"),
            }),
        }
    }

    pub fn admin_get_spoken_label_pcm(
        &self,
        box_iroh_addr_json: String,
        peer_node_id_hex: String,
    ) -> Result<Vec<i16>, FfiError> {
        let addr: EndpointAddr = serde_json::from_str(&box_iroh_addr_json).map_err(|e| {
            FfiError::Protocol {
                message: format!("invalid box addr: {e}"),
            }
        })?;
        let peer_node_id = parse_node_id_hex(&peer_node_id_hex)?;
        let res = self.rt.block_on(
            self.node
                .send_admin_command(&addr, AdminCommand::GetSpokenLabel { peer_node_id }),
        )?;
        match res {
            AdminResult::SpokenLabel { audio_bytes } => Ok(audio_bytes
                .and_then(|raw| decode_audio_pcm_v1(&raw))
                .unwrap_or_default()),
            AdminResult::Error(message) => Err(FfiError::Protocol { message }),
            other => Err(FfiError::Protocol {
                message: format!("unexpected admin response: {other:?}"),
            }),
        }
    }

    pub fn admin_preview_led(
        &self,
        box_iroh_addr_json: String,
        color: FfiContactColor,
        secondary_color: Option<FfiContactColor>,
    ) -> Result<(), FfiError> {
        let addr: EndpointAddr = serde_json::from_str(&box_iroh_addr_json).map_err(|e| {
            FfiError::Protocol {
                message: format!("invalid box addr: {e}"),
            }
        })?;
        let cmd = if let Some(sec) = secondary_color.filter(|&c| c != color) {
            AdminCommand::PreviewLedDuo {
                color: color.into(),
                secondary_color: Some(sec.into()),
            }
        } else {
            AdminCommand::PreviewLedColor(color.into())
        };
        let _ = self.rt.block_on(self.node.send_admin_command(&addr, cmd))?;
        Ok(())
    }

    pub fn admin_create_invite(
        &self,
        box_iroh_addr_json: String,
        role: FfiPeerRole,
    ) -> Result<String, FfiError> {
        let addr: EndpointAddr = serde_json::from_str(&box_iroh_addr_json).map_err(|e| {
            FfiError::Protocol {
                message: format!("invalid box addr: {e}"),
            }
        })?;
        let res = self.rt.block_on(self.node.send_admin_command(
            &addr,
            AdminCommand::CreateInvite {
                intended_role: role.into(),
            },
        ))?;
        match res {
            AdminResult::InviteCreated { invite_uri } => Ok(invite_uri),
            AdminResult::Error(message) => Err(FfiError::Protocol { message }),
            other => Err(FfiError::Protocol {
                message: format!("unexpected admin response: {other:?}"),
            }),
        }
    }

    /// Instructs a managed Coucou box to accept a one-time invite from another Coucou box
    /// (direct Box <-> Box E2EE pairing, ready to bind to an NFC photo card).
    pub fn admin_accept_invite(
        &self,
        box_iroh_addr_json: String,
        inviter_iroh_addr_json: String,
        invite_uri: String,
        color: FfiContactColor,
    ) -> Result<FfiPeerSummary, FfiError> {
        let addr: EndpointAddr = serde_json::from_str(&box_iroh_addr_json).map_err(|e| {
            FfiError::Protocol {
                message: format!("invalid box addr: {e}"),
            }
        })?;
        let res = self.rt.block_on(self.node.send_admin_command(
            &addr,
            AdminCommand::AcceptInvite {
                inviter_iroh_addr_json,
                invite_uri,
                color: color.into(),
            },
        ))?;
        match res {
            AdminResult::InviteAccepted {
                peer_node_id,
                display_name,
                role,
                device_kind,
            } => Ok(FfiPeerSummary {
                node_id_hex: hex::encode(peer_node_id),
                display_name,
                role: role.into(),
                device_kind: device_kind.into(),
                color,
                secondary_color: None,
                is_revoked: false,
            }),
            AdminResult::Error(message) => Err(FfiError::Protocol { message }),
            other => Err(FfiError::Protocol {
                message: format!("unexpected admin response: {other:?}"),
            }),
        }
    }

    /// Instructs a managed Coucou box to immediately check GitHub Releases for a signed OTA update,
    /// stage it into the inactive A/B slot, and restart cleanly if a newer version is available.
    pub fn admin_trigger_ota_update(
        &self,
        box_iroh_addr_json: String,
    ) -> Result<FfiOtaUpdateResult, FfiError> {
        let addr: EndpointAddr = serde_json::from_str(&box_iroh_addr_json).map_err(|e| {
            FfiError::Protocol {
                message: format!("invalid box addr: {e}"),
            }
        })?;
        let res = self
            .rt
            .block_on(self.node.send_admin_command(&addr, AdminCommand::TriggerOtaUpdate))?;
        match res {
            AdminResult::OtaUpdateResult {
                status,
                current_version,
                new_version,
                message,
            } => Ok(FfiOtaUpdateResult {
                status: match status {
                    OtaUpdateStatus::UpToDate => FfiOtaUpdateStatus::UpToDate,
                    OtaUpdateStatus::Updating => FfiOtaUpdateStatus::Updating,
                    OtaUpdateStatus::Failed => FfiOtaUpdateStatus::Failed,
                },
                current_version,
                new_version,
                message,
            }),
            AdminResult::Error(message) => Err(FfiError::Protocol { message }),
            other => Err(FfiError::Protocol {
                message: format!("unexpected admin response: {other:?}"),
            }),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiOtaUpdateStatus {
    UpToDate,
    Updating,
    Failed,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiOtaUpdateResult {
    pub status: FfiOtaUpdateStatus,
    pub current_version: String,
    pub new_version: Option<String>,
    pub message: String,
}

// ---------------------------------------------------------------------------
// Object 3: CoucouBleClientSession (Real CoreBluetooth <-> BlueZ Encrypted Onboarding)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiAdminContactInfo {
    pub node_id_hex: String,
    pub display_name: String,
    pub role: FfiPeerRole,
    pub device_kind: FfiDeviceKind,
    pub color: FfiContactColor,
    pub secondary_color: Option<FfiContactColor>,
    pub card_uid: Option<String>,
    pub has_spoken_name: bool,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiAdminBoxState {
    pub box_name: String,
    pub firmware_version: String,
    pub mic_status: String,
    pub max_volume_pct: u8,
    pub quiet_start_min: u16,
    pub quiet_end_min: u16,
    pub wait_for_reply_before_next: bool,
    pub unread_count: u32,
    pub contacts: Vec<FfiAdminContactInfo>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiBleEnrolledBox {
    pub peer: FfiPeerSummary,
    pub box_iroh_addr_json: String,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiWifiScanResult {
    pub current_ssid: Option<String>,
    pub is_online: bool,
    pub networks: Vec<FfiWifiNetwork>,
}

#[derive(uniffi::Object)]
pub struct CoucouBleClientSession {
    hello_bytes: Vec<u8>,
    handshake: Mutex<Option<BleClientHandshake>>,
    session: Mutex<Option<BleSession>>,
}

#[uniffi::export]
impl CoucouBleClientSession {
    /// Creates a fresh zero-QR ephemeral X25519 BLE client handshake.
    #[uniffi::constructor]
    pub fn new() -> Result<Arc<Self>, FfiError> {
        let (handshake, hello_bytes) = BleClientHandshake::start()?;
        Ok(Arc::new(Self {
            hello_bytes,
            handshake: Mutex::new(Some(handshake)),
            session: Mutex::new(None),
        }))
    }

    pub fn client_hello_bytes(&self) -> Vec<u8> {
        self.hello_bytes.clone()
    }

    /// Verifies the box's Ed25519-signed ServerHello, establishes the encrypted XChaCha20-Poly1305
    /// BLE session, and returns the 2-color visual SAS duo to verify against the LED ring.
    pub fn process_server_hello(
        &self,
        reply: Vec<u8>,
    ) -> Result<FfiBleHandshakeChallenge, FfiError> {
        let hs = self
            .handshake
            .lock()
            .map_err(|_| FfiError::Internal {
                message: "ble handshake mutex poisoned".into(),
            })?
            .take()
            .ok_or_else(|| FfiError::Protocol {
                message: "BLE handshake already completed".into(),
            })?;
        let res = hs.finish(&reply)?;
        {
            let mut guard = self.session.lock().map_err(|_| FfiError::Internal {
                message: "ble session mutex poisoned".into(),
            })?;
            *guard = Some(res.session);
        }
        Ok(FfiBleHandshakeChallenge {
            left_color: res.sas.left.into(),
            right_color: res.sas.right.into(),
            colors_label: res.sas.french_label(),
            box_node_id_hex: hex::encode(res.box_node_id),
            box_name: res.box_name,
            has_existing_admin: res.has_existing_admin,
        })
    }

    pub fn encrypt_check_confirmation(&self) -> Result<Vec<u8>, FfiError> {
        let mut guard = self.session.lock().map_err(|_| FfiError::Internal {
            message: "ble session mutex poisoned".into(),
        })?;
        let sess = guard.as_mut().ok_or_else(|| FfiError::Unauthorized {
            message: "BLE handshake not finished".into(),
        })?;
        Ok(sess.encrypt_payload(&BleCommand::CheckConfirmation)?)
    }

    pub fn decrypt_check_confirmation(&self, reply: Vec<u8>) -> Result<FfiBleConfirmStatus, FfiError> {
        let mut guard = self.session.lock().map_err(|_| FfiError::Internal {
            message: "ble session mutex poisoned".into(),
        })?;
        let sess = guard.as_mut().ok_or_else(|| FfiError::Unauthorized {
            message: "BLE handshake not finished".into(),
        })?;
        let resp: BleResponse = sess.decrypt_payload(&reply)?;
        match resp {
            BleResponse::ConfirmationPending => Ok(FfiBleConfirmStatus::Pending),
            BleResponse::ConfirmationAccepted => Ok(FfiBleConfirmStatus::Accepted),
            BleResponse::ConfirmationRejected { reason } => {
                Ok(FfiBleConfirmStatus::Rejected { reason })
            }
            BleResponse::Error(reason) => Ok(FfiBleConfirmStatus::Rejected { reason }),
            other => Err(FfiError::Protocol {
                message: format!("unexpected confirm status: {other:?}"),
            }),
        }
    }

    pub fn encrypt_scan_wifi(&self) -> Result<Vec<u8>, FfiError> {
        let mut guard = self.session.lock().map_err(|_| FfiError::Internal {
            message: "ble session mutex poisoned".into(),
        })?;
        let sess = guard.as_mut().ok_or_else(|| FfiError::Unauthorized {
            message: "BLE handshake not finished".into(),
        })?;
        Ok(sess.encrypt_payload(&BleCommand::ScanWifi)?)
    }

    pub fn decrypt_wifi_scan(&self, reply: Vec<u8>) -> Result<FfiWifiScanResult, FfiError> {
        let mut guard = self.session.lock().map_err(|_| FfiError::Internal {
            message: "ble session mutex poisoned".into(),
        })?;
        let sess = guard.as_mut().ok_or_else(|| FfiError::Unauthorized {
            message: "BLE handshake not finished".into(),
        })?;
        let resp: BleResponse = sess.decrypt_payload(&reply)?;
        match resp {
            BleResponse::WifiList {
                current_ssid,
                is_online,
                networks,
            } => Ok(FfiWifiScanResult {
                current_ssid,
                is_online,
                networks: networks
                    .into_iter()
                    .map(|n| FfiWifiNetwork {
                        ssid: n.ssid,
                        rssi_dbm: n.rssi_dbm,
                        secured: n.secured,
                    })
                    .collect(),
            }),
            BleResponse::Error(message) => Err(FfiError::Protocol { message }),
            other => Err(FfiError::Protocol {
                message: format!("unexpected wifi scan response: {other:?}"),
            }),
        }
    }

    pub fn encrypt_configure_wifi(
        &self,
        ssid: String,
        passphrase: String,
    ) -> Result<Vec<u8>, FfiError> {
        let mut guard = self.session.lock().map_err(|_| FfiError::Internal {
            message: "ble session mutex poisoned".into(),
        })?;
        let sess = guard.as_mut().ok_or_else(|| FfiError::Unauthorized {
            message: "BLE handshake not finished".into(),
        })?;
        Ok(sess.encrypt_payload(&BleCommand::ConfigureWifi { ssid, passphrase })?)
    }

    pub fn decrypt_wifi_configured(&self, reply: Vec<u8>) -> Result<String, FfiError> {
        let mut guard = self.session.lock().map_err(|_| FfiError::Internal {
            message: "ble session mutex poisoned".into(),
        })?;
        let sess = guard.as_mut().ok_or_else(|| FfiError::Unauthorized {
            message: "BLE handshake not finished".into(),
        })?;
        let resp: BleResponse = sess.decrypt_payload(&reply)?;
        match resp {
            BleResponse::WifiConnected { ssid } => Ok(ssid),
            BleResponse::WifiError { reason } => Err(FfiError::Protocol { message: reason }),
            BleResponse::Error(message) => Err(FfiError::Protocol { message }),
            other => Err(FfiError::Protocol {
                message: format!("unexpected wifi config response: {other:?}"),
            }),
        }
    }

    pub fn encrypt_enroll_admin(
        &self,
        client: Arc<CoucouCompanionClient>,
        box_name: String,
    ) -> Result<Vec<u8>, FfiError> {
        let mut guard = self.session.lock().map_err(|_| FfiError::Internal {
            message: "ble session mutex poisoned".into(),
        })?;
        let sess = guard.as_mut().ok_or_else(|| FfiError::Unauthorized {
            message: "BLE handshake not finished".into(),
        })?;
        let admin_card = client.node.identity_card();
        Ok(sess.encrypt_payload(&BleCommand::EnrollAdmin {
            admin_card,
            box_name,
        })?)
    }

    pub fn decrypt_admin_enrolled(
        &self,
        client: Arc<CoucouCompanionClient>,
        reply: Vec<u8>,
    ) -> Result<FfiBleEnrolledBox, FfiError> {
        let mut guard = self.session.lock().map_err(|_| FfiError::Internal {
            message: "ble session mutex poisoned".into(),
        })?;
        let sess = guard.as_mut().ok_or_else(|| FfiError::Unauthorized {
            message: "BLE handshake not finished".into(),
        })?;
        let resp: BleResponse = sess.decrypt_payload(&reply)?;
        match resp {
            BleResponse::AdminEnrolled {
                box_card,
                box_iroh_addr_json,
            } => {
                box_card.verify()?;
                {
                    let st = lock_store(&client.store)?;
                    st.upsert_peer(&box_card, PeerRole::Admin, ContactColor::Ciel, now_unix_secs())?;
                }
                Ok(FfiBleEnrolledBox {
                    peer: FfiPeerSummary {
                        node_id_hex: hex::encode(box_card.node_id),
                        display_name: box_card.display_name,
                        role: FfiPeerRole::Admin,
                        device_kind: FfiDeviceKind::Box,
                        color: FfiContactColor::Ciel,
                        secondary_color: None,
                        is_revoked: false,
                    },
                    box_iroh_addr_json,
                })
            }
            BleResponse::Error(message) => Err(FfiError::Protocol { message }),
            other => Err(FfiError::Protocol {
                message: format!("unexpected enroll response: {other:?}"),
            }),
        }
    }

    pub fn encrypt_finish_setup(&self) -> Result<Vec<u8>, FfiError> {
        let mut guard = self.session.lock().map_err(|_| FfiError::Internal {
            message: "ble session mutex poisoned".into(),
        })?;
        let sess = guard.as_mut().ok_or_else(|| FfiError::Unauthorized {
            message: "BLE handshake not finished".into(),
        })?;
        Ok(sess.encrypt_payload(&BleCommand::FinishSetup)?)
    }
}

async fn write_ble_packet(stream: &mut tokio::net::TcpStream, data: &[u8]) -> Result<(), FfiError> {
    let len = u16::try_from(data.len()).map_err(|_| FfiError::Protocol {
        message: "ble packet too large".into(),
    })?;
    stream
        .write_all(&len.to_be_bytes())
        .await
        .map_err(|e| FfiError::Transport {
            message: e.to_string(),
        })?;
    stream
        .write_all(data)
        .await
        .map_err(|e| FfiError::Transport {
            message: e.to_string(),
        })?;
    Ok(())
}

async fn read_ble_packet(stream: &mut tokio::net::TcpStream) -> Result<Vec<u8>, FfiError> {
    let mut len_buf = [0u8; 2];
    stream
        .read_exact(&mut len_buf)
        .await
        .map_err(|e| FfiError::Transport {
            message: e.to_string(),
        })?;
    let len = u16::from_be_bytes(len_buf) as usize;
    let mut buf = vec![0u8; len];
    stream
        .read_exact(&mut buf)
        .await
        .map_err(|e| FfiError::Transport {
            message: e.to_string(),
        })?;
    Ok(buf)
}

fn parse_node_id_hex(hex_str: &str) -> Result<[u8; 32], FfiError> {
    let bytes = hex::decode(hex_str).map_err(|e| FfiError::Protocol {
        message: format!("invalid node_id hex: {e}"),
    })?;
    bytes.try_into().map_err(|_| FfiError::Protocol {
        message: "node_id must be 32 bytes".into(),
    })
}

fn lock_inner(
    inner: &Arc<Mutex<SimBoxInner>>,
) -> Result<std::sync::MutexGuard<'_, SimBoxInner>, FfiError> {
    inner.lock().map_err(|_| FfiError::Internal {
        message: "simulator mutex poisoned".into(),
    })
}

fn lock_store(
    store: &Arc<Mutex<CoucouStore>>,
) -> Result<std::sync::MutexGuard<'_, CoucouStore>, FfiError> {
    store.lock().map_err(|_| FfiError::Storage {
        message: "store mutex poisoned".into(),
    })
}

fn state_label(state: &BoxState) -> String {
    match state {
        BoxState::Idle => "En veille".into(),
        BoxState::BleOnboarding { .. } => "Mode réglage BLE".into(),
        BoxState::BleAwaitingConfirm { .. } => "Confirmer couleurs (Vert)".into(),
        BoxState::CardSelected { .. } => "Carte sélectionnée".into(),
        BoxState::UnknownCard { .. } => "Carte NFC non associée".into(),
        BoxState::Recording { .. } => "Enregistrement…".into(),
        BoxState::QuickReplyWindow { .. } => "Réponse rapide (15 s)".into(),
        BoxState::NfcPairingMode { .. } => "Appairage carte NFC…".into(),
        BoxState::FactoryResetConfirm { .. } => "Reset usine (R-V-V-R)".into(),
    }
}

fn led_pattern_meta(
    p: LedPattern,
) -> (
    String,
    Option<ContactColor>,
    Option<ContactColor>,
    Option<SasColor>,
    Option<SasColor>,
) {
    match p {
        LedPattern::Off => ("off".into(), None, None, None, None),
        LedPattern::Startup { .. } => ("startup".into(), None, None, None, None),
        LedPattern::IdleOnline => ("idle_online".into(), None, None, None, None),
        LedPattern::IdleSleep => ("idle_sleep".into(), None, None, None, None),
        LedPattern::IdleOfflineAmber => ("idle_offline".into(), None, None, None, None),
        LedPattern::UnreadPulse { color, secondary } => {
            ("unread_pulse".into(), Some(color), secondary, None, None)
        }
        LedPattern::IncomingSparkle {
            color, secondary, ..
        } => ("incoming_sparkle".into(), Some(color), secondary, None, None),
        LedPattern::CardSelected {
            color, secondary, ..
        } => ("card_selected".into(), Some(color), secondary, None, None),
        LedPattern::SpokenNamePulse {
            color, secondary, ..
        } => ("spoken_name_pulse".into(), Some(color), secondary, None, None),
        LedPattern::ColorPreview {
            color, secondary, ..
        } => ("color_preview".into(), Some(color), secondary, None, None),
        LedPattern::RecordingRed { .. } => ("recording_red".into(), None, None, None, None),
        LedPattern::SentConfirm { .. } => ("sent_confirm".into(), None, None, None, None),
        LedPattern::PlayingVoice {
            color, secondary, ..
        } => ("playing_green".into(), Some(color), secondary, None, None),
        LedPattern::SoftFeedback { .. } => ("soft_feedback".into(), None, None, None, None),
        LedPattern::PromptGuideCard { .. } => ("prompt_guide_card".into(), None, None, None, None),
        LedPattern::PromptUnknownCard { .. } => {
            ("prompt_unknown_card".into(), None, None, None, None)
        }
        LedPattern::PromptNoMessage {
            color, secondary, ..
        } => ("prompt_no_message".into(), Some(color), secondary, None, None),
        LedPattern::PromptWaitReply {
            color, secondary, ..
        } => ("prompt_wait_reply".into(), Some(color), secondary, None, None),
        LedPattern::PromptMicMissing { .. } => {
            ("prompt_mic_missing".into(), None, None, None, None)
        }
        LedPattern::SetupSuccess {
            color, secondary, ..
        } => ("setup_success".into(), color, secondary, None, None),
        LedPattern::BleOnboardingBlue => ("ble_blue".into(), None, None, None, None),
        LedPattern::BleConfirmDuo { left, right } => {
            ("ble_confirm_duo".into(), None, None, Some(left), Some(right))
        }
        LedPattern::NfcPairingPulse { color, secondary } => {
            ("nfc_pairing".into(), Some(color), secondary, None, None)
        }
        LedPattern::FactoryResetHold { .. } => ("factory_reset_hold".into(), None, None, None, None),
        LedPattern::FactoryResetConfirm { .. } => {
            ("factory_reset_confirm".into(), None, None, None, None)
        }
        LedPattern::SettingsVoice {
            mode,
            color,
            secondary,
            ..
        } => {
            let name = match mode {
                SettingsVoiceKind::BleBlue => "settings_voice_ble",
                SettingsVoiceKind::NfcPairing => "settings_voice_nfc",
                SettingsVoiceKind::FactoryReset => "settings_voice_reset",
            };
            (name.into(), color, secondary, None, None)
        }
    }
}

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(1_700_000_000)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn ffi_full_ble_loopback_onboarding_and_voice_roundtrip() -> Result<(), FfiError> {
        let dir_box = TempDir::new().map_err(|e| FfiError::Internal {
            message: e.to_string(),
        })?;
        let dir_phone = TempDir::new().map_err(|e| FfiError::Internal {
            message: e.to_string(),
        })?;

        let box_sim = CoucouBoxSimulator::new(
            dir_box.path().to_string_lossy().into_owned(),
            "pi3b-ffi-test".into(),
            "Boîte de Léo".into(),
            true,
        )?;
        let port = box_sim.start_ble_loopback_server(0)?;
        // Fresh box boots with BLE strictly OFF until Red + Green held 5 s!
        assert!(!box_sim.snapshot()?.ble_advertising);
        box_sim.trigger_ble_setup()?;
        assert!(box_sim.snapshot()?.ble_advertising);

        let phone = CoucouCompanionClient::new(
            dir_phone.path().to_string_lossy().into_owned(),
            "Maman".into(),
            true,
        )?;

        // Spawn helper thread to physically press Green once the 2-color SAS arrives on the box!
        let box_for_green = Arc::clone(&box_sim);
        let confirmer = std::thread::spawn(move || {
            for _ in 0..40 {
                if box_for_green
                    .snapshot()
                    .map(|s| s.is_awaiting_ble_confirm)
                    .unwrap_or(false)
                {
                    let _ = box_for_green.press_green();
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
        });

        // 1. Real zero-QR encrypted BLE loopback onboarding (X25519 + 2-color SAS + Green press)
        let enrolled_box = phone.onboard_box_via_loopback(
            port,
            "Maison-Famille-2.4G".into(),
            "supersecretwifi".into(),
            "Boîte de Léo".into(),
        )?;
        let _ = confirmer.join();
        assert_eq!(enrolled_box.display_name, "Boîte de Léo");

        // 2. Phone sends real normalized voice PCM over iroh to Box
        let snap1 = box_sim.snapshot()?;
        let msg_id = phone.send_voice_pcm(
            Some(snap1.iroh_addr_json.clone()),
            snap1.node_id_hex.clone(),
            vec![1200, -1200, 3500, -3500, 2200, -2200],
            2_500,
        )?;
        assert!(!msg_id.is_empty());

        // 3. Child presses Green (Écouter) on Box Simulator -> decrypts & returns PCM!
        let playback = box_sim.press_green()?;
        assert!(playback.is_some());

        // 4. Child immediately uses 15s quick-reply (Red button) -> seals E2EE to outbox -> Phone pulls!
        box_sim.press_red()?;
        assert!(box_sim.release_red(vec![800, -800, 2000, -2000], 1_800)?);
        let pulled = phone.pull_from_box(snap1.iroh_addr_json)?;
        assert_eq!(pulled, 1);

        // 5. Abrupt power cut recovers cleanly from SQLite WAL
        box_sim.simulate_power_cut()?;
        let snap_after = box_sim.snapshot()?;
        assert_eq!(snap_after.box_name, "Boîte de Léo");
        assert!(!snap_after.peers.is_empty());
        Ok(())
    }
}
