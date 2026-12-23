//! Automated Red Team Adversarial Security Test Suite (`SEC-01` through `SEC-09`).
//!
//! Run via `make security-check` or `cargo test --workspace --test security`.

use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use coucou_core::{
    CoucouError, Result,
    ble::{
        BLE_LOCKOUT_SECS, BleClientHandshake, BleCommand, BleHandshakeGate,
        MAX_BLE_FAILED_ATTEMPTS,
    },
    crypto::{DeviceIdentity, DeviceKind, VoiceEnvelope, VoicePayload},
    ota::OtaManifest,
    protocol::{AdminCommand, BoxSettings, ContactColor, InvitePayload, PeerRole, WireFrame},
    storage::CoucouStore,
    transport::{CoucouNode, TransportMode},
};
use ed25519_dalek::SigningKey;
use rand::rngs::OsRng;
use tempfile::TempDir;
use uuid::Uuid;

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(1_700_000_000)
}

/// SEC-01: Unpaired intruder NodeId connecting over iroh is rejected immediately.
#[tokio::test]
async fn sec01_unpaired_intruder_rejected() -> Result<()> {
    let dir_box = TempDir::new()?;
    let dir_evil = TempDir::new()?;
    let (st_box, id_box) = CoucouStore::open(dir_box.path(), "pi3b-sec01", None)?;
    let (st_evil, id_evil) = CoucouStore::open(dir_evil.path(), "evil-node", None)?;
    let st_box = Arc::new(Mutex::new(st_box));
    let st_evil = Arc::new(Mutex::new(st_evil));

    let victim = CoucouNode::start(
        TransportMode::LocalTest,
        id_box.clone(),
        "Boîte de Léo",
        DeviceKind::Box,
        Arc::clone(&st_box),
    )
    .await?;
    let intruder = CoucouNode::start(
        TransportMode::LocalTest,
        id_evil.clone(),
        "Intruder",
        DeviceKind::Phone,
        Arc::clone(&st_evil),
    )
    .await?;

    // Intruder crafts a validly encrypted envelope knowing victim's public key, without being whitelisted.
    let env = VoiceEnvelope::seal(
        &id_evil,
        id_box.node_id(),
        id_box.x25519_public_bytes(),
        Uuid::now_v7(),
        now_secs(),
        &VoicePayload {
            format_version: 1,
            duration_ms: 1_500,
            waveform_peaks: vec![10],
            audio_bytes: b"OggS-intruder".to_vec(),
        },
    )?;

    let err = intruder.deliver_envelope(&victim.addr(), &env, now_secs()).await;
    assert!(err.is_err());

    // Intruder also attempts an AdminCommand.
    let admin_err = intruder
        .send_admin_command(&victim.addr(), AdminCommand::GetBoxState)
        .await;
    assert!(admin_err.is_err());

    // Zero messages stored on victim.
    {
        let st = st_box.lock().map_err(|_| CoucouError::Storage("lock".into()))?;
        assert!(st.list_unread_inbox(None)?.is_empty());
    }

    victim.shutdown().await;
    intruder.shutdown().await;
    Ok(())
}

/// SEC-02 & SEC-06: Role escalation (Contact -> AdminCommand) is FORBIDDEN,
/// and revoked peers are immediately blocked from sending messages.
#[tokio::test]
async fn sec02_and_sec06_role_escalation_and_revocation_blocked() -> Result<()> {
    let dir_box = TempDir::new()?;
    let dir_contact = TempDir::new()?;
    let (st_box, id_box) = CoucouStore::open(dir_box.path(), "pi3b-sec02", None)?;
    let (st_contact, id_contact) = CoucouStore::open(dir_contact.path(), "phone-mamie", None)?;

    let now = now_secs();
    st_box.upsert_peer(
        &id_contact.signed_card("Mamie", DeviceKind::Phone),
        PeerRole::Contact,
        ContactColor::Lavande,
        now,
    )?;
    st_contact.upsert_peer(
        &id_box.signed_card("Boîte de Léo", DeviceKind::Box),
        PeerRole::Contact,
        ContactColor::Ciel,
        now,
    )?;

    let st_box = Arc::new(Mutex::new(st_box));
    let st_contact = Arc::new(Mutex::new(st_contact));

    let victim = CoucouNode::start(
        TransportMode::LocalTest,
        id_box,
        "Boîte de Léo",
        DeviceKind::Box,
        Arc::clone(&st_box),
    )
    .await?;
    let mamie = CoucouNode::start(
        TransportMode::LocalTest,
        id_contact,
        "Mamie",
        DeviceKind::Phone,
        Arc::clone(&st_contact),
    )
    .await?;

    // SEC-06: Contact role MUST NOT be able to execute AdminCommand.
    let escalation = mamie
        .send_admin_command(
            &victim.addr(),
            AdminCommand::SetSettings(BoxSettings::default()),
        )
        .await;
    assert!(matches!(escalation, Err(CoucouError::Forbidden(_))));

    // SEC-02: Revoke peer, then ensure all subsequent messages fail.
    {
        let st = st_box.lock().map_err(|_| CoucouError::Storage("lock".into()))?;
        st.revoke_peer(&mamie.node_id())?;
    }
    let (_, delivered) = mamie
        .send_voice(
            Some(victim.addr()),
            victim.node_id(),
            b"OggS-after-revoke".to_vec(),
            vec![1, 2],
            1_200,
            now + 10,
        )
        .await?;
    assert!(!delivered);

    victim.shutdown().await;
    mamie.shutdown().await;
    Ok(())
}

/// SEC-03 & SEC-04: Replayed envelopes are deduplicated, and 1-bit tampered envelopes fail verification.
#[tokio::test]
async fn sec03_and_sec04_replay_and_tamper_resistance() -> Result<()> {
    let dir_box = TempDir::new()?;
    let dir_sender = TempDir::new()?;
    let (st_box, id_box) = CoucouStore::open(dir_box.path(), "pi3b-sec03", None)?;
    let (st_sender, id_sender) = CoucouStore::open(dir_sender.path(), "phone-sender", None)?;

    let now = now_secs();
    st_box.upsert_peer(
        &id_sender.signed_card("Papa", DeviceKind::Phone),
        PeerRole::Admin,
        ContactColor::Prairie,
        now,
    )?;

    let st_box = Arc::new(Mutex::new(st_box));
    let st_sender = Arc::new(Mutex::new(st_sender));

    let victim = CoucouNode::start(
        TransportMode::LocalTest,
        id_box.clone(),
        "Boîte de Léo",
        DeviceKind::Box,
        Arc::clone(&st_box),
    )
    .await?;
    let sender = CoucouNode::start(
        TransportMode::LocalTest,
        id_sender.clone(),
        "Papa",
        DeviceKind::Phone,
        Arc::clone(&st_sender),
    )
    .await?;

    let valid_env = VoiceEnvelope::seal(
        &id_sender,
        id_box.node_id(),
        id_box.x25519_public_bytes(),
        Uuid::now_v7(),
        now,
        &VoicePayload {
            format_version: 1,
            duration_ms: 2_000,
            waveform_peaks: vec![20, 40],
            audio_bytes: b"OggS-authentic-voice".to_vec(),
        },
    )?;

    // SEC-04: Flip 1 bit in ciphertext -> rejected!
    let mut tampered = valid_env.clone();
    tampered.ciphertext[0] ^= 0x01;
    assert!(sender.deliver_envelope(&victim.addr(), &tampered, now).await.is_err());

    // SEC-03: Deliver valid envelope twice (replay) -> stored strictly once.
    sender.deliver_envelope(&victim.addr(), &valid_env, now).await?;
    sender.deliver_envelope(&victim.addr(), &valid_env, now + 1).await?;
    {
        let st = st_box.lock().map_err(|_| CoucouError::Storage("lock".into()))?;
        assert_eq!(st.list_unread_inbox(None)?.len(), 1);
    }

    victim.shutdown().await;
    sender.shutdown().await;
    Ok(())
}

/// SEC-05: Expired or already-consumed one-time invites are strictly rejected.
#[test]
fn sec05_expired_and_reused_invites_rejected() -> Result<()> {
    let dir = TempDir::new()?;
    let (store, id) = CoucouStore::open(dir.path(), "pi3b-sec05", None)?;
    let now = 1_700_000_000;

    let invite = InvitePayload::generate(
        id.signed_card("Boîte", DeviceKind::Box),
        PeerRole::Contact,
        now,
    );
    store.register_invite(&invite)?;

    // First consumption succeeds.
    assert_eq!(store.consume_invite(&invite.token, now + 100)?, PeerRole::Contact);
    // Second consumption (replay) fails.
    assert!(store.consume_invite(&invite.token, now + 101).is_err());

    // Expired invite fails.
    let old_invite = InvitePayload::generate(
        id.signed_card("Boîte", DeviceKind::Box),
        PeerRole::Contact,
        now,
    );
    store.register_invite(&old_invite)?;
    assert!(store.consume_invite(&old_invite.token, old_invite.expires_at_utc + 1).is_err());
    Ok(())
}

/// SEC-07: Neighbor BLE pairing attempts without physical Green confirmation
/// are blocked from privileged commands and trigger a 60 s lockout after 5 rejections/timeouts.
#[test]
fn sec07_ble_neighbor_without_physical_confirm_triggers_lockout() -> Result<()> {
    let box_id = DeviceIdentity::generate();
    let mut gate = BleHandshakeGate::new(&box_id);

    let now = 5_000;
    for _ in 0..MAX_BLE_FAILED_ATTEMPTS {
        let (client_hs, hello) = BleClientHandshake::start()?;
        let (reply, mut box_sess, box_sas) = gate.accept_hello(&hello, "Boîte", false, now)?;
        let mut phone_res = client_hs.finish(&reply)?;
        assert_eq!(box_sas, phone_res.sas);
        assert_ne!(box_sas.left, box_sas.right);

        // Neighbor tries to bypass physical Green button and call ConfigureWifi directly -> BLOCKED!
        let wifi_wire = phone_res.session.encrypt_payload(&BleCommand::ConfigureWifi {
            ssid: "EvilAP".into(),
            passphrase: "hack".into(),
        })?;
        let decoded: BleCommand = box_sess.decrypt_payload(&wifi_wire)?;
        assert!(matches!(
            box_sess.ensure_confirmed_for(&decoded),
            Err(CoucouError::Unauthorized(_))
        ));

        // Box rejects/times out unconfirmed pairing -> increments failure streak.
        gate.record_failure(now);
    }

    // Even a fresh hello is temporarily blocked during the 60 s lockout window!
    let (_hs2, fresh_hello) = BleClientHandshake::start()?;
    assert!(matches!(
        gate.accept_hello(&fresh_hello, "Boîte", false, now + 10),
        Err(CoucouError::RateLimited { .. })
    ));

    // After lockout expires, handshake succeeds cleanly again.
    assert!(
        gate.accept_hello(&fresh_hello, "Boîte", false, now + BLE_LOCKOUT_SECS + 1)
            .is_ok()
    );
    Ok(())
}

/// SEC-08: Forged or downgraded OTA manifest is rejected.
#[test]
fn sec08_forged_and_downgraded_ota_rejected() {
    let maintainer = SigningKey::generate(&mut OsRng);
    let attacker = SigningKey::generate(&mut OsRng);
    let bin = b"coucou-device-binary";
    let pinned_pk = maintainer.verifying_key().to_bytes();

    // Forged signature by attacker
    let forged = OtaManifest::sign_new(&attacker, "0.2.0", "aarch64-unknown-linux-gnu", "https://evil", bin);
    assert!(forged.verify_candidate(&pinned_pk, "0.1.0", "aarch64-unknown-linux-gnu", bin).is_err());

    // Validly signed older version (downgrade attempt)
    let downgrade = OtaManifest::sign_new(&maintainer, "0.1.0", "aarch64-unknown-linux-gnu", "https://ok", bin);
    assert!(downgrade.verify_candidate(&pinned_pk, "0.2.0", "aarch64-unknown-linux-gnu", bin).is_err());
}

/// SEC-09: Plaintext-on-disk audit — asserts zero cleartext `OggS` audio headers in `/data/blobs/`.
#[test]
fn sec09_zero_plaintext_audio_on_disk_audit() -> Result<()> {
    let dir = TempDir::new()?;
    let (store, box_id) = CoucouStore::open(dir.path(), "pi3b-sec09", None)?;
    let peer = DeviceIdentity::generate();
    store.upsert_peer(
        &peer.signed_card("Tonton", DeviceKind::Phone),
        PeerRole::Contact,
        ContactColor::Tournesol,
        1_000,
    )?;

    let sentinel_plaintext = b"OggS-SUPER-SECRET-CHILD-VOICE-SENTINEL-2026";
    // Store in inbox (encrypted at rest)
    store.store_inbox_message(
        Uuid::now_v7(),
        &peer.node_id(),
        3_000,
        &[10, 20],
        sentinel_plaintext,
        1_000,
    )?;
    // Enqueue in outbox (sealed E2EE for peer)
    let env = VoiceEnvelope::seal(
        &box_id,
        peer.node_id(),
        peer.x25519_public_bytes(),
        Uuid::now_v7(),
        1_001,
        &VoicePayload {
            format_version: 1,
            duration_ms: 3_000,
            waveform_peaks: vec![10, 20],
            audio_bytes: sentinel_plaintext.to_vec(),
        },
    )?;
    store.enqueue_outbox(&env, &[10, 20])?;

    // Recursively scan every single file inside `/data` for plaintext leakage.
    let mut files_scanned = 0usize;
    scan_dir_for_plaintext(dir.path(), b"OggS-SUPER-SECRET", &mut files_scanned)?;
    assert!(files_scanned >= 3);
    Ok(())
}

fn scan_dir_for_plaintext(dir: &Path, needle: &[u8], count: &mut usize) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            scan_dir_for_plaintext(&path, needle, count)?;
        } else {
            *count += 1;
            let bytes = fs::read(&path)?;
            assert!(
                !bytes.windows(needle.len()).any(|w| w == needle),
                "PLAINTEXT LEAK DETECTED in {}",
                path.display()
            );
        }
    }
    Ok(())
}

#[test]
fn wire_frame_decoder_survives_arbitrary_garbage_without_panic() {
    let malformed_inputs: [&[u8]; 5] = [
        b"",
        b"\x00\x00\x00\x00",
        b"\xff\xff\xff\xfftruncated",
        b"\x00\x00\x00\x05\xff\xfe\xfd\xfc\xfb",
        &[0x00, 0x00, 0x00, 0x02, 0xa1, 0x00],
    ];
    for raw in malformed_inputs {
        let res = coucou_core::protocol::decode_wire_frame(raw, 4096);
        assert!(res.is_err());
    }
    // Reference WireFrame to keep import active
    let _ = WireFrame::Error {
        code: 400,
        message: "ok".into(),
    };
}
