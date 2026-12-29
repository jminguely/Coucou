//! Crash-safe local SQLite WAL persistence, atomic encrypted blob writes,
//! 1-to-1 NFC card mapping, and 7-day retention janitor.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, params};
use uuid::Uuid;
use zeroize::Zeroize;

use crate::{
    CoucouError, Result,
    crypto::{AckStatus, AtRestCipher, DeviceIdentity, DeviceKind, PeerIdentityCard, VoiceEnvelope},
    protocol::{BoxSettings, ContactColor, InvitePayload, PeerRole, hash_invite_token},
};

/// Default retention window for read messages on a Coucou box (7 days).
pub const BOX_READ_RETENTION_SECS: i64 = 7 * 24 * 3600;

/// Default expiry for undelivered outbox blobs (14 days).
pub const OUTBOX_EXPIRY_SECS: i64 = 14 * 24 * 3600;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeerStatus {
    Active,
    Revoked,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerRecord {
    pub node_id: [u8; 32],
    pub x25519_pk: [u8; 32],
    pub display_name: String,
    pub role: PeerRole,
    pub device_kind: DeviceKind,
    pub color: ContactColor,
    pub secondary_color: Option<ContactColor>,
    pub status: PeerStatus,
    pub wake_url: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageDirection {
    In,
    Out,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageState {
    Queued,
    Sent,
    Received,
    Played,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredMessage {
    pub msg_id: Uuid,
    pub peer_node_id: [u8; 32],
    pub direction: MessageDirection,
    pub blob_rel_path: String,
    pub duration_ms: u32,
    pub waveform_peaks: Vec<u8>,
    pub state: MessageState,
    pub created_at_utc: i64,
    pub played_at_utc: Option<i64>,
}

/// Local-first SQLite + encrypted blob storage rooted at `data_dir` (e.g., `/data` on Pi).
pub struct CoucouStore {
    data_dir: PathBuf,
    conn: Connection,
    at_rest: AtRestCipher,
}

impl CoucouStore {
    /// Opens or initializes a Coucou store inside `data_dir`.
    pub fn open(
        data_dir: impl AsRef<Path>,
        hardware_serial: &str,
        identity_override: Option<DeviceIdentity>,
    ) -> Result<(Self, DeviceIdentity)> {
        let data_dir = data_dir.as_ref().to_path_buf();
        fs::create_dir_all(data_dir.join("db"))?;
        fs::create_dir_all(data_dir.join("blobs/inbox"))?;
        fs::create_dir_all(data_dir.join("blobs/outbox"))?;
        fs::create_dir_all(data_dir.join("blobs/labels"))?;
        fs::create_dir_all(data_dir.join("identity"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(data_dir.join("identity"), fs::Permissions::from_mode(0o700));
        }

        let key_path = data_dir.join("identity/device.key");
        let identity = if let Some(id) = identity_override {
            let new_raw = id.to_raw_bytes();
            let needs_write = match fs::read(&key_path) {
                Ok(mut existing) => {
                    let same = existing.as_slice() == new_raw.as_slice();
                    existing.zeroize();
                    !same
                }
                Err(_) => true,
            };
            if needs_write {
                write_file_atomic(&key_path, &new_raw[..])?;
            }
            id
        } else if key_path.exists() {
            let mut raw = fs::read(&key_path)?;
            let res = DeviceIdentity::from_raw_bytes(&raw);
            raw.zeroize();
            res?
        } else {
            let id = DeviceIdentity::generate();
            let raw = id.to_raw_bytes();
            write_file_atomic(&key_path, &raw[..])?;
            id
        };

        // Derive device-bound at-rest key from the private X25519 material + hardware serial.
        let raw_id = identity.to_raw_bytes();
        let mut local_secret = [0u8; 32];
        local_secret.copy_from_slice(&raw_id[32..64]);
        let at_rest = AtRestCipher::new(&local_secret, hardware_serial)?;
        local_secret.zeroize();

        let db_path = data_dir.join("db/coucou.sqlite");
        let conn = Connection::open(db_path)?;
        conn.busy_timeout(Duration::from_secs(5))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "FULL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;

        let store = Self {
            data_dir,
            conn,
            at_rest,
        };
        store.migrate()?;
        Ok((store, identity))
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    fn migrate(&self) -> Result<()> {
        self.conn.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS box_settings (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                box_name TEXT NOT NULL,
                max_volume_pct INTEGER NOT NULL,
                quiet_start_min INTEGER NOT NULL,
                quiet_end_min INTEGER NOT NULL,
                active_led_pct INTEGER NOT NULL,
                quiet_led_pct INTEGER NOT NULL,
                wait_for_reply_before_next INTEGER NOT NULL DEFAULT 0
            );

            CREATE TABLE IF NOT EXISTS peers (
                node_id BLOB PRIMARY KEY,
                x25519_pk BLOB NOT NULL,
                display_name TEXT NOT NULL,
                role TEXT NOT NULL,
                device_kind TEXT NOT NULL,
                color_id TEXT NOT NULL,
                secondary_color_id TEXT,
                status TEXT NOT NULL,
                wake_url TEXT,
                created_at_utc INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS nfc_cards (
                card_uid TEXT PRIMARY KEY,
                peer_node_id BLOB NOT NULL UNIQUE REFERENCES peers(node_id) ON DELETE CASCADE,
                assigned_at_utc INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS invites (
                token_hash BLOB PRIMARY KEY,
                intended_role TEXT NOT NULL,
                expires_at_utc INTEGER NOT NULL,
                consumed_at_utc INTEGER
            );

            CREATE TABLE IF NOT EXISTS messages (
                msg_id TEXT PRIMARY KEY,
                peer_node_id BLOB NOT NULL REFERENCES peers(node_id),
                direction TEXT NOT NULL,
                blob_rel_path TEXT NOT NULL,
                duration_ms INTEGER NOT NULL,
                waveform_peaks BLOB NOT NULL,
                state TEXT NOT NULL,
                created_at_utc INTEGER NOT NULL,
                played_at_utc INTEGER
            );

            CREATE INDEX IF NOT EXISTS idx_messages_inbox_unread
                ON messages(direction, played_at_utc, created_at_utc);
            CREATE INDEX IF NOT EXISTS idx_messages_outbox_pending
                ON messages(direction, state, peer_node_id);
            ",
        )?;

        // Idempotent migration for existing boxes upgrading from v0.1–v0.3.1 to v0.3.2 duotones.
        let _ = self
            .conn
            .execute("ALTER TABLE peers ADD COLUMN secondary_color_id TEXT", []);
        // Idempotent migration for `wait_for_reply_before_next` option.
        let _ = self.conn.execute(
            "ALTER TABLE box_settings ADD COLUMN wait_for_reply_before_next INTEGER NOT NULL DEFAULT 0",
            [],
        );

        // Seed default box settings if missing.
        let defaults = BoxSettings::default();
        self.conn.execute(
            "INSERT OR IGNORE INTO box_settings
             (id, box_name, max_volume_pct, quiet_start_min, quiet_end_min, active_led_pct, quiet_led_pct, wait_for_reply_before_next)
             VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                defaults.box_name,
                defaults.max_volume_pct,
                defaults.quiet_start_min,
                defaults.quiet_end_min,
                defaults.active_led_pct,
                defaults.quiet_led_pct,
                i32::from(defaults.wait_for_reply_before_next),
            ],
        )?;
        Ok(())
    }

    // ---- Settings ----

    pub fn get_settings(&self) -> Result<BoxSettings> {
        self.conn
            .query_row(
                "SELECT box_name, max_volume_pct, quiet_start_min, quiet_end_min, active_led_pct, quiet_led_pct, wait_for_reply_before_next
                 FROM box_settings WHERE id = 1",
                [],
                |r| {
                    let wait_flag: i32 = r.get(6)?;
                    Ok(BoxSettings {
                        box_name: r.get(0)?,
                        max_volume_pct: r.get(1)?,
                        quiet_start_min: r.get(2)?,
                        quiet_end_min: r.get(3)?,
                        active_led_pct: r.get(4)?,
                        quiet_led_pct: r.get(5)?,
                        wait_for_reply_before_next: wait_flag != 0,
                    })
                },
            )
            .map_err(Into::into)
    }

    pub fn save_settings(&self, settings: &BoxSettings) -> Result<()> {
        let s = settings.clone().sanitized();
        self.conn.execute(
            "UPDATE box_settings
             SET box_name = ?1, max_volume_pct = ?2, quiet_start_min = ?3,
                 quiet_end_min = ?4, active_led_pct = ?5, quiet_led_pct = ?6,
                 wait_for_reply_before_next = ?7
             WHERE id = 1",
            params![
                s.box_name,
                s.max_volume_pct,
                s.quiet_start_min,
                s.quiet_end_min,
                s.active_led_pct,
                s.quiet_led_pct,
                i32::from(s.wait_for_reply_before_next),
            ],
        )?;
        Ok(())
    }

    // ---- Peers & Authorization ----

    pub fn upsert_peer(
        &self,
        card: &PeerIdentityCard,
        role: PeerRole,
        color: ContactColor,
        now_utc: i64,
    ) -> Result<()> {
        card.verify()?;
        self.conn.execute(
            "INSERT INTO peers (node_id, x25519_pk, display_name, role, device_kind, color_id, status, wake_url, created_at_utc)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'Active', NULL, ?7)
             ON CONFLICT(node_id) DO UPDATE SET
               x25519_pk = excluded.x25519_pk,
               display_name = excluded.display_name,
               role = excluded.role,
               color_id = excluded.color_id,
               status = 'Active'",
            params![
                card.node_id.as_slice(),
                card.x25519_pk.as_slice(),
                card.display_name,
                role_to_str(role),
                kind_to_str(card.device_kind),
                color.id(),
                now_utc,
            ],
        )?;
        Ok(())
    }

    pub fn get_peer(&self, node_id: &[u8; 32]) -> Result<Option<PeerRecord>> {
        self.conn
            .query_row(
                "SELECT node_id, x25519_pk, display_name, role, device_kind, color_id, status, wake_url, secondary_color_id
                 FROM peers WHERE node_id = ?1",
                params![node_id.as_slice()],
                row_to_peer,
            )
            .optional()
            .map_err(Into::into)
    }

    pub fn list_active_peers(&self) -> Result<Vec<PeerRecord>> {
        let mut stmt = self.conn.prepare(
            "SELECT node_id, x25519_pk, display_name, role, device_kind, color_id, status, wake_url, secondary_color_id
             FROM peers WHERE status = 'Active' ORDER BY display_name ASC",
        )?;
        let rows = stmt.query_map([], row_to_peer)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn count_active_admins(&self) -> Result<u32> {
        let count: u32 = self.conn.query_row(
            "SELECT COUNT(*) FROM peers WHERE role = 'Admin' AND status = 'Active'",
            [],
            |r| r.get(0),
        )?;
        Ok(count)
    }

    pub fn has_any_admin(&self) -> Result<bool> {
        Ok(self.count_active_admins()? > 0)
    }

    pub fn revoke_peer(&self, node_id: &[u8; 32]) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "UPDATE peers SET status = 'Revoked' WHERE node_id = ?1",
            params![node_id.as_slice()],
        )?;
        tx.execute(
            "DELETE FROM nfc_cards WHERE peer_node_id = ?1",
            params![node_id.as_slice()],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn update_peer_color(&self, node_id: &[u8; 32], color: ContactColor) -> Result<()> {
        self.conn.execute(
            "UPDATE peers SET color_id = ?1 WHERE node_id = ?2",
            params![color.id(), node_id.as_slice()],
        )?;
        Ok(())
    }

    // ---- 1-to-1 NFC Cards ----

    /// Assigns `card_uid` strictly 1-to-1 to `peer_node_id` inside an atomic SQLite transaction.
    /// Replaces any prior binding for that card UID or that peer.
    pub fn assign_nfc_card(
        &self,
        card_uid: &str,
        peer_node_id: &[u8; 32],
        now_utc: i64,
    ) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "DELETE FROM nfc_cards WHERE card_uid = ?1 OR peer_node_id = ?2",
            params![card_uid, peer_node_id.as_slice()],
        )?;
        tx.execute(
            "INSERT INTO nfc_cards (card_uid, peer_node_id, assigned_at_utc) VALUES (?1, ?2, ?3)",
            params![card_uid, peer_node_id.as_slice(), now_utc],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Removes only the physical NFC card mapping for `peer_node_id`, preserving the peer & messages.
    pub fn remove_nfc_card_for_peer(&self, peer_node_id: &[u8; 32]) -> Result<()> {
        self.conn.execute(
            "DELETE FROM nfc_cards WHERE peer_node_id = ?1",
            params![peer_node_id.as_slice()],
        )?;
        Ok(())
    }

    pub fn resolve_nfc_card(&self, card_uid: &str) -> Result<Option<PeerRecord>> {
        self.conn
            .query_row(
                "SELECT p.node_id, p.x25519_pk, p.display_name, p.role, p.device_kind, p.color_id, p.status, p.wake_url, p.secondary_color_id
                 FROM nfc_cards c
                 JOIN peers p ON p.node_id = c.peer_node_id
                 WHERE c.card_uid = ?1 AND p.status = 'Active'",
                params![card_uid],
                row_to_peer,
            )
            .optional()
            .map_err(Into::into)
    }

    pub fn count_nfc_cards(&self) -> Result<u32> {
        let count: u32 = self.conn.query_row(
            "SELECT COUNT(*) FROM nfc_cards c JOIN peers p ON p.node_id = c.peer_node_id WHERE p.status = 'Active'",
            [],
            |r| r.get(0),
        )?;
        Ok(count)
    }

    pub fn list_nfc_cards(&self) -> Result<Vec<(String, [u8; 32])>> {
        let mut stmt = self.conn.prepare(
            "SELECT c.card_uid, c.peer_node_id FROM nfc_cards c
             JOIN peers p ON p.node_id = c.peer_node_id
             WHERE p.status = 'Active'
             ORDER BY c.assigned_at_utc ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            let uid: String = r.get(0)?;
            let vec: Vec<u8> = r.get(1)?;
            let mut peer = [0u8; 32];
            if vec.len() == 32 {
                peer.copy_from_slice(&vec);
            }
            Ok((uid, peer))
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// Lists all messages (incoming and outgoing) for a specific peer in chronological order.
    pub fn list_messages_for_peer(&self, peer_node_id: &[u8; 32]) -> Result<Vec<StoredMessage>> {
        let mut stmt = self.conn.prepare(
            "SELECT msg_id, peer_node_id, direction, blob_rel_path, duration_ms, waveform_peaks, state, created_at_utc, played_at_utc
             FROM messages
             WHERE peer_node_id = ?1
             ORDER BY created_at_utc ASC",
        )?;
        let mut out = Vec::new();
        for r in stmt.query_map(params![peer_node_id.as_slice()], row_to_message)? {
            out.push(r?);
        }
        Ok(out)
    }

    /// Returns total pending undelivered messages in the local outbox.
    pub fn pending_outbox_count(&self) -> Result<u32> {
        let count: u32 = self.conn.query_row(
            "SELECT COUNT(*) FROM messages WHERE direction = 'Out' AND state IN ('Queued', 'Sent')",
            [],
            |r| r.get(0),
        )?;
        Ok(count)
    }

    /// Returns true if the most recent message exchanged with `peer_node_id` is outgoing (`Out`),
    /// meaning the contact has not yet replied since the last message sent by this box.
    /// Applies to all contacts (phones and boxes), unlocks immediately on any incoming message
    /// (even before playback), and has no time expiry.
    pub fn has_unanswered_outgoing(&self, peer_node_id: &[u8; 32]) -> Result<bool> {
        let dir: Option<String> = self
            .conn
            .query_row(
                "SELECT direction FROM messages
                 WHERE peer_node_id = ?1
                 ORDER BY created_at_utc DESC, rowid DESC
                 LIMIT 1",
                params![peer_node_id.as_slice()],
                |r| r.get(0),
            )
            .optional()?;
        Ok(dir.as_deref() == Some("Out"))
    }

    // ---- One-Time Invites ----

    pub fn register_invite(&self, invite: &InvitePayload) -> Result<()> {
        let hash = invite.token_hash();
        self.conn.execute(
            "INSERT INTO invites (token_hash, intended_role, expires_at_utc, consumed_at_utc)
             VALUES (?1, ?2, ?3, NULL)",
            params![
                hash.as_slice(),
                role_to_str(invite.intended_role),
                invite.expires_at_utc
            ],
        )?;
        Ok(())
    }

    /// Atomically verifies and consumes a one-time invite token.
    pub fn consume_invite(&self, raw_token: &[u8; 32], now_utc: i64) -> Result<PeerRole> {
        let hash = hash_invite_token(raw_token);
        let row: Option<(String, i64, Option<i64>)> = self
            .conn
            .query_row(
                "SELECT intended_role, expires_at_utc, consumed_at_utc FROM invites WHERE token_hash = ?1",
                params![hash.as_slice()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;

        let (role_str, expires_at, consumed_at) =
            row.ok_or_else(|| CoucouError::Unauthorized("unknown invite token".into()))?;
        if consumed_at.is_some() {
            return Err(CoucouError::Unauthorized("invite token already consumed".into()));
        }
        if now_utc > expires_at {
            return Err(CoucouError::Unauthorized("invite token expired".into()));
        }

        let updated = self.conn.execute(
            "UPDATE invites SET consumed_at_utc = ?1 WHERE token_hash = ?2 AND consumed_at_utc IS NULL",
            params![now_utc, hash.as_slice()],
        )?;
        if updated != 1 {
            return Err(CoucouError::Unauthorized("invite token race rejected".into()));
        }
        Ok(str_to_role(&role_str))
    }

    // ---- Messages & Encrypted Blobs ----

    /// Stores an already E2EE-sealed outgoing `VoiceEnvelope` in `blobs/outbox/<msg_id>.enc`.
    pub fn enqueue_outbox(&self, envelope: &VoiceEnvelope, waveform_peaks: &[u8]) -> Result<()> {
        let mut cbor = Vec::new();
        ciborium::into_writer(envelope, &mut cbor)
            .map_err(|e| CoucouError::Protocol(format!("encode outbox envelope: {e}")))?;

        let rel = format!("blobs/outbox/{}.enc", envelope.msg_id);
        let full = self.data_dir.join(&rel);
        write_file_atomic(&full, &cbor)?;

        self.conn.execute(
            "INSERT OR IGNORE INTO messages
             (msg_id, peer_node_id, direction, blob_rel_path, duration_ms, waveform_peaks, state, created_at_utc, played_at_utc)
             VALUES (?1, ?2, 'Out', ?3, ?4, ?5, 'Queued', ?6, NULL)",
            params![
                envelope.msg_id.to_string(),
                envelope.recipient_id.as_slice(),
                rel,
                envelope.duration_ms,
                waveform_peaks,
                envelope.created_at_utc,
            ],
        )?;
        Ok(())
    }

    /// Loads pending sealed `VoiceEnvelope`s addressed to `peer_node_id`.
    pub fn pending_outbox_for_peer(&self, peer_node_id: &[u8; 32]) -> Result<Vec<VoiceEnvelope>> {
        let mut stmt = self.conn.prepare(
            "SELECT blob_rel_path FROM messages
             WHERE direction = 'Out' AND state IN ('Queued', 'Sent') AND peer_node_id = ?1
             ORDER BY created_at_utc ASC",
        )?;
        let paths = stmt.query_map(params![peer_node_id.as_slice()], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for rel in paths {
            let rel = rel?;
            let full = self.data_dir.join(&rel);
            if full.exists() {
                let raw = fs::read(&full)?;
                let env: VoiceEnvelope = ciborium::from_reader(raw.as_slice())
                    .map_err(|e| CoucouError::Storage(format!("corrupt outbox envelope: {e}")))?;
                out.push(env);
            }
        }
        Ok(out)
    }

    /// Stores a verified incoming voice message encrypted at rest in `blobs/inbox/<msg_id>.enc`.
    /// Idempotent by `msg_id`: returns `Ok(false)` if already stored (replay deduplication).
    pub fn store_inbox_message(
        &self,
        msg_id: Uuid,
        sender_node_id: &[u8; 32],
        duration_ms: u32,
        waveform_peaks: &[u8],
        plaintext_audio: &[u8],
        created_at_utc: i64,
    ) -> Result<bool> {
        let exists: bool = self
            .conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM messages WHERE msg_id = ?1)",
                params![msg_id.to_string()],
                |r| r.get(0),
            )?;
        if exists {
            return Ok(false);
        }

        let rel = format!("blobs/inbox/{msg_id}.enc");
        let full = self.data_dir.join(&rel);
        let encrypted = self.at_rest.encrypt_blob(&msg_id.to_string(), plaintext_audio)?;
        write_file_atomic(&full, &encrypted)?;

        self.conn.execute(
            "INSERT INTO messages
             (msg_id, peer_node_id, direction, blob_rel_path, duration_ms, waveform_peaks, state, created_at_utc, played_at_utc)
             VALUES (?1, ?2, 'In', ?3, ?4, ?5, 'Received', ?6, NULL)",
            params![
                msg_id.to_string(),
                sender_node_id.as_slice(),
                rel,
                duration_ms,
                waveform_peaks,
                created_at_utc,
            ],
        )?;
        Ok(true)
    }

    /// Reads and decrypts the audio bytes of a stored inbox message.
    pub fn read_inbox_audio(&self, msg_id: Uuid) -> Result<Vec<u8>> {
        let rel: String = self.conn.query_row(
            "SELECT blob_rel_path FROM messages WHERE msg_id = ?1 AND direction = 'In'",
            params![msg_id.to_string()],
            |r| r.get(0),
        )?;
        let sealed = fs::read(self.data_dir.join(rel))?;
        self.at_rest.decrypt_blob(&msg_id.to_string(), &sealed)
    }

    /// Updates a paired contact's display name and calibrated uni/duotone LED color(s).
    pub fn update_peer_profile(
        &self,
        node_id: &[u8; 32],
        display_name: &str,
        color: ContactColor,
        secondary_color: Option<ContactColor>,
    ) -> Result<()> {
        let sec = secondary_color.filter(|&c| c != color).map(ContactColor::id);
        self.conn.execute(
            "UPDATE peers SET display_name = ?1, color_id = ?2, secondary_color_id = ?3 WHERE node_id = ?4",
            params![display_name, color.id(), sec, node_id.as_slice()],
        )?;
        Ok(())
    }

    /// Encrypts and persists a parent-recorded spoken contact name in `blobs/labels/<peer_hex>.enc`.
    pub fn save_spoken_label(&self, peer_node_id: &[u8; 32], plaintext_audio: &[u8]) -> Result<()> {
        let hex_id = hex::encode(peer_node_id);
        let full = self.data_dir.join(format!("blobs/labels/{hex_id}.enc"));
        let encrypted = self.at_rest.encrypt_blob(&format!("label:{hex_id}"), plaintext_audio)?;
        write_file_atomic(&full, &encrypted)
    }

    /// Returns whether an encrypted spoken contact name exists on disk for `peer_node_id`.
    pub fn has_spoken_label(&self, peer_node_id: &[u8; 32]) -> bool {
        let hex_id = hex::encode(peer_node_id);
        self.data_dir.join(format!("blobs/labels/{hex_id}.enc")).exists()
    }

    /// Loads and decrypts a parent-recorded spoken contact name if present.
    pub fn read_spoken_label(&self, peer_node_id: &[u8; 32]) -> Result<Option<Vec<u8>>> {
        let hex_id = hex::encode(peer_node_id);
        let full = self.data_dir.join(format!("blobs/labels/{hex_id}.enc"));
        if !full.exists() {
            return Ok(None);
        }
        let sealed = fs::read(full)?;
        Ok(Some(
            self.at_rest.decrypt_blob(&format!("label:{hex_id}"), &sealed)?,
        ))
    }

    /// Applies an incoming `DeliveryAck` strictly scoped to `expected_peer_id`:
    /// marks the message Received/Played (never downgrading `Played` back to `Received`)
    /// and purges the outbox blob.
    pub fn apply_delivery_ack(
        &self,
        msg_id: Uuid,
        expected_peer_id: &[u8; 32],
        status: AckStatus,
        now_utc: i64,
    ) -> Result<()> {
        let rel: Option<String> = self
            .conn
            .query_row(
                "SELECT blob_rel_path FROM messages
                 WHERE msg_id = ?1 AND direction = 'Out' AND peer_node_id = ?2",
                params![msg_id.to_string(), expected_peer_id.as_slice()],
                |r| r.get(0),
            )
            .optional()?;

        if let Some(rel) = rel {
            let full = self.data_dir.join(rel);
            if full.exists() {
                let _ = fs::remove_file(full);
            }
            match status {
                AckStatus::Received => {
                    self.conn.execute(
                        "UPDATE messages
                         SET state = CASE WHEN state = 'Played' THEN 'Played' ELSE 'Received' END
                         WHERE msg_id = ?1 AND direction = 'Out' AND peer_node_id = ?2",
                        params![msg_id.to_string(), expected_peer_id.as_slice()],
                    )?;
                }
                AckStatus::Played => {
                    self.conn.execute(
                        "UPDATE messages
                         SET state = 'Played', played_at_utc = COALESCE(played_at_utc, ?1)
                         WHERE msg_id = ?2 AND direction = 'Out' AND peer_node_id = ?3",
                        params![now_utc, msg_id.to_string(), expected_peer_id.as_slice()],
                    )?;
                }
            }
        }
        Ok(())
    }

    /// Marks an incoming message as played by the child / user.
    pub fn mark_inbox_played(&self, msg_id: Uuid, now_utc: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE messages SET state = 'Played', played_at_utc = COALESCE(played_at_utc, ?1)
             WHERE msg_id = ?2 AND direction = 'In'",
            params![now_utc, msg_id.to_string()],
        )?;
        Ok(())
    }

    /// Lists unread incoming messages oldest-first (optionally filtered to a specific sender).
    pub fn list_unread_inbox(&self, peer_filter: Option<&[u8; 32]>) -> Result<Vec<StoredMessage>> {
        let mut out = Vec::new();
        if let Some(peer) = peer_filter {
            let mut stmt = self.conn.prepare(
                "SELECT msg_id, peer_node_id, direction, blob_rel_path, duration_ms, waveform_peaks, state, created_at_utc, played_at_utc
                 FROM messages
                 WHERE direction = 'In' AND played_at_utc IS NULL AND peer_node_id = ?1
                 ORDER BY created_at_utc ASC",
            )?;
            for r in stmt.query_map(params![peer.as_slice()], row_to_message)? {
                out.push(r?);
            }
        } else {
            let mut stmt = self.conn.prepare(
                "SELECT msg_id, peer_node_id, direction, blob_rel_path, duration_ms, waveform_peaks, state, created_at_utc, played_at_utc
                 FROM messages
                 WHERE direction = 'In' AND played_at_utc IS NULL
                 ORDER BY created_at_utc ASC",
            )?;
            for r in stmt.query_map([], row_to_message)? {
                out.push(r?);
            }
        }
        Ok(out)
    }

    /// Returns the most recent incoming message (optionally for a specific sender) for replay.
    pub fn latest_inbox_message(&self, peer_filter: Option<&[u8; 32]>) -> Result<Option<StoredMessage>> {
        if let Some(peer) = peer_filter {
            self.conn
                .query_row(
                    "SELECT msg_id, peer_node_id, direction, blob_rel_path, duration_ms, waveform_peaks, state, created_at_utc, played_at_utc
                     FROM messages WHERE direction = 'In' AND peer_node_id = ?1
                     ORDER BY created_at_utc DESC LIMIT 1",
                    params![peer.as_slice()],
                    row_to_message,
                )
                .optional()
                .map_err(Into::into)
        } else {
            self.conn
                .query_row(
                    "SELECT msg_id, peer_node_id, direction, blob_rel_path, duration_ms, waveform_peaks, state, created_at_utc, played_at_utc
                     FROM messages WHERE direction = 'In'
                     ORDER BY created_at_utc DESC LIMIT 1",
                    [],
                    row_to_message,
                )
                .optional()
                .map_err(Into::into)
        }
    }

    /// Enforces box retention policy:
    /// - Never deletes unread incoming messages.
    /// - Always keeps at least the most recent read incoming message per contact.
    /// - Purges older read incoming messages beyond `BOX_READ_RETENTION_SECS` (7 days).
    /// - Purges expired undelivered outbox blobs beyond `OUTBOX_EXPIRY_SECS` (14 days).
    pub fn run_retention_janitor(&self, now_utc: i64) -> Result<usize> {
        let cutoff_in = now_utc - BOX_READ_RETENTION_SECS;
        let cutoff_out = now_utc - OUTBOX_EXPIRY_SECS;

        let mut stmt = self.conn.prepare(
            "SELECT m.msg_id, m.blob_rel_path FROM messages m
             WHERE m.direction = 'In'
               AND m.played_at_utc IS NOT NULL
               AND m.created_at_utc < ?1
               AND m.msg_id NOT IN (
                   SELECT m2.msg_id FROM messages m2
                   WHERE m2.direction = 'In' AND m2.peer_node_id = m.peer_node_id
                   ORDER BY m2.created_at_utc DESC LIMIT 1
               )
             UNION
             SELECT m.msg_id, m.blob_rel_path FROM messages m
             WHERE m.direction = 'Out'
               AND m.created_at_utc < ?2
               AND EXISTS (
                   SELECT 1 FROM messages m3
                   WHERE m3.peer_node_id = m.peer_node_id
                     AND (
                         m3.created_at_utc > m.created_at_utc
                         OR (m3.created_at_utc = m.created_at_utc AND m3.rowid > m.rowid)
                     )
               )",
        )?;

        let mut to_delete: Vec<(String, String)> = Vec::new();
        for row in stmt.query_map(params![cutoff_in, cutoff_out], |r| Ok((r.get(0)?, r.get(1)?)))? {
            to_delete.push(row?);
        }
        drop(stmt);

        let tx = self.conn.unchecked_transaction()?;
        for (msg_id, rel) in &to_delete {
            let full = self.data_dir.join(rel);
            if full.exists() {
                let _ = fs::remove_file(full);
            }
            tx.execute("DELETE FROM messages WHERE msg_id = ?1", params![msg_id])?;
        }
        // Also prune expired or consumed one-time invites so SQLite stays tidy.
        tx.execute(
            "DELETE FROM invites WHERE consumed_at_utc IS NOT NULL OR expires_at_utc < ?1",
            params![now_utc],
        )?;
        tx.commit()?;
        Ok(to_delete.len())
    }
}

/// Crash-safe atomic file write: write `0600` temp file → `sync_all()` → atomic `rename()`.
pub fn write_file_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| CoucouError::Storage("path has no parent directory".into()))?;
    fs::create_dir_all(parent)?;
    let tmp_name = format!(
        ".{}.{}.tmp",
        path.file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("coucou"),
        Uuid::now_v7()
    );
    let tmp_path = parent.join(tmp_name);
    {
        let mut opts = OpenOptions::new();
        opts.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&tmp_path)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    fs::rename(&tmp_path, path)?;
    if let Ok(dir_file) = File::open(parent) {
        let _ = dir_file.sync_all();
    }
    Ok(())
}

fn role_to_str(role: PeerRole) -> &'static str {
    match role {
        PeerRole::Admin => "Admin",
        PeerRole::Contact => "Contact",
    }
}

fn str_to_role(s: &str) -> PeerRole {
    match s {
        "Admin" => PeerRole::Admin,
        _ => PeerRole::Contact,
    }
}

fn kind_to_str(kind: DeviceKind) -> &'static str {
    match kind {
        DeviceKind::Box => "Box",
        DeviceKind::Phone => "Phone",
    }
}

fn row_to_peer(r: &rusqlite::Row<'_>) -> rusqlite::Result<PeerRecord> {
    let node_vec: Vec<u8> = r.get(0)?;
    let x_vec: Vec<u8> = r.get(1)?;
    let mut node_id = [0u8; 32];
    let mut x25519_pk = [0u8; 32];
    if node_vec.len() == 32 {
        node_id.copy_from_slice(&node_vec);
    }
    if x_vec.len() == 32 {
        x25519_pk.copy_from_slice(&x_vec);
    }
    let role_s: String = r.get(3)?;
    let kind_s: String = r.get(4)?;
    let color_s: String = r.get(5)?;
    let status_s: String = r.get(6)?;
    let sec_color_s: Option<String> = r.get(8).ok().flatten();
    let color = ContactColor::from_id(&color_s).unwrap_or(ContactColor::Ciel);
    let secondary_color = sec_color_s
        .as_deref()
        .and_then(ContactColor::from_id)
        .filter(|&c| c != color);
    Ok(PeerRecord {
        node_id,
        x25519_pk,
        display_name: r.get(2)?,
        role: str_to_role(&role_s),
        device_kind: if kind_s == "Box" {
            DeviceKind::Box
        } else {
            DeviceKind::Phone
        },
        color,
        secondary_color,
        status: if status_s == "Active" {
            PeerStatus::Active
        } else {
            PeerStatus::Revoked
        },
        wake_url: r.get(7)?,
    })
}

fn row_to_message(r: &rusqlite::Row<'_>) -> rusqlite::Result<StoredMessage> {
    let id_str: String = r.get(0)?;
    let msg_id = Uuid::parse_str(&id_str).unwrap_or_else(|_| Uuid::nil());
    let peer_vec: Vec<u8> = r.get(1)?;
    let mut peer_node_id = [0u8; 32];
    if peer_vec.len() == 32 {
        peer_node_id.copy_from_slice(&peer_vec);
    }
    let dir_s: String = r.get(2)?;
    let state_s: String = r.get(6)?;
    Ok(StoredMessage {
        msg_id,
        peer_node_id,
        direction: if dir_s == "In" {
            MessageDirection::In
        } else {
            MessageDirection::Out
        },
        blob_rel_path: r.get(3)?,
        duration_ms: r.get(4)?,
        waveform_peaks: r.get(5)?,
        state: match state_s.as_str() {
            "Queued" => MessageState::Queued,
            "Sent" => MessageState::Sent,
            "Played" => MessageState::Played,
            _ => MessageState::Received,
        },
        created_at_utc: r.get(7)?,
        played_at_utc: r.get(8)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn retention_preserves_unread_and_latest_read_per_contact() -> Result<()> {
        let dir = TempDir::new()?;
        let (store, _id) = CoucouStore::open(dir.path(), "pi3b-serial-001", None)?;
        let mamie = DeviceIdentity::generate();
        let card = mamie.signed_card("Mamie", DeviceKind::Phone);
        store.upsert_peer(&card, PeerRole::Contact, ContactColor::Neige, 1_000)?;

        let old_read_1 = Uuid::now_v7();
        let old_read_2 = Uuid::now_v7();
        let old_unread = Uuid::now_v7();

        let now = 20 * 24 * 3600;
        let t_old_1 = now - (10 * 24 * 3600);
        let t_old_2 = now - (9 * 24 * 3600);
        let t_old_unread = now - (11 * 24 * 3600);

        store.store_inbox_message(old_read_1, &mamie.node_id(), 3000, &[1, 2], b"OggS-1", t_old_1)?;
        store.mark_inbox_played(old_read_1, t_old_1 + 10)?;

        store.store_inbox_message(old_read_2, &mamie.node_id(), 3000, &[1, 2], b"OggS-2", t_old_2)?;
        store.mark_inbox_played(old_read_2, t_old_2 + 10)?;

        store.store_inbox_message(old_unread, &mamie.node_id(), 3000, &[1, 2], b"OggS-3", t_old_unread)?;

        let deleted = store.run_retention_janitor(now)?;
        // Only old_read_1 is deleted: old_read_2 is the latest message for Mamie, and old_unread is unread!
        assert_eq!(deleted, 1);
        assert!(store.read_inbox_audio(old_read_1).is_err());
        assert_eq!(store.read_inbox_audio(old_read_2)?, b"OggS-2");
        assert_eq!(store.read_inbox_audio(old_unread)?, b"OggS-3");
        Ok(())
    }

    #[test]
    fn remove_nfc_card_preserves_peer_spoken_label_and_messages() -> Result<()> {
        let dir = TempDir::new()?;
        let (store, _id) = CoucouStore::open(dir.path(), "pi3b-serial-002", None)?;
        let mamie = DeviceIdentity::generate();
        store.upsert_peer(
            &mamie.signed_card("Mamie", DeviceKind::Phone),
            PeerRole::Contact,
            ContactColor::Ciel,
            1_000,
        )?;
        store.save_spoken_label(&mamie.node_id(), b"label-audio")?;
        store.assign_nfc_card("04AABBCC112233", &mamie.node_id(), 1_000)?;
        assert!(store.resolve_nfc_card("04AABBCC112233")?.is_some());

        store.remove_nfc_card_for_peer(&mamie.node_id())?;
        assert!(store.resolve_nfc_card("04AABBCC112233")?.is_none());
        assert!(store.get_peer(&mamie.node_id())?.is_some());
        assert_eq!(
            store.read_spoken_label(&mamie.node_id())?,
            Some(b"label-audio".to_vec())
        );
        Ok(())
    }

    #[test]
    fn wait_for_reply_setting_and_unanswered_outgoing_tracking() -> Result<()> {
        let dir = TempDir::new()?;
        let (store, box_id) = CoucouStore::open(dir.path(), "pi3b-serial-003", None)?;
        let mamie = DeviceIdentity::generate();
        store.upsert_peer(
            &mamie.signed_card("Mamie", DeviceKind::Phone),
            PeerRole::Contact,
            ContactColor::Ciel,
            1_000,
        )?;

        // Default is false and persists across save_settings
        let mut settings = store.get_settings()?;
        assert!(!settings.wait_for_reply_before_next);
        settings.wait_for_reply_before_next = true;
        store.save_settings(&settings)?;
        assert!(store.get_settings()?.wait_for_reply_before_next);

        // No messages yet -> not blocked
        assert!(!store.has_unanswered_outgoing(&mamie.node_id())?);

        // Enqueue outgoing message -> blocked
        let payload = crate::crypto::VoicePayload {
            format_version: 1,
            duration_ms: 1_500,
            waveform_peaks: vec![10, 20],
            audio_bytes: vec![1, 2, 3],
        };
        let env = VoiceEnvelope::seal(
            &box_id,
            mamie.node_id(),
            mamie.x25519_public_bytes(),
            Uuid::now_v7(),
            1_000,
            &payload,
        )?;
        store.enqueue_outbox(&env, &[10, 20])?;
        assert!(store.has_unanswered_outgoing(&mamie.node_id())?);

        // Retention janitor beyond 14 days preserves the latest unanswered outgoing row
        let far_future = 1_000 + OUTBOX_EXPIRY_SECS + 86_400;
        assert_eq!(store.run_retention_janitor(far_future)?, 0);
        assert!(store.has_unanswered_outgoing(&mamie.node_id())?);

        // Receiving an incoming reply (even before playback!) unlocks sending immediately
        let reply_id = Uuid::now_v7();
        store.store_inbox_message(reply_id, &mamie.node_id(), 1_200, &[5, 10], b"reply", 2_000)?;
        assert!(!store.has_unanswered_outgoing(&mamie.node_id())?);
        Ok(())
    }
}
