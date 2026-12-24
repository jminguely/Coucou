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

/// Maximum raw capture buffer (60 s @ 24 kHz mono S16_LE = 2.88 MB).
pub const MAX_CAPTURE_BYTES: usize = 60 * 24_000 * 2;

/// Parses `arecord -l` output and returns the best ALSA capture device string
/// (e.g. `plughw:CARD=Device,DEV=0`), skipping non-mic devices like `Loopback` or HDMI.
pub fn parse_arecord_capture_device(output: &str) -> Option<String> {
    let mut fallback: Option<String> = None;
    for line in output.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with("card ") {
            continue;
        }
        // Format: `card 2: Device [USB PnP Sound Device], device 0: USB Audio [USB Audio]`
        let Some((_, rest)) = trimmed.split_once(": ") else {
            continue;
        };
        let Some((card_part, dev_part)) = rest.split_once(", device ") else {
            continue;
        };
        let card_id = card_part
            .split_whitespace()
            .next()
            .unwrap_or("")
            .trim();
        let dev_num = dev_part
            .split(':')
            .next()
            .unwrap_or("0")
            .trim();
        if card_id.is_empty() || !dev_num.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        if lower.contains("loopback") || lower.contains("hdmi") {
            continue;
        }
        let device = format!("plughw:CARD={card_id},DEV={dev_num}");
        if lower.contains("usb") || lower.contains("mic") || lower.contains("audio") {
            return Some(device);
        }
        if fallback.is_none() {
            fallback = Some(device);
        }
    }
    fallback
}

/// Probes `arecord -l` on Linux to dynamically locate the plugged-in USB microphone
/// (e.g. Sertronics Mini M305), independent of ALSA card numbering.
#[cfg(target_os = "linux")]
pub fn detect_usb_capture_device() -> Option<String> {
    let out = Command::new("arecord").arg("-l").output().ok()?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    parse_arecord_capture_device(&stdout)
}

#[cfg(target_os = "linux")]
struct ActiveRecording {
    child: Child,
    reader: std::thread::JoinHandle<Vec<u8>>,
    device_name: String,
}

#[cfg(target_os = "linux")]
pub struct LinuxAlsaAudio {
    playback_device: String,
    capture_device: Option<String>,
    amp_sd_pin: Option<rppal::gpio::OutputPin>,
    active_record: Option<ActiveRecording>,
    active_playback: Option<Child>,
}

#[cfg(target_os = "linux")]
impl LinuxAlsaAudio {
    pub fn new(playback_device: impl Into<String>, capture_device: impl Into<String>) -> Self {
        let cap = capture_device.into();
        let capture_device = if cap.trim().is_empty() {
            detect_usb_capture_device()
        } else {
            Some(cap)
        };
        Self::with_capture(playback_device, capture_device)
    }

    pub fn auto_capture(playback_device: impl Into<String>) -> Self {
        let detected = detect_usb_capture_device();
        match &detected {
            Some(dev) => println!("coucou-audio: USB microphone detected on ALSA '{dev}'"),
            None => println!("coucou-audio: no USB microphone detected at boot (will auto-probe on press)"),
        }
        Self::with_capture(playback_device, detected)
    }

    fn with_capture(playback_device: impl Into<String>, capture_device: Option<String>) -> Self {
        let amp_sd_pin = rppal::gpio::Gpio::new()
            .ok()
            .and_then(|g| g.get(super::gpio_buttons::GPIO_AMP_SHUTDOWN).ok())
            .map(|p| p.into_output_low());
        Self {
            playback_device: playback_device.into(),
            capture_device,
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
        // Re-probe USB mic dynamically if not found at boot (supports hotplugging M305!)
        if self.capture_device.is_none() {
            self.capture_device = detect_usb_capture_device();
            if let Some(dev) = &self.capture_device {
                println!("  [MIC] Hotplugged USB microphone detected: {dev}");
            }
        }
        let Some(dev) = self.capture_device.clone() else {
            self.active_record = None;
            return;
        };

        if let Ok(mut child) = Command::new("arecord")
            .args([
                "-q",
                "-D",
                &dev,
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
            && let Some(mut stdout) = child.stdout.take()
        {
            // Continuously drain stdout on a background thread so the 64 KiB Linux pipe
            // NEVER fills up and blocks `arecord` on recordings longer than ~1.3 s!
            let reader = std::thread::spawn(move || {
                let mut raw = Vec::with_capacity(48_000 * 4);
                let mut buf = [0u8; 4096];
                while let Ok(n) = stdout.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    let remaining = MAX_CAPTURE_BYTES.saturating_sub(raw.len());
                    if remaining == 0 {
                        break;
                    }
                    raw.extend_from_slice(&buf[..n.min(remaining)]);
                }
                raw
            });
            self.active_record = Some(ActiveRecording {
                child,
                reader,
                device_name: dev,
            });
        } else {
            // Mic might have been unplugged — clear cached name so next press re-probes.
            self.capture_device = None;
            self.active_record = None;
        }
    }

    fn stop_recording(&mut self) -> Vec<i16> {
        let Some(mut rec) = self.active_record.take() else {
            println!("  [MIC] No USB microphone connected — using fallback chime");
            return synthesize_fallback_voice_pcm();
        };
        let _ = rec.child.kill();
        let _ = rec.child.wait();
        let raw = rec.reader.join().unwrap_or_default();
        let (chunks, _) = raw.as_chunks::<2>();
        let pcm: Vec<i16> = chunks.iter().map(|p| i16::from_le_bytes(*p)).collect();
        if pcm.len() < 1200 {
            println!(
                "  [MIC] Capture from '{}' returned only {} samples — re-probing next time",
                rec.device_name,
                pcm.len()
            );
            self.capture_device = None;
            synthesize_fallback_voice_pcm()
        } else {
            let secs = pcm.len() as f32 / SAMPLE_RATE_HZ as f32;
            println!(
                "  [MIC] Captured {} samples ({secs:.1} s) from '{}'",
                pcm.len(),
                rec.device_name
            );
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

    #[test]
    fn arecord_parser_finds_usb_microphone_independent_of_card_index() {
        let sample = "\
**** List of CAPTURE Hardware Devices ****
card 2: Device [USB PnP Sound Device], device 0: USB Audio [USB Audio]
  Subdevices: 1/1
  Subdevice #0: subdevice #0
";
        assert_eq!(
            parse_arecord_capture_device(sample),
            Some("plughw:CARD=Device,DEV=0".into())
        );
        assert_eq!(parse_arecord_capture_device("**** List of CAPTURE Hardware Devices ****\n"), None);
    }
}
