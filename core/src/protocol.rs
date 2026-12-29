use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use rand::RngCore;
use rand::rngs::OsRng;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{
    CoucouError, Result,
    crypto::{DeliveryAck, DeviceKind, PeerIdentityCard, VoiceEnvelope},
};

/// ALPN protocol identifier for Coucou over `iroh` QUIC.
pub const COUCOU_ALPN: &[u8] = b"coucou/v1";

/// Hard upper bound on any authenticated wire frame (1 MiB).
pub const MAX_FRAME_BYTES: usize = 1024 * 1024;

/// Hard upper bound on an unauthenticated `InviteAccept` frame (4 KiB).
pub const MAX_UNAUTH_FRAME_BYTES: usize = 4 * 1024;

/// Default invite token lifetime (24 hours).
pub const INVITE_TTL_SECS: i64 = 24 * 3600;

/// Authorization role of a paired peer relative to a Coucou box.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PeerRole {
    /// Local parent administrator (settings, Wi-Fi, NFC cards, invites, revocation).
    Admin,
    /// Voice contact (another Coucou box, grandparent, aunt, uncle).
    Contact,
}

/// The 8 ultra-distinct UI ↔ WS2812B LED contact colors (gamma-calibrated, zero Blue/Purple clash).
/// Can be combined 1-color (uni) or 2-color (duotone) for 36+ distinct photo cards.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ContactColor {
    Coquelicot,
    Mandarine,
    Tournesol,
    Prairie,
    Lagon,
    Ciel,
    Framboise,
    #[serde(alias = "Lavande")]
    Neige,
}

impl ContactColor {
    pub const ALL: [ContactColor; 8] = [
        ContactColor::Coquelicot,
        ContactColor::Mandarine,
        ContactColor::Tournesol,
        ContactColor::Prairie,
        ContactColor::Lagon,
        ContactColor::Ciel,
        ContactColor::Framboise,
        ContactColor::Neige,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::Coquelicot => "coquelicot",
            Self::Mandarine => "mandarine",
            Self::Tournesol => "tournesol",
            Self::Prairie => "prairie",
            Self::Lagon => "lagon",
            Self::Ciel => "ciel",
            Self::Framboise => "framboise",
            Self::Neige => "neige",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        if id.eq_ignore_ascii_case("lavande") {
            return Some(Self::Neige);
        }
        Self::ALL.into_iter().find(|c| c.id() == id)
    }

    /// Pure saturated sRGB color for WS2812B LEDs (gamma 2.2 is applied in the SPI driver,
    /// so primary channels stay clean without stray cross-channel bleed).
    pub fn led_rgb(self) -> [u8; 3] {
        match self {
            Self::Coquelicot => [0xFF, 0x00, 0x00], // Pure Red
            Self::Mandarine => [0xFF, 0x5A, 0x00],  // Crisp Orange
            Self::Tournesol => [0xFF, 0xD4, 0x00],  // Pure Yellow
            Self::Prairie => [0x00, 0xF0, 0x20],    // Pure Green
            Self::Lagon => [0x00, 0xE5, 0xD8],      // Vivid Turquoise / Cyan
            Self::Ciel => [0x00, 0x38, 0xFF],       // Deep Pure Blue
            Self::Framboise => [0xFF, 0x00, 0x88],  // Vivid Hot Pink / Magenta
            Self::Neige => [0xFF, 0xF8, 0xEE],      // Crisp Warm White
        }
    }
}

/// Box configuration editable by an `Admin` parent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoxSettings {
    pub box_name: String,
    pub max_volume_pct: u8,
    /// Minutes since midnight (e.g., 20:00 = 1200).
    pub quiet_start_min: u16,
    /// Minutes since midnight (e.g., 07:30 = 450).
    pub quiet_end_min: u16,
    /// Hard-capped at 40% to respect Pi 3B 5V/2.5A power budget.
    pub active_led_pct: u8,
    pub quiet_led_pct: u8,
    /// When true, blocks sending a second consecutive voice message to any contact
    /// until that contact sends a reply back (applies to both phones and boxes).
    #[serde(default)]
    pub wait_for_reply_before_next: bool,
}

impl Default for BoxSettings {
    fn default() -> Self {
        Self {
            box_name: "Ma boîte Coucou".into(),
            max_volume_pct: 75,
            quiet_start_min: 20 * 60,
            quiet_end_min: 7 * 60 + 30,
            active_led_pct: 35,
            quiet_led_pct: 8,
            wait_for_reply_before_next: false,
        }
    }
}

impl BoxSettings {
    /// Clamps power- and safety-sensitive values (LED brightness ≤ 40%, volume ≤ 100%, name ≤ 64 chars).
    pub fn sanitized(mut self) -> Self {
        let trimmed: String = self.box_name.trim().chars().take(64).collect();
        self.box_name = if trimmed.is_empty() {
            "Ma boîte Coucou".into()
        } else {
            trimmed
        };
        self.max_volume_pct = self.max_volume_pct.min(100);
        self.active_led_pct = self.active_led_pct.clamp(5, 40);
        self.quiet_led_pct = self.quiet_led_pct.min(15);
        self.quiet_start_min %= 24 * 60;
        self.quiet_end_min %= 24 * 60;
        self
    }

    /// Returns true if `minutes_since_midnight` falls within the configured quiet window.
    pub fn is_quiet_at(&self, minutes_since_midnight: u16) -> bool {
        let m = minutes_since_midnight % (24 * 60);
        if self.quiet_start_min == self.quiet_end_min {
            return false;
        }
        if self.quiet_start_min < self.quiet_end_min {
            m >= self.quiet_start_min && m < self.quiet_end_min
        } else {
            // Spans midnight (e.g., 20:00 -> 07:30)
            m >= self.quiet_start_min || m < self.quiet_end_min
        }
    }
}

/// One-time invitation payload shared via QR code or `coucou://invite/v1?...` link.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InvitePayload {
    pub inviter_card: PeerIdentityCard,
    pub intended_role: PeerRole,
    pub token: [u8; 32],
    pub expires_at_utc: i64,
}

impl InvitePayload {
    pub fn generate(
        inviter_card: PeerIdentityCard,
        intended_role: PeerRole,
        now_utc: i64,
    ) -> Self {
        let mut token = [0u8; 32];
        OsRng.fill_bytes(&mut token);
        Self {
            inviter_card,
            intended_role,
            token,
            expires_at_utc: now_utc + INVITE_TTL_SECS,
        }
    }

    pub fn token_hash(&self) -> [u8; 32] {
        hash_invite_token(&self.token)
    }

    pub fn to_uri(&self) -> Result<String> {
        let mut cbor = Vec::new();
        ciborium::into_writer(self, &mut cbor)
            .map_err(|e| CoucouError::Protocol(format!("encode invite: {e}")))?;
        Ok(format!(
            "coucou://invite/v1?p={}",
            URL_SAFE_NO_PAD.encode(cbor)
        ))
    }

    pub fn from_uri(uri: &str) -> Result<Self> {
        let rest = uri
            .trim()
            .strip_prefix("coucou://invite/v1?p=")
            .ok_or_else(|| CoucouError::Protocol("invalid invite URI prefix".into()))?;
        let encoded = rest.split('&').next().unwrap_or(rest);
        if encoded.len() > MAX_UNAUTH_FRAME_BYTES * 2 {
            return Err(CoucouError::Protocol("invite URI too large".into()));
        }
        let raw = URL_SAFE_NO_PAD
            .decode(encoded)
            .map_err(|e| CoucouError::Protocol(format!("invalid invite base64: {e}")))?;
        let payload: Self = ciborium::from_reader(raw.as_slice())
            .map_err(|e| CoucouError::Protocol(format!("invalid invite payload: {e}")))?;
        payload.inviter_card.verify()?;
        Ok(payload)
    }
}

pub fn hash_invite_token(token: &[u8; 32]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"coucou-v1-invite-token");
    h.update(token);
    h.finalize().into()
}

/// Administrative commands strictly restricted to `PeerRole::Admin`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AdminCommand {
    GetBoxState,
    SetSettings(BoxSettings),
    UpdateContact {
        peer_node_id: [u8; 32],
        display_name: String,
        color: ContactColor,
        #[serde(default)]
        secondary_color: Option<ContactColor>,
        #[serde(default, with = "serde_bytes")]
        spoken_label_audio: Option<Vec<u8>>,
    },
    RevokePeer {
        peer_node_id: [u8; 32],
    },
    StartNfcPairing {
        peer_node_id: [u8; 32],
        timeout_secs: u16,
    },
    CancelNfcPairing,
    PreviewLedColor(ContactColor),
    PreviewLedDuo {
        color: ContactColor,
        secondary_color: Option<ContactColor>,
    },
    CreateInvite {
        intended_role: PeerRole,
    },
    /// Instructs this box to accept an invitation from another Coucou box (Box <-> Box P2P pairing).
    AcceptInvite {
        inviter_iroh_addr_json: String,
        invite_uri: String,
        color: ContactColor,
    },
    /// Triggers an immediate Ed25519-verified OTA check & update on the box (skipping the 6 h/5 min waits).
    TriggerOtaUpdate,
    /// Persists the parent's IANA timezone (e.g. `Europe/Zurich`) in `/data/timezone` so quiet hours
    /// follow real local time & daylight saving even on read-only OverlayFS images.
    SetTimezone {
        tz_name: String,
    },
    /// Unlinks only the physical NFC card bound to `peer_node_id`, keeping the contact, voice label,
    /// colors, and message history intact.
    RemoveNfcCard {
        peer_node_id: [u8; 32],
    },
    /// Fetches the stored spoken-name audio label for `peer_node_id` so the parent app can play it.
    GetSpokenLabel {
        peer_node_id: [u8; 32],
    },
}

/// Outcome of an admin-triggered OTA check on the Coucou box.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum OtaUpdateStatus {
    UpToDate,
    Updating,
    Failed,
}

fn default_device_kind_phone() -> DeviceKind {
    DeviceKind::Phone
}

/// Summary of a paired contact returned to a box Admin over `iroh`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdminContactInfo {
    pub node_id: [u8; 32],
    pub display_name: String,
    pub role: PeerRole,
    pub color: ContactColor,
    #[serde(default)]
    pub secondary_color: Option<ContactColor>,
    pub card_uid: Option<String>,
    pub has_spoken_name: bool,
    #[serde(default = "default_device_kind_phone")]
    pub device_kind: DeviceKind,
}

/// Result returned by a Coucou box for an `AdminCommand`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AdminResult {
    Ok,
    BoxState {
        settings: BoxSettings,
        unread_count: u32,
        peer_count: u32,
        nfc_card_count: u32,
        #[serde(default)]
        contacts: Vec<AdminContactInfo>,
        #[serde(default)]
        firmware_version: String,
        #[serde(default)]
        mic_status: String,
    },
    NfcPairingStarted,
    InviteCreated {
        invite_uri: String,
    },
    InviteAccepted {
        peer_node_id: [u8; 32],
        display_name: String,
        role: PeerRole,
        device_kind: DeviceKind,
    },
    OtaUpdateResult {
        status: OtaUpdateStatus,
        current_version: String,
        new_version: Option<String>,
        message: String,
    },
    SpokenLabel {
        #[serde(default, with = "serde_bytes")]
        audio_bytes: Option<Vec<u8>>,
    },
    Error(String),
}

/// Top-level canonical CBOR wire frame exchanged on `coucou/v1` QUIC streams.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum WireFrame {
    VoiceEnvelope(VoiceEnvelope),
    DeliveryAck(DeliveryAck),
    PullRequest {
        requester_id: [u8; 32],
        /// Optional future V2 hook for blind stateless wake ping (None in V1).
        wake_url: Option<String>,
    },
    PullBatch {
        envelopes: Vec<VoiceEnvelope>,
        acks: Vec<DeliveryAck>,
    },
    InviteAccept {
        token: [u8; 32],
        invitee_card: PeerIdentityCard,
    },
    InviteAccepted {
        inviter_card: PeerIdentityCard,
        assigned_role: PeerRole,
    },
    AdminCommand(AdminCommand),
    AdminResult(AdminResult),
    Error {
        code: u16,
        message: String,
    },
    /// Lightweight response acknowledging receipt of a `VoiceEnvelope` or `DeliveryAck`.
    MessageAccepted {
        msg_id: Uuid,
    },
}

/// Encodes a `WireFrame` with a 4-byte big-endian length prefix, enforcing `max_bytes`.
pub fn encode_wire_frame(frame: &WireFrame, max_bytes: usize) -> Result<Vec<u8>> {
    let mut body = Vec::new();
    ciborium::into_writer(frame, &mut body)
        .map_err(|e| CoucouError::Protocol(format!("cbor encode frame: {e}")))?;
    if body.len() > max_bytes {
        return Err(CoucouError::Protocol(format!(
            "frame size {} exceeds limit {}",
            body.len(),
            max_bytes
        )));
    }
    let len = u32::try_from(body.len())
        .map_err(|_| CoucouError::Protocol("frame length overflow".into()))?;
    let mut out = Vec::with_capacity(4 + body.len());
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(&body);
    Ok(out)
}

/// Decodes a length-prefixed `WireFrame` safely without ever panicking on malformed input.
pub fn decode_wire_frame(bytes: &[u8], max_bytes: usize) -> Result<WireFrame> {
    if bytes.len() < 4 {
        return Err(CoucouError::Protocol("frame shorter than 4-byte length prefix".into()));
    }
    let len = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
    if len == 0 || len > max_bytes {
        return Err(CoucouError::Protocol(format!(
            "invalid frame length {len} (max {max_bytes})"
        )));
    }
    let body = &bytes[4..];
    if body.len() != len {
        return Err(CoucouError::Protocol(
            "frame length mismatch (truncated or trailing bytes)".into(),
        ));
    }
    ciborium::from_reader(body)
        .map_err(|e| CoucouError::Protocol(format!("cbor decode frame: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::{DeviceIdentity, DeviceKind};

    #[test]
    fn wire_frame_roundtrip_and_size_limit() -> Result<()> {
        let id = DeviceIdentity::generate();
        let frame = WireFrame::PullRequest {
            requester_id: id.node_id(),
            wake_url: None,
        };
        let encoded = encode_wire_frame(&frame, MAX_FRAME_BYTES)?;
        let decoded = decode_wire_frame(&encoded, MAX_FRAME_BYTES)?;
        assert_eq!(frame, decoded);

        // Reject oversized frames cleanly without panicking.
        let mut fake = Vec::new();
        fake.extend_from_slice(&((MAX_FRAME_BYTES as u32) + 1).to_be_bytes());
        assert!(decode_wire_frame(&fake, MAX_FRAME_BYTES).is_err());
        Ok(())
    }

    #[test]
    fn invite_uri_roundtrip() -> Result<()> {
        let id = DeviceIdentity::generate();
        let card = id.signed_card("Boîte de Léo", DeviceKind::Box);
        let invite = InvitePayload::generate(card, PeerRole::Contact, 1_700_000_000);
        let uri = invite.to_uri()?;
        assert!(uri.starts_with("coucou://invite/v1?p="));
        let parsed = InvitePayload::from_uri(&uri)?;
        assert_eq!(invite, parsed);
        Ok(())
    }

    #[test]
    fn quiet_hours_across_midnight() {
        let settings = BoxSettings::default(); // 20:00 -> 07:30
        assert!(settings.is_quiet_at(21 * 60));
        assert!(settings.is_quiet_at(2 * 60));
        assert!(!settings.is_quiet_at(14 * 60));
        assert!(!settings.is_quiet_at(7 * 60 + 30));
    }

    #[test]
    fn box_settings_clamps_led_brightness_for_pi3b_psu() {
        let s = BoxSettings {
            active_led_pct: 100,
            max_volume_pct: 150,
            ..Default::default()
        }
        .sanitized();
        assert_eq!(s.active_led_pct, 40);
        assert_eq!(s.max_volume_pct, 100);
    }
}
