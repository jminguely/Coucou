//! Audio processing helpers: DC-offset removal, loudness normalization,
//! speech-clarity biquad EQ tuned for small ABS enclosures (Teko 215P.5 + 5 W 4 Ω speaker),
//! soft peak limiting, and 32-bar waveform peak extraction for companion UI.

use std::f64::consts::PI;

/// Standard mono capture/playback sample rate across Pi 3B and iOS/macOS.
pub const SAMPLE_RATE_HZ: u32 = 24_000;

/// Minimum child button hold duration to ignore accidental bumps (800 ms).
pub const MIN_VOICE_DURATION_MS: u32 = 800;

/// Maximum voice message duration (60 s).
pub const MAX_VOICE_DURATION_MS: u32 = 60_000;

/// Direct Form II Transposed 2nd-order IIR biquad filter (zero heap allocations).
struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
}

impl Biquad {
    fn from_coeffs(b0: f64, b1: f64, b2: f64, a0: f64, a1: f64, a2: f64) -> Self {
        Self {
            b0: b0 / a0,
            b1: b1 / a0,
            b2: b2 / a0,
            a1: a1 / a0,
            a2: a2 / a0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    /// 2nd-order Butterworth High-Pass Filter (Audio EQ Cookbook).
    fn high_pass(sample_rate: f64, cutoff_hz: f64, q: f64) -> Self {
        let w0 = 2.0 * PI * cutoff_hz / sample_rate;
        let cos_w0 = w0.cos();
        let alpha = w0.sin() / (2.0 * q);
        let b0 = (1.0 + cos_w0) * 0.5;
        let b1 = -(1.0 + cos_w0);
        let b2 = (1.0 + cos_w0) * 0.5;
        let a0 = 1.0 + alpha;
        let a1 = -2.0 * cos_w0;
        let a2 = 1.0 - alpha;
        Self::from_coeffs(b0, b1, b2, a0, a1, a2)
    }

    /// 2nd-order Low-Pass Filter (Audio EQ Cookbook).
    fn low_pass(sample_rate: f64, cutoff_hz: f64, q: f64) -> Self {
        let w0 = 2.0 * PI * cutoff_hz / sample_rate;
        let cos_w0 = w0.cos();
        let alpha = w0.sin() / (2.0 * q);
        let b0 = (1.0 - cos_w0) * 0.5;
        let b1 = 1.0 - cos_w0;
        let b2 = (1.0 - cos_w0) * 0.5;
        let a0 = 1.0 + alpha;
        let a1 = -2.0 * cos_w0;
        let a2 = 1.0 - alpha;
        Self::from_coeffs(b0, b1, b2, a0, a1, a2)
    }

    /// Peaking EQ bell filter (`gain_db` positive boosts, negative cuts).
    fn peaking(sample_rate: f64, center_hz: f64, q: f64, gain_db: f64) -> Self {
        let a = 10.0_f64.powf(gain_db / 40.0);
        let w0 = 2.0 * PI * center_hz / sample_rate;
        let cos_w0 = w0.cos();
        let alpha = w0.sin() / (2.0 * q);
        let b0 = 1.0 + alpha * a;
        let b1 = -2.0 * cos_w0;
        let b2 = 1.0 - alpha * a;
        let a0 = 1.0 + alpha / a;
        let a1 = -2.0 * cos_w0;
        let a2 = 1.0 - alpha / a;
        Self::from_coeffs(b0, b1, b2, a0, a1, a2)
    }

    #[inline]
    fn process(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
}

/// Applies speech-clarity EQ tuned for small ABS enclosures (Teko 215P.5 + MAX98357A + 5 W 4 Ω):
/// 1. 240 Hz 2nd-order High-Pass (removes muddy sub-bass & box boominess)
/// 2. -4.5 dB Peaking cut @ 360 Hz (removes hollow plastic enclosure resonance)
/// 3. +5.5 dB Peaking presence boost @ 2.8 kHz (crisp speech consonants & intelligibility)
/// 4. 6.8 kHz Low-Pass (tames small-cone harshness)
/// 5. Loud bedroom RMS normalization + gentle soft-knee limiter (zero clipping)
pub fn apply_voice_clarity_eq_i16(samples: &mut [i16]) {
    if samples.is_empty() {
        return;
    }
    let sr = f64::from(SAMPLE_RATE_HZ);
    let mut hp = Biquad::high_pass(sr, 240.0, 0.707);
    let mut box_cut = Biquad::peaking(sr, 360.0, 1.1, -4.5);
    let mut presence = Biquad::peaking(sr, 2_800.0, 0.85, 5.5);
    let mut lp = Biquad::low_pass(sr, 6_800.0, 0.707);

    let mut filtered = Vec::with_capacity(samples.len());
    let mut sum_sq = 0.0_f64;
    for &s in samples.iter() {
        let y = lp.process(presence.process(box_cut.process(hp.process(f64::from(s)))));
        sum_sq += y * y;
        filtered.push(y);
    }

    let rms = (sum_sq / (filtered.len() as f64)).sqrt();
    let gain = if rms < 150.0 {
        1.0
    } else {
        // Clear, loud bedroom playback target (~ -14 dBFS)
        (6_400.0 / rms).clamp(0.25, 4.5)
    };
    let ceiling = 29_800.0;

    for (dst, y) in samples.iter_mut().zip(filtered) {
        let mut v = y * gain;
        if v.abs() > ceiling {
            let excess = (v.abs() - ceiling) / 32_767.0;
            let shaped = ceiling + (32_767.0 - ceiling) * excess.tanh();
            v = shaped.copysign(v);
        }
        *dst = v.clamp(-32_767.0, 32_767.0).round() as i16;
    }
}

/// Normalizes mono 16-bit PCM in place: removes DC offset, scales toward a clear
/// bedroom voice RMS target, and applies a gentle soft limiter to prevent clipping.
pub fn normalize_pcm_i16(samples: &mut [i16]) {
    if samples.is_empty() {
        return;
    }

    // 1. Remove DC offset
    let mean: f64 = samples.iter().map(|&s| f64::from(s)).sum::<f64>() / (samples.len() as f64);

    // 2. Compute RMS after DC removal
    let sum_sq: f64 = samples
        .iter()
        .map(|&s| {
            let v = f64::from(s) - mean;
            v * v
        })
        .sum();
    let rms = (sum_sq / (samples.len() as f64)).sqrt();

    // Skip boosting near-silence to avoid amplifying microphone floor noise.
    if rms < 150.0 {
        for s in samples.iter_mut() {
            let centered = (f64::from(*s) - mean).clamp(-32767.0, 32767.0);
            *s = centered.round() as i16;
        }
        return;
    }

    // Target RMS ~ -16 dBFS (~5200 out of 32767), capped at 12 dB max gain (4x).
    let target_rms = 5_200.0;
    let gain = (target_rms / rms).clamp(0.25, 4.0);
    let ceiling = 29_200.0; // ~ -1 dBFS

    for s in samples.iter_mut() {
        let mut v = (f64::from(*s) - mean) * gain;
        // Soft-knee limiter above ceiling
        if v.abs() > ceiling {
            let excess = (v.abs() - ceiling) / 32767.0;
            let shaped = ceiling + (32767.0 - ceiling) * excess.tanh();
            v = shaped.copysign(v);
        }
        *s = v.clamp(-32767.0, 32767.0).round() as i16;
    }
}

/// Extracts `bar_count` (typically 32) normalized amplitude peaks (`0..=255`) for UI waveforms.
pub fn extract_waveform_peaks(samples: &[i16], bar_count: usize) -> Vec<u8> {
    if bar_count == 0 {
        return Vec::new();
    }
    if samples.is_empty() {
        return vec![0; bar_count];
    }

    let mut peaks = Vec::with_capacity(bar_count);
    let chunk_size = (samples.len() as f64) / (bar_count as f64);
    for i in 0..bar_count {
        let start = ((i as f64) * chunk_size).floor() as usize;
        let end = (((i + 1) as f64) * chunk_size)
            .ceil()
            .min(samples.len() as f64) as usize;
        let slice = &samples[start.min(samples.len())..end.min(samples.len())];
        let max_abs = slice
            .iter()
            .map(|&s| s.unsigned_abs())
            .max()
            .unwrap_or(0);
        let scaled = ((u32::from(max_abs) * 255) / 32768).min(255) as u8;
        peaks.push(scaled);
    }
    peaks
}

/// Encodes mono i16 PCM into a lightweight framed container (little-endian PCM v1 in dev/test;
/// drop-in replaceable with Opus 24 kbps frames when the `opus` codec feature is enabled).
pub fn encode_audio_pcm_v1(samples: &[i16]) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + samples.len() * 2);
    out.extend_from_slice(b"CCAU"); // Coucou Audio frame magic
    out.extend_from_slice(&SAMPLE_RATE_HZ.to_le_bytes());
    for &s in samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

/// Decodes a `CCAU` audio frame back into mono i16 PCM samples.
pub fn decode_audio_pcm_v1(bytes: &[u8]) -> Option<Vec<i16>> {
    if bytes.len() < 8 || &bytes[0..4] != b"CCAU" {
        return None;
    }
    let body = &bytes[8..];
    let (chunks, remainder) = body.as_chunks::<2>();
    if !remainder.is_empty() {
        return None;
    }
    let mut out = Vec::with_capacity(chunks.len());
    for pair in chunks {
        out.push(i16::from_le_bytes(*pair));
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizer_boosts_quiet_voice_and_limits_peaks() {
        let mut samples: Vec<i16> = (0..2400)
            .map(|i| (((i as f64) * 0.1).sin() * 2_000.0) as i16)
            .collect();
        normalize_pcm_i16(&mut samples);
        let max_peak = samples.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0);
        assert!(max_peak > 4_000);
        assert!(max_peak <= 32_767);
    }

    #[test]
    fn voice_clarity_eq_cuts_boomy_low_end_and_preserves_speech_presence() {
        let sr = f64::from(SAMPLE_RATE_HZ);
        let mut mixed: Vec<i16> = (0..4800)
            .map(|i| {
                let t = (i as f64) / sr;
                // Equal-amplitude 100 Hz muddy rumble + 2800 Hz speech presence
                let low = (2.0 * PI * 100.0 * t).sin() * 4_000.0;
                let mid = (2.0 * PI * 2_800.0 * t).sin() * 4_000.0;
                (low + mid) as i16
            })
            .collect();

        apply_voice_clarity_eq_i16(&mut mixed);

        // Measure relative energy at 100 Hz vs 2800 Hz after settling (second half)
        let tail = &mixed[2400..];
        let mut low_acc = 0.0_f64;
        let mut mid_acc = 0.0_f64;
        for (idx, &s) in tail.iter().enumerate() {
            let t = (idx as f64) / sr;
            low_acc += f64::from(s) * (2.0 * PI * 100.0 * t).sin();
            mid_acc += f64::from(s) * (2.0 * PI * 2_800.0 * t).sin();
        }
        // 2800 Hz presence must dominate 100 Hz boominess by > 10x (> 20 dB)!
        assert!(mid_acc.abs() > low_acc.abs() * 10.0);
    }

    #[test]
    fn waveform_extraction_returns_exact_bar_count() {
        let samples = vec![0i16, 16_384, -32_767, 8_192, 0, 4_096, 12_000, -24_000];
        let peaks = extract_waveform_peaks(&samples, 32);
        assert_eq!(peaks.len(), 32);
    }
}
