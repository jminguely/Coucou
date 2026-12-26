use chacha20poly1305::{
    XChaCha20Poly1305, XNonce,
    aead::{Aead, KeyInit, Payload},
};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use hkdf::Hkdf;
use rand::RngCore;
use rand::rngs::OsRng;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;
use x25519_dalek::{PublicKey as X25519PublicKey, StaticSecret as X25519StaticSecret};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::{CoucouError, Result};

const DOMAIN_IDENTITY_CARD: &[u8] = b"coucou-v1-identity-card";
const DOMAIN_VOICE_ENVELOPE: &[u8] = b"coucou-v1-voice-envelope";
const DOMAIN_VOICE_SIG: &[u8] = b"coucou-v1-voice-sig";
const DOMAIN_DELIVERY_ACK: &[u8] = b"coucou-v1-delivery-ack";
const DOMAIN_AT_REST: &[u8] = b"coucou-v1-inbox-at-rest";

/// Kind of physical or mobile Coucou endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DeviceKind {
    Box,
    Phone,
}

/// Delivery acknowledgement state for a voice message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AckStatus {
    Received,
    Played,
}

/// Persistent cryptographic identity of a Coucou box or companion phone.
///
/// The Ed25519 public key doubles as the `iroh` P2P `EndpointId`.
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct DeviceIdentity {
    ed25519_seed: [u8; 32],
    x25519_secret: [u8; 32],
}

impl std::fmt::Debug for DeviceIdentity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeviceIdentity")
            .field("node_id", &hex::encode(self.node_id()))
            .finish_non_exhaustive()
    }
}

impl DeviceIdentity {
    /// Generates a fresh identity using the OS CSPRNG.
    pub fn generate() -> Self {
        let mut ed25519_seed = [0u8; 32];
        let mut x25519_secret = [0u8; 32];
        OsRng.fill_bytes(&mut ed25519_seed);
        OsRng.fill_bytes(&mut x25519_secret);
        Self {
            ed25519_seed,
            x25519_secret,
        }
    }

    /// Restores an identity from persisted raw 64-byte key material.
    pub fn from_raw_bytes(bytes: &[u8]) -> Result<Self> {
        if bytes.len() != 64 {
            return Err(CoucouError::Crypto(format!(
                "invalid identity key length: expected 64, got {}",
                bytes.len()
            )));
        }
        let mut ed25519_seed = [0u8; 32];
        let mut x25519_secret = [0u8; 32];
        ed25519_seed.copy_from_slice(&bytes[0..32]);
        x25519_secret.copy_from_slice(&bytes[32..64]);
        Ok(Self {
            ed25519_seed,
            x25519_secret,
        })
    }

    /// Serializes raw secret key bytes for secure local storage (Keychain / chmod 0600 file).
    pub fn to_raw_bytes(&self) -> Zeroizing<[u8; 64]> {
        let mut out = Zeroizing::new([0u8; 64]);
        out[0..32].copy_from_slice(&self.ed25519_seed);
        out[32..64].copy_from_slice(&self.x25519_secret);
        out
    }

    pub fn signing_key(&self) -> SigningKey {
        SigningKey::from_bytes(&self.ed25519_seed)
    }

    pub fn iroh_secret_key(&self) -> iroh::SecretKey {
        iroh::SecretKey::from_bytes(&self.ed25519_seed)
    }

    pub fn node_id(&self) -> [u8; 32] {
        self.signing_key().verifying_key().to_bytes()
    }

    pub fn node_id_hex(&self) -> String {
        hex::encode(self.node_id())
    }

    pub fn x25519_static_secret(&self) -> X25519StaticSecret {
        X25519StaticSecret::from(self.x25519_secret)
    }

    pub fn x25519_public_bytes(&self) -> [u8; 32] {
        let sk = self.x25519_static_secret();
        X25519PublicKey::from(&sk).to_bytes()
    }

    /// Creates a self-signed identity card binding the Ed25519 NodeId to the X25519 public key.
    pub fn signed_card(&self, display_name: impl Into<String>, device_kind: DeviceKind) -> PeerIdentityCard {
        let display_name = display_name.into();
        let node_id = self.node_id();
        let x25519_pk = self.x25519_public_bytes();
        let digest = identity_card_digest(&node_id, &x25519_pk, &display_name, device_kind);
        let sig = self.signing_key().sign(&digest).to_bytes().to_vec();
        PeerIdentityCard {
            node_id,
            x25519_pk,
            display_name,
            device_kind,
            sig,
        }
    }
}

/// Public signed identity card exchanged during BLE onboarding or QR/link pairing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerIdentityCard {
    pub node_id: [u8; 32],
    pub x25519_pk: [u8; 32],
    pub display_name: String,
    pub device_kind: DeviceKind,
    pub sig: Vec<u8>,
}

impl PeerIdentityCard {
    /// Verifies that `sig` is a valid Ed25519 signature by `node_id` over this card's fields.
    pub fn verify(&self) -> Result<()> {
        let vk = VerifyingKey::from_bytes(&self.node_id)
            .map_err(|e| CoucouError::Crypto(format!("invalid Ed25519 public key: {e}")))?;
        let sig = parse_ed25519_sig(&self.sig)?;
        let digest = identity_card_digest(
            &self.node_id,
            &self.x25519_pk,
            &self.display_name,
            self.device_kind,
        );
        vk.verify_strict(&digest, &sig)
            .map_err(|_| CoucouError::Crypto("invalid identity card signature".into()))
    }
}

fn identity_card_digest(
    node_id: &[u8; 32],
    x25519_pk: &[u8; 32],
    display_name: &str,
    device_kind: DeviceKind,
) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(DOMAIN_IDENTITY_CARD);
    h.update(node_id);
    h.update(x25519_pk);
    h.update((display_name.len() as u32).to_be_bytes());
    h.update(display_name.as_bytes());
    h.update([match device_kind {
        DeviceKind::Box => 1u8,
        DeviceKind::Phone => 2u8,
    }]);
    h.finalize().into()
}

/// Plaintext payload sealed inside a `VoiceEnvelope`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoicePayload {
    pub format_version: u8,
    pub duration_ms: u32,
    #[serde(with = "serde_bytes")]
    pub waveform_peaks: Vec<u8>,
    #[serde(with = "serde_bytes")]
    pub audio_bytes: Vec<u8>,
}

/// Double-authenticated E2EE voice message envelope.
///
/// Uses fresh ephemeral X25519 per message (sender forward secrecy),
/// XChaCha20-Poly1305 with bound metadata AAD, and an Ed25519 sender signature.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceEnvelope {
    pub msg_id: Uuid,
    pub sender_id: [u8; 32],
    pub recipient_id: [u8; 32],
    pub created_at_utc: i64,
    pub duration_ms: u32,
    pub ephemeral_x25519_pk: [u8; 32],
    pub nonce: [u8; 24],
    #[serde(with = "serde_bytes")]
    pub ciphertext: Vec<u8>,
    #[serde(with = "serde_bytes")]
    pub sig: Vec<u8>,
}

impl VoiceEnvelope {
    /// Seals a `VoicePayload` for `recipient` and signs the envelope as `sender`.
    pub fn seal(
        sender: &DeviceIdentity,
        recipient_node_id: [u8; 32],
        recipient_x25519_pk: [u8; 32],
        msg_id: Uuid,
        created_at_utc: i64,
        payload: &VoicePayload,
    ) -> Result<Self> {
        let mut eph_bytes = [0u8; 32];
        OsRng.fill_bytes(&mut eph_bytes);
        let eph_sk = X25519StaticSecret::from(eph_bytes);
        eph_bytes.zeroize();
        let eph_pk = X25519PublicKey::from(&eph_sk).to_bytes();

        let shared = eph_sk.diffie_hellman(&X25519PublicKey::from(recipient_x25519_pk));
        if !shared.was_contributory() {
            return Err(CoucouError::Crypto(
                "non-contributory recipient X25519 public key".into(),
            ));
        }
        let mut aead_key = derive_key(shared.as_bytes(), msg_id.as_bytes(), DOMAIN_VOICE_ENVELOPE)?;

        let mut nonce = [0u8; 24];
        OsRng.fill_bytes(&mut nonce);

        let mut plaintext = Vec::new();
        ciborium::into_writer(payload, &mut plaintext)
            .map_err(|e| CoucouError::Protocol(format!("cbor encode payload: {e}")))?;

        let sender_id = sender.node_id();
        let aad = voice_aad(&msg_id, &sender_id, &recipient_node_id, created_at_utc, payload.duration_ms);
        let cipher = XChaCha20Poly1305::new((&aead_key).into());
        aead_key.zeroize();
        let ciphertext = cipher
            .encrypt(
                XNonce::from_slice(&nonce),
                Payload {
                    msg: &plaintext,
                    aad: &aad,
                },
            )
            .map_err(|_| CoucouError::Crypto("voice envelope encryption failed".into()))?;
        plaintext.zeroize();

        let digest = voice_sig_digest(
            &msg_id,
            &sender_id,
            &recipient_node_id,
            created_at_utc,
            payload.duration_ms,
            &eph_pk,
            &nonce,
            &ciphertext,
        );
        let sig = sender.signing_key().sign(&digest).to_bytes().to_vec();

        Ok(Self {
            msg_id,
            sender_id,
            recipient_id: recipient_node_id,
            created_at_utc,
            duration_ms: payload.duration_ms,
            ephemeral_x25519_pk: eph_pk,
            nonce,
            ciphertext,
            sig,
        })
    }

    /// Verifies the sender signature and decrypts the sealed `VoicePayload` as `recipient`.
    pub fn open(
        &self,
        recipient: &DeviceIdentity,
        expected_sender_id: &[u8; 32],
    ) -> Result<VoicePayload> {
        if self.sender_id != *expected_sender_id {
            return Err(CoucouError::Unauthorized("sender id mismatch".into()));
        }
        if self.recipient_id != recipient.node_id() {
            return Err(CoucouError::Unauthorized("envelope not addressed to this device".into()));
        }

        // Verify signature before performing DH or AEAD decryption.
        self.verify_signature()?;

        let shared = recipient
            .x25519_static_secret()
            .diffie_hellman(&X25519PublicKey::from(self.ephemeral_x25519_pk));
        if !shared.was_contributory() {
            return Err(CoucouError::Crypto(
                "non-contributory ephemeral X25519 public key".into(),
            ));
        }
        let mut aead_key = derive_key(shared.as_bytes(), self.msg_id.as_bytes(), DOMAIN_VOICE_ENVELOPE)?;
        let aad = voice_aad(
            &self.msg_id,
            &self.sender_id,
            &self.recipient_id,
            self.created_at_utc,
            self.duration_ms,
        );
        let cipher = XChaCha20Poly1305::new((&aead_key).into());
        aead_key.zeroize();
        let mut plaintext = cipher
            .decrypt(
                XNonce::from_slice(&self.nonce),
                Payload {
                    msg: &self.ciphertext,
                    aad: &aad,
                },
            )
            .map_err(|_| CoucouError::Crypto("voice envelope decryption failed".into()))?;

        let payload_res: Result<VoicePayload> = ciborium::from_reader(plaintext.as_slice())
            .map_err(|e| CoucouError::Protocol(format!("cbor decode payload: {e}")));
        plaintext.zeroize();
        let payload = payload_res?;
        if payload.format_version != 1 {
            return Err(CoucouError::Protocol(format!(
                "unsupported voice payload format_version {}",
                payload.format_version
            )));
        }
        if payload.duration_ms != self.duration_ms {
            return Err(CoucouError::Crypto("voice payload duration mismatch".into()));
        }
        Ok(payload)
    }

    /// Verifies the Ed25519 signature of this envelope without requiring decryption keys.
    pub fn verify_signature(&self) -> Result<()> {
        let vk = VerifyingKey::from_bytes(&self.sender_id)
            .map_err(|e| CoucouError::Crypto(format!("invalid sender key: {e}")))?;
        let sig = parse_ed25519_sig(&self.sig)?;
        let digest = voice_sig_digest(
            &self.msg_id,
            &self.sender_id,
            &self.recipient_id,
            self.created_at_utc,
            self.duration_ms,
            &self.ephemeral_x25519_pk,
            &self.nonce,
            &self.ciphertext,
        );
        vk.verify_strict(&digest, &sig)
            .map_err(|_| CoucouError::Crypto("invalid voice envelope signature".into()))
    }
}

/// Signed delivery/playback receipt sent back to the original message sender.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeliveryAck {
    pub msg_id: Uuid,
    pub ack_sender_id: [u8; 32],
    pub status: AckStatus,
    pub timestamp_utc: i64,
    pub sig: Vec<u8>,
}

impl DeliveryAck {
    pub fn sign(signer: &DeviceIdentity, msg_id: Uuid, status: AckStatus, timestamp_utc: i64) -> Self {
        let ack_sender_id = signer.node_id();
        let digest = ack_digest(&msg_id, &ack_sender_id, status, timestamp_utc);
        let sig = signer.signing_key().sign(&digest).to_bytes().to_vec();
        Self {
            msg_id,
            ack_sender_id,
            status,
            timestamp_utc,
            sig,
        }
    }

    pub fn verify(&self, expected_sender_id: &[u8; 32]) -> Result<()> {
        if self.ack_sender_id != *expected_sender_id {
            return Err(CoucouError::Unauthorized("ack sender mismatch".into()));
        }
        let vk = VerifyingKey::from_bytes(&self.ack_sender_id)
            .map_err(|e| CoucouError::Crypto(format!("invalid ack key: {e}")))?;
        let sig = parse_ed25519_sig(&self.sig)?;
        let digest = ack_digest(&self.msg_id, &self.ack_sender_id, self.status, self.timestamp_utc);
        vk.verify_strict(&digest, &sig)
            .map_err(|_| CoucouError::Crypto("invalid delivery ack signature".into()))
    }
}

/// Device-bound at-rest encryption for inbox blobs stored on the Pi's `/data` partition.
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct AtRestCipher {
    key: [u8; 32],
}

impl AtRestCipher {
    /// Derives an at-rest encryption key bound to both a local secret and hardware serial.
    pub fn new(local_secret: &[u8; 32], hardware_serial: &str) -> Result<Self> {
        let key = derive_key(local_secret, hardware_serial.as_bytes(), DOMAIN_AT_REST)?;
        Ok(Self { key })
    }

    /// Encrypts `plaintext` with a random 24-byte nonce prepended (`nonce || ciphertext`).
    pub fn encrypt_blob(&self, blob_id: &str, plaintext: &[u8]) -> Result<Vec<u8>> {
        let mut nonce = [0u8; 24];
        OsRng.fill_bytes(&mut nonce);
        let cipher = XChaCha20Poly1305::new((&self.key).into());
        let ct = cipher
            .encrypt(
                XNonce::from_slice(&nonce),
                Payload {
                    msg: plaintext,
                    aad: blob_id.as_bytes(),
                },
            )
            .map_err(|_| CoucouError::Crypto("at-rest encryption failed".into()))?;
        let mut out = Vec::with_capacity(24 + ct.len());
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&ct);
        Ok(out)
    }

    /// Decrypts a blob produced by `encrypt_blob`, validating integrity and `blob_id` AAD.
    pub fn decrypt_blob(&self, blob_id: &str, sealed: &[u8]) -> Result<Vec<u8>> {
        if sealed.len() < 24 + 16 {
            return Err(CoucouError::Crypto("at-rest blob truncated".into()));
        }
        let (nonce, ct) = sealed.split_at(24);
        let cipher = XChaCha20Poly1305::new((&self.key).into());
        cipher
            .decrypt(
                XNonce::from_slice(nonce),
                Payload {
                    msg: ct,
                    aad: blob_id.as_bytes(),
                },
            )
            .map_err(|_| CoucouError::Crypto("at-rest decryption failed".into()))
    }
}

pub(crate) fn derive_key(ikm: &[u8], salt: &[u8], info: &[u8]) -> Result<[u8; 32]> {
    let hk = Hkdf::<Sha256>::new(Some(salt), ikm);
    let mut okm = [0u8; 32];
    hk.expand(info, &mut okm)
        .map_err(|_| CoucouError::Crypto("hkdf expand failed".into()))?;
    Ok(okm)
}

pub(crate) fn parse_ed25519_sig(raw: &[u8]) -> Result<Signature> {
    let bytes: [u8; 64] = raw
        .try_into()
        .map_err(|_| CoucouError::Crypto(format!("invalid signature length: {}", raw.len())))?;
    Ok(Signature::from_bytes(&bytes))
}

fn voice_aad(
    msg_id: &Uuid,
    sender_id: &[u8; 32],
    recipient_id: &[u8; 32],
    created_at_utc: i64,
    duration_ms: u32,
) -> Vec<u8> {
    let mut aad = Vec::with_capacity(16 + 32 + 32 + 8 + 4);
    aad.extend_from_slice(msg_id.as_bytes());
    aad.extend_from_slice(sender_id);
    aad.extend_from_slice(recipient_id);
    aad.extend_from_slice(&created_at_utc.to_be_bytes());
    aad.extend_from_slice(&duration_ms.to_be_bytes());
    aad
}

#[allow(clippy::too_many_arguments)]
fn voice_sig_digest(
    msg_id: &Uuid,
    sender_id: &[u8; 32],
    recipient_id: &[u8; 32],
    created_at_utc: i64,
    duration_ms: u32,
    ephemeral_pk: &[u8; 32],
    nonce: &[u8; 24],
    ciphertext: &[u8],
) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(DOMAIN_VOICE_SIG);
    h.update(msg_id.as_bytes());
    h.update(sender_id);
    h.update(recipient_id);
    h.update(created_at_utc.to_be_bytes());
    h.update(duration_ms.to_be_bytes());
    h.update(ephemeral_pk);
    h.update(nonce);
    h.update((ciphertext.len() as u64).to_be_bytes());
    h.update(ciphertext);
    h.finalize().into()
}

fn ack_digest(
    msg_id: &Uuid,
    ack_sender_id: &[u8; 32],
    status: AckStatus,
    timestamp_utc: i64,
) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(DOMAIN_DELIVERY_ACK);
    h.update(msg_id.as_bytes());
    h.update(ack_sender_id);
    h.update([match status {
        AckStatus::Received => 1u8,
        AckStatus::Played => 2u8,
    }]);
    h.update(timestamp_utc.to_be_bytes());
    h.finalize().into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_card_roundtrip_and_tamper_rejection() -> Result<()> {
        let id = DeviceIdentity::generate();
        let mut card = id.signed_card("Boîte de Léo", DeviceKind::Box);
        card.verify()?;

        card.display_name = "Boîte pirate".into();
        assert!(card.verify().is_err());
        Ok(())
    }

    #[test]
    fn voice_envelope_seal_open_and_unique_nonces() -> Result<()> {
        let sender = DeviceIdentity::generate();
        let recipient = DeviceIdentity::generate();
        let payload = VoicePayload {
            format_version: 1,
            duration_ms: 4200,
            waveform_peaks: vec![10, 80, 120, 40],
            audio_bytes: b"OggS-simulated-opus-voice-data".to_vec(),
        };

        let env1 = VoiceEnvelope::seal(
            &sender,
            recipient.node_id(),
            recipient.x25519_public_bytes(),
            Uuid::now_v7(),
            1_700_000_000,
            &payload,
        )?;
        let env2 = VoiceEnvelope::seal(
            &sender,
            recipient.node_id(),
            recipient.x25519_public_bytes(),
            Uuid::now_v7(),
            1_700_000_001,
            &payload,
        )?;

        assert_ne!(env1.nonce, env2.nonce);
        assert_ne!(env1.ephemeral_x25519_pk, env2.ephemeral_x25519_pk);
        assert_ne!(env1.ciphertext, env2.ciphertext);

        let opened = env1.open(&recipient, &sender.node_id())?;
        assert_eq!(opened, payload);

        // Wrong recipient cannot decrypt.
        let intruder = DeviceIdentity::generate();
        assert!(env1.open(&intruder, &sender.node_id()).is_err());
        Ok(())
    }

    #[test]
    fn at_rest_cipher_binds_hardware_serial_and_blob_id() -> Result<()> {
        let secret = [0x42u8; 32];
        let pi_a = AtRestCipher::new(&secret, "00000000abcdef01")?;
        let pi_b = AtRestCipher::new(&secret, "0000000099999999")?;

        let raw = b"OggS-secret-child-voice";
        let sealed = pi_a.encrypt_blob("msg-1", raw)?;
        assert!(!sealed.windows(4).any(|w| w == b"OggS"));

        assert_eq!(pi_a.decrypt_blob("msg-1", &sealed)?, raw);
        assert!(pi_a.decrypt_blob("msg-2", &sealed).is_err());
        assert!(pi_b.decrypt_blob("msg-1", &sealed).is_err());
        Ok(())
    }
}
