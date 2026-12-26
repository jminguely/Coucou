//! Ed25519-signed A/B OTA poller & atomic slot staging for Raspberry Pi 3B.
//!
//! Security & reliability invariants:
//! - Downloads `manifest.json` over HTTPS (`rustls`, zero OpenSSL C dependency).
//! - Verifies Ed25519 signature against `PINNED_MAINTAINER_PK_HEX`, architecture (`aarch64-unknown-linux-gnu`),
//!   strict `SemVer > current` (anti-downgrade), and SHA-256 of the downloaded binary.
//! - Writes binary atomically (`fsync` + `0755`) into the inactive A/B slot (`slot_a` <-> `slot_b`),
//!   updates `ota_state.json`, and atomically swaps `/data/app/current`.
//! - Never restarts mid-use: sets `restart_pending` so `daemon.rs` waits until the box has been
//!   in `BoxState::Idle` for >= 5 minutes before exiting for a ~2 s `systemd` restart.

use std::fs;
use std::path::Path;
#[cfg(target_os = "linux")]
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use coucou_core::{
    CoucouError, Result,
    ota::{OtaManifest, OtaSlot, OtaState},
    storage::write_file_atomic,
};

/// Default GitHub Releases HTTPS manifest URL (overridable via `COUCOU_OTA_URL` for staging tests).
pub const DEFAULT_OTA_MANIFEST_URL: &str =
    "https://github.com/jminguely/Coucou/releases/latest/download/manifest.json";

/// Target architecture accepted by Raspberry Pi 3B 64-bit Coucou boxes.
pub const PI3B_TARGET_ARCH: &str = "aarch64-unknown-linux-gnu";

/// Poll cadence (6 hours) + up to 15 min jitter so boxes don't hammer GitHub simultaneously.
pub const OTA_CHECK_INTERVAL_SECS: u64 = 6 * 3600;

/// Minimum continuous `BoxState::Idle` time before switching into a freshly staged OTA slot.
pub const OTA_IDLE_MIN_SECS: u64 = 5 * 60;

/// Hard download cap (64 MiB) to protect Pi 3B 1 GB RAM from malformed/oversized responses.
pub const MAX_OTA_BINARY_BYTES: usize = 64 * 1024 * 1024;

/// Pinned Ed25519 maintainer public key (32 bytes hex).
/// Generated once via `./scripts/ota-keygen.sh` (private key stays strictly off-repo in `~/.config/coucou/ota-signing.key`).
pub const PINNED_MAINTAINER_PK_HEX: &str =
    "c0afb80084c2975d81979f50b427438131c27e96276cf676d0cf73653d0ecf11";

/// Parses `PINNED_MAINTAINER_PK_HEX`; returns `None` if placeholder all-zero key (OTA safely disabled).
pub fn pinned_maintainer_pk() -> Option<[u8; 32]> {
    let raw = hex::decode(PINNED_MAINTAINER_PK_HEX).ok()?;
    let arr: [u8; 32] = raw.try_into().ok()?;
    if arr.iter().all(|&b| b == 0) {
        return None;
    }
    Some(arr)
}

/// Verifies `manifest` + `candidate_bytes` against `pinned_pk` and `current_version`,
/// then atomically writes the binary into the inactive slot, persists `ota_state.json`,
/// and atomically swaps `app_dir/current`.
pub fn stage_verified_ota(
    app_dir: &Path,
    pinned_pk: &[u8; 32],
    current_version: &str,
    manifest: &OtaManifest,
    candidate_bytes: &[u8],
) -> Result<OtaSlot> {
    if candidate_bytes.is_empty() || candidate_bytes.len() > MAX_OTA_BINARY_BYTES {
        return Err(CoucouError::Ota("invalid OTA binary size".into()));
    }

    let _new_ver = manifest.verify_candidate(
        pinned_pk,
        current_version,
        PI3B_TARGET_ARCH,
        candidate_bytes,
    )?;

    fs::create_dir_all(app_dir)?;
    let state_path = app_dir.join("ota_state.json");
    let mut state: OtaState = if state_path.exists() {
        let raw = fs::read_to_string(&state_path)?;
        serde_json::from_str(&raw).unwrap_or_default()
    } else {
        OtaState::default()
    };

    let next_slot = state.stage_next_slot();
    let slot_dir = app_dir.join(next_slot.dir_name());
    fs::create_dir_all(&slot_dir)?;
    let bin_path = slot_dir.join("coucou-device");
    write_file_atomic(&bin_path, candidate_bytes)?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&bin_path, fs::Permissions::from_mode(0o755))?;
    }

    let state_json = serde_json::to_vec_pretty(&state)
        .map_err(|e| CoucouError::Storage(format!("serialize ota_state: {e}")))?;
    write_file_atomic(&state_path, &state_json)?;

    // Atomically swap `app_dir/current -> next_slot` with unique temp link + parent dir fsync.
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let tmp_link = app_dir.join(format!(".current.{}.tmp", uuid::Uuid::now_v7()));
        let final_link = app_dir.join("current");
        let _ = fs::remove_file(&tmp_link);
        symlink(next_slot.dir_name(), &tmp_link)?;
        fs::rename(&tmp_link, &final_link)?;
        if let Ok(dir_file) = fs::File::open(app_dir) {
            let _ = dir_file.sync_all();
        }
    }

    Ok(next_slot)
}

/// Spawns the background HTTPS OTA checker on Raspberry Pi 3B Linux.
/// Sets `restart_pending` to `true` once a verified newer binary has been staged into the inactive slot.
#[cfg(target_os = "linux")]
pub fn spawn_ota_poller(app_dir: std::path::PathBuf, restart_pending: Arc<AtomicBool>) {
    let Some(pinned_pk) = pinned_maintainer_pk() else {
        println!("coucou-ota: maintainer public key not pinned yet — background OTA disabled");
        return;
    };

    let manifest_url = std::env::var("COUCOU_OTA_URL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_OTA_MANIFEST_URL.to_string());

    tokio::spawn(async move {
        use std::time::Duration;
        // Wait 90 seconds after boot before first check so Wi-Fi/NTP/boot settle cleanly.
        tokio::time::sleep(Duration::from_secs(90)).await;

        let Ok(client) = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(90))
            .user_agent(format!("coucou-device/{}", env!("CARGO_PKG_VERSION")))
            .build()
        else {
            return;
        };

        loop {
            if !restart_pending.load(Ordering::Relaxed) {
                match check_and_stage_once(&client, &manifest_url, &app_dir, &pinned_pk).await {
                    Ok(Some((ver, slot))) => {
                        println!(
                            "coucou-ota: verified v{ver} staged into {} — waiting for >= 5 min Idle to switch",
                            slot.dir_name()
                        );
                        restart_pending.store(true, Ordering::Release);
                    }
                    Ok(None) => {}
                    Err(e) => {
                        eprintln!("coucou-ota: check skipped ({e})");
                    }
                }
            }

            // 6 h + 0..900 s pseudo-jitter derived from monotonic time
            let jitter = (std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.subsec_nanos() as u64)
                .unwrap_or(0))
                % 900;
            tokio::time::sleep(Duration::from_secs(OTA_CHECK_INTERVAL_SECS + jitter)).await;
        }
    });
}

#[cfg(target_os = "linux")]
pub async fn trigger_ota_check_now(app_dir: &Path) -> coucou_core::protocol::AdminResult {
    use coucou_core::protocol::{AdminResult, OtaUpdateStatus};
    use std::time::Duration;

    let current_version = env!("CARGO_PKG_VERSION").to_string();
    let Some(pinned_pk) = pinned_maintainer_pk() else {
        return AdminResult::OtaUpdateResult {
            status: OtaUpdateStatus::Failed,
            current_version,
            new_version: None,
            message: "Clé publique OTA non configurée sur cette boîte.".into(),
        };
    };

    let manifest_url = std::env::var("COUCOU_OTA_URL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_OTA_MANIFEST_URL.to_string());

    let client = match reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(90))
        .user_agent(format!("coucou-device/{current_version}"))
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            return AdminResult::OtaUpdateResult {
                status: OtaUpdateStatus::Failed,
                current_version,
                new_version: None,
                message: format!("Client HTTPS indisponible : {e}"),
            };
        }
    };

    match check_and_stage_once(&client, &manifest_url, app_dir, &pinned_pk).await {
        Ok(Some((new_ver, slot))) => {
            println!(
                "coucou-ota: admin-forced update v{new_ver} verified & staged in {} — restarting now!",
                slot.dir_name()
            );
            AdminResult::OtaUpdateResult {
                status: OtaUpdateStatus::Updating,
                current_version,
                new_version: Some(new_ver.clone()),
                message: format!("Mise à jour v{new_ver} installée ! La boîte redémarre…"),
            }
        }
        Ok(None) => AdminResult::OtaUpdateResult {
            status: OtaUpdateStatus::UpToDate,
            current_version: current_version.clone(),
            new_version: None,
            message: format!("La boîte est déjà à jour (v{current_version})."),
        },
        Err(e) => {
            eprintln!("coucou-ota: admin-forced check failed ({e})");
            AdminResult::OtaUpdateResult {
                status: OtaUpdateStatus::Failed,
                current_version,
                new_version: None,
                message: format!("Impossible de vérifier la mise à jour : {e}"),
            }
        }
    }
}

#[cfg(target_os = "linux")]
async fn check_and_stage_once(
    client: &reqwest::Client,
    manifest_url: &str,
    app_dir: &Path,
    pinned_pk: &[u8; 32],
) -> Result<Option<(String, OtaSlot)>> {
    let resp = client
        .get(manifest_url)
        .send()
        .await
        .map_err(|e| CoucouError::Ota(format!("manifest fetch failed: {e}")))?;
    if !resp.status().is_success() {
        return Err(CoucouError::Ota(format!(
            "manifest HTTP status {}",
            resp.status()
        )));
    }
    let manifest: OtaManifest = resp
        .json()
        .await
        .map_err(|e| CoucouError::Ota(format!("manifest json invalid: {e}")))?;

    let current_ver = env!("CARGO_PKG_VERSION");
    let cur = semver::Version::parse(current_ver)
        .map_err(|e| CoucouError::Ota(format!("invalid local version: {e}")))?;
    let cand = semver::Version::parse(&manifest.version)
        .map_err(|e| CoucouError::Ota(format!("invalid manifest version: {e}")))?;
    if cand <= cur {
        return Ok(None);
    }

    // CRITICAL: Verify manifest Ed25519 signature, HTTPS URL, arch, and SemVer BEFORE
    // downloading any binary bytes into RAM (protects MemoryMax=256M against forged/OOM payloads!).
    manifest.verify_manifest_signature(pinned_pk, current_ver, PI3B_TARGET_ARCH)?;

    let mut bin_resp = client
        .get(&manifest.download_url)
        .send()
        .await
        .map_err(|e| CoucouError::Ota(format!("binary fetch failed: {e}")))?;
    if !bin_resp.status().is_success() {
        return Err(CoucouError::Ota(format!(
            "binary HTTP status {}",
            bin_resp.status()
        )));
    }
    if let Some(len) = bin_resp.content_length()
        && len as usize > MAX_OTA_BINARY_BYTES
    {
        return Err(CoucouError::Ota("remote binary exceeds 64 MiB cap".into()));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = bin_resp
        .chunk()
        .await
        .map_err(|e| CoucouError::Ota(format!("binary stream read failed: {e}")))?
    {
        if bytes.len().saturating_add(chunk.len()) > MAX_OTA_BINARY_BYTES {
            return Err(CoucouError::Ota("remote binary exceeds 64 MiB cap".into()));
        }
        bytes.extend_from_slice(&chunk);
    }

    let slot = stage_verified_ota(app_dir, pinned_pk, current_ver, &manifest, &bytes)?;
    Ok(Some((manifest.version, slot)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::SigningKey;
    use rand::rngs::OsRng;
    use tempfile::TempDir;

    #[test]
    fn stage_verified_ota_writes_opposite_slot_swaps_symlink_and_blocks_downgrade() -> Result<()> {
        let dir = TempDir::new()?;
        let sk = SigningKey::generate(&mut OsRng);
        let pk = sk.verifying_key().to_bytes();

        let fake_binary = b"#!/bin/sh\necho coucou-v0.2.0\n";
        let manifest = OtaManifest::sign_new(
            &sk,
            "0.2.0",
            PI3B_TARGET_ARCH,
            "https://github.com/jminguely/Coucou/releases/download/v0.2.0/coucou-device",
            fake_binary,
        );

        let slot = stage_verified_ota(dir.path(), &pk, "0.1.0", &manifest, fake_binary)?;
        assert_eq!(slot, OtaSlot::SlotB);
        assert_eq!(
            fs::read(dir.path().join("slot_b/coucou-device"))?,
            fake_binary
        );

        #[cfg(unix)]
        {
            assert_eq!(
                fs::read_link(dir.path().join("current"))?.to_string_lossy(),
                "slot_b"
            );
        }

        // Anti-downgrade: re-staging 0.2.0 when already on 0.2.0 must fail!
        assert!(stage_verified_ota(dir.path(), &pk, "0.2.0", &manifest, fake_binary).is_err());

        // Rogue key rejection!
        let rogue_sk = SigningKey::generate(&mut OsRng);
        let rogue_manifest = OtaManifest::sign_new(
            &rogue_sk,
            "9.9.9",
            PI3B_TARGET_ARCH,
            "https://evil.example/coucou-device",
            fake_binary,
        );
        assert!(stage_verified_ota(dir.path(), &pk, "0.2.0", &rogue_manifest, fake_binary).is_err());
        Ok(())
    }
}
