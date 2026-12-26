//! Encrypted BLE GATT onboarding protocol (v2 — Zero-QR, Ready-Out-of-the-Box):
//! - Ephemeral X25519 key exchange + Ed25519 server identity signature
//! - Visual 2-Color Short Authentication String (SAS) on the 12-LED ring (6 + 6 LEDs, 20 distinct duos)
//! - Mandatory physical Green button confirmation on the Coucou box (30 s timeout)
//! - Anti-neighbor rate limiting (5 rejected/failed handshakes -> 60 s lockout)
//! - End-to-end XChaCha20-Poly1305 encrypted command channel with monotonic anti-replay counters
//!
//! Used identically over BlueZ GATT on Raspberry Pi 3B and over the
//! `#if DEBUG && targetEnvironment(simulator)` local loopback in Xcode.

use chacha20poly1305::{
    XChaCha20Poly1305, XNonce,
    aead::{Aead, KeyInit},
};
use ed25519_dalek::{Signature, Signer, VerifyingKey};
use rand::RngCore;
use rand::rngs::OsRng;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use x25519_dalek::{PublicKey as X25519PublicKey, StaticSecret as X25519StaticSecret};
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::{
    CoucouError, Result,
    crypto::{DeviceIdentity, PeerIdentityCard, derive_key},
};

/// BLE onboarding protocol version (v2 = zero-QR X25519 + 2-color SAS + physical Green confirm).
pub const BLE_PROTOCOL_VERSION: u8 = 2;

/// Maximum BLE GATT frame payload size (4 KiB).
pub const MAX_BLE_FRAME_BYTES: usize = 4096;

/// Max consecutive failed or rejected BLE handshakes before triggering lockout.
pub const MAX_BLE_FAILED_ATTEMPTS: u32 = 5;

/// Lockout duration after `MAX_BLE_FAILED_ATTEMPTS` failures (seconds).
pub const BLE_LOCKOUT_SECS: i64 = 60;

/// Maximum time the user has to verify the 2-color SAS and press Green on the box (seconds).
pub const BLE_CONFIRM_TIMEOUT_SECS: i64 = 30;

const DOMAIN_BLE_SESSION: &[u8] = b"coucou-v2-ble-session";
const DOMAIN_BLE_SERVER_HELLO: &[u8] = b"coucou-v2-ble-server-hello";
const DOMAIN_BLE_SAS: &[u8] = b"coucou-v2-ble-sas";

/// 6 ultra-distinct pure LED colors (Rouge, Jaune, Vert, Bleu, Rose, Blanc) for zero
/// visual confusion on direct-hole WS2812B LEDs (`Purple` retained only for v2 fallback).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SasColor {
    Red,
    Yellow,
    Green,
    Blue,
    Purple,
    Pink,
    White,
}

impl SasColor {
    /// Active v3 6-color palette (30 distinct non-confusable pairs).
    pub const ALL_V3: [Self; 6] = [
        Self::Red,
        Self::Yellow,
        Self::Green,
        Self::Blue,
        Self::Pink,
        Self::White,
    ];

    /// Legacy v2 5-color palette (for backwards compatibility with older boxes/apps).
    pub const ALL: [Self; 5] = [
        Self::Red,
        Self::Yellow,
        Self::Green,
        Self::Blue,
        Self::Purple,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            Self::Red => "red",
            Self::Yellow => "yellow",
            Self::Green => "green",
            Self::Blue => "blue",
            Self::Purple => "purple",
            Self::Pink => "pink",
            Self::White => "white",
        }
    }

    pub const fn french_name(self) -> &'static str {
        match self {
            Self::Red => "Rouge",
            Self::Yellow => "Jaune",
            Self::Green => "Vert",
            Self::Blue => "Bleu",
            Self::Purple => "Violet",
            Self::Pink => "Rose",
            Self::White => "Blanc",
        }
    }

    /// Pure saturated sRGB values (gamma 2.2 applied in WS2812B SPI encoder).
    pub const fn led_rgb(self) -> [u8; 3] {
        match self {
            Self::Red => [0xFF, 0x00, 0x00],
            Self::Yellow => [0xFF, 0xD4, 0x00],
            Self::Green => [0x00, 0xF0, 0x20],
            Self::Blue => [0x00, 0x38, 0xFF],
            Self::Purple => [0x90, 0x10, 0xFF],
            Self::Pink => [0xFF, 0x00, 0x88],
            Self::White => [0xFF, 0xF8, 0xEE],
        }
    }

    const fn from_idx_v2(idx: u8) -> Self {
        match idx % 5 {
            0 => Self::Red,
            1 => Self::Yellow,
            2 => Self::Green,
            3 => Self::Blue,
            _ => Self::Purple,
        }
    }

    const fn from_idx_v3(idx: u8) -> Self {
        match idx % 6 {
            0 => Self::Red,
            1 => Self::Yellow,
            2 => Self::Green,
            3 => Self::Blue,
            4 => Self::Pink,
            _ => Self::White,
        }
    }
}

/// Visual 2-color verification duo displayed on the 12-LED ring (6 LEDs + 6 LEDs)
/// and on the parent's iPhone screen. Always guaranteed `left != right` (30 distinct duos in v3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SasColorDuo {
    pub left: SasColor,
    pub right: SasColor,
}

impl SasColorDuo {
    /// Legacy v2 derivation (5 colors, 20 pairs).
    pub fn derive(
        phone_eph_pk: &[u8; 32],
        box_eph_pk: &[u8; 32],
        box_node_id: &[u8; 32],
    ) -> Self {
        Self::derive_with_palette(phone_eph_pk, box_eph_pk, box_node_id, false)
    }

    /// Negotiated derivation: v3 uses 6 pure primaries + White (30 pairs); v2 falls back to 5 colors.
    pub fn derive_with_palette(
        phone_eph_pk: &[u8; 32],
        box_eph_pk: &[u8; 32],
        box_node_id: &[u8; 32],
        use_v3_palette: bool,
    ) -> Self {
        let mut hasher = Sha256::new();
        hasher.update(DOMAIN_BLE_SAS);
        hasher.update(phone_eph_pk);
        hasher.update(box_eph_pk);
        hasher.update(box_node_id);
        let digest = hasher.finalize();
        if use_v3_palette {
            let left_idx = digest[0] % 6;
            let offset = 1 + (digest[1] % 5);
            let right_idx = (left_idx + offset) % 6;
            Self {
                left: SasColor::from_idx_v3(left_idx),
                right: SasColor::from_idx_v3(right_idx),
            }
        } else {
            let left_idx = digest[0] % 5;
            let offset = 1 + (digest[1] % 4);
            let right_idx = (left_idx + offset) % 5;
            Self {
                left: SasColor::from_idx_v2(left_idx),
                right: SasColor::from_idx_v2(right_idx),
            }
        }
    }

    pub fn french_label(self) -> String {
        format!("{} & {}", self.left.french_name(), self.right.french_name())
    }
}

/// Unencrypted initial client hello carrying a fresh ephemeral X25519 public key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BleClientHello {
    pub protocol_version: u8,
    pub phone_ephemeral_pk: [u8; 32],
    /// Signals support for the 6-color (with Pink + White, no Purple) SAS palette.
    #[serde(default)]
    pub palette_v3: bool,
}

/// Box response to `BleClientHello` proving identity ownership and providing ephemeral X25519 key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BleServerHello {
    pub protocol_version: u8,
    pub box_ephemeral_pk: [u8; 32],
    pub box_node_id: [u8; 32],
    pub box_name: String,
    pub has_existing_admin: bool,
    #[serde(with = "serde_bytes")]
    pub signature: Vec<u8>,
    /// Confirms the 6-color SAS palette was used by the box (false on legacy v0.1-v0.3.1 boxes).
    #[serde(default)]
    pub palette_v3: bool,
}

/// Wire reply to `BleClientHello`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum BleHandshakeReply {
    Challenge(BleServerHello),
    Rejected { reason: String },
    RateLimited { retry_after_secs: u64 },
}

/// Encrypted envelope exchanged after the BLE handshake succeeds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BleEncryptedFrame {
    pub counter: u64,
    pub nonce: [u8; 24],
    #[serde(with = "serde_bytes")]
    pub ciphertext: Vec<u8>,
}

/// 2.4 GHz Wi-Fi network discovered by the Pi 3B.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WifiNetworkInfo {
    pub ssid: String,
    pub rssi_dbm: i8,
    pub secured: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum BleCommand {
    /// Polls whether the physical Green button has been pressed on the box to confirm the 2-color SAS.
    CheckConfirmation,
    ScanWifi,
    ConfigureWifi {
        ssid: String,
        passphrase: String,
    },
    EnrollAdmin {
        admin_card: PeerIdentityCard,
        box_name: String,
    },
    FinishSetup,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum BleResponse {
    ConfirmationPending,
    ConfirmationAccepted,
    ConfirmationRejected { reason: String },
    WifiList {
        #[serde(default)]
        current_ssid: Option<String>,
        #[serde(default)]
        is_online: bool,
        networks: Vec<WifiNetworkInfo>,
    },
    WifiConnected { ssid: String },
    WifiError { reason: String },
    AdminEnrolled {
        box_card: PeerIdentityCard,
        #[serde(default)]
        box_iroh_addr_json: String,
    },
    SetupFinished,
    Error(String),
}

/// Established encrypted BLE session shared by both phone (client) and box (server).
///
/// On the box side, `confirmed` starts as `false` and MUST be flipped to `true` ONLY when
/// the user physically presses the Green arcade button after verifying the 2-color SAS.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct BleSession {
    key: [u8; 32],
    /// `true` for phone (client), `false` for box (server) — separates bidirectional AAD domains.
    is_client: bool,
    tx_counter: u64,
    rx_counter: u64,
    confirmed: bool,
}

impl BleSession {
    pub fn is_confirmed(&self) -> bool {
        self.confirmed
    }

    pub fn mark_confirmed(&mut self) {
        self.confirmed = true;
    }

    fn frame_aad(is_from_client: bool, counter: u64) -> [u8; 9] {
        let mut aad = [0u8; 9];
        aad[0] = if is_from_client { b'C' } else { b'S' };
        aad[1..9].copy_from_slice(&counter.to_be_bytes());
        aad
    }

    pub fn encrypt_payload<T: Serialize>(&mut self, value: &T) -> Result<Vec<u8>> {
        let mut plaintext = Vec::new();
        ciborium::into_writer(value, &mut plaintext)
            .map_err(|e| CoucouError::Protocol(format!("ble cbor encode: {e}")))?;
        let mut nonce = [0u8; 24];
        OsRng.fill_bytes(&mut nonce);
        let cipher = XChaCha20Poly1305::new((&self.key).into());
        let counter = self.tx_counter;
        let next_counter = self
            .tx_counter
            .checked_add(1)
            .ok_or_else(|| CoucouError::Crypto("ble tx counter exhausted".into()))?;
        let aad = Self::frame_aad(self.is_client, counter);
        let ct = cipher
            .encrypt(
                XNonce::from_slice(&nonce),
                chacha20poly1305::aead::Payload {
                    msg: &plaintext,
                    aad: &aad,
                },
            )
            .map_err(|_| CoucouError::Crypto("ble encrypt failed".into()))?;
        plaintext.zeroize();
        self.tx_counter = next_counter;

        let frame = BleEncryptedFrame {
            counter,
            nonce,
            ciphertext: ct,
        };
        let mut out = Vec::new();
        ciborium::into_writer(&frame, &mut out)
            .map_err(|e| CoucouError::Protocol(format!("ble frame encode: {e}")))?;
        if out.len() > MAX_BLE_FRAME_BYTES {
            return Err(CoucouError::Protocol("ble frame exceeds 4 KiB cap".into()));
        }
        Ok(out)
    }

    pub fn decrypt_payload<T: for<'de> Deserialize<'de>>(&mut self, raw: &[u8]) -> Result<T> {
        if raw.is_empty() || raw.len() > MAX_BLE_FRAME_BYTES {
            return Err(CoucouError::Protocol("invalid ble frame length".into()));
        }
        let frame: BleEncryptedFrame = ciborium::from_reader(raw)
            .map_err(|e| CoucouError::Protocol(format!("ble frame decode: {e}")))?;
        if frame.counter < self.rx_counter {
            return Err(CoucouError::Unauthorized("replayed ble frame counter".into()));
        }
        let next_rx = frame
            .counter
            .checked_add(1)
            .ok_or_else(|| CoucouError::Unauthorized("ble rx counter overflow".into()))?;
        let cipher = XChaCha20Poly1305::new((&self.key).into());
        // Expect peer's direction tag (opposite of `self.is_client`).
        let aad = Self::frame_aad(!self.is_client, frame.counter);
        let mut plaintext = cipher
            .decrypt(
                XNonce::from_slice(&frame.nonce),
                chacha20poly1305::aead::Payload {
                    msg: &frame.ciphertext,
                    aad: &aad,
                },
            )
            .map_err(|_| CoucouError::Crypto("ble decrypt failed".into()))?;
        let decoded: Result<T> = ciborium::from_reader(plaintext.as_slice())
            .map_err(|e| CoucouError::Protocol(format!("ble payload decode: {e}")));
        plaintext.zeroize();
        let value = decoded?;
        self.rx_counter = next_rx;
        Ok(value)
    }

    /// Server-side security guard: blocks every privileged command until physical Green press.
    pub fn ensure_confirmed_for(&self, cmd: &BleCommand) -> Result<()> {
        if self.confirmed || matches!(cmd, BleCommand::CheckConfirmation) {
            return Ok(());
        }
        Err(CoucouError::Unauthorized(
            "Appuyez d'abord sur le bouton Vert de la boîte pour confirmer les couleurs.".into(),
        ))
    }
}

/// Phone-side ephemeral BLE handshake state.
pub struct BleClientHandshake {
    eph_sk: X25519StaticSecret,
    eph_pk: [u8; 32],
}

/// Result returned to the phone after verifying `BleServerHello`.
pub struct BleClientHandshakeResult {
    pub session: BleSession,
    pub sas: SasColorDuo,
    pub box_node_id: [u8; 32],
    pub box_name: String,
    pub has_existing_admin: bool,
}

impl BleClientHandshake {
    /// Generates a fresh ephemeral X25519 keypair and serializes `BleClientHello`.
    pub fn start() -> Result<(Self, Vec<u8>)> {
        let mut eph_bytes = [0u8; 32];
        OsRng.fill_bytes(&mut eph_bytes);
        let eph_sk = X25519StaticSecret::from(eph_bytes);
        eph_bytes.zeroize();
        let eph_pk = X25519PublicKey::from(&eph_sk).to_bytes();

        let hello = BleClientHello {
            protocol_version: BLE_PROTOCOL_VERSION,
            phone_ephemeral_pk: eph_pk,
            palette_v3: true,
        };
        let mut raw = Vec::new();
        ciborium::into_writer(&hello, &mut raw)
            .map_err(|e| CoucouError::Protocol(format!("ble hello encode: {e}")))?;
        Ok((Self { eph_sk, eph_pk }, raw))
    }

    /// Verifies the box's `BleHandshakeReply`, derives the shared encrypted `BleSession`,
    /// and computes the visual 2-color `SasColorDuo` to display to the parent.
    pub fn finish(self, reply_bytes: &[u8]) -> Result<BleClientHandshakeResult> {
        if reply_bytes.is_empty() || reply_bytes.len() > MAX_BLE_FRAME_BYTES {
            return Err(CoucouError::Protocol("invalid ble server reply length".into()));
        }
        let reply: BleHandshakeReply = ciborium::from_reader(reply_bytes)
            .map_err(|e| CoucouError::Protocol(format!("ble server reply decode: {e}")))?;

        let server_hello = match reply {
            BleHandshakeReply::Challenge(h) => h,
            BleHandshakeReply::Rejected { reason } => return Err(CoucouError::Unauthorized(reason)),
            BleHandshakeReply::RateLimited { retry_after_secs } => {
                return Err(CoucouError::RateLimited { retry_after_secs });
            }
        };

        if server_hello.protocol_version != BLE_PROTOCOL_VERSION {
            return Err(CoucouError::Protocol(format!(
                "unsupported BLE protocol version {}",
                server_hello.protocol_version
            )));
        }

        let vk = VerifyingKey::from_bytes(&server_hello.box_node_id)
            .map_err(|_| CoucouError::Crypto("invalid box Ed25519 public key".into()))?;
        let sig_bytes: [u8; 64] = server_hello
            .signature
            .as_slice()
            .try_into()
            .map_err(|_| CoucouError::Crypto("invalid server hello signature length".into()))?;
        let sig = Signature::from_bytes(&sig_bytes);
        let transcript = server_hello_transcript(
            server_hello.protocol_version,
            &self.eph_pk,
            &server_hello.box_ephemeral_pk,
            &server_hello.box_node_id,
            &server_hello.box_name,
            server_hello.has_existing_admin,
            server_hello.palette_v3,
        );
        vk.verify_strict(&transcript, &sig)
            .map_err(|_| CoucouError::Unauthorized("invalid box BLE signature".into()))?;

        let shared = self
            .eph_sk
            .diffie_hellman(&X25519PublicKey::from(server_hello.box_ephemeral_pk));
        if !shared.was_contributory() {
            return Err(CoucouError::Crypto(
                "non-contributory box BLE X25519 key".into(),
            ));
        }
        let key = derive_key(shared.as_bytes(), &transcript, DOMAIN_BLE_SESSION)?;
        let sas = SasColorDuo::derive_with_palette(
            &self.eph_pk,
            &server_hello.box_ephemeral_pk,
            &server_hello.box_node_id,
            server_hello.palette_v3,
        );

        Ok(BleClientHandshakeResult {
            session: BleSession {
                key,
                is_client: true,
                tx_counter: 0,
                rx_counter: 0,
                confirmed: false,
            },
            sas,
            box_node_id: server_hello.box_node_id,
            box_name: server_hello.box_name,
            has_existing_admin: server_hello.has_existing_admin,
        })
    }
}

/// Box-side BLE handshake gatekeeper with strict anti-neighbor rate-limiting.
pub struct BleHandshakeGate {
    identity: DeviceIdentity,
    consecutive_failures: u32,
    locked_until_utc: Option<i64>,
}

impl BleHandshakeGate {
    pub fn new(box_identity: &DeviceIdentity) -> Self {
        Self {
            identity: box_identity.clone(),
            consecutive_failures: 0,
            locked_until_utc: None,
        }
    }

    /// Processes an incoming `BleClientHello`, returning the CBOR `BleHandshakeReply`,
    /// an **unconfirmed** `BleSession` (locked until physical Green button press), and the `SasColorDuo`.
    pub fn accept_hello(
        &mut self,
        raw: &[u8],
        box_name: &str,
        has_existing_admin: bool,
        now_utc: i64,
    ) -> Result<(Vec<u8>, BleSession, SasColorDuo)> {
        if let Some(until) = self.locked_until_utc {
            if now_utc < until {
                return Err(CoucouError::RateLimited {
                    retry_after_secs: (until - now_utc) as u64,
                });
            }
            self.locked_until_utc = None;
            self.consecutive_failures = 0;
        }

        if raw.is_empty() || raw.len() > MAX_BLE_FRAME_BYTES {
            self.record_failure(now_utc);
            return Err(CoucouError::Protocol("invalid ble hello size".into()));
        }

        let hello: BleClientHello = match ciborium::from_reader::<BleClientHello, _>(raw) {
            Ok(h) if h.protocol_version == BLE_PROTOCOL_VERSION => h,
            Ok(h) => {
                self.record_failure(now_utc);
                return Err(CoucouError::Protocol(format!(
                    "unsupported ble protocol version {}",
                    h.protocol_version
                )));
            }
            Err(e) => {
                self.record_failure(now_utc);
                return Err(CoucouError::Protocol(format!("malformed ble hello: {e}")));
            }
        };

        let mut eph_bytes = [0u8; 32];
        OsRng.fill_bytes(&mut eph_bytes);
        let box_eph_sk = X25519StaticSecret::from(eph_bytes);
        eph_bytes.zeroize();
        let box_eph_pk = X25519PublicKey::from(&box_eph_sk).to_bytes();
        let box_node_id = self.identity.node_id();

        let shared = box_eph_sk.diffie_hellman(&X25519PublicKey::from(hello.phone_ephemeral_pk));
        if !shared.was_contributory() {
            self.record_failure(now_utc);
            return Err(CoucouError::Crypto(
                "non-contributory phone BLE X25519 key".into(),
            ));
        }

        let bounded_name: String = box_name.trim().chars().take(64).collect();
        let use_v3 = hello.palette_v3;
        let transcript = server_hello_transcript(
            BLE_PROTOCOL_VERSION,
            &hello.phone_ephemeral_pk,
            &box_eph_pk,
            &box_node_id,
            &bounded_name,
            has_existing_admin,
            use_v3,
        );
        let signature = self.identity.signing_key().sign(&transcript).to_bytes().to_vec();

        let key = derive_key(shared.as_bytes(), &transcript, DOMAIN_BLE_SESSION)?;
        let sas = SasColorDuo::derive_with_palette(
            &hello.phone_ephemeral_pk,
            &box_eph_pk,
            &box_node_id,
            use_v3,
        );

        let reply = BleHandshakeReply::Challenge(BleServerHello {
            protocol_version: BLE_PROTOCOL_VERSION,
            box_ephemeral_pk: box_eph_pk,
            box_node_id,
            box_name: bounded_name,
            has_existing_admin,
            signature,
            palette_v3: use_v3,
        });
        let mut reply_bytes = Vec::new();
        ciborium::into_writer(&reply, &mut reply_bytes)
            .map_err(|e| CoucouError::Protocol(format!("ble reply encode: {e}")))?;

        Ok((
            reply_bytes,
            BleSession {
                key,
                is_client: false,
                tx_counter: 0,
                rx_counter: 0,
                confirmed: false,
            },
            sas,
        ))
    }

    /// Encodes a structured rejection or rate-limit reply for wire transmission.
    pub fn encode_error_reply(err: &CoucouError) -> Vec<u8> {
        let reply = match err {
            CoucouError::RateLimited { retry_after_secs } => BleHandshakeReply::RateLimited {
                retry_after_secs: *retry_after_secs,
            },
            other => BleHandshakeReply::Rejected {
                reason: other.to_string(),
            },
        };
        let mut out = Vec::new();
        let _ = ciborium::into_writer(&reply, &mut out);
        out
    }

    /// Called when the physical user presses Red to reject or the 30 s confirmation window expires.
    pub fn record_failure(&mut self, now_utc: i64) {
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        if self.consecutive_failures >= MAX_BLE_FAILED_ATTEMPTS {
            self.locked_until_utc = Some(now_utc + BLE_LOCKOUT_SECS);
        }
    }

    /// Called when the physical user confirms with the Green button.
    pub fn reset_failures(&mut self) {
        self.consecutive_failures = 0;
        self.locked_until_utc = None;
    }
}

fn server_hello_transcript(
    protocol_version: u8,
    phone_eph_pk: &[u8; 32],
    box_eph_pk: &[u8; 32],
    box_node_id: &[u8; 32],
    box_name: &str,
    has_existing_admin: bool,
    palette_v3: bool,
) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(DOMAIN_BLE_SERVER_HELLO);
    hasher.update([protocol_version]);
    hasher.update(phone_eph_pk);
    hasher.update(box_eph_pk);
    hasher.update(box_node_id);
    hasher.update((box_name.len() as u32).to_be_bytes());
    hasher.update(box_name.as_bytes());
    hasher.update([u8::from(has_existing_admin), u8::from(palette_v3)]);
    hasher.finalize().into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_qr_ble_sas_handshake_and_physical_confirm_gate() -> Result<()> {
        let box_id = DeviceIdentity::generate();
        let mut gate = BleHandshakeGate::new(&box_id);

        let (client_hs, hello_bytes) = BleClientHandshake::start()?;
        let (reply_bytes, mut box_sess, box_sas) =
            gate.accept_hello(&hello_bytes, "Boîte de Léo", false, 1_000)?;
        let phone_res = client_hs.finish(&reply_bytes)?;

        // Both sides MUST compute the exact same 2-color SAS with left != right!
        assert_eq!(box_sas, phone_res.sas);
        assert_ne!(box_sas.left, box_sas.right);
        assert_eq!(phone_res.box_node_id, box_id.node_id());
        assert!(!phone_res.has_existing_admin);

        let mut phone_sess = phone_res.session;

        // Before physical Green press, privileged commands MUST be blocked!
        let scan_wire = phone_sess.encrypt_payload(&BleCommand::ScanWifi)?;
        let cmd: BleCommand = box_sess.decrypt_payload(&scan_wire)?;
        assert!(box_sess.ensure_confirmed_for(&cmd).is_err());

        // CheckConfirmation is allowed before confirmation.
        let poll_wire = phone_sess.encrypt_payload(&BleCommand::CheckConfirmation)?;
        let poll_cmd: BleCommand = box_sess.decrypt_payload(&poll_wire)?;
        assert!(box_sess.ensure_confirmed_for(&poll_cmd).is_ok());

        // Once physical Green button is pressed, ScanWifi succeeds and replay is blocked.
        box_sess.mark_confirmed();
        let scan_wire2 = phone_sess.encrypt_payload(&BleCommand::ScanWifi)?;
        let cmd2: BleCommand = box_sess.decrypt_payload(&scan_wire2)?;
        assert!(box_sess.ensure_confirmed_for(&cmd2).is_ok());
        assert!(box_sess.decrypt_payload::<BleCommand>(&scan_wire2).is_err());
        Ok(())
    }
}
