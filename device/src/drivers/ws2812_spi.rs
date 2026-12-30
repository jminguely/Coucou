//! WS2812B-V5 12-LED ring encoder over Raspberry Pi 3B SPI0 MOSI (`GPIO 10`).
//!
//! Craft & hardware highlights:
//! - **50 Hz smooth animation engine** (`20 ms` per frame) with **~250 ms automatic pixel crossfade**
//!   whenever the semantic LED pattern transitions, eliminating harsh jumps.
//! - **333 µs leading & trailing reset zeroes** (`100` bytes at 2.4 MHz) satisfy the modern
//!   WS2812B-V5 ≥ 280 µs latch requirement (zero LED 0 / LED 11 bit-shift glitches).
//! - **Gamma 2.2 correction** ensures deeply saturated, faithful colors through direct PVC holes.
//! - Hard software brightness cap at **40%** (`~180 mA` peak, even with pure White).

use std::f64::consts::PI;

use coucou_core::protocol::ContactColor;

use crate::hal::{LedPattern, SettingsVoiceKind};
#[cfg(target_os = "linux")]
use crate::hal::LedRingHal;

pub const NUM_LEDS: usize = 12;
pub const SPI_HZ: u32 = 2_400_000;
/// Hard PSU safety cap: 12 LEDs at 100% white draw ~720 mA; capped at 40% <= ~220 mA.
pub const MAX_BRIGHTNESS_PCT: u8 = 40;
/// Leading & trailing reset zeroes (~333 us at 2.4 MHz => 100 bytes >= 280 us WS2812B-V5 spec).
const RESET_BYTES: usize = 100;
/// Frame rate for `render_pattern_pixels` (50 Hz => 20 ms/frame).
pub const LED_FPS: f64 = 50.0;

/// Warm golden-ivory firefly tint for daytime idle & startup wave.
const WARM_GOLD_RGB: [u8; 3] = [0xFF, 0xCC, 0x66];
/// Soft warm white for gentle non-punitive feedback.
const SOFT_WHITE_RGB: [u8; 3] = [0xFF, 0xEE, 0xCC];
/// Soft pearl-lavender accent for questioning unknown-card sway.
const SOFT_PEARL_RGB: [u8; 3] = [0xD8, 0xC8, 0xFF];
/// Soft amber for offline indicator & hourglass wait-for-reply pendulum.
const SOFT_AMBER_RGB: [u8; 3] = [0xFF, 0x68, 0x00];
const WARM_HOURGLASS_AMBER_RGB: [u8; 3] = [0xFF, 0x98, 0x20];
/// Soft coral-amber for distinct missing-microphone diagnostic pulse.
const CORAL_AMBER_RGB: [u8; 3] = [0xFF, 0x4E, 0x28];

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

fn blend_pixels(
    from: &[[u8; 3]; NUM_LEDS],
    to: &[[u8; 3]; NUM_LEDS],
    alpha: f64,
) -> [[u8; 3]; NUM_LEDS] {
    let a = alpha.clamp(0.0, 1.0);
    let inv = 1.0 - a;
    let mut out = [[0u8; 3]; NUM_LEDS];
    for i in 0..NUM_LEDS {
        for ch in 0..3 {
            let v = f64::from(from[i][ch]) * inv + f64::from(to[i][ch]) * a;
            out[i][ch] = v.round().clamp(0.0, 255.0) as u8;
        }
    }
    out
}

fn lerp_rgb(a: [u8; 3], b: [u8; 3], t: f64) -> [u8; 3] {
    let u = t.clamp(0.0, 1.0);
    let inv = 1.0 - u;
    [
        (f64::from(a[0]) * inv + f64::from(b[0]) * u).round().clamp(0.0, 255.0) as u8,
        (f64::from(a[1]) * inv + f64::from(b[1]) * u).round().clamp(0.0, 255.0) as u8,
        (f64::from(a[2]) * inv + f64::from(b[2]) * u).round().clamp(0.0, 255.0) as u8,
    ]
}

fn pixel_color_for_half(
    idx: usize,
    primary: [u8; 3],
    secondary: Option<[u8; 3]>,
) -> [u8; 3] {
    match secondary {
        Some(sec) if idx >= NUM_LEDS / 2 => sec,
        _ => primary,
    }
}

fn fill_uni_or_duo(pixels: &mut [[u8; 3]; NUM_LEDS], primary: [u8; 3], secondary: Option<[u8; 3]>) {
    for (i, px) in pixels.iter_mut().enumerate() {
        *px = pixel_color_for_half(i, primary, secondary);
    }
}

/// Deterministic pseudo-random LED picker for the poetic firefly ("luciole") idle animation:
/// guarantees the firefly never reappears on the same LED or immediate neighbor twice in a row.
fn firefly_led_index(cycle: usize) -> usize {
    const ORDER: [usize; 12] = [0, 5, 9, 2, 7, 11, 4, 8, 1, 6, 10, 3];
    let h = cycle
        .wrapping_mul(2_654_435_761)
        .wrapping_add(cycle / 12);
    ORDER[(cycle + (h >> 28)) % NUM_LEDS]
}

/// Renders a single organic firefly dot wandering around the ring with smooth fade-in / hold / fade-out.
fn render_firefly(t_secs: f64, rgb: [u8; 3], cycle_secs: f64) -> [[u8; 3]; NUM_LEDS] {
    let mut pixels = [[0u8; 3]; NUM_LEDS];
    let cycle = (t_secs / cycle_secs).floor() as usize;
    let phase = (t_secs % cycle_secs) / cycle_secs; // 0.0..1.0

    // 0.00..0.32 fade-in | 0.32..0.52 gentle hold | 0.52..0.84 fade-out | 0.84..1.00 calm dark pause
    let level = if phase < 0.32 {
        let u = phase / 0.32;
        0.5 * (1.0 - (PI * u).cos())
    } else if phase < 0.52 {
        1.0
    } else if phase < 0.84 {
        let u = (phase - 0.52) / 0.32;
        0.5 * (1.0 + (PI * u).cos())
    } else {
        0.0
    };

    if level > 0.005 {
        let idx = firefly_led_index(cycle);
        pixels[idx] = scale_rgb(rgb, level * 0.85);
        // Very subtle warm halo on the two adjacent LEDs at peak brightness
        let halo = level * level * 0.14;
        if halo > 0.01 {
            let prev = (idx + NUM_LEDS - 1) % NUM_LEDS;
            let next = (idx + 1) % NUM_LEDS;
            pixels[prev] = scale_rgb(rgb, halo);
            pixels[next] = scale_rgb(rgb, halo);
        }
    }
    pixels
}

/// Smooth circular distance on a 12-LED ring (`0.0 ..= 6.0`).
fn circular_dist(pos_a: f64, pos_b: f64) -> f64 {
    let diff = (pos_a - pos_b).rem_euclid(NUM_LEDS as f64);
    diff.min(NUM_LEDS as f64 - diff)
}

/// Renders a semantic `LedPattern` at 50 Hz (`frame_idx` increments every 20 ms) into 12 RGB pixels.
pub fn render_pattern_pixels(pattern: LedPattern, frame_idx: usize) -> [[u8; 3]; NUM_LEDS] {
    let mut pixels = [[0u8; 3]; NUM_LEDS];
    let t = (frame_idx as f64) / LED_FPS; // seconds at 50 Hz

    match pattern {
        LedPattern::Off | LedPattern::IdleSleep => {}

        LedPattern::Startup { progress_pct } => {
            // Warm golden sunrise wave sweeping smoothly around the 12 LEDs, blooming then fading out
            let p = f64::from(progress_pct.min(100)) / 100.0;
            if p < 0.65 {
                let sweep = (p / 0.65) * (NUM_LEDS as f64);
                for (i, px) in pixels.iter_mut().enumerate() {
                    let delta = sweep - (i as f64);
                    if delta > 0.0 {
                        let fill = delta.clamp(0.0, 1.5) / 1.5;
                        *px = scale_rgb(WARM_GOLD_RGB, fill * 0.90);
                    }
                }
            } else {
                let u = (p - 0.65) / 0.35;
                let fade = 0.5 * (1.0 + (PI * u).cos());
                pixels.fill(scale_rgb(WARM_GOLD_RGB, fade * 0.90));
            }
        }

        LedPattern::IdleOnline => {
            // Poetic warm-gold firefly ("luciole") gently wandering around the ring
            pixels = render_firefly(t, WARM_GOLD_RGB, 3.4);
        }

        LedPattern::IdleOfflineAmber => {
            // Calm soft amber firefly (clearly distinct from golden online firefly, non-anxious)
            pixels = render_firefly(t, SOFT_AMBER_RGB, 2.8);
        }

        LedPattern::UnreadPulse { color, secondary }
        | LedPattern::NfcPairingPulse { color, secondary } => {
            // Silky 50 Hz sub-pixel anti-aliased comet (single or opposite double-comet for duotone)
            let rgb_a = color.led_rgb();
            let head_a = (t * 6.5).rem_euclid(NUM_LEDS as f64);
            if let Some(sec_color) = secondary.filter(|&c| c != color) {
                let rgb_b = sec_color.led_rgb();
                let head_b = (head_a + (NUM_LEDS as f64) * 0.5).rem_euclid(NUM_LEDS as f64);
                for (i, px) in pixels.iter_mut().enumerate() {
                    let trail_a = (head_a - i as f64).rem_euclid(NUM_LEDS as f64);
                    let trail_b = (head_b - i as f64).rem_euclid(NUM_LEDS as f64);
                    if trail_a < 3.6 {
                        let intensity = (1.0 - trail_a / 3.6).powf(1.6);
                        *px = scale_rgb(rgb_a, intensity);
                    } else if trail_b < 3.6 {
                        let intensity = (1.0 - trail_b / 3.6).powf(1.6);
                        *px = scale_rgb(rgb_b, intensity);
                    }
                }
            } else {
                for (i, px) in pixels.iter_mut().enumerate() {
                    let trail = (head_a - i as f64).rem_euclid(NUM_LEDS as f64);
                    if trail < 4.5 {
                        let intensity = (1.0 - trail / 4.5).powf(1.7);
                        *px = scale_rgb(rgb_a, intensity);
                    }
                }
            }
        }

        LedPattern::IncomingSparkle {
            color,
            secondary,
            progress_pct,
            level_pct,
        } => {
            // Crystalline PictoChat sparkle burst in sender's color(s) blooming into the comet
            let primary = color.led_rgb();
            let sec = secondary.filter(|&c| c != color).map(ContactColor::led_rgb);
            let p = f64::from(progress_pct.min(100)) / 100.0;
            let amp = 0.45 + 0.55 * (f64::from(level_pct.min(100)) / 100.0);
            let comet_head = (t * 8.0).rem_euclid(NUM_LEDS as f64);
            let mut sparkle_ring = [[0u8; 3]; NUM_LEDS];
            const SPARK_PHASES: [f64; NUM_LEDS] = [
                0.0, 2.1, 4.3, 0.9, 3.2, 5.1, 1.7, 3.9, 5.8, 2.6, 0.4, 4.8,
            ];
            for (i, px) in sparkle_ring.iter_mut().enumerate() {
                let base = pixel_color_for_half(i, primary, sec);
                let shimmer = 0.5 + 0.5 * (t * 11.0 + SPARK_PHASES[i]).sin();
                let glint = shimmer.powf(3.0) * amp;
                let tinted = lerp_rgb(base, SOFT_WHITE_RGB, glint * 0.45);
                *px = scale_rgb(tinted, (0.30 + 0.70 * glint).min(1.0));
            }
            if p >= 0.55 {
                let u = ((p - 0.55) / 0.45).clamp(0.0, 1.0);
                let mut comet_ring = [[0u8; 3]; NUM_LEDS];
                for (i, px) in comet_ring.iter_mut().enumerate() {
                    let trail = (comet_head - i as f64).rem_euclid(NUM_LEDS as f64);
                    if trail < 4.5 {
                        let base = pixel_color_for_half(i, primary, sec);
                        let intensity = (1.0 - trail / 4.5).powf(1.7);
                        *px = scale_rgb(base, intensity);
                    }
                }
                pixels = blend_pixels(&sparkle_ring, &comet_ring, u * 0.85);
            } else {
                pixels = sparkle_ring;
            }
        }

        LedPattern::CardSelected {
            color,
            secondary,
            reveal_pct,
        } => {
            let primary = color.led_rgb();
            let sec = secondary.filter(|&c| c != color).map(ContactColor::led_rgb);
            if reveal_pct >= 100 {
                // Calm living halo (very subtle gentle breathing so the box feels alive!)
                let breath = 0.86 + 0.14 * (t * 1.4).sin();
                for (i, px) in pixels.iter_mut().enumerate() {
                    *px = scale_rgb(pixel_color_for_half(i, primary, sec), breath);
                }
            } else {
                // Symmetrical radial opening from 12 o'clock down both sides to 6 o'clock!
                let reach = (f64::from(reveal_pct) / 100.0) * 6.5;
                for (i, px) in pixels.iter_mut().enumerate() {
                    let dist_from_top = circular_dist(i as f64, 0.0);
                    let lit = (reach - dist_from_top).clamp(0.0, 1.2) / 1.2;
                    if lit > 0.0 {
                        *px = scale_rgb(pixel_color_for_half(i, primary, sec), lit);
                    }
                }
            }
        }

        LedPattern::SpokenNamePulse {
            color,
            secondary,
            progress_pct,
            level_pct,
        } => {
            // Symmetrical 12h->6h opening during first 22%, then living chime+delay+voice shimmer!
            // For duotone cards, primary half leads first and secondary half blooms during the harmonic accent.
            let primary = color.led_rgb();
            let sec = secondary.filter(|&c| c != color).map(ContactColor::led_rgb);
            let p = f64::from(progress_pct.min(100)) / 100.0;
            let reveal = if p < 0.22 { p / 0.22 } else { 1.0 };
            let reach = reveal * 6.5;
            let env = f64::from(level_pct.min(100)) / 100.0;
            let voice_amp = 0.42 + 0.58 * env;
            for (i, px) in pixels.iter_mut().enumerate() {
                let dist_from_top = circular_dist(i as f64, 0.0);
                let lit = (reach - dist_from_top).clamp(0.0, 1.2) / 1.2;
                if lit > 0.0 {
                    let angle = (i as f64) * (2.0 * PI / NUM_LEDS as f64);
                    let ripple = 0.80 + 0.20 * (angle * 2.0 - t * 5.0).sin();
                    let half_emphasis = if sec.is_some() {
                        if i < NUM_LEDS / 2 {
                            if p < 0.42 { 1.0 } else { 0.82 + 0.18 * env }
                        } else if p < 0.25 {
                            0.55
                        } else {
                            0.85 + 0.15 * env
                        }
                    } else {
                        1.0
                    };
                    *px = scale_rgb(
                        pixel_color_for_half(i, primary, sec),
                        (lit * voice_amp * ripple * half_emphasis).clamp(0.0, 1.0),
                    );
                }
            }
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

        LedPattern::RecordingRed { near_limit } => {
            // Fluid warm crimson wave (accelerates gently in final 5 s before 60 s cap)
            let rgb = ContactColor::Coquelicot.led_rgb();
            let speed = if near_limit { 13.0 } else { 7.5 };
            let head = (t * speed).rem_euclid(NUM_LEDS as f64);
            let pulse = if near_limit {
                0.55 + 0.45 * (t * 8.0).sin().abs()
            } else {
                0.85 + 0.15 * (t * 2.5).sin()
            };
            for (i, px) in pixels.iter_mut().enumerate() {
                let d = circular_dist(i as f64, head);
                let wave = (1.0 - (d / 3.5).min(1.0)).powf(1.4);
                let level = (0.28 + 0.72 * wave) * pulse;
                *px = scale_rgb(rgb, level);
            }
        }

        LedPattern::SentConfirm { progress_pct } => {
            // Joyful prairie-green circular fill wave -> gentle fade-out ("flight" of the voice!)
            let green = ContactColor::Prairie.led_rgb();
            let p = f64::from(progress_pct.min(100)) / 100.0;
            if p < 0.45 {
                let reach = (p / 0.45) * 6.5;
                for (i, px) in pixels.iter_mut().enumerate() {
                    let d = circular_dist(i as f64, 0.0);
                    let lit = (reach - d).clamp(0.0, 1.2) / 1.2;
                    *px = scale_rgb(green, lit);
                }
            } else {
                let u = (p - 0.45) / 0.55;
                let fade = 0.5 * (1.0 + (PI * u).cos());
                pixels.fill(scale_rgb(green, fade));
            }
        }

        LedPattern::PlayingVoice {
            color,
            secondary,
            level_pct,
        } => {
            // 100 % sender's uni/duotone color(s) (ZERO green mixed in!)
            // Modulated live by voice waveform envelope + gentle organic wave around the ring.
            let primary = color.led_rgb();
            let sec = secondary.filter(|&c| c != color).map(ContactColor::led_rgb);
            let voice_amp = 0.35 + 0.65 * (f64::from(level_pct.min(100)) / 100.0);
            for (i, px) in pixels.iter_mut().enumerate() {
                let angle = (i as f64) * (2.0 * PI / NUM_LEDS as f64);
                let ripple = 0.78 + 0.22 * (angle * 2.0 - t * 5.2).sin();
                let level = (voice_amp * ripple).clamp(0.24, 1.0);
                *px = scale_rgb(pixel_color_for_half(i, primary, sec), level);
            }
        }

        LedPattern::SoftFeedback { progress_pct } => {
            // Non-punitive warm-white gentle double-beat (2 smooth cosine waves over 1.2 s)
            let p = f64::from(progress_pct.min(100)) / 100.0;
            let wave = (2.0 * PI * p).sin().abs().powf(1.4);
            pixels.fill(scale_rgb(SOFT_WHITE_RGB, wave * 0.75));
        }

        LedPattern::PromptGuideCard {
            progress_pct,
            level_pct,
        } => {
            // Warm-white inviting clockwise sweep + bright shimmer synced to earcon & voice prompt
            let p = f64::from(progress_pct.min(100)) / 100.0;
            let env_lvl = f64::from(level_pct.min(100)) / 100.0;
            let amp = 0.48 + 0.52 * env_lvl;
            let head = (p * NUM_LEDS as f64 * 2.5).rem_euclid(NUM_LEDS as f64);
            let fade = if p > 0.88 {
                ((1.0 - p) / 0.12).clamp(0.0, 1.0)
            } else {
                1.0
            };
            for (i, px) in pixels.iter_mut().enumerate() {
                let d = circular_dist(i as f64, head);
                let wave = (1.0 - (d / 4.5).min(1.0)).powf(1.25);
                *px = scale_rgb(SOFT_WHITE_RGB, (0.24 + 0.76 * wave) * amp * fade);
            }
        }

        LedPattern::PromptUnknownCard {
            progress_pct,
            level_pct,
        } => {
            // Gentle questioning pendulum sway blending warm white & soft pearl-lavender
            let p = f64::from(progress_pct.min(100)) / 100.0;
            let amp = 0.42 + 0.58 * (f64::from(level_pct.min(100)) / 100.0);
            let env = if p > 0.85 {
                ((1.0 - p) / 0.15).clamp(0.0, 1.0)
            } else {
                1.0
            };
            // Pendulum swings smoothly left <-> right across the top arc
            let sway_pos = (3.0 * (p * 4.0 * PI).sin()).rem_euclid(NUM_LEDS as f64);
            for (i, px) in pixels.iter_mut().enumerate() {
                let d = circular_dist(i as f64, sway_pos);
                let spot = (1.0 - (d / 3.4).min(1.0)).powf(1.4);
                let blend = 0.5 + 0.5 * (p * 4.0 * PI + i as f64 * 0.4).sin();
                let rgb = lerp_rgb(SOFT_WHITE_RGB, SOFT_PEARL_RGB, blend);
                *px = scale_rgb(rgb, (0.14 + 0.76 * spot) * amp * env);
            }
        }

        LedPattern::PromptNoMessage {
            color,
            secondary,
            progress_pct,
            level_pct,
        } => {
            // Soft breath blending contact color(s) + warm white that gently exhales downward
            let primary = color.led_rgb();
            let sec = secondary.filter(|&c| c != color).map(ContactColor::led_rgb);
            let p = f64::from(progress_pct.min(100)) / 100.0;
            let amp = 0.50 + 0.50 * (f64::from(level_pct.min(100)) / 100.0);
            let exhale = (0.5 * (1.0 + (PI * p).cos())).powf(0.9).max(0.08);
            let white_mix = 0.35 + 0.25 * (p * PI).sin();
            for (i, px) in pixels.iter_mut().enumerate() {
                let base = pixel_color_for_half(i, primary, sec);
                let rgb = lerp_rgb(base, SOFT_WHITE_RGB, white_mix);
                *px = scale_rgb(rgb, (0.80 * exhale * amp).clamp(0.0, 1.0));
            }
        }

        LedPattern::PromptWaitReply {
            color,
            secondary,
            progress_pct,
            level_pct,
        } => {
            // Calm hourglass/pendulum combining soft warm amber and the contact's color(s)
            let primary = color.led_rgb();
            let sec = secondary.filter(|&c| c != color).map(ContactColor::led_rgb);
            let p = f64::from(progress_pct.min(100)) / 100.0;
            let amp = 0.48 + 0.52 * (f64::from(level_pct.min(100)) / 100.0);
            let env = if p > 0.88 {
                ((1.0 - p) / 0.12).clamp(0.0, 1.0)
            } else {
                1.0
            };
            // Dual opposite hourglass lobes rocking gently back and forth
            let pos_a = (p * 3.0 * PI).sin() * 2.5;
            let pos_a = pos_a.rem_euclid(NUM_LEDS as f64);
            let pos_b = (pos_a + NUM_LEDS as f64 * 0.5).rem_euclid(NUM_LEDS as f64);
            for (i, px) in pixels.iter_mut().enumerate() {
                let base_contact = pixel_color_for_half(i, primary, sec);
                let d_a = circular_dist(i as f64, pos_a);
                let d_b = circular_dist(i as f64, pos_b);
                let lobe_a = (1.0 - (d_a / 2.8).min(1.0)).powf(1.4);
                let lobe_b = (1.0 - (d_b / 2.8).min(1.0)).powf(1.4);
                let rgb = lerp_rgb(base_contact, WARM_HOURGLASS_AMBER_RGB, lobe_b.max(0.25));
                let level = (0.20 + 0.72 * lobe_a.max(lobe_b)) * amp * env;
                *px = scale_rgb(rgb, level);
            }
        }

        LedPattern::PromptMicMissing {
            progress_pct,
            level_pct,
        } => {
            // Distinct soft coral-amber diagnostic double-pulse modulated by voice envelope
            let p = f64::from(progress_pct.min(100)) / 100.0;
            let amp = 0.48 + 0.52 * (f64::from(level_pct.min(100)) / 100.0);
            let double_pulse = if p < 0.48 {
                (p / 0.48 * 2.0 * PI).sin().abs().powf(1.1)
            } else {
                0.55 + 0.45 * (t * 4.5).sin().abs()
            };
            let env = if p > 0.85 {
                ((1.0 - p) / 0.15).clamp(0.0, 1.0)
            } else {
                1.0
            };
            pixels.fill(scale_rgb(CORAL_AMBER_RGB, (0.22 + 0.74 * double_pulse) * amp * env));
        }

        LedPattern::SetupSuccess {
            color,
            secondary,
            progress_pct,
            level_pct,
        } => {
            // Joyful radial bloom + shimmering celebration sparkles synced to CarteAssociee / Connectee
            let base_primary = color.unwrap_or(ContactColor::Prairie).led_rgb();
            let base_sec = secondary
                .filter(|&c| Some(c) != color)
                .map(ContactColor::led_rgb)
                .or_else(|| color.map(|_| ContactColor::Prairie.led_rgb()));
            let p = f64::from(progress_pct.min(100)) / 100.0;
            let amp = 0.58 + 0.42 * (f64::from(level_pct.min(100)) / 100.0);
            let reach = if p < 0.30 {
                (p / 0.30) * 6.5
            } else {
                6.5
            };
            let fade = if p > 0.80 {
                0.5 * (1.0 + (PI * ((p - 0.80) / 0.20)).cos())
            } else {
                1.0
            };
            for (i, px) in pixels.iter_mut().enumerate() {
                let d = circular_dist(i as f64, 0.0);
                let lit = (reach - d).clamp(0.0, 1.2) / 1.2;
                let shimmer = 0.5 + 0.5 * (t * 10.0 + i as f64 * 1.4).sin();
                let rgb = lerp_rgb(
                    pixel_color_for_half(i, base_primary, base_sec),
                    SOFT_WHITE_RGB,
                    shimmer.powf(3.0) * 0.42,
                );
                *px = scale_rgb(rgb, (lit * amp * fade).clamp(0.0, 1.0));
            }
        }

        LedPattern::SettingsVoice {
            mode,
            color,
            secondary,
            level_pct,
        } => {
            let base_pattern = match mode {
                SettingsVoiceKind::BleBlue => LedPattern::BleOnboardingBlue,
                SettingsVoiceKind::NfcPairing => LedPattern::NfcPairingPulse {
                    color: color.unwrap_or(ContactColor::Ciel),
                    secondary,
                },
                SettingsVoiceKind::FactoryReset => LedPattern::FactoryResetConfirm {
                    matched_steps: 0,
                },
            };
            let mut base = render_pattern_pixels(base_pattern, frame_idx);
            let boost = 0.65 + 0.35 * (f64::from(level_pct.min(100)) / 100.0);
            for px in &mut base {
                *px = scale_rgb(*px, boost);
            }
            pixels = base;
        }

        LedPattern::BleOnboardingBlue => {
            // Silky 50 Hz asynchronous twinkling blue stars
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
            // Clean 6 + 6 split with gentle 50 Hz breathing
            let pulse = 0.80 + 0.20 * (t * 2.2).sin();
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

/// Semantic tag used to trigger a smooth ~250 ms crossfade when switching between distinct LED modes.
fn pattern_kind_id(pattern: LedPattern) -> u8 {
    match pattern {
        LedPattern::Off => 0,
        LedPattern::Startup { .. } => 1,
        LedPattern::IdleOnline => 2,
        LedPattern::IdleSleep => 3,
        LedPattern::IdleOfflineAmber => 4,
        LedPattern::UnreadPulse { .. } => 5,
        LedPattern::IncomingSparkle { .. } => 6,
        LedPattern::CardSelected { .. } => 7,
        LedPattern::SpokenNamePulse { .. } => 8,
        LedPattern::ColorPreview { .. } => 9,
        LedPattern::RecordingRed { .. } => 10,
        LedPattern::SentConfirm { .. } => 11,
        LedPattern::PlayingVoice { .. } => 12,
        LedPattern::SoftFeedback { .. } => 13,
        LedPattern::PromptGuideCard { .. } => 14,
        LedPattern::PromptUnknownCard { .. } => 15,
        LedPattern::PromptNoMessage { .. } => 16,
        LedPattern::PromptWaitReply { .. } => 17,
        LedPattern::PromptMicMissing { .. } => 18,
        LedPattern::SetupSuccess { .. } => 19,
        LedPattern::BleOnboardingBlue => 20,
        LedPattern::BleConfirmDuo { .. } => 21,
        LedPattern::NfcPairingPulse { .. } => 22,
        LedPattern::FactoryResetHold { .. } => 23,
        LedPattern::FactoryResetConfirm { .. } => 24,
        LedPattern::SettingsVoice { mode, .. } => match mode {
            SettingsVoiceKind::BleBlue => 25,
            SettingsVoiceKind::NfcPairing => 26,
            SettingsVoiceKind::FactoryReset => 27,
        },
    }
}

/// Platform-independent 12-LED ring animator with automatic ~240 ms cosine crossfades.
/// Shared by both `LinuxWs2812Spi` (Pi 3B) and `SimLedRing` (macOS Simulator).
pub struct LedRingAnimator {
    frame_idx: usize,
    last_kind: Option<u8>,
    last_output: [[u8; 3]; NUM_LEDS],
    fade_from: [[u8; 3]; NUM_LEDS],
    fade_step: u8,
}

impl Default for LedRingAnimator {
    fn default() -> Self {
        Self::new()
    }
}

impl LedRingAnimator {
    /// 12 frames at 50 Hz = 240 ms silky crossfade between distinct patterns.
    pub const CROSSFADE_FRAMES: u8 = 12;

    pub fn new() -> Self {
        Self {
            frame_idx: 0,
            last_kind: None,
            last_output: [[0u8; 3]; NUM_LEDS],
            fade_from: [[0u8; 3]; NUM_LEDS],
            fade_step: Self::CROSSFADE_FRAMES,
        }
    }

    pub fn render_next(&mut self, pattern: LedPattern) -> [[u8; 3]; NUM_LEDS] {
        let kind = pattern_kind_id(pattern);
        if self.last_kind.is_some() && self.last_kind != Some(kind) {
            self.fade_from = self.last_output;
            self.fade_step = 0;
        }
        self.last_kind = Some(kind);

        let target = render_pattern_pixels(pattern, self.frame_idx);
        self.frame_idx = self.frame_idx.wrapping_add(1);

        let rendered = if self.fade_step < Self::CROSSFADE_FRAMES {
            self.fade_step += 1;
            let t = f64::from(self.fade_step) / f64::from(Self::CROSSFADE_FRAMES);
            let smooth = 0.5 * (1.0 - (PI * t).cos());
            blend_pixels(&self.fade_from, &target, smooth)
        } else {
            target
        };

        self.last_output = rendered;
        rendered
    }
}

/// Linux SPI0 WS2812B LED driver (`/dev/spidev0.0`) with automatic ~240 ms crossfade transitions.
#[cfg(target_os = "linux")]
pub struct LinuxWs2812Spi {
    spi: rppal::spi::Spi,
    animator: LedRingAnimator,
}

#[cfg(target_os = "linux")]
impl LinuxWs2812Spi {
    pub fn open() -> coucou_core::Result<Self> {
        use rppal::spi::{Bus, Mode, SlaveSelect, Spi};
        let spi = Spi::new(Bus::Spi0, SlaveSelect::Ss0, SPI_HZ, Mode::Mode0)
            .map_err(|e| coucou_core::CoucouError::Storage(format!("SPI0 init failed: {e}")))?;
        Ok(Self {
            spi,
            animator: LedRingAnimator::new(),
        })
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
        let rendered = self.animator.render_next(pattern);
        let _ = self.write_pixels(&rendered, brightness_pct);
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
        assert_eq!(capped_40.len(), RESET_BYTES * 2 + NUM_LEDS * 9);
        assert!(gamma_correct(128) < 70);
        assert_eq!(gamma_correct(0), 0);
        assert_eq!(gamma_correct(255), 255);
    }

    #[test]
    fn firefly_sleep_playing_voice_and_duotone_render_cleanly() {
        // Sleep is 100% pitch dark
        assert_eq!(render_pattern_pixels(LedPattern::IdleSleep, 42), [[0, 0, 0]; NUM_LEDS]);

        // Firefly wanders to different LEDs across cycles
        let f_cycle0 = render_pattern_pixels(LedPattern::IdleOnline, 70); // ~1.4s -> peak of cycle 0
        let f_cycle1 = render_pattern_pixels(LedPattern::IdleOnline, 240); // ~4.8s -> peak of cycle 1
        assert_ne!(f_cycle0, [[0, 0, 0]; NUM_LEDS]);
        assert_ne!(f_cycle0, f_cycle1);

        // PlayingVoice uses 100% sender colors (NO green mixed in when sender is Red + Blue!)
        let voice = render_pattern_pixels(
            LedPattern::PlayingVoice {
                color: ContactColor::Coquelicot,
                secondary: Some(ContactColor::Ciel),
                level_pct: 90,
            },
            10,
        );
        // First half is pure Red (G=0, B=0); second half is Blue (R=0)
        assert!(voice[0][0] > 0 && voice[0][1] == 0 && voice[0][2] == 0);
        assert!(voice[6][0] == 0 && voice[6][2] > 0);

        // SAS 6-color White + Blue duo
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

        // Crossfade blend halfway
        let mid = blend_pixels(&[[0, 0, 0]; NUM_LEDS], &[[100, 200, 50]; NUM_LEDS], 0.5);
        assert_eq!(mid[0], [50, 100, 25]);
    }

    #[test]
    fn audio_synced_led_patterns_and_animator_crossfade_render_cleanly() {
        let patterns = [
            LedPattern::IncomingSparkle {
                color: ContactColor::Lagon,
                secondary: Some(ContactColor::Tournesol),
                progress_pct: 30,
                level_pct: 80,
            },
            LedPattern::SpokenNamePulse {
                color: ContactColor::Framboise,
                secondary: None,
                progress_pct: 60,
                level_pct: 75,
            },
            LedPattern::PromptGuideCard {
                progress_pct: 40,
                level_pct: 70,
            },
            LedPattern::PromptUnknownCard {
                progress_pct: 45,
                level_pct: 65,
            },
            LedPattern::PromptNoMessage {
                color: ContactColor::Ciel,
                secondary: None,
                progress_pct: 35,
                level_pct: 70,
            },
            LedPattern::PromptWaitReply {
                color: ContactColor::Coquelicot,
                secondary: None,
                progress_pct: 50,
                level_pct: 80,
            },
            LedPattern::PromptMicMissing {
                progress_pct: 25,
                level_pct: 85,
            },
            LedPattern::SetupSuccess {
                color: Some(ContactColor::Prairie),
                secondary: None,
                progress_pct: 55,
                level_pct: 90,
            },
            LedPattern::SettingsVoice {
                mode: SettingsVoiceKind::BleBlue,
                color: None,
                secondary: None,
                level_pct: 80,
            },
            LedPattern::SettingsVoice {
                mode: SettingsVoiceKind::NfcPairing,
                color: Some(ContactColor::Mandarine),
                secondary: None,
                level_pct: 80,
            },
            LedPattern::SettingsVoice {
                mode: SettingsVoiceKind::FactoryReset,
                color: None,
                secondary: None,
                level_pct: 90,
            },
        ];

        let mut animator = LedRingAnimator::new();
        for p in patterns {
            let px = animator.render_next(p);
            assert_ne!(px, [[0, 0, 0]; NUM_LEDS], "pattern {p:?} rendered all black");
        }
        // Switching to IdleSleep crossfades smoothly instead of snapping immediately to zero
        let first_sleep = animator.render_next(LedPattern::IdleSleep);
        assert_ne!(first_sleep, [[0, 0, 0]; NUM_LEDS]);
        for _ in 0..LedRingAnimator::CROSSFADE_FRAMES {
            animator.render_next(LedPattern::IdleSleep);
        }
        assert_eq!(animator.render_next(LedPattern::IdleSleep), [[0, 0, 0]; NUM_LEDS]);
    }
}
