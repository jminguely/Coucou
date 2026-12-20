//! WS2812B 12-LED ring encoder over Raspberry Pi 3B SPI0 MOSI (`GPIO 10`).
//!
//! Uses `2.4 MHz` SPI clock (requiring `core_freq=250` in `/boot/firmware/config.txt`):
//! - Each WS2812B bit maps to 3 SPI bits (`0` -> `100`, `1` -> `110`), giving ~417 ns per SPI bit:
//!   - Bit `0`: 417 ns HIGH, 833 ns LOW (within WS2812B T0H/T0L spec)
//!   - Bit `1`: 833 ns HIGH, 417 ns LOW (within WS2812B T1H/T1L spec)
//! - Hard software brightness cap at **40%** (`~180 mA` peak) to protect the Pi 3B 5 V / 2.5 A PSU.

use coucou_core::protocol::ContactColor;

use crate::hal::LedPattern;
#[cfg(target_os = "linux")]
use crate::hal::LedRingHal;

pub const NUM_LEDS: usize = 12;
pub const SPI_HZ: u32 = 2_400_000;
/// Hard PSU safety cap: 12 LEDs at 100% white draw ~720 mA; capped at 40% <= ~220 mA.
pub const MAX_BRIGHTNESS_PCT: u8 = 40;
/// Leading & trailing reset zeroes (~65 us at 2.4 MHz => 20 bytes = 160 bits = 66.7 us).
const RESET_BYTES: usize = 24;

/// Encodes 12 RGB pixels into an SPI MOSI byte stream in WS2812B **GRB** order.
pub fn encode_ws2812_spi_frame(pixels: &[[u8; 3]; NUM_LEDS], brightness_pct: u8) -> Vec<u8> {
    let clamped_pct = u16::from(brightness_pct.min(MAX_BRIGHTNESS_PCT));
    // 12 LEDs * 3 bytes/LED * 3 SPI bytes/byte + leading/trailing reset zeros
    let mut out = Vec::with_capacity(RESET_BYTES * 2 + NUM_LEDS * 9);
    out.resize(RESET_BYTES, 0x00);

    for &[r, g, b] in pixels {
        let g_scaled = ((u16::from(g) * clamped_pct) / 100) as u8;
        let r_scaled = ((u16::from(r) * clamped_pct) / 100) as u8;
        let b_scaled = ((u16::from(b) * clamped_pct) / 100) as u8;
        // WS2812B expects GRB byte order!
        for byte in [g_scaled, r_scaled, b_scaled] {
            out.extend_from_slice(&encode_ws2812_byte_3bit(byte));
        }
    }

    out.resize(out.len() + RESET_BYTES, 0x00);
    out
}

/// Maps 1 WS2812B data byte (8 bits, MSB first) into 24 SPI bits (3 bytes):
/// `0` -> `0b100`, `1` -> `0b110`.
pub fn encode_ws2812_byte_3bit(byte: u8) -> [u8; 3] {
    let mut acc: u32 = 0;
    for bit_idx in (0..8).rev() {
        let symbol: u32 = if (byte >> bit_idx) & 1 == 1 {
            0b110
        } else {
            0b100
        };
        acc = (acc << 3) | symbol;
    }
    [
        ((acc >> 16) & 0xFF) as u8,
        ((acc >> 8) & 0xFF) as u8,
        (acc & 0xFF) as u8,
    ]
}

/// Renders a semantic `LedPattern` at animation phase `frame_idx` into 12 RGB pixels.
pub fn render_pattern_pixels(pattern: LedPattern, frame_idx: usize) -> [[u8; 3]; NUM_LEDS] {
    let mut pixels = [[0u8; 3]; NUM_LEDS];
    match pattern {
        LedPattern::Off => {}
        LedPattern::IdleOnline => {
            // Calm soft green breathing dot at 12 o'clock
            pixels[0] = [0x18, 0xD8, 0x48];
        }
        LedPattern::IdleOfflineAmber => {
            // Gentle amber quarter ring (non-anxious offline indicator)
            for i in [0, 3, 6, 9] {
                pixels[i] = [0xFF, 0x80, 0x00];
            }
        }
        LedPattern::UnreadPulse { color } | LedPattern::NfcPairingPulse { color } => {
            let rgb = color.led_rgb();
            let active = frame_idx % NUM_LEDS;
            for (i, px) in pixels.iter_mut().enumerate() {
                let dist = (i + NUM_LEDS - active) % NUM_LEDS;
                if dist < 4 {
                    let scale = 4 - dist as u16;
                    *px = [
                        ((u16::from(rgb[0]) * scale) / 4) as u8,
                        ((u16::from(rgb[1]) * scale) / 4) as u8,
                        ((u16::from(rgb[2]) * scale) / 4) as u8,
                    ];
                }
            }
        }
        LedPattern::CardSelected { color } => {
            pixels.fill(color.led_rgb());
        }
        LedPattern::RecordingRed => {
            let rgb = ContactColor::Coquelicot.led_rgb();
            let head = frame_idx % NUM_LEDS;
            for (i, px) in pixels.iter_mut().enumerate() {
                if i == head || i == (head + NUM_LEDS - 1) % NUM_LEDS {
                    *px = rgb;
                } else {
                    *px = [rgb[0] / 4, rgb[1] / 4, rgb[2] / 4];
                }
            }
        }
        LedPattern::SentConfirm => {
            pixels.fill(ContactColor::Prairie.led_rgb());
        }
        LedPattern::PlayingGreen { color } => {
            let green = ContactColor::Prairie.led_rgb();
            let accent = color.led_rgb();
            for (i, px) in pixels.iter_mut().enumerate() {
                *px = if i % 2 == 0 { green } else { accent };
            }
        }
        LedPattern::BleOnboardingBlue => {
            pixels.fill([0x18, 0x70, 0xFF]);
        }
    }
    pixels
}

/// Linux SPI0 WS2812B LED driver (`/dev/spidev0.0`).
#[cfg(target_os = "linux")]
pub struct LinuxWs2812Spi {
    spi: rppal::spi::Spi,
    frame_idx: usize,
}

#[cfg(target_os = "linux")]
impl LinuxWs2812Spi {
    pub fn open() -> coucou_core::Result<Self> {
        use rppal::spi::{Bus, Mode, SlaveSelect, Spi};
        let spi = Spi::new(Bus::Spi0, SlaveSelect::Ss0, SPI_HZ, Mode::Mode0)
            .map_err(|e| coucou_core::CoucouError::Storage(format!("SPI0 init failed: {e}")))?;
        Ok(Self { spi, frame_idx: 0 })
    }

    pub fn write_pixels(&mut self, pixels: &[[u8; 3]; NUM_LEDS], brightness_pct: u8) -> coucou_core::Result<()> {
        let frame = encode_ws2812_spi_frame(pixels, brightness_pct);
        self.spi
            .write(&frame)
            .map_err(|e| coucou_core::CoucouError::Storage(format!("SPI0 write failed: {e}")))?;
        Ok(())
    }
}

#[cfg(target_os = "linux")]
impl LedRingHal for LinuxWs2812Spi {
    fn show(&mut self, pattern: LedPattern, brightness_pct: u8) {
        let pixels = render_pattern_pixels(pattern, self.frame_idx);
        self.frame_idx = self.frame_idx.wrapping_add(1);
        let _ = self.write_pixels(&pixels, brightness_pct);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ws2812_byte_encoding_matches_3bit_spi_timings() {
        // 0x00 -> eight `100` symbols = 0b100_100_10_0100_1001_0010_0100 = 0x92, 0x49, 0x24
        assert_eq!(encode_ws2812_byte_3bit(0x00), [0x92, 0x49, 0x24]);
        // 0xFF -> eight `110` symbols = 0b110_110_11_0110_1101_1011_0110 = 0xDB, 0x6D, 0xB6
        assert_eq!(encode_ws2812_byte_3bit(0xFF), [0xDB, 0x6D, 0xB6]);
    }

    #[test]
    fn ws2812_frame_enforces_40pct_psu_brightness_cap() {
        let white = [[0xFF, 0xFF, 0xFF]; NUM_LEDS];
        let capped_40 = encode_ws2812_spi_frame(&white, 40);
        let requested_100 = encode_ws2812_spi_frame(&white, 100);
        // Requesting 100% MUST produce the exact same bytes as 40% to protect the 2.5A PSU!
        assert_eq!(capped_40, requested_100);
        assert_eq!(capped_40.len(), RESET_BYTES * 2 + NUM_LEDS * 9);
    }
}
