//! Real `iroh` P2P QUIC transport (`coucou/v1` ALPN) with default-deny Ed25519 allowlist,
//! role-based authorization (`Admin` vs `Contact`), outbox delivery, and mobile pull sync.

use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use iroh::{Endpoint, EndpointAddr, endpoint::presets};
use tokio::sync::{Semaphore, broadcast, mpsc};
use tokio::task::JoinHandle;
use uuid::Uuid;

/// Hard cap on simultaneous inbound QUIC connections (anti-Slowloris DoS on Pi 3B).
const MAX_CONCURRENT_INBOUND_CONNS: usize = 32;
/// Hard per-stream I/O timeout for framed QUIC requests/replies.
const STREAM_IO_TIMEOUT: Duration = Duration::from_secs(20);
/// Maximum byte budget per `PullBatch` response so batched envelopes never overflow `MAX_FRAME_BYTES`.
const MAX_PULL_BATCH_BYTES: usize = 750 * 1024;
/// Maximum paginated `PullRequest` rounds in one mobile sync pass.
const MAX_PULL_BATCH_ROUNDS: usize = 16;

use crate::{
    CoucouError, Result,
    crypto::{
        AckStatus, DeliveryAck, DeviceIdentity, DeviceKind, PeerIdentityCard, VoiceEnvelope,
        VoicePayload,
    },
    protocol::{
        AdminCommand, AdminContactInfo, AdminResult, COUCOU_ALPN, ContactColor, InvitePayload,
        MAX_FRAME_BYTES, MAX_UNAUTH_FRAME_BYTES, PeerRole, WireFrame, decode_wire_frame,
        encode_wire_frame,
    },
    storage::{CoucouStore, PeerStatus},
};

/// Real-time hardware hook emitted when an authenticated `Admin` triggers a physical box action.
#[derive(Debug)]
pub enum AdminHookEvent {
    StartNfcPairing {
        peer_node_id: [u8; 32],
        color: ContactColor,
        secondary_color: Option<ContactColor>,
    },
    CancelNfcPairing,
    PreviewLedColor {
        color: ContactColor,
        secondary_color: Option<ContactColor>,
    },
    PeerAddrLearned {
        peer_node_id: [u8; 32],
        addr_json: String,
    },
    TriggerOtaUpdate {
        reply_tx: tokio::sync::oneshot::Sender<AdminResult>,
    },
    TimezoneUpdated(String),
    SettingsUpdated,
}

/// Mode of `iroh` endpoint binding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportMode {
    /// Production P2P NAT hole-punching + stateless relay fallback.
    Internet,
    /// Localhost-only QUIC with relays disabled (deterministic E2E & Red Team tests).
    LocalTest,
}

/// Live `iroh` P2P node wrapping a `DeviceIdentity` and `CoucouStore`.
pub struct CoucouNode {
    endpoint: Endpoint,
    identity: DeviceIdentity,
    display_name: String,
    device_kind: DeviceKind,
    store: Arc<Mutex<CoucouStore>>,
    shutdown_tx: broadcast::Sender<()>,
    accept_task: JoinHandle<()>,
}

impl CoucouNode {
    /// Spawns a live `iroh` endpoint listening on `COUCOU_ALPN` with a default-deny gatekeeper.
    pub async fn start(
        mode: TransportMode,
        identity: DeviceIdentity,
        display_name: impl Into<String>,
        device_kind: DeviceKind,
        store: Arc<Mutex<CoucouStore>>,
    ) -> Result<Self> {
        Self::start_with_admin_hook(mode, identity, display_name, device_kind, store, None, None).await
    }

    /// Spawns a live `iroh` endpoint with an optional hook forwarding live `Admin` hardware events
    /// (NFC pairing mode, LED preview, OTA trigger) and live USB microphone status.
    pub async fn start_with_admin_hook(
        mode: TransportMode,
        identity: DeviceIdentity,
        display_name: impl Into<String>,
        device_kind: DeviceKind,
        store: Arc<Mutex<CoucouStore>>,
        admin_tx: Option<mpsc::UnboundedSender<AdminHookEvent>>,
        mic_status: Option<Arc<Mutex<String>>>,
    ) -> Result<Self> {
        let display_name = display_name.into();
        let builder = match mode {
            TransportMode::Internet => Endpoint::builder(presets::N0),
            TransportMode::LocalTest => Endpoint::builder(presets::Minimal),
        };
        let endpoint = builder
            .secret_key(identity.iroh_secret_key())
            .alpns(vec![COUCOU_ALPN.to_vec()])
            .bind()
            .await
            .map_err(|e| CoucouError::Transport(format!("iroh bind failed: {e}")))?;

        let (shutdown_tx, mut shutdown_rx) = broadcast::channel::<()>(4);
        let ep_clone = endpoint.clone();
        let id_clone = identity.clone();
        let name_clone = display_name.clone();
        let store_clone = Arc::clone(&store);

        let conn_permits = Arc::new(Semaphore::new(MAX_CONCURRENT_INBOUND_CONNS));

        let accept_task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = shutdown_rx.recv() => break,
                    incoming = ep_clone.accept() => {
                        let Some(incoming) = incoming else { break; };
                        let Ok(permit) = Arc::clone(&conn_permits).try_acquire_owned() else {
                            // Drop excess connections cleanly when saturated.
                            drop(incoming);
                            continue;
                        };
                        let id = id_clone.clone();
                        let name = name_clone.clone();
                        let st = Arc::clone(&store_clone);
                        let ep = ep_clone.clone();
                        let hook = admin_tx.clone();
                        let mic = mic_status.clone();
                        tokio::spawn(async move {
                            let _permit = permit;
                            if let Ok(Ok(conn)) = tokio::time::timeout(STREAM_IO_TIMEOUT, incoming).await {
                                let _ = handle_connection(conn, ep, id, name, device_kind, st, hook, mic).await;
                            }
                        });
                    }
                }
            }
        });

        Ok(Self {
            endpoint,
            identity,
            display_name,
            device_kind,
            store,
            shutdown_tx,
            accept_task,
        })
    }

    pub fn addr(&self) -> EndpointAddr {
        self.endpoint.addr()
    }

    pub fn node_id(&self) -> [u8; 32] {
        self.identity.node_id()
    }

    pub fn identity_card(&self) -> PeerIdentityCard {
        self.identity
            .signed_card(&self.display_name, self.device_kind)
    }

    pub fn store(&self) -> &Arc<Mutex<CoucouStore>> {
        &self.store
    }

    /// Seals an outgoing E2EE voice message into the local outbox, then attempts live delivery.
    /// Returns `(msg_id, delivered_now)`.
    pub async fn send_voice(
        &self,
        remote_addr: Option<EndpointAddr>,
        recipient_id: [u8; 32],
        audio_bytes: Vec<u8>,
        waveform_peaks: Vec<u8>,
        duration_ms: u32,
        now_utc: i64,
    ) -> Result<(Uuid, bool)> {
        let recipient = {
            let st = lock_store(&self.store)?;
            st.get_peer(&recipient_id)?
                .filter(|p| p.status == PeerStatus::Active)
                .ok_or_else(|| CoucouError::Unauthorized("recipient is not an active peer".into()))?
        };

        let msg_id = Uuid::now_v7();
        let payload = VoicePayload {
            format_version: 1,
            duration_ms,
            waveform_peaks: waveform_peaks.clone(),
            audio_bytes,
        };
        let envelope = VoiceEnvelope::seal(
            &self.identity,
            recipient.node_id,
            recipient.x25519_pk,
            msg_id,
            now_utc,
            &payload,
        )?;

        {
            let st = lock_store(&self.store)?;
            st.enqueue_outbox(&envelope, &waveform_peaks)?;
        }

        let Some(addr) = remote_addr else {
            return Ok((msg_id, false));
        };

        match self.deliver_envelope(&addr, &envelope, now_utc).await {
            Ok(()) => Ok((msg_id, true)),
            Err(_) => Ok((msg_id, false)),
        }
    }

    /// Retries all queued outbox messages for `peer_id`. Returns the count delivered.
    pub async fn flush_outbox(
        &self,
        remote_addr: &EndpointAddr,
        peer_id: &[u8; 32],
        now_utc: i64,
    ) -> Result<usize> {
        let pending = {
            let st = lock_store(&self.store)?;
            st.pending_outbox_for_peer(peer_id)?
        };
        let mut delivered = 0;
        for env in pending {
            if self.deliver_envelope(remote_addr, &env, now_utc).await.is_ok() {
                delivered += 1;
            }
        }
        Ok(delivered)
    }

    /// Sends a single pre-built `VoiceEnvelope` directly over `iroh` and processes its `DeliveryAck`.
    pub async fn deliver_envelope(
        &self,
        remote_addr: &EndpointAddr,
        envelope: &VoiceEnvelope,
        now_utc: i64,
    ) -> Result<()> {
        let resp = self
            .request_frame(remote_addr, &WireFrame::VoiceEnvelope(envelope.clone()))
            .await?;
        match resp {
            WireFrame::DeliveryAck(ack) => {
                ack.verify(&envelope.recipient_id)?;
                let st = lock_store(&self.store)?;
                st.apply_delivery_ack(ack.msg_id, &envelope.recipient_id, ack.status, now_utc)?;
                Ok(())
            }
            WireFrame::Error { code, message } => Err(CoucouError::Unauthorized(format!(
                "remote rejected envelope ({code}): {message}"
            ))),
            other => Err(CoucouError::Protocol(format!(
                "unexpected response to envelope: {other:?}"
            ))),
        }
    }

    /// Pulls queued messages from a box in bounded paginated batches (used by iOS on app open /
    /// `BGAppRefreshTask`), strictly enforcing sender/peer authorization, and sends back signed
    /// `DeliveryAck(Received)` receipts.
    pub async fn pull_from_peer(&self, remote_addr: &EndpointAddr, now_utc: i64) -> Result<usize> {
        let remote_id: [u8; 32] = *remote_addr.id.as_bytes();
        {
            let st = lock_store(&self.store)?;
            let active = st
                .get_peer(&remote_id)?
                .is_some_and(|p| p.status == PeerStatus::Active);
            if !active {
                return Err(CoucouError::Unauthorized(
                    "cannot pull from unpaired or revoked peer".into(),
                ));
            }
        }

        let mut total_stored = 0usize;
        for _ in 0..MAX_PULL_BATCH_ROUNDS {
            let resp = self
                .request_frame(
                    remote_addr,
                    &WireFrame::PullRequest {
                        requester_id: self.identity.node_id(),
                        wake_url: None,
                    },
                )
                .await?;

            let WireFrame::PullBatch { envelopes, acks } = resp else {
                return Err(CoucouError::Protocol(format!(
                    "unexpected response to pull: {resp:?}"
                )));
            };

            for ack in acks {
                if ack.ack_sender_id == remote_id && ack.verify(&remote_id).is_ok() {
                    let st = lock_store(&self.store)?;
                    st.apply_delivery_ack(ack.msg_id, &remote_id, ack.status, now_utc)?;
                }
            }

            if envelopes.is_empty() {
                break;
            }

            let batch_len = envelopes.len();
            let mut acked_any = false;
            for env in envelopes {
                if env.sender_id != remote_id {
                    return Err(CoucouError::Unauthorized(
                        "pulled envelope sender_id does not match authenticated remote peer".into(),
                    ));
                }
                let payload = env.open(&self.identity, &remote_id)?;
                {
                    let st = lock_store(&self.store)?;
                    if st.store_inbox_message(
                        env.msg_id,
                        &remote_id,
                        payload.duration_ms,
                        &payload.waveform_peaks,
                        &payload.audio_bytes,
                        env.created_at_utc,
                    )? {
                        total_stored += 1;
                    }
                }
                let ack = DeliveryAck::sign(&self.identity, env.msg_id, AckStatus::Received, now_utc);
                if self
                    .request_frame(remote_addr, &WireFrame::DeliveryAck(ack))
                    .await
                    .is_ok()
                {
                    acked_any = true;
                }
            }

            // If we failed to ACK anything, stop looping to avoid re-pulling the exact same batch.
            if !acked_any || batch_len == 0 {
                break;
            }
        }
        Ok(total_stored)
    }

    /// Completes a bilateral cryptographic invitation handshake with `inviter_addr`.
    pub async fn accept_invite(
        &self,
        inviter_addr: &EndpointAddr,
        invite: &InvitePayload,
        color: ContactColor,
        now_utc: i64,
    ) -> Result<PeerRole> {
        let resp = self
            .request_frame(
                inviter_addr,
                &WireFrame::InviteAccept {
                    token: invite.token,
                    invitee_card: self.identity_card(),
                },
            )
            .await?;
        match resp {
            WireFrame::InviteAccepted {
                inviter_card,
                assigned_role,
            } => {
                inviter_card.verify()?;
                if inviter_card.node_id != invite.inviter_card.node_id {
                    return Err(CoucouError::Unauthorized("inviter identity mismatch".into()));
                }
                let st = lock_store(&self.store)?;
                st.upsert_peer(&inviter_card, assigned_role, color, now_utc)?;
                Ok(assigned_role)
            }
            WireFrame::Error { code, message } => Err(CoucouError::Unauthorized(format!(
                "invite rejected ({code}): {message}"
            ))),
            other => Err(CoucouError::Protocol(format!(
                "unexpected invite response: {other:?}"
            ))),
        }
    }

    /// Sends an `AdminCommand` to a managed Coucou box.
    pub async fn send_admin_command(
        &self,
        box_addr: &EndpointAddr,
        cmd: AdminCommand,
    ) -> Result<AdminResult> {
        let resp = self
            .request_frame(box_addr, &WireFrame::AdminCommand(cmd))
            .await?;
        match resp {
            WireFrame::AdminResult(res) => Ok(res),
            WireFrame::Error { code: 403, message } => Err(CoucouError::Forbidden(message)),
            WireFrame::Error { code, message } => Err(CoucouError::Unauthorized(format!(
                "admin command rejected ({code}): {message}"
            ))),
            other => Err(CoucouError::Protocol(format!(
                "unexpected admin response: {other:?}"
            ))),
        }
    }

    /// Sends a single `WireFrame` on a fresh bidirectional stream and reads one `WireFrame` reply.
    pub async fn request_frame(
        &self,
        remote_addr: &EndpointAddr,
        frame: &WireFrame,
    ) -> Result<WireFrame> {
        send_frame_on_endpoint(&self.endpoint, remote_addr, frame).await
    }

    pub async fn shutdown(self) {
        let _ = self.shutdown_tx.send(());
        self.endpoint.close().await;
        self.accept_task.abort();
    }
}

#[allow(clippy::too_many_arguments)]
async fn handle_connection(
    conn: iroh::endpoint::Connection,
    endpoint: Endpoint,
    identity: DeviceIdentity,
    display_name: String,
    device_kind: DeviceKind,
    store: Arc<Mutex<CoucouStore>>,
    admin_tx: Option<mpsc::UnboundedSender<AdminHookEvent>>,
    mic_status: Option<Arc<Mutex<String>>>,
) -> Result<()> {
    let remote_id: [u8; 32] = *conn.remote_id().as_bytes();

    while let Ok(Ok((mut send, mut recv))) =
        tokio::time::timeout(STREAM_IO_TIMEOUT, conn.accept_bi()).await
    {
        let peer_record = {
            let st = lock_store(&store)?;
            st.get_peer(&remote_id)?
        };

        let is_active = peer_record
            .as_ref()
            .is_some_and(|p| p.status == PeerStatus::Active);
        let max_size = if is_active {
            MAX_FRAME_BYTES
        } else {
            MAX_UNAUTH_FRAME_BYTES
        };

        let raw = match tokio::time::timeout(STREAM_IO_TIMEOUT, recv.read_to_end(max_size + 4)).await {
            Ok(Ok(b)) => b,
            _ => break,
        };
        let frame = match decode_wire_frame(&raw, max_size) {
            Ok(f) => f,
            Err(e) => {
                let _ = write_reply(
                    &mut send,
                    &WireFrame::Error {
                        code: 400,
                        message: e.to_string(),
                    },
                )
                .await;
                break;
            }
        };

        let now = now_unix_secs();
        let reply = match (peer_record, frame) {
            // Unpaired or revoked peer: strictly ONLY valid one-time InviteAccept is allowed for unpaired.
            (None, WireFrame::InviteAccept { token, invitee_card }) => {
                handle_invite_accept(&store, &identity, &display_name, device_kind, &remote_id, &token, &invitee_card, now)
            }
            (None, _) => WireFrame::Error {
                code: 401,
                message: "unauthorized peer".into(),
            },
            (Some(p), _) if p.status != PeerStatus::Active => WireFrame::Error {
                code: 401,
                message: "peer has been revoked".into(),
            },
            // Active peer: VoiceEnvelope
            (Some(_peer), WireFrame::VoiceEnvelope(env)) => {
                handle_voice_envelope(&store, &identity, &remote_id, &env, now)
            }
            // Active peer: DeliveryAck (strictly scoped to remote_id — prevents cross-peer IDOR)
            (Some(_peer), WireFrame::DeliveryAck(ack)) => match ack.verify(&remote_id) {
                Ok(()) => match lock_store(&store).and_then(|st| st.apply_delivery_ack(ack.msg_id, &remote_id, ack.status, now)) {
                    Ok(()) => WireFrame::MessageAccepted { msg_id: ack.msg_id },
                    Err(e) => WireFrame::Error {
                        code: 500,
                        message: e.to_string(),
                    },
                },
                Err(e) => WireFrame::Error {
                    code: 401,
                    message: e.to_string(),
                },
            },
            // Active peer: PullRequest (mobile wake / sync) — paginated to stay well under MAX_FRAME_BYTES!
            (Some(_peer), WireFrame::PullRequest { requester_id, .. }) => {
                if requester_id != remote_id {
                    WireFrame::Error {
                        code: 401,
                        message: "requester_id mismatch".into(),
                    }
                } else {
                    match lock_store(&store).and_then(|st| st.pending_outbox_for_peer(&remote_id)) {
                        Ok(all_envelopes) => {
                            let mut batch = Vec::new();
                            let mut approx_bytes = 0usize;
                            for env in all_envelopes {
                                let env_bytes = env.ciphertext.len() + env.sig.len() + 256;
                                if !batch.is_empty()
                                    && approx_bytes.saturating_add(env_bytes) > MAX_PULL_BATCH_BYTES
                                {
                                    break;
                                }
                                approx_bytes = approx_bytes.saturating_add(env_bytes);
                                batch.push(env);
                            }
                            WireFrame::PullBatch {
                                envelopes: batch,
                                acks: Vec::new(),
                            }
                        }
                        Err(e) => WireFrame::Error {
                            code: 500,
                            message: e.to_string(),
                        },
                    }
                }
            }
            // Active peer: AdminCommand — strictly requires PeerRole::Admin!
            (Some(peer), WireFrame::AdminCommand(cmd)) => {
                if peer.role != PeerRole::Admin {
                    WireFrame::Error {
                        code: 403,
                        message: "admin role required".into(),
                    }
                } else {
                    handle_admin_command(&store, &endpoint, &identity, device_kind, &remote_id, admin_tx.as_ref(), mic_status.as_ref(), cmd, now).await
                }
            }
            _ => WireFrame::Error {
                code: 400,
                message: "unsupported frame".into(),
            },
        };

        let _ = write_reply(&mut send, &reply).await;
        if !is_active {
            // Let the peer finish reading our single reply before closing an unauthenticated conn.
            let _ = tokio::time::timeout(Duration::from_secs(2), send.stopped()).await;
            break;
        }
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn handle_invite_accept(
    store: &Arc<Mutex<CoucouStore>>,
    identity: &DeviceIdentity,
    display_name: &str,
    device_kind: DeviceKind,
    remote_id: &[u8; 32],
    token: &[u8; 32],
    invitee_card: &PeerIdentityCard,
    now: i64,
) -> WireFrame {
    if invitee_card.node_id != *remote_id {
        return WireFrame::Error {
            code: 401,
            message: "invitee card node_id mismatch".into(),
        };
    }
    if let Err(e) = invitee_card.verify() {
        return WireFrame::Error {
            code: 401,
            message: e.to_string(),
        };
    }
    let st = match lock_store(store) {
        Ok(s) => s,
        Err(e) => {
            return WireFrame::Error {
                code: 500,
                message: e.to_string(),
            };
        }
    };
    let role = match st.consume_invite(token, now) {
        Ok(r) => r,
        Err(e) => {
            return WireFrame::Error {
                code: 401,
                message: e.to_string(),
            };
        }
    };
    if let Err(e) = st.upsert_peer(invitee_card, role, ContactColor::Ciel, now) {
        return WireFrame::Error {
            code: 500,
            message: e.to_string(),
        };
    }
    WireFrame::InviteAccepted {
        inviter_card: identity.signed_card(display_name, device_kind),
        assigned_role: role,
    }
}

fn handle_voice_envelope(
    store: &Arc<Mutex<CoucouStore>>,
    identity: &DeviceIdentity,
    remote_id: &[u8; 32],
    env: &VoiceEnvelope,
    now: i64,
) -> WireFrame {
    let payload = match env.open(identity, remote_id) {
        Ok(p) => p,
        Err(e) => {
            return WireFrame::Error {
                code: 401,
                message: e.to_string(),
            };
        }
    };
    let st = match lock_store(store) {
        Ok(s) => s,
        Err(e) => {
            return WireFrame::Error {
                code: 500,
                message: e.to_string(),
            };
        }
    };
    if let Err(e) = st.store_inbox_message(
        env.msg_id,
        remote_id,
        payload.duration_ms,
        &payload.waveform_peaks,
        &payload.audio_bytes,
        env.created_at_utc,
    ) {
        return WireFrame::Error {
            code: 500,
            message: e.to_string(),
        };
    }
    let ack = DeliveryAck::sign(identity, env.msg_id, AckStatus::Received, now);
    WireFrame::DeliveryAck(ack)
}

async fn send_frame_on_endpoint(
    endpoint: &Endpoint,
    remote_addr: &EndpointAddr,
    frame: &WireFrame,
) -> Result<WireFrame> {
    let is_ota = matches!(frame, WireFrame::AdminCommand(AdminCommand::TriggerOtaUpdate));
    let io_timeout = if is_ota {
        Duration::from_secs(90)
    } else {
        STREAM_IO_TIMEOUT
    };

    let conn = tokio::time::timeout(
        STREAM_IO_TIMEOUT,
        endpoint.connect(remote_addr.clone(), COUCOU_ALPN),
    )
    .await
    .map_err(|_| CoucouError::Transport("iroh connect timed out".into()))?
    .map_err(|e| CoucouError::Transport(format!("iroh connect failed: {e}")))?;

    let (mut send, mut recv) = tokio::time::timeout(STREAM_IO_TIMEOUT, conn.open_bi())
        .await
        .map_err(|_| CoucouError::Transport("open_bi timed out".into()))?
        .map_err(|e| CoucouError::Transport(format!("open_bi failed: {e}")))?;

    let bytes = encode_wire_frame(frame, MAX_FRAME_BYTES)?;
    tokio::time::timeout(STREAM_IO_TIMEOUT, send.write_all(&bytes))
        .await
        .map_err(|_| CoucouError::Transport("stream write timed out".into()))?
        .map_err(|e| CoucouError::Transport(format!("stream write failed: {e}")))?;
    send.finish()
        .map_err(|e| CoucouError::Transport(format!("stream finish failed: {e}")))?;

    let resp_bytes = tokio::time::timeout(io_timeout, recv.read_to_end(MAX_FRAME_BYTES + 4))
        .await
        .map_err(|_| CoucouError::Transport("stream read timed out".into()))?
        .map_err(|e| CoucouError::Transport(format!("stream read failed: {e}")))?;
    decode_wire_frame(&resp_bytes, MAX_FRAME_BYTES)
}

#[allow(clippy::too_many_arguments)]
async fn handle_admin_command(
    store: &Arc<Mutex<CoucouStore>>,
    endpoint: &Endpoint,
    identity: &DeviceIdentity,
    device_kind: DeviceKind,
    caller_node_id: &[u8; 32],
    admin_tx: Option<&mpsc::UnboundedSender<AdminHookEvent>>,
    mic_status: Option<&Arc<Mutex<String>>>,
    cmd: AdminCommand,
    now: i64,
) -> WireFrame {
    // Handle async commands before acquiring the synchronous MutexGuard.
    if let AdminCommand::TriggerOtaUpdate = cmd {
        if let Some(tx) = admin_tx {
            let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
            if tx.send(AdminHookEvent::TriggerOtaUpdate { reply_tx }).is_ok() {
                let res = tokio::time::timeout(Duration::from_secs(85), reply_rx)
                    .await
                    .ok()
                    .and_then(|r| r.ok())
                    .unwrap_or_else(|| {
                        AdminResult::Error(
                            "La boîte n’a pas répondu à la demande de mise à jour.".into(),
                        )
                    });
                return WireFrame::AdminResult(res);
            }
        }
        return WireFrame::AdminResult(AdminResult::Error(
            "Mises à jour OTA non disponibles sur cet appareil.".into(),
        ));
    }

    if let AdminCommand::AcceptInvite {
        inviter_iroh_addr_json,
        invite_uri,
        color,
    } = cmd
    {
        let res = accept_invite_from_box_admin(
            store,
            endpoint,
            identity,
            device_kind,
            admin_tx,
            &inviter_iroh_addr_json,
            &invite_uri,
            color,
            now,
        )
        .await;
        return WireFrame::AdminResult(res.unwrap_or_else(|e| AdminResult::Error(e.to_string())));
    }

    let st = match lock_store(store) {
        Ok(s) => s,
        Err(e) => {
            return WireFrame::AdminResult(AdminResult::Error(e.to_string()));
        }
    };
    match cmd {
        AdminCommand::GetBoxState => {
            let res = (|| -> Result<AdminResult> {
                let settings = st.get_settings()?;
                let unread_count = st.list_unread_inbox(None)?.len() as u32;
                let peers = st.list_active_peers()?;
                let cards = st.list_nfc_cards()?;
                let peer_count = peers.len() as u32;
                let nfc_card_count = cards.len() as u32;
                let contacts = peers
                    .into_iter()
                    .map(|p| {
                        let card_uid = cards
                            .iter()
                            .find(|(_, pid)| *pid == p.node_id)
                            .map(|(uid, _)| uid.clone());
                        let has_spoken_name = st.has_spoken_label(&p.node_id);
                        AdminContactInfo {
                            node_id: p.node_id,
                            display_name: p.display_name,
                            role: p.role,
                            device_kind: p.device_kind,
                            color: p.color,
                            secondary_color: p.secondary_color,
                            card_uid,
                            has_spoken_name,
                        }
                    })
                    .collect();
                let current_mic_status = mic_status
                    .and_then(|m| m.lock().ok().map(|s| s.clone()))
                    .unwrap_or_default();
                Ok(AdminResult::BoxState {
                    settings,
                    unread_count,
                    peer_count,
                    nfc_card_count,
                    contacts,
                    firmware_version: env!("CARGO_PKG_VERSION").to_string(),
                    mic_status: current_mic_status,
                })
            })();
            WireFrame::AdminResult(res.unwrap_or_else(|e| AdminResult::Error(e.to_string())))
        }
        AdminCommand::SetSettings(settings) => match st.save_settings(&settings) {
            Ok(()) => {
                if let Some(tx) = admin_tx {
                    let _ = tx.send(AdminHookEvent::SettingsUpdated);
                }
                WireFrame::AdminResult(AdminResult::Ok)
            }
            Err(e) => WireFrame::AdminResult(AdminResult::Error(e.to_string())),
        },
        AdminCommand::SetTimezone { tz_name } => {
            let trimmed = tz_name.trim();
            let valid = !trimmed.is_empty()
                && trimmed.len() <= 64
                && !trimmed.starts_with('/')
                && !trimmed.contains("..")
                && trimmed
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'_' | b'-' | b'+'));
            if !valid {
                WireFrame::AdminResult(AdminResult::Error("invalid IANA timezone".into()))
            } else {
                let tz_path = st.data_dir().join("timezone");
                match crate::storage::write_file_atomic(&tz_path, trimmed.as_bytes()) {
                    Ok(()) => {
                        if let Some(tx) = admin_tx {
                            let _ = tx.send(AdminHookEvent::TimezoneUpdated(trimmed.to_string()));
                        }
                        WireFrame::AdminResult(AdminResult::Ok)
                    }
                    Err(e) => WireFrame::AdminResult(AdminResult::Error(e.to_string())),
                }
            }
        }
        AdminCommand::RevokePeer { peer_node_id } => {
            if &peer_node_id == caller_node_id {
                return WireFrame::AdminResult(AdminResult::Error(
                    "Vous ne pouvez pas vous retirer vous-même.".into(),
                ));
            }
            let target_is_admin = st
                .get_peer(&peer_node_id)
                .ok()
                .flatten()
                .is_some_and(|p| p.role == PeerRole::Admin && p.status == PeerStatus::Active);
            if target_is_admin && st.count_active_admins().unwrap_or(0) <= 1 {
                return WireFrame::AdminResult(AdminResult::Error(
                    "Impossible de retirer le dernier administrateur de la boîte.".into(),
                ));
            }
            match st.revoke_peer(&peer_node_id) {
                Ok(()) => WireFrame::AdminResult(AdminResult::Ok),
                Err(e) => WireFrame::AdminResult(AdminResult::Error(e.to_string())),
            }
        }
        AdminCommand::RemoveNfcCard { peer_node_id } => {
            match st.remove_nfc_card_for_peer(&peer_node_id) {
                Ok(()) => WireFrame::AdminResult(AdminResult::Ok),
                Err(e) => WireFrame::AdminResult(AdminResult::Error(e.to_string())),
            }
        }
        AdminCommand::GetSpokenLabel { peer_node_id } => {
            match st.read_spoken_label(&peer_node_id) {
                Ok(audio_bytes) => WireFrame::AdminResult(AdminResult::SpokenLabel { audio_bytes }),
                Err(e) => WireFrame::AdminResult(AdminResult::Error(e.to_string())),
            }
        }
        AdminCommand::UpdateContact {
            peer_node_id,
            display_name,
            color,
            secondary_color,
            spoken_label_audio,
        } => {
            let bounded_name: String = display_name.trim().chars().take(64).collect();
            let final_name = if bounded_name.is_empty() {
                "Contact".to_string()
            } else {
                bounded_name
            };
            let res = (|| -> Result<()> {
                st.update_peer_profile(&peer_node_id, &final_name, color, secondary_color)?;
                if let Some(audio) = spoken_label_audio
                    && !audio.is_empty()
                {
                    st.save_spoken_label(&peer_node_id, &audio)?;
                }
                Ok(())
            })();
            match res {
                Ok(()) => WireFrame::AdminResult(AdminResult::Ok),
                Err(e) => WireFrame::AdminResult(AdminResult::Error(e.to_string())),
            }
        }
        AdminCommand::StartNfcPairing { peer_node_id, .. } => {
            let (color, secondary_color) = st
                .get_peer(&peer_node_id)
                .ok()
                .flatten()
                .map(|p| (p.color, p.secondary_color))
                .unwrap_or((ContactColor::Ciel, None));
            if let Some(tx) = admin_tx {
                let _ = tx.send(AdminHookEvent::StartNfcPairing {
                    peer_node_id,
                    color,
                    secondary_color,
                });
            }
            WireFrame::AdminResult(AdminResult::NfcPairingStarted)
        }
        AdminCommand::CancelNfcPairing => {
            if let Some(tx) = admin_tx {
                let _ = tx.send(AdminHookEvent::CancelNfcPairing);
            }
            WireFrame::AdminResult(AdminResult::Ok)
        }
        AdminCommand::PreviewLedColor(color) => {
            if let Some(tx) = admin_tx {
                let _ = tx.send(AdminHookEvent::PreviewLedColor {
                    color,
                    secondary_color: None,
                });
            }
            WireFrame::AdminResult(AdminResult::Ok)
        }
        AdminCommand::PreviewLedDuo {
            color,
            secondary_color,
        } => {
            if let Some(tx) = admin_tx {
                let _ = tx.send(AdminHookEvent::PreviewLedColor {
                    color,
                    secondary_color,
                });
            }
            WireFrame::AdminResult(AdminResult::Ok)
        }
        AdminCommand::CreateInvite { intended_role } => {
            let res = (|| -> Result<AdminResult> {
                let box_name = st.get_settings()?.box_name;
                let card = identity.signed_card(box_name, device_kind);
                let invite = InvitePayload::generate(card, intended_role, now);
                st.register_invite(&invite)?;
                let base_uri = invite.to_uri()?;
                let addr_json = serde_json::to_string(&endpoint.addr())
                    .map_err(|e| CoucouError::Protocol(format!("addr serialize: {e}")))?;
                let addr_b64 = URL_SAFE_NO_PAD.encode(addr_json.as_bytes());
                Ok(AdminResult::InviteCreated {
                    invite_uri: format!("{base_uri}&addr={addr_b64}"),
                })
            })();
            WireFrame::AdminResult(res.unwrap_or_else(|e| AdminResult::Error(e.to_string())))
        }
        AdminCommand::AcceptInvite { .. } | AdminCommand::TriggerOtaUpdate => {
            unreachable!("handled before lock")
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn accept_invite_from_box_admin(
    store: &Arc<Mutex<CoucouStore>>,
    endpoint: &Endpoint,
    identity: &DeviceIdentity,
    device_kind: DeviceKind,
    admin_tx: Option<&mpsc::UnboundedSender<AdminHookEvent>>,
    inviter_iroh_addr_json: &str,
    invite_uri: &str,
    color: ContactColor,
    now: i64,
) -> Result<AdminResult> {
    let inviter_addr: EndpointAddr = serde_json::from_str(inviter_iroh_addr_json)
        .map_err(|e| CoucouError::Protocol(format!("invalid inviter addr: {e}")))?;
    let invite = InvitePayload::from_uri(invite_uri)?;
    if inviter_addr.id.as_bytes() != &invite.inviter_card.node_id {
        return Err(CoucouError::Unauthorized(
            "inviter address does not match signed invite identity".into(),
        ));
    }
    if invite.inviter_card.node_id == identity.node_id() {
        return Err(CoucouError::Protocol(
            "impossible de connecter une boîte à elle-même".into(),
        ));
    }
    let box_name = {
        let st = lock_store(store)?;
        st.get_settings()?.box_name
    };
    let invitee_card = identity.signed_card(box_name, device_kind);
    let resp = send_frame_on_endpoint(
        endpoint,
        &inviter_addr,
        &WireFrame::InviteAccept {
            token: invite.token,
            invitee_card,
        },
    )
    .await?;

    match resp {
        WireFrame::InviteAccepted {
            inviter_card,
            assigned_role,
        } => {
            inviter_card.verify()?;
            if inviter_card.node_id != invite.inviter_card.node_id {
                return Err(CoucouError::Unauthorized(
                    "inviter identity mismatch".into(),
                ));
            }
            {
                let st = lock_store(store)?;
                st.upsert_peer(&inviter_card, assigned_role, color, now)?;
            }
            if let Some(tx) = admin_tx {
                let _ = tx.send(AdminHookEvent::PeerAddrLearned {
                    peer_node_id: inviter_card.node_id,
                    addr_json: inviter_iroh_addr_json.to_string(),
                });
            }
            Ok(AdminResult::InviteAccepted {
                peer_node_id: inviter_card.node_id,
                display_name: inviter_card.display_name,
                role: assigned_role,
                device_kind: inviter_card.device_kind,
            })
        }
        WireFrame::Error { code, message } => Err(CoucouError::Unauthorized(format!(
            "invite rejected ({code}): {message}"
        ))),
        other => Err(CoucouError::Protocol(format!(
            "unexpected invite response: {other:?}"
        ))),
    }
}

async fn write_reply(send: &mut iroh::endpoint::SendStream, frame: &WireFrame) -> Result<()> {
    let bytes = encode_wire_frame(frame, MAX_FRAME_BYTES)?;
    tokio::time::timeout(STREAM_IO_TIMEOUT, send.write_all(&bytes))
        .await
        .map_err(|_| CoucouError::Transport("reply write timed out".into()))?
        .map_err(|e| CoucouError::Transport(format!("reply write failed: {e}")))?;
    send.finish()
        .map_err(|e| CoucouError::Transport(format!("reply finish failed: {e}")))?;
    Ok(())
}

fn lock_store(store: &Arc<Mutex<CoucouStore>>) -> Result<std::sync::MutexGuard<'_, CoucouStore>> {
    store
        .lock()
        .map_err(|_| CoucouError::Storage("store mutex poisoned".into()))
}

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
