//! Audio processing helpers: DC-offset removal, loudness normalization,
//! soft peak limiting, and 32-bar waveform peak extraction for companion UI.

/// Standard mono capture/playback sample rate across Pi 3B and iOS/macOS.
pub const SAMPLE_RATE_HZ: u32 = 24_000;

/// Minimum child button hold duration to ignore accidental bumps (800 ms).
pub const MIN_VOICE_DURATION_MS: u32 = 800;

/// Maximum voice message duration (60 s).
pub const MAX_VOICE_DURATION_MS: u32 = 60_000;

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
    fn waveform_extraction_returns_exact_bar_count() {
        let samples = vec![0i16, 16_384, -32_767, 8_192, 0, 4_096, 12_000, -24_000];
        let peaks = extract_waveform_peaks(&samples, 32);
        assert_eq!(peaks.len(), 32);
    }
}
