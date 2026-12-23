//! PN532 V3 NFC reader protocol over Raspberry Pi 3B I2C1 (`GPIO 2/3`, address `0x24`).
//!
//! Hardware reminder (`hardware/WIRING.md`):
//! - Power PN532 V3 from **3.3 V** (Pin 1), never 5 V on I2C.
//! - Set module DIP switches to I2C mode: **`SEL0 = 1, SEL1 = 0`**.

use coucou_core::{CoucouError, Result};

pub const PN532_I2C_ADDR: u16 = 0x24;
const PN532_HOST_TO_PN532: u8 = 0xD4;
const PN532_PN532_TO_HOST: u8 = 0xD5;

pub const CMD_GET_FIRMWARE_VERSION: u8 = 0x02;
pub const CMD_SAM_CONFIGURATION: u8 = 0x14;
pub const CMD_RF_CONFIGURATION: u8 = 0x32;
pub const CMD_IN_LIST_PASSIVE_TARGET: u8 = 0x4A;

pub const PN532_ACK_FRAME: [u8; 6] = [0x00, 0x00, 0xFF, 0x00, 0xFF, 0x00];

/// Builds a standard PN532 host-to-PN532 command frame with length checksum (LCS) and data checksum (DCS).
pub fn build_pn532_command_frame(cmd_and_params: &[u8]) -> Result<Vec<u8>> {
    if cmd_and_params.is_empty() || cmd_and_params.len() > 250 {
        return Err(CoucouError::Protocol("invalid PN532 payload length".into()));
    }
    let len = (cmd_and_params.len() + 1) as u8; // TFI + payload
    let lcs = 0u8.wrapping_sub(len);

    let mut sum = PN532_HOST_TO_PN532;
    for &b in cmd_and_params {
        sum = sum.wrapping_add(b);
    }
    let dcs = 0u8.wrapping_sub(sum);

    let mut frame = Vec::with_capacity(7 + cmd_and_params.len());
    frame.push(0x00); // Preamble
    frame.push(0x00); // Start code 1
    frame.push(0xFF); // Start code 2
    frame.push(len);
    frame.push(lcs);
    frame.push(PN532_HOST_TO_PN532);
    frame.extend_from_slice(cmd_and_params);
    frame.push(dcs);
    frame.push(0x00); // Postamble
    Ok(frame)
}

/// Command bytes for `SAMConfiguration(Normal, timeout=50ms, IRQ=1)`.
pub fn cmd_sam_configuration() -> Vec<u8> {
    vec![CMD_SAM_CONFIGURATION, 0x01, 0x14, 0x01]
}

/// Command bytes for `RFConfiguration(MaxRetries)`:
/// `MxRtyATR=0xFF`, `MxRtyPSL=0x01`, `MxRtyPassiveActivation=0x0A` (~40 ms poll, strong through LED ring + plexi).
pub fn cmd_rf_config_max_retries() -> Vec<u8> {
    vec![CMD_RF_CONFIGURATION, 0x05, 0xFF, 0x01, 0x0A]
}

/// Command bytes for `InListPassiveTarget(max_targets=1, baud=106kbps Type A / NTAG215)`.
pub fn cmd_in_list_passive_target() -> Vec<u8> {
    vec![CMD_IN_LIST_PASSIVE_TARGET, 0x01, 0x00]
}

/// Parses a PN532 I2C response frame (stripping the leading I2C ready byte `0x01` if present)
/// and returns the response payload bytes starting after `0xD5`.
pub fn parse_pn532_response_frame(raw: &[u8]) -> Result<Vec<u8>> {
    // Locate `00 FF` start code
    let start = raw
        .windows(2)
        .position(|w| w == [0x00, 0xFF])
        .ok_or_else(|| CoucouError::Protocol("PN532 start code not found".into()))?;
    let rest = &raw[start + 2..];
    if rest.len() < 4 {
        return Err(CoucouError::Protocol("PN532 response truncated".into()));
    }
    let len = rest[0] as usize;
    let lcs = rest[1];
    if len == 0 || (len as u8).wrapping_add(lcs) != 0 {
        return Err(CoucouError::Protocol("PN532 invalid length checksum".into()));
    }
    if rest.len() < 2 + len + 1 {
        return Err(CoucouError::Protocol("PN532 payload truncated".into()));
    }
    let tfi_and_data = &rest[2..2 + len];
    let dcs = rest[2 + len];
    let sum = tfi_and_data.iter().fold(0u8, |acc, &b| acc.wrapping_add(b));
    if sum.wrapping_add(dcs) != 0 {
        return Err(CoucouError::Protocol("PN532 invalid data checksum".into()));
    }
    if tfi_and_data[0] != PN532_PN532_TO_HOST {
        return Err(CoucouError::Protocol("PN532 unexpected TFI".into()));
    }
    Ok(tfi_and_data[1..].to_vec())
}

/// Extracts the uppercase hex UID (e.g., `"04AABBCC112233"` for 7-byte NTAG215)
/// from an `InListPassiveTarget` response payload (`[0x4B, NbTg, Tg, SENS_RES(2), SEL_RES, NFCIDLength, UID...]`).
pub fn extract_uid_from_passive_target(payload: &[u8]) -> Result<Option<String>> {
    if payload.len() < 2 || payload[0] != CMD_IN_LIST_PASSIVE_TARGET + 1 {
        return Err(CoucouError::Protocol("not an InListPassiveTarget response".into()));
    }
    let nb_targets = payload[1];
    if nb_targets == 0 {
        return Ok(None);
    }
    if payload.len() < 7 {
        return Err(CoucouError::Protocol("target header truncated".into()));
    }
    let uid_len = payload[6] as usize;
    if uid_len == 0 || uid_len > 10 || payload.len() < 7 + uid_len {
        return Err(CoucouError::Protocol("invalid NFC UID length".into()));
    }
    let uid_bytes = &payload[7..7 + uid_len];
    let mut hex_uid = String::with_capacity(uid_len * 2);
    for b in uid_bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut hex_uid, "{b:02X}");
    }
    Ok(Some(hex_uid))
}

#[cfg(target_os = "linux")]
pub struct LinuxPn532I2c {
    i2c: rppal::i2c::I2c,
}

#[cfg(target_os = "linux")]
impl LinuxPn532I2c {
    pub fn open() -> Result<Self> {
        let mut i2c = rppal::i2c::I2c::new()
            .map_err(|e| CoucouError::Storage(format!("I2C1 init failed: {e}")))?;
        i2c.set_slave_address(PN532_I2C_ADDR)
            .map_err(|e| CoucouError::Storage(format!("PN532 address 0x24 failed: {e}")))?;
        let mut dev = Self { i2c };
        let mut last_err = None;
        for _ in 0..3 {
            // Per NXP PN532 UM0701-02 §6.2.4, only ever read >1 byte if the 1-byte RDY status is 0x01.
            let mut status = [0u8; 1];
            if dev.i2c.read(&mut status).is_ok() && status[0] == 0x01 {
                let mut flush = [0u8; 32];
                let _ = dev.i2c.read(&mut flush);
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            match dev.configure_sam() {
                Ok(()) => return Ok(dev),
                Err(e) => {
                    last_err = Some(e);
                    std::thread::sleep(std::time::Duration::from_millis(60));
                }
            }
        }
        Err(last_err.unwrap_or_else(|| CoucouError::Transport("PN532 init failed".into())))
    }

    pub fn configure_sam(&mut self) -> Result<()> {
        let sam = build_pn532_command_frame(&cmd_sam_configuration())?;
        self.transact(&sam)?;
        let rf = build_pn532_command_frame(&cmd_rf_config_max_retries())?;
        self.transact(&rf)?;
        Ok(())
    }

    pub fn poll_uid(&mut self) -> Result<Option<String>> {
        let frame = build_pn532_command_frame(&cmd_in_list_passive_target())?;
        match self.transact(&frame) {
            Ok(resp) => {
                let uid = extract_uid_from_passive_target(&resp)?;
                if uid.is_none() {
                    // Briefly drop the 13.56 MHz RF field so a stationary card in ACTIVE/HALT
                    // resets cleanly and is immediately re-detected on the next poll.
                    if let Ok(rf_off) = build_pn532_command_frame(&[CMD_RF_CONFIGURATION, 0x01, 0x00]) {
                        let _ = self.transact(&rf_off);
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                }
                Ok(uid)
            }
            Err(e) => {
                // Wait briefly and re-sync SAM/RF configuration without illegal I2C reads.
                std::thread::sleep(std::time::Duration::from_millis(30));
                let _ = self.configure_sam();
                Err(e)
            }
        }
    }

    fn transact(&mut self, frame: &[u8]) -> Result<Vec<u8>> {
        use std::thread;
        use std::time::Duration;

        self.i2c
            .write(frame)
            .map_err(|e| CoucouError::Storage(format!("PN532 write failed: {e}")))?;

        // Wait for ready byte (0x01) + ACK frame
        self.wait_ready(Duration::from_millis(100))?;
        let mut ack_buf = [0u8; 7];
        self.i2c
            .read(&mut ack_buf)
            .map_err(|e| CoucouError::Storage(format!("PN532 ack read failed: {e}")))?;
        if ack_buf[1..7] != PN532_ACK_FRAME {
            return Err(CoucouError::Protocol("PN532 missing ACK".into()));
        }

        // Allow PN532 to clear its ACK ready flag before polling for the actual response frame.
        thread::sleep(Duration::from_millis(5));

        // Wait for ready byte (0x01) + data response
        self.wait_ready(Duration::from_millis(250))?;
        let mut resp_buf = [0u8; 32];
        self.i2c
            .read(&mut resp_buf)
            .map_err(|e| CoucouError::Storage(format!("PN532 response read failed: {e}")))?;
        thread::sleep(Duration::from_millis(5));
        parse_pn532_response_frame(&resp_buf[1..])
    }

    fn wait_ready(&mut self, timeout: std::time::Duration) -> Result<()> {
        let start = std::time::Instant::now();
        let mut status = [0u8; 1];
        while start.elapsed() < timeout {
            if self.i2c.read(&mut status).is_ok() && status[0] == 0x01 {
                return Ok(());
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        Err(CoucouError::Transport("PN532 ready timeout".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pn532_command_frame_checksums_are_exact() -> Result<()> {
        let frame = build_pn532_command_frame(&[CMD_GET_FIRMWARE_VERSION])?;
        // Standard PN532 GetFirmwareVersion frame: 00 00 FF 02 FE D4 02 2A 00
        assert_eq!(frame, vec![0x00, 0x00, 0xFF, 0x02, 0xFE, 0xD4, 0x02, 0x2A, 0x00]);
        Ok(())
    }

    #[test]
    fn pn532_extracts_7byte_ntag215_uid() -> Result<()> {
        // Synthetic valid response for 1 target with 7-byte UID 04:AA:BB:CC:11:22:33
        let data = [
            0xD5, 0x4B, 0x01, 0x01, 0x00, 0x44, 0x00, 0x07, 0x04, 0xAA, 0xBB, 0xCC, 0x11, 0x22,
            0x33,
        ];
        let len = data.len() as u8;
        let lcs = 0u8.wrapping_sub(len);
        let dcs = 0u8.wrapping_sub(data.iter().fold(0u8, |a, &b| a.wrapping_add(b)));
        let mut raw = vec![0x00, 0x00, 0xFF, len, lcs];
        raw.extend_from_slice(&data);
        raw.push(dcs);
        raw.push(0x00);

        let payload = parse_pn532_response_frame(&raw)?;
        assert_eq!(
            extract_uid_from_passive_target(&payload)?,
            Some("04AABBCC112233".into())
        );
        Ok(())
    }
}
