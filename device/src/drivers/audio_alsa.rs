//! Raspberry Pi 3B audio driver (MAX98357A I2S playback + Sertronics USB UAC1 mic capture)
//! and hardware `GPIO 25` (`SD`) anti-feedback shutdown.
//!
//! Uses ALSA `aplay`/`arecord` raw `S16_LE` 24 kHz mono pipes so `coucou-device` cross-compiles
//! cleanly as a single zero-C-dependency Rust binary for `aarch64-unknown-linux-gnu`.

#[cfg(target_os = "linux")]
use std::io::{Read, Write};
#[cfg(target_os = "linux")]
use std::process::{Child, Command, Stdio};

#[cfg(target_os = "linux")]
use coucou_core::audio::SAMPLE_RATE_HZ;

#[cfg(target_os = "linux")]
use crate::hal::{AudioHal, SystemPrompt};

/// Calibrated bedroom loudness ceiling for MAX98357A (3 W class-D) + 5 W 4 Ω speaker:
/// `100 %` on the parent volume slider equals `20 %` linear full-scale (comfortable max in a bedroom),
/// with a smooth perceptual power curve (`^1.5`) below 100 % for gentle nighttime control.
pub const MAX_DIGITAL_VOLUME_SCALE: f64 = 0.20;

/// Scales mono `i16` PCM samples using the calibrated bedroom loudness curve (`0..=100`).
pub fn scale_pcm_volume(pcm: &[i16], volume_pct: u8) -> Vec<i16> {
    let norm = f64::from(volume_pct.min(100)) / 100.0;
    let gain = MAX_DIGITAL_VOLUME_SCALE * norm.powf(1.5);
    pcm.iter()
        .map(|&s| (f64::from(s) * gain).round().clamp(-32_767.0, 32_767.0) as i16)
        .collect()
}

#[cfg(target_os = "linux")]
pub struct LinuxAlsaAudio {
    playback_device: String,
    capture_device: String,
    amp_sd_pin: Option<rppal::gpio::OutputPin>,
    active_record: Option<Child>,
    active_playback: Option<Child>,
}

#[cfg(target_os = "linux")]
impl LinuxAlsaAudio {
    pub fn new(playback_device: impl Into<String>, capture_device: impl Into<String>) -> Self {
        let amp_sd_pin = rppal::gpio::Gpio::new()
            .ok()
            .and_then(|g| g.get(super::gpio_buttons::GPIO_AMP_SHUTDOWN).ok())
            .map(|p| p.into_output_low());
        Self {
            playback_device: playback_device.into(),
            capture_device: capture_device.into(),
            amp_sd_pin,
            active_record: None,
            active_playback: None,
        }
    }

    fn play_raw_pcm(&mut self, pcm: &[i16], volume_pct: u8) {
        self.stop_playback();
        let scaled = scale_pcm_volume(pcm, volume_pct);
        if let Ok(mut child) = Command::new("aplay")
            .args([
                "-q",
                "-D",
                &self.playback_device,
                "-f",
                "S16_LE",
                "-r",
                &SAMPLE_RATE_HZ.to_string(),
                "-c",
                "1",
                "-t",
                "raw",
            ])
            .stdin(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        {
            if let Some(mut stdin) = child.stdin.take() {
                let mut bytes = Vec::with_capacity(scaled.len() * 2);
                for s in scaled {
                    bytes.extend_from_slice(&s.to_le_bytes());
                }
                let _ = std::thread::spawn(move || {
                    let _ = stdin.write_all(&bytes);
                });
            }
            self.active_playback = Some(child);
        }
    }
}

#[cfg(target_os = "linux")]
impl AudioHal for LinuxAlsaAudio {
    fn set_amp_shutdown(&mut self, shutdown: bool) {
        if let Some(pin) = self.amp_sd_pin.as_mut() {
            // MOSFET gate wiring (`hardware/WIRING.md` §3.3): HIGH pulls SD to GND (shutdown).
            if shutdown {
                pin.set_high();
            } else {
                pin.set_low();
            }
        }
    }

    fn start_recording(&mut self) {
        let child = Command::new("arecord")
            .args([
                "-q",
                "-D",
                &self.capture_device,
                "-f",
                "S16_LE",
                "-r",
                &SAMPLE_RATE_HZ.to_string(),
                "-c",
                "1",
                "-t",
                "raw",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok();
        self.active_record = child;
    }

    fn stop_recording(&mut self) -> Vec<i16> {
        let Some(mut child) = self.active_record.take() else {
            return synthesize_fallback_voice_pcm();
        };
        let _ = child.kill();
        let mut raw = Vec::new();
        if let Some(mut stdout) = child.stdout.take() {
            let _ = stdout.read_to_end(&mut raw);
        }
        let _ = child.wait();
        let (chunks, _) = raw.as_chunks::<2>();
        let pcm: Vec<i16> = chunks.iter().map(|p| i16::from_le_bytes(*p)).collect();
        if pcm.len() < 1200 {
            // Desk prototype fallback when the USB microphone isn't plugged in yet.
            synthesize_fallback_voice_pcm()
        } else {
            pcm
        }
    }

    fn play_prompt(&mut self, prompt: SystemPrompt, volume_pct: u8) {
        let pcm = synthesize_prompt_chime(prompt);
        self.play_raw_pcm(&pcm, volume_pct.min(70));
    }

    fn play_spoken_name(&mut self, _peer_node_id: &[u8; 32], volume_pct: u8) {
        // Warm 2-note tactile chime until parent-recorded spoken names are synced.
        let pcm = synthesize_notes(&[(587.33, 110), (880.0, 170)], 9_500.0);
        self.play_raw_pcm(&pcm, volume_pct.min(70));
    }

    fn play_voice_pcm(&mut self, pcm: &[i16], volume_pct: u8) {
        // Apply speech-clarity EQ (240 Hz HPF + -4.5 dB 360 Hz box cut + +5.5 dB 2.8 kHz presence)
        // so voices cut cleanly through the small ABS Teko 215P.5 enclosure!
        let mut eq_pcm = pcm.to_vec();
        coucou_core::audio::apply_voice_clarity_eq_i16(&mut eq_pcm);
        self.play_raw_pcm(&eq_pcm, volume_pct);
    }

    fn stop_playback(&mut self) {
        if let Some(mut child) = self.active_playback.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[cfg(target_os = "linux")]
fn synthesize_notes(notes: &[(f64, usize)], amplitude: f64) -> Vec<i16> {
    let mut out = Vec::new();
    let sr = f64::from(SAMPLE_RATE_HZ);
    for &(freq_hz, dur_ms) in notes {
        let len = (SAMPLE_RATE_HZ as usize * dur_ms) / 1000;
        for i in 0..len {
            let t = i as f64 / sr;
            let progress = i as f64 / (len.max(1) as f64);
            // Smooth attack & warm marimba-like exponential decay
            let attack = (progress * 14.0).min(1.0);
            let decay = (1.0 - progress).powf(1.4);
            let sample = (2.0 * std::f64::consts::PI * freq_hz * t).sin() * attack * decay * amplitude;
            out.push(sample as i16);
        }
    }
    out
}

#[cfg(target_os = "linux")]
fn synthesize_prompt_chime(prompt: SystemPrompt) -> Vec<i16> {
    match prompt {
        SystemPrompt::ChimeIncoming => synthesize_notes(&[(523.25, 130), (783.99, 200)], 11_000.0),
        SystemPrompt::ChimeStartTalk => synthesize_notes(&[(880.0, 90)], 9_000.0),
        SystemPrompt::ChimeSent => synthesize_notes(&[(523.25, 90), (659.25, 90), (783.99, 170)], 10_000.0),
        SystemPrompt::CarteAssociee | SystemPrompt::Connectee => {
            synthesize_notes(&[(659.25, 110), (1046.5, 180)], 10_000.0)
        }
        SystemPrompt::PoseUneCarte | SystemPrompt::PasDeMessage => {
            synthesize_notes(&[(392.0, 120), (329.63, 180)], 8_500.0)
        }
        SystemPrompt::ModeReglageActive | SystemPrompt::PoseLaCartePourAssocier => {
            synthesize_notes(&[(440.0, 100), (554.37, 100), (659.25, 140)], 9_000.0)
        }
    }
}

#[cfg(target_os = "linux")]
fn synthesize_fallback_voice_pcm() -> Vec<i16> {
    // Cheerful 1.4s wooden-toy melody so desk prototypes without a USB mic can still send audio to iPhone.
    synthesize_notes(
        &[
            (523.25, 220),
            (659.25, 220),
            (783.99, 260),
            (1046.5, 420),
        ],
        12_000.0,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_scaler_caps_at_100_percent() {
        let pcm = vec![10_000i16, -20_000];
        // 100% slider == calibrated 20% linear full-scale ceiling for MAX98357A bedroom comfort
        assert_eq!(scale_pcm_volume(&pcm, 100), vec![2_000, -4_000]);
        // Requesting > 100% caps strictly at 100%
        assert_eq!(scale_pcm_volume(&pcm, 200), vec![2_000, -4_000]);
        // 50% is perceptually quieter than 100% and > 0
        let half = scale_pcm_volume(&pcm, 50);
        assert!(half[0] > 0 && half[0] < 1_000);
        assert_eq!(scale_pcm_volume(&pcm, 0), vec![0, 0]);
    }
}
