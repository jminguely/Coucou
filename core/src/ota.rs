//! Ed25519-signed A/B OTA manifest verification and rollback state tracking.

use ed25519_dalek::{Signer, SigningKey, VerifyingKey};
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use crate::{CoucouError, Result, crypto::parse_ed25519_sig};

const DOMAIN_OTA_MANIFEST: &[u8] = b"coucou-v1-ota-manifest";

/// Signed OTA release manifest hosted on HTTPS (e.g., GitHub Releases).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OtaManifest {
    pub version: String,
    pub target_arch: String,
    pub download_url: String,
    pub sha256_hex: String,
    pub ed25519_sig_hex: String,
}

impl OtaManifest {
    /// Helper for maintainers/tests to create a validly signed OTA manifest.
    pub fn sign_new(
        maintainer_sk: &SigningKey,
        version: impl Into<String>,
        target_arch: impl Into<String>,
        download_url: impl Into<String>,
        binary_bytes: &[u8],
    ) -> Self {
        let version = version.into();
        let target_arch = target_arch.into();
        let download_url = download_url.into();
        let sha256_hex = hex::encode(Sha256::digest(binary_bytes));
        let digest = ota_digest(&version, &target_arch, &download_url, &sha256_hex);
        let sig_hex = hex::encode(maintainer_sk.sign(&digest).to_bytes());
        Self {
            version,
            target_arch,
            download_url,
            sha256_hex,
            ed25519_sig_hex: sig_hex,
        }
    }

    /// Verifies manifest Ed25519 signature, HTTPS download URL, target arch, and strict SemVer
    /// anti-downgrade BEFORE downloading any candidate binary bytes over the network.
    pub fn verify_manifest_signature(
        &self,
        pinned_maintainer_pk: &[u8; 32],
        current_version: &str,
        expected_arch: &str,
    ) -> Result<Version> {
        let vk = VerifyingKey::from_bytes(pinned_maintainer_pk)
            .map_err(|e| CoucouError::Ota(format!("invalid maintainer pk: {e}")))?;
        let raw_sig = hex::decode(&self.ed25519_sig_hex)
            .map_err(|e| CoucouError::Ota(format!("invalid signature hex: {e}")))?;
        let sig = parse_ed25519_sig(&raw_sig)?;
        let digest = ota_digest(
            &self.version,
            &self.target_arch,
            &self.download_url,
            &self.sha256_hex,
        );
        vk.verify_strict(&digest, &sig)
            .map_err(|_| CoucouError::Ota("invalid OTA Ed25519 signature".into()))?;

        if self.target_arch != expected_arch {
            return Err(CoucouError::Ota(format!(
                "architecture mismatch: expected {expected_arch}, got {}",
                self.target_arch
            )));
        }
        if !self.download_url.starts_with("https://") {
            return Err(CoucouError::Ota(
                "OTA download_url must use https://".into(),
            ));
        }

        let current = Version::parse(current_version)
            .map_err(|e| CoucouError::Ota(format!("invalid current version: {e}")))?;
        let candidate = Version::parse(&self.version)
            .map_err(|e| CoucouError::Ota(format!("invalid candidate version: {e}")))?;
        if candidate <= current {
            return Err(CoucouError::Ota(format!(
                "downgrade or same-version rejected: candidate {candidate} <= current {current}"
            )));
        }
        Ok(candidate)
    }

    /// Strictly verifies:
    /// 1. Ed25519 signature against the pinned maintainer public key.
    /// 2. Target architecture & `https://` download URL.
    /// 3. `SemVer(manifest.version) > SemVer(current_version)` (anti-downgrade).
    /// 4. Downloaded binary matches `sha256_hex` in constant time.
    pub fn verify_candidate(
        &self,
        pinned_maintainer_pk: &[u8; 32],
        current_version: &str,
        expected_arch: &str,
        candidate_binary: &[u8],
    ) -> Result<Version> {
        let candidate =
            self.verify_manifest_signature(pinned_maintainer_pk, current_version, expected_arch)?;

        let expected_sha = hex::decode(&self.sha256_hex)
            .map_err(|e| CoucouError::Ota(format!("invalid sha256 hex: {e}")))?;
        let actual_sha = Sha256::digest(candidate_binary);
        if expected_sha.len() != 32 || !bool::from(actual_sha.as_slice().ct_eq(&expected_sha)) {
            return Err(CoucouError::Ota("binary SHA-256 mismatch".into()));
        }

        Ok(candidate)
    }
}

/// Persistent A/B slot state saved atomically in `/data/app/ota_state.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum OtaSlot {
    SlotA,
    SlotB,
}

impl OtaSlot {
    pub fn opposite(self) -> Self {
        match self {
            Self::SlotA => Self::SlotB,
            Self::SlotB => Self::SlotA,
        }
    }

    pub fn dir_name(self) -> &'static str {
        match self {
            Self::SlotA => "slot_a",
            Self::SlotB => "slot_b",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OtaState {
    pub confirmed_slot: OtaSlot,
    pub active_slot: OtaSlot,
    pub pending_boot_attempts: u8,
}

impl Default for OtaState {
    fn default() -> Self {
        Self {
            confirmed_slot: OtaSlot::SlotA,
            active_slot: OtaSlot::SlotA,
            pending_boot_attempts: 0,
        }
    }
}

impl OtaState {
    /// Stages the opposite slot as pending activation.
    pub fn stage_next_slot(&mut self) -> OtaSlot {
        let next = self.confirmed_slot.opposite();
        self.active_slot = next;
        self.pending_boot_attempts = 0;
        next
    }

    /// Called by the systemd watchdog / pre-start guard. Returns `true` if a rollback occurred.
    pub fn record_boot_attempt_or_rollback(&mut self, max_attempts: u8) -> bool {
        if self.active_slot == self.confirmed_slot {
            return false;
        }
        if max_attempts == u8::MAX || self.pending_boot_attempts >= max_attempts {
            self.active_slot = self.confirmed_slot;
            self.pending_boot_attempts = 0;
            return true;
        }
        self.pending_boot_attempts = self.pending_boot_attempts.saturating_add(1);
        false
    }

    /// Called once the newly booted binary passes self-checks and notifies `systemd`.
    pub fn confirm_current_slot(&mut self) {
        self.confirmed_slot = self.active_slot;
        self.pending_boot_attempts = 0;
    }
}

fn ota_digest(version: &str, arch: &str, url: &str, sha256_hex: &str) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(DOMAIN_OTA_MANIFEST);
    for field in [version, arch, url, sha256_hex] {
        h.update((field.len() as u32).to_be_bytes());
        h.update(field.as_bytes());
    }
    h.finalize().into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::rngs::OsRng;

    #[test]
    fn ota_verifies_valid_upgrade_and_blocks_downgrade_or_rogue_key() -> Result<()> {
        let maintainer = SigningKey::generate(&mut OsRng);
        let rogue = SigningKey::generate(&mut OsRng);
        let bin = b"elf-binary-v0.2.0";

        let manifest = OtaManifest::sign_new(
            &maintainer,
            "0.2.0",
            "aarch64-unknown-linux-gnu",
            "https://example.invalid/coucou-0.2.0",
            bin,
        );
        let pk = maintainer.verifying_key().to_bytes();

        // Valid upgrade succeeds.
        assert_eq!(
            manifest.verify_candidate(&pk, "0.1.0", "aarch64-unknown-linux-gnu", bin)?,
            Version::new(0, 2, 0)
        );
        // Downgrade or same version rejected.
        assert!(manifest.verify_candidate(&pk, "0.2.0", "aarch64-unknown-linux-gnu", bin).is_err());
        assert!(manifest.verify_candidate(&pk, "0.3.0", "aarch64-unknown-linux-gnu", bin).is_err());
        // Corrupted binary rejected.
        assert!(manifest.verify_candidate(&pk, "0.1.0", "aarch64-unknown-linux-gnu", b"tampered").is_err());
        // Rogue key rejected.
        let rogue_manifest = OtaManifest::sign_new(
            &rogue,
            "0.2.0",
            "aarch64-unknown-linux-gnu",
            "https://example.invalid/evil",
            bin,
        );
        assert!(rogue_manifest.verify_candidate(&pk, "0.1.0", "aarch64-unknown-linux-gnu", bin).is_err());
        Ok(())
    }

    #[test]
    fn ota_slot_rolls_back_after_three_failed_boots() {
        let mut st = OtaState::default();
        assert_eq!(st.stage_next_slot(), OtaSlot::SlotB);
        assert!(!st.record_boot_attempt_or_rollback(3));
        assert!(!st.record_boot_attempt_or_rollback(3));
        assert!(!st.record_boot_attempt_or_rollback(3));
        assert!(st.record_boot_attempt_or_rollback(3));
        assert_eq!(st.active_slot, OtaSlot::SlotA);
    }
}
