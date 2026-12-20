//! Shared local-first core for Coucou (Pi 3B box, iOS companion, macOS simulator).
//!
//! Responsibilities:
//! - Cryptographic identity (`Ed25519` + `X25519`), double-encrypted E2EE voice envelopes,
//!   and device-bound at-rest encryption (`crypto`).
//! - Canonical CBOR wire protocol with strict DoS frame ceilings (`protocol`).
//! - Crash-safe SQLite WAL persistence, atomic blob writes, and 7-day retention (`storage`).
//! - Loudness normalization and waveform peak extraction (`audio`).
//! - Encrypted BLE GATT onboarding handshake with anti-neighbor rate-limiting (`ble`).
//! - Ed25519-signed A/B OTA verification with strict SemVer anti-downgrade (`ota`).
//! - Direct `iroh` P2P QUIC node with default-deny allowlist enforcement (`transport`).

pub mod audio;
pub mod ble;
pub mod crypto;
pub mod ota;
pub mod protocol;
pub mod storage;
pub mod transport;

use thiserror::Error;

/// Unified error type across `coucou-core`.
#[derive(Debug, Error)]
pub enum CoucouError {
    #[error("cryptographic failure: {0}")]
    Crypto(String),

    #[error("invalid protocol frame: {0}")]
    Protocol(String),

    #[error("unauthorized peer or action: {0}")]
    Unauthorized(String),

    #[error("forbidden for peer role: {0}")]
    Forbidden(String),

    #[error("rate limited: retry after {retry_after_secs}s")]
    RateLimited { retry_after_secs: u64 },

    #[error("storage error: {0}")]
    Storage(String),

    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    #[error("database error: {0}")]
    Sqlite(#[from] rusqlite::Error),

    #[error("transport error: {0}")]
    Transport(String),

    #[error("ota verification failed: {0}")]
    Ota(String),
}

pub type Result<T> = std::result::Result<T, CoucouError>;
