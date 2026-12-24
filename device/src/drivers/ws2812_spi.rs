//! WS2812B-V5 12-LED ring encoder over Raspberry Pi 3B SPI0 MOSI (`GPIO 10`).
//!
//! Uses `2.4 MHz` SPI clock (requiring `core_freq=250` in `/boot/firmware/config.txt`):
//! - Each WS2812B bit maps to 3 SPI bits (`0` -> `100`, `1` -> `110`), giving ~417 ns per SPI bit.
//! - **333 µs leading & trailing reset zeroes** (`100` bytes at 2.4 MHz) satisfy the modern
//!   WS2812B-V5 ≥ 280 µs latch requirement, preventing LED 0 / LED 11 bit-shift color glitches.
//! - **Gamma 2.2 correction** ensures pure, saturated colors through direct PVC holes.
//! - Hard software brightness cap at **40%** (`~180 mA` peak, even with pure White) to protect
//!   the Pi 3B 5 V / 2.5 A PSU.

use coucou_core::protocol::ContactColor;

use crate::hal::LedPattern;
#[cfg(target_os = "linux")]
use crate::hal::LedRingHal;

pub const NUM_LEDS: usize = 12;
pub const SPI_HZ: u32 = 2_400_000;
/// Hard PSU safety cap: 12 LEDs at 100% white draw ~720 mA; capped at 40% <= ~220 mA.
pub const MAX_BRIGHTNESS_PCT: u8 = 40;
/// Leading & trailing reset zeroes (~333 us at 2.4 MHz => 100 bytes = 800 bits = 333.3 us,
/// safely above the >= 280 us WS2812B-V5 latch spec).
const RESET_BYTES: usize = 100;

/// Applies perceptual Gamma 2.2 correction for linear WS2812B LEDs so colors remain pure
/// and deeply saturated instead of washing out into pastel shades.
pub fn gamma_correct(v: u8) -> u8 {
    if v == 0 {
        return 0;
    }
    if v == 255 {
        return 255;
    }
    let norm = f64::from(v) / 255.0;
    ((norm.powf(2.2) * 255.0).round() as u8).max(1)
}

/// Encodes 12 RGB pixels into an SPI MOSI byte stream in WS2812B **GRB** order with Gamma 2.2.
pub fn encode_ws2812_spi_frame(pixels: &[[u8; 3]; NUM_LEDS], brightness_pct: u8) -> Vec<u8> {
    let clamped_pct = u16::from(brightness_pct.min(MAX_BRIGHTNESS_PCT));
    let mut out = Vec::with_capacity(RESET_BYTES * 2 + NUM_LEDS * 9);
    out.resize(RESET_BYTES, 0x00);

    for &[r, g, b] in pixels {
        let g_lin = u16::from(gamma_correct(g));
        let r_lin = u16::from(gamma_correct(r));
        let b_lin = u16::from(gamma_correct(b));
        let g_scaled = ((g_lin * clamped_pct) / 100) as u8;
        let r_scaled = ((r_lin * clamped_pct) / 100) as u8;
        let b_scaled = ((b_lin * clamped_pct) / 100) as u8;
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

fn scale_rgb(rgb: [u8; 3], factor: f64) -> [u8; 3] {
    let f = factor.clamp(0.0, 1.0);
    [
        (f64::from(rgb[0]) * f).round() as u8,
        (f64::from(rgb[1]) * f).round() as u8,
        (f64::from(rgb[2]) * f).round() as u8,
    ]
}

fn fill_uni_or_duo(pixels: &mut [[u8; 3]; NUM_LEDS], primary: [u8; 3], secondary: Option<[u8; 3]>) {
    match secondary {
        Some(sec) => {
            for (i, px) in pixels.iter_mut().enumerate() {
                *px = if i < NUM_LEDS / 2 { primary } else { sec };
            }
        }
        None => pixels.fill(primary),
    }
}

/// Renders a semantic `LedPattern` at animation phase `frame_idx` (100 ms ticks) into 12 RGB pixels.
pub fn render_pattern_pixels(pattern: LedPattern, frame_idx: usize) -> [[u8; 3]; NUM_LEDS] {
    let mut pixels = [[0u8; 3]; NUM_LEDS];
    let t = (frame_idx as f64) * 0.1; // seconds at 10 Hz tick rate

    match pattern {
        LedPattern::Off => {}
        LedPattern::IdleOnline => {
            // Calm soft green breathing dot at 12 o'clock
            let pulse = 0.55 + 0.45 * (t * 1.4).sin();
            pixels[0] = scale_rgb([0x00, 0xF0, 0x20], pulse);
        }
        LedPattern::IdleOfflineAmber => {
            // Gentle amber quarter ring (non-anxious offline indicator)
            let pulse = 0.65 + 0.35 * (t * 1.2).sin();
            let amber = scale_rgb([0xFF, 0x60, 0x00], pulse);
            for i in [0, 3, 6, 9] {
                pixels[i] = amber;
            }
        }
        LedPattern::UnreadPulse { color, secondary }
        | LedPattern::NfcPairingPulse { color, secondary } => {
            let rgb_a = color.led_rgb();
            let active = frame_idx % NUM_LEDS;
            if let Some(sec_color) = secondary.filter(|&c| c != color) {
                // Duotone: two opposite 3-LED comets orbiting smoothly around the ring!
                let rgb_b = sec_color.led_rgb();
                let active_b = (active + NUM_LEDS / 2) % NUM_LEDS;
                for (i, px) in pixels.iter_mut().enumerate() {
                    let dist_a = (i + NUM_LEDS - active) % NUM_LEDS;
                    let dist_b = (i + NUM_LEDS - active_b) % NUM_LEDS;
                    if dist_a < 3 {
                        let scale = f64::from(3 - dist_a as u8) / 3.0;
                        *px = scale_rgb(rgb_a, scale);
                    } else if dist_b < 3 {
                        let scale = f64::from(3 - dist_b as u8) / 3.0;
                        *px = scale_rgb(rgb_b, scale);
                    }
                }
            } else {
                for (i, px) in pixels.iter_mut().enumerate() {
                    let dist = (i + NUM_LEDS - active) % NUM_LEDS;
                    if dist < 4 {
                        let scale = f64::from(4 - dist as u8) / 4.0;
                        *px = scale_rgb(rgb_a, scale);
                    }
                }
            }
        }
        LedPattern::CardSelected { color, secondary } => {
            let sec = secondary.filter(|&c| c != color).map(ContactColor::led_rgb);
            fill_uni_or_duo(&mut pixels, color.led_rgb(), sec);
        }
        LedPattern::ColorPreview {
            color,
            secondary,
            fade_pct,
        } => {
            let f = f64::from(fade_pct.min(100)) / 100.0;
            let primary = scale_rgb(color.led_rgb(), f);
            let sec = secondary
                .filter(|&c| c != color)
                .map(|c| scale_rgb(c.led_rgb(), f));
            fill_uni_or_duo(&mut pixels, primary, sec);
        }
        LedPattern::RecordingRed => {
            let rgb = ContactColor::Coquelicot.led_rgb();
            let head = frame_idx % NUM_LEDS;
            for (i, px) in pixels.iter_mut().enumerate() {
                if i == head || i == (head + NUM_LEDS - 1) % NUM_LEDS {
                    *px = rgb;
                } else {
                    *px = scale_rgb(rgb, 0.35);
                }
            }
        }
        LedPattern::SentConfirm => {
            pixels.fill(ContactColor::Prairie.led_rgb());
        }
        LedPattern::PlayingGreen { color, secondary } => {
            let green = ContactColor::Prairie.led_rgb();
            let accent_a = color.led_rgb();
            let accent_b = secondary.filter(|&c| c != color).map(ContactColor::led_rgb);
            for (i, px) in pixels.iter_mut().enumerate() {
                *px = if i % 2 == 0 {
                    green
                } else if let Some(b) = accent_b
                    && i >= NUM_LEDS / 2
                {
                    b
                } else {
                    accent_a
                };
            }
        }
        LedPattern::BleOnboardingBlue => {
            // Subtle organic twinkling blue breathing: each of the 12 LEDs fades independently
            // with incommensurate phases & gentle drift so the ring shimmers softly like blue stars.
            const PHASES: [f64; NUM_LEDS] = [
                0.00, 2.31, 4.72, 1.18, 5.44, 3.09, 0.77, 4.15, 2.68, 5.91, 1.62, 3.84,
            ];
            const SPEEDS: [f64; NUM_LEDS] = [
                1.15, 1.47, 0.93, 1.31, 1.07, 1.59, 0.89, 1.41, 1.23, 0.97, 1.53, 1.11,
            ];
            let global_breath = 0.72 + 0.28 * (t * 0.85).sin();
            for (i, px) in pixels.iter_mut().enumerate() {
                let wave = 0.5 + 0.5 * (t * SPEEDS[i] + PHASES[i]).sin();
                let twinkle = 0.22 + 0.78 * (wave * wave);
                let level = twinkle * global_breath;
                let g = (75.0 * wave * level).round() as u8;
                let b = (255.0 * (0.35 + 0.65 * level)).round().min(255.0) as u8;
                *px = [0, g, b];
            }
        }
        LedPattern::BleConfirmDuo { left, right } => {
            // Split ring cleanly into two halves (6 LEDs + 6 LEDs) with gentle breathing pulse.
            let pulse = 0.78 + 0.22 * (t * 2.2).sin();
            let left_rgb = scale_rgb(left.led_rgb(), pulse);
            let right_rgb = scale_rgb(right.led_rgb(), pulse);
            for (i, px) in pixels.iter_mut().enumerate() {
                *px = if i < NUM_LEDS / 2 {
                    right_rgb
                } else {
                    left_rgb
                };
            }
        }
        LedPattern::FactoryResetHold { progress_leds } => {
            let lit = usize::from(progress_leds).min(NUM_LEDS);
            for (i, px) in pixels.iter_mut().enumerate() {
                if i < lit {
                    *px = [0xFF, 0x00, 0x00];
                } else {
                    *px = [0x40, 0x00, 0x00];
                }
            }
        }
        LedPattern::FactoryResetConfirm { matched_steps } => {
            let pulse = 0.45 + 0.55 * (t * 5.0).sin().abs();
            let warning_red = scale_rgb([0xFF, 0x00, 0x00], pulse);
            let confirmed_leds = usize::from(matched_steps.min(4)) * 3;
            for (i, px) in pixels.iter_mut().enumerate() {
                if i < confirmed_leds {
                    *px = [0xFF, 0xF8, 0xEE];
                } else {
                    *px = warning_red;
                }
            }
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

    pub fn write_pixels(
        &mut self,
        pixels: &[[u8; 3]; NUM_LEDS],
        brightness_pct: u8,
    ) -> coucou_core::Result<()> {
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
    use coucou_core::ble::SasColor;

    #[test]
    fn ws2812_byte_encoding_matches_3bit_spi_timings() {
        assert_eq!(encode_ws2812_byte_3bit(0x00), [0x92, 0x49, 0x24]);
        assert_eq!(encode_ws2812_byte_3bit(0xFF), [0xDB, 0x6D, 0xB6]);
    }

    #[test]
    fn ws2812_frame_enforces_40pct_psu_brightness_cap_and_v5_reset() {
        let white = [[0xFF, 0xFF, 0xFF]; NUM_LEDS];
        let capped_40 = encode_ws2812_spi_frame(&white, 40);
        let requested_100 = encode_ws2812_spi_frame(&white, 100);
        assert_eq!(capped_40, requested_100);
        // 100 leading + 100 trailing reset bytes (~333 us for WS2812B-V5) + 12*9 pixel bytes
        assert_eq!(capped_40.len(), RESET_BYTES * 2 + NUM_LEDS * 9);
        assert!(gamma_correct(128) < 70);
        assert_eq!(gamma_correct(0), 0);
        assert_eq!(gamma_correct(255), 255);
    }

    #[test]
    fn ble_twinkle_and_duotone_cards_render_distinct_halves() {
        let f0 = render_pattern_pixels(LedPattern::BleOnboardingBlue, 0);
        let f7 = render_pattern_pixels(LedPattern::BleOnboardingBlue, 7);
        assert_ne!(f0[0], f0[1]);
        assert_ne!(f0, f7);

        let duo = render_pattern_pixels(
            LedPattern::BleConfirmDuo {
                left: SasColor::Blue,
                right: SasColor::White,
            },
            0,
        );
        assert_eq!(duo[0], duo[5]);
        assert_eq!(duo[6], duo[11]);
        assert_ne!(duo[0], duo[6]);

        let card_duo = render_pattern_pixels(
            LedPattern::CardSelected {
                color: ContactColor::Coquelicot,
                secondary: Some(ContactColor::Neige),
            },
            0,
        );
        assert_eq!(card_duo[0], ContactColor::Coquelicot.led_rgb());
        assert_eq!(card_duo[6], ContactColor::Neige.led_rgb());
    }
}
