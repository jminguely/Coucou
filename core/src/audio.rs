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

/// Wideband speech rate used inside `CCAD` IMA-ADPCM frames (16 kHz = 8 kHz bandwidth,
/// ~8 KiB/s -> 480 KiB for a full 60-second recording!).
const ADPCM_SAMPLE_RATE_HZ: u32 = 16_000;

const IMA_INDEX_TABLE: [i8; 16] = [-1, -1, -1, -1, 2, 4, 6, 8, -1, -1, -1, -1, 2, 4, 6, 8];

const IMA_STEP_TABLE: [i32; 89] = [
    7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66,
    73, 80, 88, 97, 107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449,
    494, 544, 598, 658, 724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066, 2272,
    2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630, 9493,
    10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794, 32767,
];

fn resample_linear_i16(samples: &[i16], from_hz: u32, to_hz: u32) -> Vec<i16> {
    if samples.is_empty() || from_hz == 0 || to_hz == 0 || from_hz == to_hz {
        return samples.to_vec();
    }
    let out_len = (((samples.len() as u64) * u64::from(to_hz)) / u64::from(from_hz)).max(1) as usize;
    let mut out = Vec::with_capacity(out_len);
    let ratio = f64::from(from_hz) / f64::from(to_hz);
    let last_idx = samples.len() - 1;
    for i in 0..out_len {
        let pos = (i as f64) * ratio;
        let idx = (pos.floor() as usize).min(last_idx);
        let next = (idx + 1).min(last_idx);
        let frac = pos - (idx as f64);
        let interp = f64::from(samples[idx]) * (1.0 - frac) + f64::from(samples[next]) * frac;
        out.push(interp.round().clamp(-32768.0, 32767.0) as i16);
    }
    out
}

fn ima_step_decode(nibble: u8, predictor: &mut i32, index: &mut usize) -> i16 {
    let step = IMA_STEP_TABLE[*index];
    let mut diff = step >> 3;
    if (nibble & 1) != 0 {
        diff += step >> 2;
    }
    if (nibble & 2) != 0 {
        diff += step >> 1;
    }
    if (nibble & 4) != 0 {
        diff += step;
    }
    if (nibble & 8) != 0 {
        *predictor -= diff;
    } else {
        *predictor += diff;
    }
    *predictor = (*predictor).clamp(-32768, 32767);
    let next_idx = (*index as i32) + i32::from(IMA_INDEX_TABLE[usize::from(nibble & 0x0F)]);
    *index = next_idx.clamp(0, 88) as usize;
    *predictor as i16
}

fn ima_step_encode(sample: i16, predictor: &mut i32, index: &mut usize) -> u8 {
    let step = IMA_STEP_TABLE[*index];
    let mut diff = i32::from(sample) - *predictor;
    let mut nibble: u8 = 0;
    if diff < 0 {
        nibble = 8;
        diff = -diff;
    }
    if diff >= step {
        nibble |= 4;
        diff -= step;
    }
    if diff >= (step >> 1) {
        nibble |= 2;
        diff -= step >> 1;
    }
    if diff >= (step >> 2) {
        nibble |= 1;
    }
    let _ = ima_step_decode(nibble, predictor, index);
    nibble
}

/// Encodes mono 24 kHz i16 PCM into a compact `CCAD` wideband 16 kHz IMA-ADPCM container
/// (~8 KiB/s -> ~480 KiB for a full 60-second voice message, 6x smaller than raw 24 kHz PCM
/// and >20x smaller on the wire with CBOR byte strings).
pub fn encode_audio_pcm_v1(samples: &[i16]) -> Vec<u8> {
    let down = resample_linear_i16(samples, SAMPLE_RATE_HZ, ADPCM_SAMPLE_RATE_HZ);
    let count = down.len() as u32;
    let initial_pred = down.first().copied().unwrap_or(0);
    let nibble_count = down.len().saturating_sub(1);
    let packed_bytes = nibble_count.div_ceil(2);

    let mut out = Vec::with_capacity(16 + packed_bytes);
    out.extend_from_slice(b"CCAD");
    out.extend_from_slice(&ADPCM_SAMPLE_RATE_HZ.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&initial_pred.to_le_bytes());
    out.push(0); // initial_step_index
    out.push(0); // reserved

    let mut predictor = i32::from(initial_pred);
    let mut index: usize = 0;
    let mut low_nibble: Option<u8> = None;
    for &s in down.iter().skip(1) {
        let nib = ima_step_encode(s, &mut predictor, &mut index);
        if let Some(lo) = low_nibble.take() {
            out.push((lo & 0x0F) | ((nib & 0x0F) << 4));
        } else {
            low_nibble = Some(nib);
        }
    }
    if let Some(lo) = low_nibble {
        out.push(lo & 0x0F);
    }
    out
}

/// Decodes either a compact `CCAD` IMA-ADPCM frame or a legacy `CCAU` raw PCM frame
/// back into mono 24 kHz (`SAMPLE_RATE_HZ`) i16 PCM samples.
pub fn decode_audio_pcm_v1(bytes: &[u8]) -> Option<Vec<i16>> {
    if bytes.len() < 8 {
        return None;
    }
    match &bytes[0..4] {
        b"CCAU" => {
            let sr = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
            if !(8_000..=48_000).contains(&sr) {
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
            Some(resample_linear_i16(&out, sr, SAMPLE_RATE_HZ))
        }
        b"CCAD" => {
            if bytes.len() < 16 {
                return None;
            }
            let sr = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
            let count = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
            if !(8_000..=48_000).contains(&sr) || count > 4_000_000 {
                return None;
            }
            if count == 0 {
                return Some(Vec::new());
            }
            let initial_pred = i16::from_le_bytes([bytes[12], bytes[13]]);
            let initial_idx = usize::from(bytes[14]);
            if initial_idx > 88 {
                return None;
            }
            let needed_nibbles = count - 1;
            let body = &bytes[16..];
            if body.len() < needed_nibbles.div_ceil(2) {
                return None;
            }

            let mut decoded = Vec::with_capacity(count);
            decoded.push(initial_pred);
            let mut predictor = i32::from(initial_pred);
            let mut index = initial_idx;
            for n in 0..needed_nibbles {
                let byte = body[n / 2];
                let nib = if n % 2 == 0 { byte & 0x0F } else { (byte >> 4) & 0x0F };
                decoded.push(ima_step_decode(nib, &mut predictor, &mut index));
            }
            Some(resample_linear_i16(&decoded, sr, SAMPLE_RATE_HZ))
        }
        _ => None,
    }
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

    #[test]
    fn adpcm_60s_voice_fits_well_under_half_megabyte_and_decodes_legacy_ccau() {
        // 60 s of 24 kHz voice (1_440_000 samples = 2.88 MB raw)
        let sr = f64::from(SAMPLE_RATE_HZ);
        let sixty_sec: Vec<i16> = (0..(SAMPLE_RATE_HZ as usize * 60))
            .map(|i| ((2.0 * PI * 440.0 * (i as f64) / sr).sin() * 12_000.0) as i16)
            .collect();
        let encoded = encode_audio_pcm_v1(&sixty_sec);
        assert_eq!(&encoded[0..4], b"CCAD");
        // Must be ~480 KiB (well below 1 MiB MAX_FRAME_BYTES!)
        assert!(encoded.len() < 500_000, "encoded 60s was {} bytes", encoded.len());
        let decoded = decode_audio_pcm_v1(&encoded).unwrap_or_default();
        assert_eq!(decoded.len(), sixty_sec.len());

        // Legacy CCAU frames still decode cleanly!
        let mut legacy = Vec::new();
        legacy.extend_from_slice(b"CCAU");
        legacy.extend_from_slice(&SAMPLE_RATE_HZ.to_le_bytes());
        for s in [100i16, -200, 300, -400] {
            legacy.extend_from_slice(&s.to_le_bytes());
        }
        assert_eq!(decode_audio_pcm_v1(&legacy), Some(vec![100, -200, 300, -400]));
    }
}
