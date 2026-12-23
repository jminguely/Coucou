//! Encrypted BLE GATT onboarding protocol with physical QR secret authentication
//! and anti-neighbor rate limiting (5 failures -> 60 s lockout).
//!
//! Used identically over BlueZ GATT on Raspberry Pi 3B and over the
//! `#if DEBUG && targetEnvironment(simulator)` local loopback in Xcode.

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use chacha20poly1305::{
    XChaCha20Poly1305, XNonce,
    aead::{Aead, KeyInit},
};
use hmac::{Hmac, Mac};
use rand::RngCore;
use rand::rngs::OsRng;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use subtle::ConstantTimeEq;
use x25519_dalek::{PublicKey as X25519PublicKey, StaticSecret as X25519StaticSecret};
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::{
    CoucouError, Result,
    crypto::{DeviceIdentity, PeerIdentityCard, derive_key},
};

type HmacSha256 = Hmac<Sha256>;

/// Maximum BLE GATT frame payload size (4 KiB).
pub const MAX_BLE_FRAME_BYTES: usize = 4096;

/// Max consecutive failed BLE handshakes before triggering lockout.
pub const MAX_BLE_FAILED_ATTEMPTS: u32 = 5;

/// Lockout duration after `MAX_BLE_FAILED_ATTEMPTS` failures (seconds).
pub const BLE_LOCKOUT_SECS: i64 = 60;

const DOMAIN_BLE_SESSION: &[u8] = b"coucou-v1-ble-session";

/// Physical QR payload printed on the underside of each Coucou box.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoxSetupQr {
    pub ble_name: String,
    pub box_x25519_pk: [u8; 32],
    pub secret: [u8; 16],
}

impl BoxSetupQr {
    pub fn generate(ble_name: impl Into<String>, box_identity: &DeviceIdentity) -> Self {
        let mut secret = [0u8; 16];
        OsRng.fill_bytes(&mut secret);
        Self {
            ble_name: ble_name.into(),
            box_x25519_pk: box_identity.x25519_public_bytes(),
            secret,
        }
    }

    pub fn to_uri(&self) -> String {
        format!(
            "coucou://setup/v1?ble={}&pk={}&secret={}",
            self.ble_name,
            URL_SAFE_NO_PAD.encode(self.box_x25519_pk),
            URL_SAFE_NO_PAD.encode(self.secret),
        )
    }

    pub fn from_uri(uri: &str) -> Result<Self> {
        let query = uri
            .strip_prefix("coucou://setup/v1?")
            .ok_or_else(|| CoucouError::Protocol("invalid setup QR prefix".into()))?;
        let mut ble_name = None;
        let mut pk_raw = None;
        let mut secret_raw = None;
        for part in query.split('&') {
            if let Some((k, v)) = part.split_once('=') {
                match k {
                    "ble" => ble_name = Some(v.to_string()),
                    "pk" => pk_raw = Some(v),
                    "secret" => secret_raw = Some(v),
                    _ => {}
                }
            }
        }
        let ble_name = ble_name.ok_or_else(|| CoucouError::Protocol("missing ble name".into()))?;
        let pk_bytes = URL_SAFE_NO_PAD
            .decode(pk_raw.ok_or_else(|| CoucouError::Protocol("missing box pk".into()))?)
            .map_err(|e| CoucouError::Protocol(format!("invalid pk b64: {e}")))?;
        let secret_bytes = URL_SAFE_NO_PAD
            .decode(secret_raw.ok_or_else(|| CoucouError::Protocol("missing secret".into()))?)
            .map_err(|e| CoucouError::Protocol(format!("invalid secret b64: {e}")))?;
        let box_x25519_pk: [u8; 32] = pk_bytes
            .try_into()
            .map_err(|_| CoucouError::Protocol("invalid box pk length".into()))?;
        let secret: [u8; 16] = secret_bytes
            .try_into()
            .map_err(|_| CoucouError::Protocol("invalid secret length".into()))?;
        Ok(Self {
            ble_name,
            box_x25519_pk,
            secret,
        })
    }
}

/// Unencrypted initial client hello authenticating against the physical box QR secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BleClientHello {
    pub phone_ephemeral_pk: [u8; 32],
    pub proof_hmac: [u8; 32],
}

/// Encrypted envelope exchanged after the BLE handshake succeeds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BleEncryptedFrame {
    pub counter: u64,
    pub nonce: [u8; 24],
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
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct BleSession {
    key: [u8; 32],
    tx_counter: u64,
    rx_counter: u64,
}

impl BleSession {
    pub fn encrypt_payload<T: Serialize>(&mut self, value: &T) -> Result<Vec<u8>> {
        let mut plaintext = Vec::new();
        ciborium::into_writer(value, &mut plaintext)
            .map_err(|e| CoucouError::Protocol(format!("ble cbor encode: {e}")))?;
        let mut nonce = [0u8; 24];
        OsRng.fill_bytes(&mut nonce);
        let cipher = XChaCha20Poly1305::new((&self.key).into());
        let counter = self.tx_counter;
        self.tx_counter = self.tx_counter.saturating_add(1);
        let ct = cipher
            .encrypt(
                XNonce::from_slice(&nonce),
                chacha20poly1305::aead::Payload {
                    msg: &plaintext,
                    aad: &counter.to_be_bytes(),
                },
            )
            .map_err(|_| CoucouError::Crypto("ble encrypt failed".into()))?;
        plaintext.zeroize();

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
        let cipher = XChaCha20Poly1305::new((&self.key).into());
        let plaintext = cipher
            .decrypt(
                XNonce::from_slice(&frame.nonce),
                chacha20poly1305::aead::Payload {
                    msg: &frame.ciphertext,
                    aad: &frame.counter.to_be_bytes(),
                },
            )
            .map_err(|_| CoucouError::Crypto("ble decrypt failed".into()))?;
        self.rx_counter = frame.counter.saturating_add(1);
        ciborium::from_reader(plaintext.as_slice())
            .map_err(|e| CoucouError::Protocol(format!("ble payload decode: {e}")))
    }
}

/// Phone-side handshake initiator from a scanned `BoxSetupQr`.
pub fn initiate_ble_handshake(qr: &BoxSetupQr) -> Result<(Vec<u8>, BleSession)> {
    let mut eph_bytes = [0u8; 32];
    OsRng.fill_bytes(&mut eph_bytes);
    let eph_sk = X25519StaticSecret::from(eph_bytes);
    eph_bytes.zeroize();
    let eph_pk = X25519PublicKey::from(&eph_sk).to_bytes();

    let proof_hmac = compute_qr_proof(&qr.secret, &eph_pk, &qr.box_x25519_pk)?;
    let shared = eph_sk.diffie_hellman(&X25519PublicKey::from(qr.box_x25519_pk));
    let key = derive_key(shared.as_bytes(), &qr.secret, DOMAIN_BLE_SESSION)?;

    let hello = BleClientHello {
        phone_ephemeral_pk: eph_pk,
        proof_hmac,
    };
    let mut raw = Vec::new();
    ciborium::into_writer(&hello, &mut raw)
        .map_err(|e| CoucouError::Protocol(format!("ble hello encode: {e}")))?;
    Ok((
        raw,
        BleSession {
            key,
            tx_counter: 0,
            rx_counter: 0,
        },
    ))
}

/// Box-side BLE handshake gatekeeper with strict anti-neighbor rate-limiting.
pub struct BleHandshakeGate {
    box_x25519_secret: [u8; 32],
    box_x25519_pk: [u8; 32],
    qr_secret: [u8; 16],
    consecutive_failures: u32,
    locked_until_utc: Option<i64>,
}

impl BleHandshakeGate {
    pub fn new(box_identity: &DeviceIdentity, qr_secret: [u8; 16]) -> Self {
        let raw = box_identity.to_raw_bytes();
        let mut box_x25519_secret = [0u8; 32];
        box_x25519_secret.copy_from_slice(&raw[32..64]);
        Self {
            box_x25519_secret,
            box_x25519_pk: box_identity.x25519_public_bytes(),
            qr_secret,
            consecutive_failures: 0,
            locked_until_utc: None,
        }
    }

    /// Validates an incoming `BleClientHello` and returns an established `BleSession`.
    pub fn accept_hello(&mut self, raw: &[u8], now_utc: i64) -> Result<BleSession> {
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

        let hello: BleClientHello = match ciborium::from_reader(raw) {
            Ok(h) => h,
            Err(e) => {
                self.record_failure(now_utc);
                return Err(CoucouError::Protocol(format!("malformed ble hello: {e}")));
            }
        };

        let expected = compute_qr_proof(&self.qr_secret, &hello.phone_ephemeral_pk, &self.box_x25519_pk)?;
        if !bool::from(expected.ct_eq(&hello.proof_hmac)) {
            self.record_failure(now_utc);
            return Err(CoucouError::Unauthorized("invalid BLE QR secret proof".into()));
        }

        self.consecutive_failures = 0;
        let sk = X25519StaticSecret::from(self.box_x25519_secret);
        let shared = sk.diffie_hellman(&X25519PublicKey::from(hello.phone_ephemeral_pk));
        let key = derive_key(shared.as_bytes(), &self.qr_secret, DOMAIN_BLE_SESSION)?;
        Ok(BleSession {
            key,
            tx_counter: 0,
            rx_counter: 0,
        })
    }

    fn record_failure(&mut self, now_utc: i64) {
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        if self.consecutive_failures >= MAX_BLE_FAILED_ATTEMPTS {
            self.locked_until_utc = Some(now_utc + BLE_LOCKOUT_SECS);
        }
    }
}

fn compute_qr_proof(
    secret: &[u8; 16],
    phone_eph_pk: &[u8; 32],
    box_pk: &[u8; 32],
) -> Result<[u8; 32]> {
    let mut mac = <HmacSha256 as Mac>::new_from_slice(secret)
        .map_err(|_| CoucouError::Crypto("hmac init failed".into()))?;
    mac.update(DOMAIN_BLE_SESSION);
    mac.update(phone_eph_pk);
    mac.update(box_pk);
    let out: [u8; 32] = mac.finalize().into_bytes().into();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qr_and_encrypted_ble_session_roundtrip() -> Result<()> {
        let box_id = DeviceIdentity::generate();
        let qr = BoxSetupQr::generate("Coucou-4821", &box_id);
        let parsed = BoxSetupQr::from_uri(&qr.to_uri())?;
        assert_eq!(qr, parsed);

        let mut gate = BleHandshakeGate::new(&box_id, qr.secret);
        let (hello_bytes, mut phone_sess) = initiate_ble_handshake(&parsed)?;
        let mut box_sess = gate.accept_hello(&hello_bytes, 1_000)?;

        let wire = phone_sess.encrypt_payload(&BleCommand::ScanWifi)?;
        let cmd: BleCommand = box_sess.decrypt_payload(&wire)?;
        assert_eq!(cmd, BleCommand::ScanWifi);

        // Replaying the same BLE frame must fail.
        assert!(box_sess.decrypt_payload::<BleCommand>(&wire).is_err());
        Ok(())
    }
}
