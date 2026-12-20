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

/// Scales mono `i16` PCM samples cleanly by `volume_pct` (`0..=100`).
pub fn scale_pcm_volume(pcm: &[i16], volume_pct: u8) -> Vec<i16> {
    let pct = i32::from(volume_pct.min(100));
    pcm.iter()
        .map(|&s| ((i32::from(s) * pct) / 100) as i16)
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
            return Vec::new();
        };
        let _ = child.kill();
        let mut raw = Vec::new();
        if let Some(mut stdout) = child.stdout.take() {
            let _ = stdout.read_to_end(&mut raw);
        }
        let _ = child.wait();
        let (chunks, _) = raw.as_chunks::<2>();
        chunks.iter().map(|p| i16::from_le_bytes(*p)).collect()
    }

    fn play_prompt(&mut self, _prompt: SystemPrompt, _volume_pct: u8) {
        // Pre-recorded French Opus prompts bundled in `/data/assets/prompts/` (V1 asset pass).
    }

    fn play_spoken_name(&mut self, _peer_node_id: &[u8; 32], _volume_pct: u8) {
        // Parent-recorded spoken name loaded from `/data/blobs/labels/<peer>.opus`.
    }

    fn play_voice_pcm(&mut self, pcm: &[i16], volume_pct: u8) {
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
                let _ = stdin.write_all(&bytes);
            }
            self.active_playback = Some(child);
        }
    }

    fn stop_playback(&mut self) {
        if let Some(mut child) = self.active_playback.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_scaler_caps_at_100_percent() {
        let pcm = vec![10_000i16, -20_000];
        assert_eq!(scale_pcm_volume(&pcm, 50), vec![5_000, -10_000]);
        assert_eq!(scale_pcm_volume(&pcm, 200), vec![10_000, -20_000]);
    }
}
