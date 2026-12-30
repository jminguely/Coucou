#!/usr/bin/env python3
"""Generate Coucou Box Nintendo DS melodic jingles and French voice prompts.

Outputs:
  - device/assets/audio/src/<name>.wav   (24 kHz mono 16-bit PCM source WAVs)
  - device/assets/audio/ccad/<name>.ccad (16 kHz IMA-ADPCM CCAD embedded assets)

Usage:
  uv run --with edge-tts --with numpy python3 scripts/generate-audio-assets.py --all
  uv run --with numpy python3 scripts/generate-audio-assets.py --encode-only
"""

from __future__ import annotations

import argparse
import asyncio
import math
import struct
import subprocess
import tempfile
import wave
from pathlib import Path
from typing import Iterable, Sequence

import numpy as np

REPO_ROOT = Path(__file__).resolve().parent.parent
SRC_DIR = REPO_ROOT / "device" / "assets" / "audio" / "src"
CCAD_DIR = REPO_ROOT / "device" / "assets" / "audio" / "ccad"

SAMPLE_RATE_HZ = 24_000
ADPCM_SAMPLE_RATE_HZ = 16_000
EDGE_VOICE = "fr-FR-DeniseNeural"
EDGE_RATE = "-4%"

IMA_INDEX_TABLE = (-1, -1, -1, -1, 2, 4, 6, 8, -1, -1, -1, -1, 2, 4, 6, 8)
IMA_STEP_TABLE = (
    7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31,
    34, 37, 41, 45, 50, 55, 60, 66, 73, 80, 88, 97, 107, 118, 130, 143,
    157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449, 494, 544, 598, 658,
    724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066, 2272, 2499, 2749, 3024,
    3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630, 9493, 10442, 11487, 12635, 13899,
    15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794, 32767,
)

# Musical pitch helpers (Hz)
NOTES = {
    "G3": 196.00,
    "A3": 220.00,
    "C4": 261.63,
    "D4": 293.66,
    "E4": 329.63,
    "F4": 349.23,
    "G4": 392.00,
    "A4": 440.00,
    "B4": 493.88,
    "C5": 523.25,
    "D5": 587.33,
    "E5": 659.25,
    "F5": 698.46,
    "G5": 783.99,
    "A5": 880.00,
    "B5": 987.77,
    "C6": 1046.50,
    "D6": 1174.66,
    "E6": 1318.51,
}


# ---------------------------------------------------------------------------
# Biquad EQ (matches core/src/audio.rs Direct Form II Transposed coefficients)
# ---------------------------------------------------------------------------

def _biquad_process(x: np.ndarray, b0: float, b1: float, b2: float, a0: float, a1: float, a2: float) -> np.ndarray:
    nb0, nb1, nb2 = b0 / a0, b1 / a0, b2 / a0
    na1, na2 = a1 / a0, a2 / a0
    y = np.empty_like(x, dtype=np.float64)
    z1 = 0.0
    z2 = 0.0
    for i in range(x.shape[0]):
        xi = float(x[i])
        yi = nb0 * xi + z1
        z1 = nb1 * xi - na1 * yi + z2
        z2 = nb2 * xi - na2 * yi
        y[i] = yi
    return y


def high_pass(x: np.ndarray, cutoff_hz: float, q: float = 0.707, sr: float = SAMPLE_RATE_HZ) -> np.ndarray:
    w0 = 2.0 * math.pi * cutoff_hz / sr
    cos_w0 = math.cos(w0)
    alpha = math.sin(w0) / (2.0 * q)
    return _biquad_process(x, (1.0 + cos_w0) * 0.5, -(1.0 + cos_w0), (1.0 + cos_w0) * 0.5, 1.0 + alpha, -2.0 * cos_w0, 1.0 - alpha)


def low_pass(x: np.ndarray, cutoff_hz: float, q: float = 0.707, sr: float = SAMPLE_RATE_HZ) -> np.ndarray:
    w0 = 2.0 * math.pi * cutoff_hz / sr
    cos_w0 = math.cos(w0)
    alpha = math.sin(w0) / (2.0 * q)
    return _biquad_process(x, (1.0 - cos_w0) * 0.5, 1.0 - cos_w0, (1.0 - cos_w0) * 0.5, 1.0 + alpha, -2.0 * cos_w0, 1.0 - alpha)


def peaking_eq(x: np.ndarray, center_hz: float, q: float, gain_db: float, sr: float = SAMPLE_RATE_HZ) -> np.ndarray:
    a = 10.0 ** (gain_db / 40.0)
    w0 = 2.0 * math.pi * center_hz / sr
    cos_w0 = math.cos(w0)
    alpha = math.sin(w0) / (2.0 * q)
    return _biquad_process(x, 1.0 + alpha * a, -2.0 * cos_w0, 1.0 - alpha * a, 1.0 + alpha / a, -2.0 * cos_w0, 1.0 - alpha / a)


def apply_cosine_fades(x: np.ndarray, fade_in_ms: float = 8.0, fade_out_ms: float = 18.0) -> np.ndarray:
    out = x.copy()
    n = out.shape[0]
    if n == 0:
        return out
    fin = min(int(SAMPLE_RATE_HZ * fade_in_ms / 1000.0), n // 2)
    fout = min(int(SAMPLE_RATE_HZ * fade_out_ms / 1000.0), n // 2)
    if fin > 0:
        idx = np.arange(fin, dtype=np.float64)
        out[:fin] *= 0.5 * (1.0 - np.cos(math.pi * idx / max(1, fin)))
    if fout > 0:
        idx = np.arange(fout, dtype=np.float64)
        ramp = 0.5 * (1.0 - np.cos(math.pi * idx / max(1, fout)))
        out[n - fout:] *= ramp[::-1]
    return out


def soft_limit_normalize(x: np.ndarray, target_rms: float = 0.22, max_gain: float = 4.0, ceiling: float = 0.89) -> np.ndarray:
    if x.size == 0:
        return x
    rms = float(np.sqrt(np.mean(x * x)))
    if rms < 1e-4:
        return x.copy()
    gain = min(max(target_rms / rms, 0.25), max_gain)
    y = x * gain
    over = np.abs(y) > ceiling
    if np.any(over):
        excess = (np.abs(y[over]) - ceiling)
        y[over] = np.sign(y[over]) * (ceiling + (1.0 - ceiling) * np.tanh(excess * 1.5))
    return np.clip(y, -0.99, 0.99)


def apply_voice_clarity_eq(x: np.ndarray, target_rms: float = 0.21) -> np.ndarray:
    y = high_pass(x, 240.0, 0.707)
    y = peaking_eq(y, 360.0, 1.1, -4.5)
    y = peaking_eq(y, 2800.0, 0.85, 5.5)
    y = low_pass(y, 6800.0, 0.707)
    return soft_limit_normalize(y, target_rms=target_rms, max_gain=4.5, ceiling=0.90)


def apply_chime_eq(x: np.ndarray, target_rms: float = 0.19) -> np.ndarray:
    y = high_pass(x, 200.0, 0.707)
    y = low_pass(y, 7500.0, 0.707)
    return soft_limit_normalize(y, target_rms=target_rms, max_gain=3.8, ceiling=0.88)


# ---------------------------------------------------------------------------
# Nintendo DS melodic synthesizer + delay + airy Schroeder reverb
# ---------------------------------------------------------------------------

def synth_ds_tone(
    freq_hz: float,
    duration_s: float,
    velocity: float = 1.0,
    timbre: str = "celesta",
    attack_ms: float = 6.0,
) -> np.ndarray:
    n = max(1, int(round(duration_s * SAMPLE_RATE_HZ)))
    t = np.arange(n, dtype=np.float64) / SAMPLE_RATE_HZ
    w = 2.0 * math.pi * freq_hz

    if timbre == "bell":
        # Glassy PictoChat / DS menu bell with gentle FM sparkle
        mod = np.sin(w * 2.0 * t) * (0.45 * np.exp(-t * 9.5))
        body = (
            1.00 * np.sin(w * t + mod) * np.exp(-t * 3.8)
            + 0.30 * np.sin(w * 2.0 * t) * np.exp(-t * 6.5)
            + 0.12 * np.sin(w * 3.0 * t) * np.exp(-t * 11.0)
            + 0.05 * np.sin(w * 5.0 * t) * np.exp(-t * 18.0)
        )
    elif timbre == "rhodes":
        # Warm Nintendo DS electric-piano / Animal Crossing chime
        mod = np.sin(w * 1.0 * t) * (0.28 * np.exp(-t * 7.0))
        body = (
            1.00 * np.sin(w * t + mod) * np.exp(-t * 2.6)
            + 0.24 * np.sin(w * 2.0 * t) * np.exp(-t * 5.2)
            + 0.08 * np.sin(w * 3.0 * t) * np.exp(-t * 9.5)
        )
    elif timbre == "pip":
        # Crisp tactile start-talk pip
        body = (
            1.00 * np.sin(w * t) * np.exp(-t * 24.0)
            + 0.32 * np.sin(w * 2.0 * t) * np.exp(-t * 38.0)
            + 0.10 * np.sin(w * 3.0 * t) * np.exp(-t * 52.0)
        )
    elif timbre == "alert":
        # Calm, grounded woody-electric low-mid motif
        mod = np.sin(w * 1.5 * t) * (0.18 * np.exp(-t * 8.0))
        body = (
            1.00 * np.sin(w * t + mod) * np.exp(-t * 4.2)
            + 0.26 * np.sin(w * 2.0 * t) * np.exp(-t * 8.5)
            + 0.08 * np.sin(w * 4.0 * t) * np.exp(-t * 16.0)
        )
    else:
        # Default "celesta": bright crystalline DS chime, zero harshness
        mod = np.sin(w * 2.0 * t) * (0.22 * np.exp(-t * 11.0))
        body = (
            1.00 * np.sin(w * t + mod) * np.exp(-t * 3.4)
            + 0.34 * np.sin(w * 2.0 * t) * np.exp(-t * 6.0)
            + 0.14 * np.sin(w * 3.0 * t) * np.exp(-t * 10.5)
            + 0.06 * np.sin(w * 4.0 * t) * np.exp(-t * 16.0)
        )

    attack_n = max(1, int(SAMPLE_RATE_HZ * attack_ms / 1000.0))
    env = np.ones(n, dtype=np.float64)
    if attack_n < n:
        idx = np.arange(attack_n, dtype=np.float64)
        env[:attack_n] = 0.5 * (1.0 - np.cos(math.pi * idx / attack_n))
    # Smooth end tail to prevent clicks
    rel_n = min(int(SAMPLE_RATE_HZ * 0.025), n // 3)
    if rel_n > 0:
        idx = np.arange(rel_n, dtype=np.float64)
        env[n - rel_n:] *= 0.5 * (1.0 + np.cos(math.pi * idx / max(1, rel_n)))

    return body * env * velocity


def apply_delay(
    x: np.ndarray,
    taps: Sequence[tuple[float, float]] = ((0.125, 0.34), (0.250, 0.19), (0.375, 0.09)),
) -> np.ndarray:
    y = x.copy()
    cutoffs = (3800.0, 2900.0, 2200.0)
    for idx, (delay_s, gain) in enumerate(taps):
        d = int(round(delay_s * SAMPLE_RATE_HZ))
        if 0 < d < y.shape[0]:
            # Progressively warmer/darker echoes so repeats shimmer cleanly on a small 5 W speaker
            cutoff = cutoffs[min(idx, len(cutoffs) - 1)]
            echo = low_pass(x, cutoff, 0.707)
            y[d:] += echo[:-d] * gain
    return y


def _comb_filter(x: np.ndarray, delay_samples: int, feedback: float, damp: float) -> np.ndarray:
    n = x.shape[0]
    buf = np.zeros(delay_samples, dtype=np.float64)
    out = np.zeros(n, dtype=np.float64)
    idx = 0
    store = 0.0
    inv_damp = 1.0 - damp
    for i in range(n):
        delayed = buf[idx]
        store = delayed * inv_damp + store * damp
        buf[idx] = x[i] + store * feedback
        out[i] = delayed
        idx += 1
        if idx >= delay_samples:
            idx = 0
    return out


def _allpass_filter(x: np.ndarray, delay_samples: int, gain: float = 0.5) -> np.ndarray:
    n = x.shape[0]
    buf = np.zeros(delay_samples, dtype=np.float64)
    out = np.zeros(n, dtype=np.float64)
    idx = 0
    for i in range(n):
        b = buf[idx]
        xi = x[i]
        yi = -gain * xi + b
        buf[idx] = xi + gain * yi
        out[i] = yi
        idx += 1
        if idx >= delay_samples:
            idx = 0
    return out


def apply_schroeder_reverb(x: np.ndarray, wet: float = 0.35, feedback: float = 0.79, damp: float = 0.32) -> np.ndarray:
    # Tuned prime-like comb lengths at 24 kHz for warm, airy music-box plate shimmer
    combs = (
        _comb_filter(x, 601, feedback, damp),
        _comb_filter(x, 733, feedback * 0.99, damp + 0.02),
        _comb_filter(x, 863, feedback * 0.98, damp + 0.04),
        _comb_filter(x, 997, feedback * 0.96, damp + 0.06),
    )
    summed = (combs[0] + combs[1] + combs[2] + combs[3]) * 0.25
    diffused = _allpass_filter(_allpass_filter(summed, 149, 0.52), 97, 0.46)
    diffused = low_pass(high_pass(diffused, 240.0), 6400.0)
    return x * (1.0 - wet * 0.40) + diffused * wet


def render_melody(
    events: Sequence[tuple[float, str | float, float, float, str]],
    total_s: float,
    delay_taps: Sequence[tuple[float, float]] = ((0.125, 0.34), (0.250, 0.19), (0.375, 0.09)),
    reverb_wet: float = 0.35,
    reverb_feedback: float = 0.79,
    attack_ms: float = 6.0,
    target_rms: float = 0.20,
    fade_out_ms: float = 42.0,
) -> np.ndarray:
    total_n = max(1, int(round(total_s * SAMPLE_RATE_HZ)))
    buf = np.zeros(total_n, dtype=np.float64)
    for start_s, pitch, dur_s, vel, timbre in events:
        freq = NOTES[pitch] if isinstance(pitch, str) else float(pitch)
        tone = synth_ds_tone(freq, dur_s, velocity=vel, timbre=timbre, attack_ms=attack_ms)
        start_i = int(round(start_s * SAMPLE_RATE_HZ))
        end_i = min(total_n, start_i + tone.shape[0])
        if start_i < total_n and end_i > start_i:
            buf[start_i:end_i] += tone[: end_i - start_i]
    if delay_taps:
        buf = apply_delay(buf, delay_taps)
    if reverb_wet > 0.0:
        buf = apply_schroeder_reverb(buf, wet=reverb_wet, feedback=reverb_feedback)
    buf = apply_chime_eq(buf, target_rms=target_rms)
    return apply_cosine_fades(buf, fade_in_ms=4.0, fade_out_ms=fade_out_ms)


# ---------------------------------------------------------------------------
# Pure Nintendo DS Jingles
# ---------------------------------------------------------------------------

def build_pure_jingles() -> dict[str, np.ndarray]:
    sig_delay = ((0.115, 0.32), (0.230, 0.16))
    accent_delay = ((0.100, 0.28), (0.200, 0.13))
    return {
        # Warm airy DS sunrise arpeggio (Cmaj9 shimmer, crisp < 1.5 s)
        "chime_startup": render_melody(
            [
                (0.00, "C5", 0.76, 0.85, "rhodes"),
                (0.10, "G5", 0.74, 0.82, "celesta"),
                (0.20, "B5", 0.72, 0.80, "celesta"),
                (0.31, "D6", 0.84, 0.90, "bell"),
                (0.31, "C5", 0.86, 0.36, "rhodes"),
            ],
            total_s=1.48,
            delay_taps=((0.130, 0.36), (0.260, 0.20), (0.390, 0.10)),
            reverb_wet=0.38,
            reverb_feedback=0.81,
            attack_ms=9.0,
            target_rms=0.20,
            fade_out_ms=65.0,
        ),
        # Playful crystalline PictoChat-inspired incoming chime (< 1.5 s with 3 damped echoes)
        "chime_incoming": render_melody(
            [
                (0.00, "E5", 0.50, 0.88, "bell"),
                (0.09, "G5", 0.52, 0.90, "bell"),
                (0.185, "C6", 0.68, 1.00, "celesta"),
                (0.185, "E5", 0.58, 0.32, "rhodes"),
            ],
            total_s=1.35,
            delay_taps=((0.125, 0.36), (0.250, 0.20), (0.375, 0.10)),
            reverb_wet=0.37,
            reverb_feedback=0.80,
            attack_ms=5.0,
            target_rms=0.22,
            fade_out_ms=55.0,
        ),
        # Light tactile glassy 2-note tap (fallback / generic)
        "chime_card_tap": render_melody(
            [
                (0.00, "G5", 0.20, 0.82, "bell"),
                (0.065, "D6", 0.28, 0.90, "celesta"),
            ],
            total_s=0.52,
            delay_taps=((0.105, 0.26), (0.210, 0.12)),
            reverb_wet=0.30,
            reverb_feedback=0.72,
            attack_ms=4.0,
            target_rms=0.18,
            fade_out_ms=35.0,
        ),
        # Warm 2-note bell/marimba fallback when contact has no custom spoken name
        "chime_spoken_fallback": render_melody(
            [
                (0.00, "D5", 0.36, 0.88, "rhodes"),
                (0.11, "A5", 0.46, 0.92, "celesta"),
            ],
            total_s=0.92,
            delay_taps=((0.120, 0.32), (0.240, 0.16)),
            reverb_wet=0.35,
            reverb_feedback=0.78,
            attack_ms=6.0,
            target_rms=0.20,
            fade_out_ms=45.0,
        ),
        # Ultra-crisp tight DS start-talk pip (~105 ms total so it finishes cleanly before amp mute!)
        "chime_start_talk": render_melody(
            [
                (0.00, "A5", 0.082, 0.95, "pip"),
                (0.012, "E6", 0.070, 0.28, "pip"),
            ],
            total_s=0.105,
            delay_taps=(),
            reverb_wet=0.06,
            reverb_feedback=0.30,
            attack_ms=3.0,
            target_rms=0.19,
            fade_out_ms=20.0,
        ),
        # Joyful ascending DS flight arpeggio (sent confirmation, < 1.5 s)
        "chime_sent": render_melody(
            [
                (0.00, "C5", 0.44, 0.82, "rhodes"),
                (0.072, "E5", 0.46, 0.85, "celesta"),
                (0.145, "G5", 0.50, 0.90, "celesta"),
                (0.225, "C6", 0.68, 1.00, "bell"),
            ],
            total_s=1.44,
            delay_taps=((0.130, 0.35), (0.260, 0.19), (0.390, 0.09)),
            reverb_wet=0.37,
            reverb_feedback=0.80,
            attack_ms=5.0,
            target_rms=0.21,
            fade_out_ms=55.0,
        ),
        # ---- 8 Distinct Color Card Signatures (played when tapping a contact's NFC card) ----
        # 1. Coquelicot (Red) — joyful warm fanfare
        "card_sig_coquelicot": render_melody(
            [
                (0.00, "C5", 0.26, 0.86, "rhodes"),
                (0.085, "E5", 0.26, 0.88, "bell"),
                (0.170, "G5", 0.30, 0.92, "celesta"),
                (0.260, "C6", 0.38, 0.98, "bell"),
            ],
            total_s=0.86,
            delay_taps=sig_delay,
            reverb_wet=0.34,
            reverb_feedback=0.77,
            target_rms=0.19,
        ),
        # 2. Mandarine (Orange) — sunny warm bounce
        "card_sig_mandarine": render_melody(
            [
                (0.00, "D5", 0.26, 0.88, "rhodes"),
                (0.095, "G5", 0.26, 0.90, "rhodes"),
                (0.180, "A5", 0.28, 0.86, "celesta"),
                (0.275, "D6", 0.38, 0.96, "celesta"),
            ],
            total_s=0.86,
            delay_taps=sig_delay,
            reverb_wet=0.34,
            reverb_feedback=0.77,
            target_rms=0.19,
        ),
        # 3. Tournesol (Yellow) — bright rising sunbeam
        "card_sig_tournesol": render_melody(
            [
                (0.00, "E5", 0.24, 0.84, "celesta"),
                (0.080, "G5", 0.24, 0.88, "celesta"),
                (0.160, "B5", 0.28, 0.92, "bell"),
                (0.250, "E6", 0.38, 0.98, "bell"),
            ],
            total_s=0.86,
            delay_taps=sig_delay,
            reverb_wet=0.35,
            reverb_feedback=0.78,
            target_rms=0.19,
        ),
        # 4. Prairie (Green) — gentle woodland rhodes sway
        "card_sig_prairie": render_melody(
            [
                (0.00, "G4", 0.30, 0.88, "rhodes"),
                (0.095, "B4", 0.28, 0.86, "rhodes"),
                (0.190, "D5", 0.30, 0.90, "rhodes"),
                (0.285, "G5", 0.38, 0.95, "celesta"),
            ],
            total_s=0.86,
            delay_taps=sig_delay,
            reverb_wet=0.34,
            reverb_feedback=0.76,
            target_rms=0.19,
        ),
        # 5. Lagon (Turquoise) — sparkling water droplets
        "card_sig_lagon": render_melody(
            [
                (0.00, "G5", 0.24, 0.86, "bell"),
                (0.085, "D6", 0.26, 0.94, "bell"),
                (0.185, "B5", 0.26, 0.86, "celesta"),
                (0.275, "G5", 0.36, 0.82, "rhodes"),
            ],
            total_s=0.88,
            delay_taps=sig_delay,
            reverb_wet=0.36,
            reverb_feedback=0.79,
            target_rms=0.19,
        ),
        # 6. Ciel (Blue) — airy cloud harp arpeggio
        "card_sig_ciel": render_melody(
            [
                (0.00, "F5", 0.28, 0.84, "celesta"),
                (0.085, "A5", 0.28, 0.88, "celesta"),
                (0.170, "C6", 0.32, 0.92, "celesta"),
                (0.265, "E6", 0.38, 0.96, "bell"),
            ],
            total_s=0.88,
            delay_taps=sig_delay,
            reverb_wet=0.37,
            reverb_feedback=0.80,
            target_rms=0.19,
        ),
        # 7. Framboise (Pink) — playful music-box wink
        "card_sig_framboise": render_melody(
            [
                (0.00, "A5", 0.22, 0.88, "bell"),
                (0.080, "C6", 0.22, 0.92, "celesta"),
                (0.175, "B5", 0.22, 0.86, "bell"),
                (0.255, "E6", 0.38, 0.98, "celesta"),
            ],
            total_s=0.88,
            delay_taps=sig_delay,
            reverb_wet=0.35,
            reverb_feedback=0.78,
            target_rms=0.19,
        ),
        # 8. Neige (Warm White) — gentle crystal lullaby
        "card_sig_neige": render_melody(
            [
                (0.00, "E5", 0.30, 0.84, "rhodes"),
                (0.105, "B5", 0.30, 0.88, "bell"),
                (0.205, "G5", 0.28, 0.84, "celesta"),
                (0.300, "C6", 0.38, 0.94, "bell"),
            ],
            total_s=0.88,
            delay_taps=sig_delay,
            reverb_wet=0.36,
            reverb_feedback=0.79,
            target_rms=0.19,
        ),
        # ---- 8 Short Duotone Secondary-Color Harmonic Accents (~0.42 s) ----
        "card_accent_coquelicot": render_melody(
            [(0.00, "G5", 0.16, 0.82, "bell"), (0.075, "C6", 0.22, 0.92, "bell")],
            total_s=0.42, delay_taps=accent_delay, reverb_wet=0.32, reverb_feedback=0.72, target_rms=0.18,
        ),
        "card_accent_mandarine": render_melody(
            [(0.00, "A5", 0.16, 0.84, "rhodes"), (0.075, "D6", 0.22, 0.92, "celesta")],
            total_s=0.42, delay_taps=accent_delay, reverb_wet=0.32, reverb_feedback=0.72, target_rms=0.18,
        ),
        "card_accent_tournesol": render_melody(
            [(0.00, "B5", 0.16, 0.84, "celesta"), (0.075, "E6", 0.22, 0.94, "bell")],
            total_s=0.42, delay_taps=accent_delay, reverb_wet=0.33, reverb_feedback=0.73, target_rms=0.18,
        ),
        "card_accent_prairie": render_melody(
            [(0.00, "D5", 0.18, 0.86, "rhodes"), (0.080, "G5", 0.22, 0.90, "celesta")],
            total_s=0.42, delay_taps=accent_delay, reverb_wet=0.32, reverb_feedback=0.72, target_rms=0.18,
        ),
        "card_accent_lagon": render_melody(
            [(0.00, "D6", 0.16, 0.88, "bell"), (0.080, "B5", 0.22, 0.84, "celesta")],
            total_s=0.42, delay_taps=accent_delay, reverb_wet=0.34, reverb_feedback=0.74, target_rms=0.18,
        ),
        "card_accent_ciel": render_melody(
            [(0.00, "C6", 0.18, 0.86, "celesta"), (0.080, "E6", 0.22, 0.92, "bell")],
            total_s=0.42, delay_taps=accent_delay, reverb_wet=0.34, reverb_feedback=0.75, target_rms=0.18,
        ),
        "card_accent_framboise": render_melody(
            [(0.00, "B5", 0.15, 0.86, "bell"), (0.070, "E6", 0.23, 0.94, "celesta")],
            total_s=0.42, delay_taps=accent_delay, reverb_wet=0.33, reverb_feedback=0.74, target_rms=0.18,
        ),
        "card_accent_neige": render_melody(
            [(0.00, "B5", 0.18, 0.84, "bell"), (0.085, "C6", 0.22, 0.90, "celesta")],
            total_s=0.42, delay_taps=accent_delay, reverb_wet=0.34, reverb_feedback=0.75, target_rms=0.18,
        ),
    }


# ---------------------------------------------------------------------------
# French Voice Prompts (Edge Neural TTS + mood-matched soft DS earcon)
# ---------------------------------------------------------------------------

VOICE_PROMPTS: list[tuple[str, str, list[tuple[float, str, float, float, str]], float]] = [
    (
        "prompt_pose_une_carte",
        "Pose d'abord une carte pour envoyer un message.",
        [
            (0.00, "E5", 0.22, 0.80, "rhodes"),
            (0.10, "G5", 0.24, 0.85, "celesta"),
        ],
        0.34,
    ),
    (
        "prompt_carte_inconnue",
        "Cette carte n'est pas encore associée.",
        [
            (0.00, "D5", 0.22, 0.78, "bell"),
            (0.11, "F5", 0.25, 0.75, "rhodes"),
        ],
        0.35,
    ),
    (
        "prompt_pas_de_message",
        "Tu n'as pas encore de message ici.",
        [
            (0.00, "G5", 0.22, 0.78, "rhodes"),
            (0.11, "E5", 0.25, 0.72, "rhodes"),
        ],
        0.35,
    ),
    (
        "prompt_pas_de_nouveau_message",
        "Pas de nouveau message. Pose une carte pour réécouter.",
        [
            (0.00, "G5", 0.22, 0.76, "rhodes"),
            (0.10, "E5", 0.22, 0.74, "rhodes"),
            (0.20, "D5", 0.26, 0.70, "celesta"),
        ],
        0.40,
    ),
    (
        "prompt_attends_reponse",
        "Attends la réponse avant d'envoyer un autre message.",
        [
            (0.00, "F5", 0.24, 0.78, "rhodes"),
            (0.12, "C5", 0.26, 0.72, "rhodes"),
        ],
        0.36,
    ),
    (
        "prompt_micro_absent",
        "Le micro n'est pas branché.",
        [
            (0.00, "E4", 0.16, 0.88, "alert"),
            (0.11, "E4", 0.18, 0.82, "alert"),
        ],
        0.32,
    ),
    (
        "prompt_mode_reglage",
        "Mode réglage activé.",
        [
            (0.00, "A4", 0.19, 0.78, "bell"),
            (0.085, "C5", 0.19, 0.82, "celesta"),
            (0.170, "E5", 0.24, 0.86, "celesta"),
        ],
        0.38,
    ),
    (
        "prompt_pose_carte_associer",
        "Pose la carte sur la boîte pour l'associer.",
        [
            (0.00, "D5", 0.20, 0.80, "rhodes"),
            (0.095, "A5", 0.24, 0.86, "celesta"),
        ],
        0.34,
    ),
    (
        "prompt_carte_associee",
        "Carte associée !",
        [
            (0.00, "C5", 0.20, 0.82, "bell"),
            (0.08, "E5", 0.20, 0.86, "celesta"),
            (0.16, "C6", 0.26, 0.94, "celesta"),
        ],
        0.38,
    ),
    (
        "prompt_connectee",
        "Boîte connectée !",
        [
            (0.00, "E5", 0.20, 0.84, "bell"),
            (0.08, "G5", 0.20, 0.88, "celesta"),
            (0.16, "C6", 0.28, 0.95, "celesta"),
        ],
        0.38,
    ),
    (
        "prompt_mode_reinitialisation",
        "Mode réinitialisation.",
        [
            (0.00, "G3", 0.24, 0.90, "alert"),
            (0.13, "D4", 0.26, 0.85, "alert"),
        ],
        0.38,
    ),
]


def trim_silence(x: np.ndarray, threshold: float = 0.008, margin_ms: float = 20.0) -> np.ndarray:
    if x.size == 0:
        return x
    above = np.where(np.abs(x) >= threshold)[0]
    if above.size == 0:
        return x
    margin = int(SAMPLE_RATE_HZ * margin_ms / 1000.0)
    start = max(0, int(above[0]) - margin)
    end = min(x.shape[0], int(above[-1]) + margin + 1)
    return x[start:end]


async def _synthesize_edge_tts_mp3(text: str, out_mp3: Path) -> None:
    import edge_tts

    communicate = edge_tts.Communicate(text=text, voice=EDGE_VOICE, rate=EDGE_RATE)
    await communicate.save(str(out_mp3))


def _decode_mp3_to_pcm_f64(mp3_path: Path) -> np.ndarray:
    cmd = [
        "ffmpeg",
        "-y",
        "-v", "error",
        "-i", str(mp3_path),
        "-ac", "1",
        "-ar", str(SAMPLE_RATE_HZ),
        "-f", "s16le",
        "-",
    ]
    res = subprocess.run(cmd, check=True, capture_output=True)
    return np.frombuffer(res.stdout, dtype="<i2").astype(np.float64) / 32768.0


def build_voice_prompt(text: str, earcon_events: Sequence[tuple[float, str, float, float, str]], earcon_len_s: float) -> np.ndarray:
    with tempfile.TemporaryDirectory() as tmp:
        mp3_path = Path(tmp) / "tts.mp3"
        asyncio.run(_synthesize_edge_tts_mp3(text, mp3_path))
        voice = _decode_mp3_to_pcm_f64(mp3_path)

    voice = trim_silence(voice, threshold=0.008, margin_ms=22.0)
    voice = apply_voice_clarity_eq(voice, target_rms=0.22)
    voice = apply_cosine_fades(voice, fade_in_ms=10.0, fade_out_ms=24.0)

    earcon = render_melody(
        earcon_events,
        total_s=earcon_len_s + 0.12,
        delay_taps=((0.110, 0.28), (0.220, 0.14)),
        reverb_wet=0.31,
        reverb_feedback=0.72,
        attack_ms=5.0,
        target_rms=0.18,
        fade_out_ms=34.0,
    )
    pause = np.zeros(int(SAMPLE_RATE_HZ * 0.110), dtype=np.float64)
    combined = np.concatenate([earcon, pause, voice])
    return np.clip(combined, -0.99, 0.99)


# ---------------------------------------------------------------------------
# WAV & CCAD (IMA-ADPCM 16 kHz) I/O — exact match with core/src/audio.rs
# ---------------------------------------------------------------------------

def float_to_i16(x: np.ndarray) -> np.ndarray:
    return np.clip(np.round(x * 32767.0), -32768, 32767).astype("<i2")


def write_wav_mono_24k(path: Path, samples_i16: np.ndarray) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    with wave.open(str(path), "wb") as wf:
        wf.setnchannels(1)
        wf.setsampwidth(2)
        wf.setframerate(SAMPLE_RATE_HZ)
        wf.writeframes(samples_i16.astype("<i2").tobytes())


def read_wav_mono_24k(path: Path) -> np.ndarray:
    with wave.open(str(path), "rb") as wf:
        channels = wf.getnchannels()
        width = wf.getsampwidth()
        sr = wf.getframerate()
        raw = wf.readframes(wf.getnframes())
    if width != 2:
        raise ValueError(f"{path}: expected 16-bit PCM WAV, got {width * 8}-bit")
    data = np.frombuffer(raw, dtype="<i2").astype(np.float64)
    if channels > 1:
        data = data.reshape(-1, channels).mean(axis=1)
    if sr != SAMPLE_RATE_HZ:
        out_len = max(1, int(round(data.shape[0] * SAMPLE_RATE_HZ / sr)))
        x_old = np.linspace(0.0, 1.0, num=data.shape[0], endpoint=False)
        x_new = np.linspace(0.0, 1.0, num=out_len, endpoint=False)
        data = np.interp(x_new, x_old, data)
    return np.clip(np.round(data), -32768, 32767).astype("<i2")


def resample_linear_i16(samples: np.ndarray, from_hz: int, to_hz: int) -> np.ndarray:
    if samples.size == 0 or from_hz == to_hz:
        return samples.astype("<i2", copy=True)
    out_len = max(1, (int(samples.size) * to_hz) // from_hz)
    ratio = float(from_hz) / float(to_hz)
    last_idx = int(samples.size) - 1
    out = np.empty(out_len, dtype="<i2")
    for i in range(out_len):
        pos = i * ratio
        idx = min(int(math.floor(pos)), last_idx)
        nxt = min(idx + 1, last_idx)
        frac = pos - idx
        interp = float(samples[idx]) * (1.0 - frac) + float(samples[nxt]) * frac
        out[i] = int(max(-32768, min(32767, round(interp))))
    return out


def encode_ccad_bytes(samples_24k_i16: np.ndarray) -> bytes:
    """Encodes mono 24 kHz i16 PCM into the exact Rust CCAD 16 kHz IMA-ADPCM format."""
    down = resample_linear_i16(samples_24k_i16, SAMPLE_RATE_HZ, ADPCM_SAMPLE_RATE_HZ)
    count = int(down.size)
    initial_pred = int(down[0]) if count > 0 else 0
    header = struct.pack("<4sIIhBB", b"CCAD", ADPCM_SAMPLE_RATE_HZ, count, initial_pred, 0, 0)

    predictor = initial_pred
    index = 0
    packed = bytearray()
    low_nibble: int | None = None

    for s in down[1:]:
        step = IMA_STEP_TABLE[index]
        diff = int(s) - predictor
        nibble = 0
        if diff < 0:
            nibble = 8
            diff = -diff
        if diff >= step:
            nibble |= 4
            diff -= step
        if diff >= (step >> 1):
            nibble |= 2
            diff -= step >> 1
        if diff >= (step >> 2):
            nibble |= 1

        # Exact decoder feedback step
        dec_diff = step >> 3
        if nibble & 1:
            dec_diff += step >> 2
        if nibble & 2:
            dec_diff += step >> 1
        if nibble & 4:
            dec_diff += step
        if nibble & 8:
            predictor -= dec_diff
        else:
            predictor += dec_diff
        predictor = max(-32768, min(32767, predictor))
        index = max(0, min(88, index + IMA_INDEX_TABLE[nibble & 0x0F]))

        if low_nibble is None:
            low_nibble = nibble
        else:
            packed.append((low_nibble & 0x0F) | ((nibble & 0x0F) << 4))
            low_nibble = None

    if low_nibble is not None:
        packed.append(low_nibble & 0x0F)

    return header + bytes(packed)


def encode_all_wavs(names: Iterable[str] | None = None) -> None:
    CCAD_DIR.mkdir(parents=True, exist_ok=True)
    wav_paths = (
        [SRC_DIR / f"{name}.wav" for name in names]
        if names is not None
        else sorted(SRC_DIR.glob("*.wav"))
    )
    if not wav_paths:
        raise SystemExit(f"No WAV files found in {SRC_DIR}")

    total_wav = 0
    total_ccad = 0
    for wav_path in wav_paths:
        pcm = read_wav_mono_24k(wav_path)
        ccad = encode_ccad_bytes(pcm)
        out_path = CCAD_DIR / f"{wav_path.stem}.ccad"
        out_path.write_bytes(ccad)
        dur_ms = int(round(pcm.size * 1000.0 / SAMPLE_RATE_HZ))
        total_wav += wav_path.stat().st_size
        total_ccad += len(ccad)
        print(f"  {wav_path.stem:30s} {dur_ms:4d} ms  wav={wav_path.stat().st_size:7d} B  ccad={len(ccad):6d} B")
    print(f"TOTAL: wav={total_wav / 1024:.1f} KiB, ccad={total_ccad / 1024:.1f} KiB ({len(wav_paths)} assets)")


def main() -> None:
    parser = argparse.ArgumentParser(description="Generate Coucou Box DS jingles and FR voice prompts.")
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--all", action="store_true", help="Generate all WAVs (DS jingles + Edge TTS) and encode CCAD.")
    group.add_argument("--jingles-only", action="store_true", help="Regenerate pure melodic jingles & card signatures only, keeping existing voice WAVs, then encode all CCAD.")
    group.add_argument("--encode-only", action="store_true", help="Re-encode existing WAVs in src/ to CCAD.")
    args = parser.parse_args()

    if args.encode_only:
        print(f"Encoding existing WAVs from {SRC_DIR} -> {CCAD_DIR}...")
        encode_all_wavs()
        return

    SRC_DIR.mkdir(parents=True, exist_ok=True)
    print("1/3 Synthesizing Nintendo DS melodic jingles & 8+8 color card signatures (24 kHz + delay + reverb)...")
    jingles = build_pure_jingles()
    for name, audio in jingles.items():
        wav_path = SRC_DIR / f"{name}.wav"
        write_wav_mono_24k(wav_path, float_to_i16(audio))
        print(f"  [jingle] {wav_path.name} ({audio.size * 1000 // SAMPLE_RATE_HZ} ms)")

    if args.jingles_only:
        print("2/3 Keeping existing French voice prompt WAVs and encoding all CCAD assets...")
        encode_all_wavs()
        return

    print(f"2/3 Synthesizing French voice prompts ({EDGE_VOICE}, rate={EDGE_RATE})...")
    for name, text, earcon_events, earcon_len in VOICE_PROMPTS:
        audio = build_voice_prompt(text, earcon_events, earcon_len)
        wav_path = SRC_DIR / f"{name}.wav"
        write_wav_mono_24k(wav_path, float_to_i16(audio))
        print(f"  [voice]  {wav_path.name} ({audio.size * 1000 // SAMPLE_RATE_HZ} ms) — \"{text}\"")

    print("3/3 Encoding CCAD (16 kHz IMA-ADPCM) embedded sound pack...")
    names = list(jingles.keys()) + [name for name, _, _, _ in VOICE_PROMPTS]
    encode_all_wavs(names)


if __name__ == "__main__":
    main()
