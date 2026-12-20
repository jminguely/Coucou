//! Multi-node E2E integration tests over real localhost `iroh` QUIC connections.
//!
//! Scenarios verified:
//! 1. Bilateral one-time QR/link invite pairing between Box A and Box B.
//! 2. Live Box A -> Box B encrypted voice delivery + ACK + outbox purge.
//! 3. Offline Box B / sleeping iPhone: outbox queuing -> reconnect/pull -> zero loss, zero duplicates.

use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use coucou_core::{
    Result,
    audio::encode_audio_pcm_v1,
    crypto::DeviceKind,
    protocol::{AdminCommand, AdminResult, BoxSettings, ContactColor, InvitePayload, PeerRole},
    storage::CoucouStore,
    transport::{CoucouNode, TransportMode},
};
use tempfile::TempDir;

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(1_700_000_000)
}

#[tokio::test]
async fn e2e_invite_pairing_offline_queue_and_mobile_pull() -> Result<()> {
    let dir_a = TempDir::new()?;
    let dir_b = TempDir::new()?;
    let dir_phone = TempDir::new()?;

    let (store_a, id_a) = CoucouStore::open(dir_a.path(), "pi3b-box-a", None)?;
    let (store_b, id_b) = CoucouStore::open(dir_b.path(), "pi3b-box-b", None)?;
    let (store_p, id_p) = CoucouStore::open(dir_phone.path(), "iphone-maman", None)?;

    let store_a = Arc::new(Mutex::new(store_a));
    let store_b = Arc::new(Mutex::new(store_b));
    let store_p = Arc::new(Mutex::new(store_p));

    let box_a = CoucouNode::start(
        TransportMode::LocalTest,
        id_a,
        "Boîte de Léo",
        DeviceKind::Box,
        Arc::clone(&store_a),
    )
    .await?;
    let box_b = CoucouNode::start(
        TransportMode::LocalTest,
        id_b,
        "Boîte de Mia",
        DeviceKind::Box,
        Arc::clone(&store_b),
    )
    .await?;
    let phone = CoucouNode::start(
        TransportMode::LocalTest,
        id_p,
        "Maman",
        DeviceKind::Phone,
        Arc::clone(&store_p),
    )
    .await?;

    let now = now_secs();

    // 1. Box A generates a one-time invite for Box B (Contact) and one for Maman (Admin).
    let invite_b = InvitePayload::generate(box_a.identity_card(), PeerRole::Contact, now);
    let invite_p = InvitePayload::generate(box_a.identity_card(), PeerRole::Admin, now);
    {
        let st = store_a.lock().map_err(|_| coucou_core::CoucouError::Storage("lock".into()))?;
        st.register_invite(&invite_b)?;
        st.register_invite(&invite_p)?;
    }

    // Roundtrip URI just like a QR/WhatsApp share.
    let parsed_invite_b = InvitePayload::from_uri(&invite_b.to_uri()?)?;
    let parsed_invite_p = InvitePayload::from_uri(&invite_p.to_uri()?)?;

    let role_b = box_b
        .accept_invite(&box_a.addr(), &parsed_invite_b, ContactColor::Ciel, now)
        .await?;
    assert_eq!(role_b, PeerRole::Contact);

    let role_p = phone
        .accept_invite(&box_a.addr(), &parsed_invite_p, ContactColor::Coquelicot, now)
        .await?;
    assert_eq!(role_p, PeerRole::Admin);

    // 2. Live Box A -> Box B voice delivery over real iroh QUIC.
    let audio_ab = encode_audio_pcm_v1(&[500, -500, 2_000, -2_000, 1_500]);
    let (msg_ab, delivered_now) = box_a
        .send_voice(
            Some(box_b.addr()),
            box_b.node_id(),
            audio_ab.clone(),
            vec![12, 88, 44],
            3_100,
            now,
        )
        .await?;
    assert!(delivered_now);

    // Verify Box A purged the sealed outbox blob upon ACK, and Box B stored & can decrypt it.
    {
        let st_a = store_a.lock().map_err(|_| coucou_core::CoucouError::Storage("lock".into()))?;
        assert!(st_a.pending_outbox_for_peer(&box_b.node_id())?.is_empty());
        let st_b = store_b.lock().map_err(|_| coucou_core::CoucouError::Storage("lock".into()))?;
        let unread_b = st_b.list_unread_inbox(None)?;
        assert_eq!(unread_b.len(), 1);
        assert_eq!(unread_b[0].msg_id, msg_ab);
        assert_eq!(st_b.read_inbox_audio(msg_ab)?, audio_ab);
    }

    // 3. Sleeping iPhone scenario: Box A sends to Maman with `remote_addr = None` (queued locally).
    let audio_ap = encode_audio_pcm_v1(&[1_200, -1_200, 4_000, -4_000]);
    let (msg_ap, delivered_to_sleep) = box_a
        .send_voice(
            None,
            phone.node_id(),
            audio_ap.clone(),
            vec![50, 120, 90],
            2_400,
            now + 5,
        )
        .await?;
    assert!(!delivered_to_sleep);

    // Phone wakes up (foreground or BGAppRefreshTask) and pulls from Box A!
    let pulled = phone.pull_from_peer(&box_a.addr(), now + 60).await?;
    assert_eq!(pulled, 1);

    // Pulling a second time must be idempotent (0 new messages, outbox purged).
    let pulled_again = phone.pull_from_peer(&box_a.addr(), now + 65).await?;
    assert_eq!(pulled_again, 0);

    {
        let st_p = store_p.lock().map_err(|_| coucou_core::CoucouError::Storage("lock".into()))?;
        assert_eq!(st_p.read_inbox_audio(msg_ap)?, audio_ap);
    }

    // 4. Admin phone updates Box A settings remotely over iroh.
    let new_settings = BoxSettings {
        box_name: "Boîte de Léo (Chambre)".into(),
        max_volume_pct: 65,
        ..Default::default()
    };
    let res = phone
        .send_admin_command(&box_a.addr(), AdminCommand::SetSettings(new_settings.clone()))
        .await?;
    assert_eq!(res, AdminResult::Ok);
    let state_res = phone
        .send_admin_command(&box_a.addr(), AdminCommand::GetBoxState)
        .await?;
    assert!(matches!(
        state_res,
        AdminResult::BoxState { settings, .. } if settings.box_name == new_settings.box_name
    ));

    box_a.shutdown().await;
    box_b.shutdown().await;
    phone.shutdown().await;
    Ok(())
}
