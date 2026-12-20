//! Real `iroh` P2P QUIC transport (`coucou/v1` ALPN) with default-deny Ed25519 allowlist,
//! role-based authorization (`Admin` vs `Contact`), outbox delivery, and mobile pull sync.

use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use iroh::{Endpoint, EndpointAddr, endpoint::presets};
use tokio::sync::broadcast;
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::{
    CoucouError, Result,
    crypto::{
        AckStatus, DeliveryAck, DeviceIdentity, DeviceKind, PeerIdentityCard, VoiceEnvelope,
        VoicePayload,
    },
    protocol::{
        AdminCommand, AdminResult, COUCOU_ALPN, ContactColor, InvitePayload, MAX_FRAME_BYTES,
        MAX_UNAUTH_FRAME_BYTES, PeerRole, WireFrame, decode_wire_frame, encode_wire_frame,
    },
    storage::{CoucouStore, PeerStatus},
};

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

        let accept_task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = shutdown_rx.recv() => break,
                    incoming = ep_clone.accept() => {
                        let Some(incoming) = incoming else { break; };
                        let id = id_clone.clone();
                        let name = name_clone.clone();
                        let st = Arc::clone(&store_clone);
                        tokio::spawn(async move {
                            if let Ok(conn) = incoming.await {
                                let _ = handle_connection(conn, id, name, device_kind, st).await;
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
                st.apply_delivery_ack(ack.msg_id, ack.status, now_utc)?;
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

    /// Pulls queued messages from a box (used by iOS on app open / `BGAppRefreshTask`)
    /// and sends back signed `DeliveryAck(Received)` receipts.
    pub async fn pull_from_peer(&self, remote_addr: &EndpointAddr, now_utc: i64) -> Result<usize> {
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

        let mut stored_count = 0usize;
        for ack in acks {
            if ack.verify(&ack.ack_sender_id).is_ok() {
                let st = lock_store(&self.store)?;
                st.apply_delivery_ack(ack.msg_id, ack.status, now_utc)?;
            }
        }

        for env in envelopes {
            let sender_id = env.sender_id;
            let payload = env.open(&self.identity, &sender_id)?;
            {
                let st = lock_store(&self.store)?;
                if st.store_inbox_message(
                    env.msg_id,
                    &sender_id,
                    payload.duration_ms,
                    &payload.waveform_peaks,
                    &payload.audio_bytes,
                    env.created_at_utc,
                )? {
                    stored_count += 1;
                }
            }
            let ack = DeliveryAck::sign(&self.identity, env.msg_id, AckStatus::Received, now_utc);
            let _ = self
                .request_frame(remote_addr, &WireFrame::DeliveryAck(ack))
                .await;
        }
        Ok(stored_count)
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
                st.upsert_peer(&inviter_card, PeerRole::Contact, color, now_utc)?;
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
        let conn = self
            .endpoint
            .connect(remote_addr.clone(), COUCOU_ALPN)
            .await
            .map_err(|e| CoucouError::Transport(format!("iroh connect failed: {e}")))?;

        let (mut send, mut recv) = conn
            .open_bi()
            .await
            .map_err(|e| CoucouError::Transport(format!("open_bi failed: {e}")))?;

        let bytes = encode_wire_frame(frame, MAX_FRAME_BYTES)?;
        send.write_all(&bytes)
            .await
            .map_err(|e| CoucouError::Transport(format!("stream write failed: {e}")))?;
        send.finish()
            .map_err(|e| CoucouError::Transport(format!("stream finish failed: {e}")))?;

        let resp_bytes = recv
            .read_to_end(MAX_FRAME_BYTES + 4)
            .await
            .map_err(|e| CoucouError::Transport(format!("stream read failed: {e}")))?;
        decode_wire_frame(&resp_bytes, MAX_FRAME_BYTES)
    }

    pub async fn shutdown(self) {
        let _ = self.shutdown_tx.send(());
        self.endpoint.close().await;
        self.accept_task.abort();
    }
}

async fn handle_connection(
    conn: iroh::endpoint::Connection,
    identity: DeviceIdentity,
    display_name: String,
    device_kind: DeviceKind,
    store: Arc<Mutex<CoucouStore>>,
) -> Result<()> {
    let remote_id: [u8; 32] = *conn.remote_id().as_bytes();

    while let Ok((mut send, mut recv)) = conn.accept_bi().await {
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

        let raw = match recv.read_to_end(max_size + 4).await {
            Ok(b) => b,
            Err(_) => break,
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
            // Active peer: DeliveryAck
            (Some(_peer), WireFrame::DeliveryAck(ack)) => match ack.verify(&remote_id) {
                Ok(()) => match lock_store(&store).and_then(|st| st.apply_delivery_ack(ack.msg_id, ack.status, now)) {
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
            // Active peer: PullRequest (mobile wake / sync)
            (Some(_peer), WireFrame::PullRequest { requester_id, .. }) => {
                if requester_id != remote_id {
                    WireFrame::Error {
                        code: 401,
                        message: "requester_id mismatch".into(),
                    }
                } else {
                    match lock_store(&store).and_then(|st| st.pending_outbox_for_peer(&remote_id)) {
                        Ok(envelopes) => WireFrame::PullBatch {
                            envelopes,
                            acks: Vec::new(),
                        },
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
                    handle_admin_command(&store, cmd)
                }
            }
            _ => WireFrame::Error {
                code: 400,
                message: "unsupported frame".into(),
            },
        };

        let _ = write_reply(&mut send, &reply).await;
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

fn handle_admin_command(store: &Arc<Mutex<CoucouStore>>, cmd: AdminCommand) -> WireFrame {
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
                let peer_count = st.list_active_peers()?.len() as u32;
                let nfc_card_count = st.count_nfc_cards()?;
                Ok(AdminResult::BoxState {
                    settings,
                    unread_count,
                    peer_count,
                    nfc_card_count,
                })
            })();
            WireFrame::AdminResult(res.unwrap_or_else(|e| AdminResult::Error(e.to_string())))
        }
        AdminCommand::SetSettings(settings) => match st.save_settings(&settings) {
            Ok(()) => WireFrame::AdminResult(AdminResult::Ok),
            Err(e) => WireFrame::AdminResult(AdminResult::Error(e.to_string())),
        },
        AdminCommand::RevokePeer { peer_node_id } => match st.revoke_peer(&peer_node_id) {
            Ok(()) => WireFrame::AdminResult(AdminResult::Ok),
            Err(e) => WireFrame::AdminResult(AdminResult::Error(e.to_string())),
        },
        AdminCommand::StartNfcPairing { .. } => {
            WireFrame::AdminResult(AdminResult::NfcPairingStarted)
        }
        AdminCommand::CancelNfcPairing
        | AdminCommand::PreviewLedColor(_)
        | AdminCommand::UpdateContact { .. } => WireFrame::AdminResult(AdminResult::Ok),
    }
}

async fn write_reply(send: &mut iroh::endpoint::SendStream, frame: &WireFrame) -> Result<()> {
    let bytes = encode_wire_frame(frame, MAX_FRAME_BYTES)?;
    send.write_all(&bytes)
        .await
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
