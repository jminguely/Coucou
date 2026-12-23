//! BLE GATT service UUIDs and MTU-safe packet chunking/reassembly shared bit-for-bit
//! between Raspberry Pi 3B (BlueZ BLE 4.1, 20-byte minimum ATT payload) and iOS `CoreBluetooth`.
//!
//! Framing wire format:
//! - Logical packet = `[len_hi: u8, len_lo: u8, payload...]` (big-endian u16 length, max 4096 B).
//! - Split across consecutive GATT writes/notifications of at most `att_mtu_payload` bytes
//!   (typically `20` bytes minimum on BLE 4.1, up to `185` bytes after iOS MTU negotiation).

use coucou_core::{CoucouError, Result, ble::MAX_BLE_FRAME_BYTES};

/// Coucou BLE Onboarding GATT Service UUID.
pub const COUCOU_BLE_SERVICE_UUID: &str = "C0C00001-434F-5543-4F55-000000000001";
/// Phone -> Box write characteristic (`RX`).
pub const COUCOU_BLE_RX_CHAR_UUID: &str = "C0C00002-434F-5543-4F55-000000000001";
/// Box -> Phone notify characteristic (`TX`).
pub const COUCOU_BLE_TX_CHAR_UUID: &str = "C0C00003-434F-5543-4F55-000000000001";

/// Encodes a logical BLE payload into `u16 BE`-prefixed MTU chunks ready for GATT write/notify.
pub fn chunk_ble_packet(payload: &[u8], max_chunk_bytes: usize) -> Result<Vec<Vec<u8>>> {
    if payload.is_empty() || payload.len() > MAX_BLE_FRAME_BYTES {
        return Err(CoucouError::Protocol(format!(
            "invalid BLE payload size: {}",
            payload.len()
        )));
    }
    let chunk_cap = max_chunk_bytes.max(20);
    let len = u16::try_from(payload.len())
        .map_err(|_| CoucouError::Protocol("BLE length overflow".into()))?;
    let mut framed = Vec::with_capacity(2 + payload.len());
    framed.extend_from_slice(&len.to_be_bytes());
    framed.extend_from_slice(payload);

    Ok(framed.chunks(chunk_cap).map(|c| c.to_vec()).collect())
}

/// Incremental reassembler for MTU-chunked BLE GATT writes/notifications.
#[derive(Debug, Default)]
pub struct BlePacketReassembler {
    buf: Vec<u8>,
}

impl BlePacketReassembler {
    /// Pushes an incoming BLE GATT chunk and returns `Ok(Some(packet))` once complete.
    pub fn push_chunk(&mut self, chunk: &[u8]) -> Result<Option<Vec<u8>>> {
        if self.buf.len().saturating_add(chunk.len()) > MAX_BLE_FRAME_BYTES + 2 {
            self.buf.clear();
            return Err(CoucouError::Protocol("BLE reassembly buffer overflow".into()));
        }
        self.buf.extend_from_slice(chunk);

        if self.buf.len() < 2 {
            return Ok(None);
        }
        let expected_len = u16::from_be_bytes([self.buf[0], self.buf[1]]) as usize;
        if expected_len == 0 || expected_len > MAX_BLE_FRAME_BYTES {
            self.buf.clear();
            return Err(CoucouError::Protocol(format!(
                "invalid BLE frame header length: {expected_len}"
            )));
        }
        if self.buf.len() < 2 + expected_len {
            return Ok(None);
        }

        let packet = self.buf[2..2 + expected_len].to_vec();
        self.buf.drain(..2 + expected_len);
        Ok(Some(packet))
    }

    pub fn reset(&mut self) {
        self.buf.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ble_mtu_20byte_chunking_and_reassembly_roundtrip() -> Result<()> {
        let payload: Vec<u8> = (0..137).map(|i| (i * 7) as u8).collect();
        let chunks = chunk_ble_packet(&payload, 20)?;
        assert!(chunks.len() >= 7);
        assert!(chunks.iter().all(|c| c.len() <= 20));

        let mut reassembler = BlePacketReassembler::default();
        let mut assembled = None;
        for chunk in chunks {
            if let Some(pkt) = reassembler.push_chunk(&chunk)? {
                assembled = Some(pkt);
            }
        }
        assert_eq!(assembled, Some(payload));
        Ok(())
    }

    #[test]
    fn ble_reassembler_rejects_oversized_header() {
        let mut r = BlePacketReassembler::default();
        // Header claims 9000 bytes (> 4096 cap)
        assert!(r.push_chunk(&[0x23, 0x28, 0x00]).is_err());
    }
}
