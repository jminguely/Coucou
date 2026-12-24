//! Raspberry Pi 3B audio driver (MAX98357A I2S zero-pop persistent playback +
//! Sertronics M305 USB UAC1 mic capture) and hardware `GPIO 25` (`SD`) anti-feedback shutdown.
//!
//! Hardware craft highlights:
//! - **Zero-Pop MAX98357A Playback**: keeps ONE persistent `aplay` stream alive feeding digital
//!   silence (`0x0000`) between sounds so I2S `BCLK`/`LRCLK` never toggles on/off (which causes
//!   the infamous MAX98357A Class-D start/stop "CLAC" pop!), combined with smooth 12 ms cosine
//!   fade-in / 15 ms fade-out envelopes on every clip and graceful 10 ms fade-out on interruption.
//! - **Kernel-Direct USB Mic Detection**: parses `/proc/asound/pcm` directly (numeric `plughw:C,D`,
//!   100 % immune to locale and USB card naming quirks), with `LC_ALL=C arecord -l` fallback,
//!   automatic `amixer` capture unmute/gain boost, 40 ms ALSA periods, continuous stdout draining
//!   (no 64 KiB pipe deadlock!), and live `mic_status` diagnostics surfaced in iPhone Box Settings.

#[cfg(target_os = "linux")]
use std::io::{Read, Write};
#[cfg(target_os = "linux")]
use std::process::{Child, Command, Stdio};
#[cfg(target_os = "linux")]
use std::sync::{Arc, Mutex};

#[cfg(target_os = "linux")]
use coucou_core::audio::SAMPLE_RATE_HZ;

#[cfg(target_os = "linux")]
use crate::hal::{AudioHal, SystemPrompt};

/// Calibrated bedroom loudness ceiling for MAX98357A (3 W class-D) + 5 W 4 Ω speaker:
/// `100 %` on the parent volume slider equals `20 %` linear full-scale (comfortable max in a bedroom),
/// with a smooth perceptual power curve (`^1.5`) below 100 % for gentle nighttime control.
pub const MAX_DIGITAL_VOLUME_SCALE: f64 = 0.20;

/// Maximum raw capture buffer (60 s @ 24 kHz mono S16_LE = 2.88 MB).
pub const MAX_CAPTURE_BYTES: usize = 60 * 24_000 * 2;

/// Scales mono `i16` PCM samples using the calibrated bedroom loudness curve (`0..=100`).
pub fn scale_pcm_volume(pcm: &[i16], volume_pct: u8) -> Vec<i16> {
    let norm = f64::from(volume_pct.min(100)) / 100.0;
    let gain = MAX_DIGITAL_VOLUME_SCALE * norm.powf(1.5);
    pcm.iter()
        .map(|&s| (f64::from(s) * gain).round().clamp(-32_767.0, 32_767.0) as i16)
        .collect()
}

/// Applies smooth raised-cosine anti-pop fade-in and fade-out ramps to a PCM slice in-place.
pub fn apply_antipop_fades(pcm: &mut [i16], fade_in_samples: usize, fade_out_samples: usize) {
    let len = pcm.len();
    if len == 0 {
        return;
    }
    let fin = fade_in_samples.min(len / 2);
    for (i, sample) in pcm.iter_mut().take(fin).enumerate() {
        let ratio = (i as f64) / (fin.max(1) as f64);
        let gain = 0.5 * (1.0 - (std::f64::consts::PI * ratio).cos());
        *sample = (f64::from(*sample) * gain).round() as i16;
    }
    let fout = fade_out_samples.min(len / 2);
    for i in 0..fout {
        let idx = len - 1 - i;
        let ratio = (i as f64) / (fout.max(1) as f64);
        let gain = 0.5 * (1.0 - (std::f64::consts::PI * ratio).cos());
        pcm[idx] = (f64::from(pcm[idx]) * gain).round() as i16;
    }
}

/// Detected ALSA USB capture target (`plughw:<card>,<dev>` + human label).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedCaptureDevice {
    pub card_num: u32,
    pub dev_num: u32,
    pub alsa_dev: String,
    pub label: String,
}

/// Parses Linux kernel `/proc/asound/pcm` to locate the first real capture device (numeric `plughw:C,D`),
/// completely immune to system locale and spaces in USB card names.
pub fn parse_proc_asound_pcm(content: &str) -> Option<DetectedCaptureDevice> {
    let mut fallback: Option<DetectedCaptureDevice> = None;
    for line in content.lines() {
        let trimmed = line.trim();
        let lower = trimmed.to_ascii_lowercase();
        if !lower.contains("capture") || lower.contains("loopback") || lower.contains("hdmi") {
            continue;
        }
        // Format: `02-00: USB Audio : USB Audio : capture 1`
        let Some((id_part, rest)) = trimmed.split_once(':') else {
            continue;
        };
        let Some((card_s, dev_s)) = id_part.trim().split_once('-') else {
            continue;
        };
        let (Ok(card_num), Ok(dev_num)) = (card_s.parse::<u32>(), dev_s.parse::<u32>()) else {
            continue;
        };
        let label = rest
            .split(':')
            .next()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("USB Mic")
            .to_string();
        let found = DetectedCaptureDevice {
            card_num,
            dev_num,
            alsa_dev: format!("plughw:{card_num},{dev_num}"),
            label,
        };
        if lower.contains("usb") || lower.contains("mic") || lower.contains("audio") {
            return Some(found);
        }
        if fallback.is_none() {
            fallback = Some(found);
        }
    }
    fallback
}

/// Fallback parser for `LC_ALL=C arecord -l` output returning numeric `plughw:<card>,<dev>`.
pub fn parse_arecord_capture_device(output: &str) -> Option<DetectedCaptureDevice> {
    let mut fallback: Option<DetectedCaptureDevice> = None;
    for line in output.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with("card ") {
            continue;
        }
        // Format: `card 2: Device [USB PnP Sound Device], device 0: USB Audio [USB Audio]`
        let Some((card_prefix, rest)) = trimmed.split_once(':') else {
            continue;
        };
        let Ok(card_num) = card_prefix.trim_start_matches("card ").trim().parse::<u32>() else {
            continue;
        };
        let Some((name_part, dev_part)) = rest.split_once(", device ") else {
            continue;
        };
        let Ok(dev_num) = dev_part
            .split(':')
            .next()
            .unwrap_or("0")
            .trim()
            .parse::<u32>()
        else {
            continue;
        };
        let lower = trimmed.to_ascii_lowercase();
        if lower.contains("loopback") || lower.contains("hdmi") {
            continue;
        }
        let label = name_part.trim().to_string();
        let found = DetectedCaptureDevice {
            card_num,
            dev_num,
            alsa_dev: format!("plughw:{card_num},{dev_num}"),
            label,
        };
        if lower.contains("usb") || lower.contains("mic") || lower.contains("audio") {
            return Some(found);
        }
        if fallback.is_none() {
            fallback = Some(found);
        }
    }
    fallback
}

/// Detects the plugged-in USB microphone (e.g. Sertronics Mini M305) directly from `/proc/asound/pcm`,
/// falling back to `LC_ALL=C arecord -l`, and ensures its ALSA capture mixer isn't muted.
#[cfg(target_os = "linux")]
pub fn detect_usb_capture_device() -> Option<DetectedCaptureDevice> {
    let detected = std::fs::read_to_string("/proc/asound/pcm")
        .ok()
        .and_then(|s| parse_proc_asound_pcm(&s))
        .or_else(|| {
            let out = Command::new("arecord")
                .arg("-l")
                .env("LC_ALL", "C")
                .output()
                .ok()?;
            parse_arecord_capture_device(&String::from_utf8_lossy(&out.stdout))
        });

    if let Some(ref dev) = detected {
        unmute_usb_capture_card(dev.card_num);
    }
    detected
}

#[cfg(target_os = "linux")]
fn unmute_usb_capture_card(card_num: u32) {
    let card = card_num.to_string();
    for control in ["Mic", "Capture", "PCM"] {
        let _ = Command::new("amixer")
            .args(["-q", "-c", &card, "sset", control, "100%", "unmute", "cap"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let _ = Command::new("amixer")
        .args(["-q", "-c", &card, "sset", "Auto Gain Control", "on"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[cfg(target_os = "linux")]
enum PlaybackCmd {
    Play(Vec<i16>),
    FadeStop,
}

#[cfg(target_os = "linux")]
struct ActiveRecording {
    child: Child,
    stdout_reader: std::thread::JoinHandle<Vec<u8>>,
    stderr_reader: std::thread::JoinHandle<String>,
    device: DetectedCaptureDevice,
}

#[cfg(target_os = "linux")]
pub struct LinuxAlsaAudio {
    capture_device: Option<DetectedCaptureDevice>,
    amp_sd_pin: Option<rppal::gpio::OutputPin>,
    active_record: Option<ActiveRecording>,
    playback_tx: std::sync::mpsc::Sender<PlaybackCmd>,
    mic_status: Arc<Mutex<String>>,
}

#[cfg(target_os = "linux")]
impl LinuxAlsaAudio {
    pub fn auto_capture(playback_device: impl Into<String>) -> Self {
        Self::auto_capture_with_status(playback_device, Arc::new(Mutex::new(String::new())))
    }

    pub fn auto_capture_with_status(
        playback_device: impl Into<String>,
        mic_status: Arc<Mutex<String>>,
    ) -> Self {
        let playback_device = playback_device.into();
        let detected = detect_usb_capture_device();
        let status_msg = match &detected {
            Some(dev) => {
                println!(
                    "coucou-audio: USB microphone detected on {} ({})",
                    dev.alsa_dev, dev.label
                );
                format!("Actif ({} • {})", dev.alsa_dev, dev.label)
            }
            None => {
                println!(
                    "coucou-audio: no USB microphone detected at boot (will auto-probe on press)"
                );
                "Non détecté (branchez le micro USB)".into()
            }
        };
        if let Ok(mut s) = mic_status.lock() {
            *s = status_msg;
        }

        let amp_sd_pin = rppal::gpio::Gpio::new()
            .ok()
            .and_then(|g| g.get(super::gpio_buttons::GPIO_AMP_SHUTDOWN).ok())
            .map(|p| p.into_output_low());

        let (playback_tx, playback_rx) = std::sync::mpsc::channel::<PlaybackCmd>();
        std::thread::spawn(move || {
            run_persistent_aplay_loop(&playback_device, playback_rx);
        });

        Self {
            capture_device: detected,
            amp_sd_pin,
            active_record: None,
            playback_tx,
            mic_status,
        }
    }

    fn set_mic_status(&self, msg: String) {
        if let Ok(mut s) = self.mic_status.lock() {
            *s = msg;
        }
    }

    fn play_raw_pcm(&mut self, pcm: &[i16], volume_pct: u8) {
        let mut scaled = scale_pcm_volume(pcm, volume_pct);
        // 12 ms fade-in (288 samples) + 15 ms fade-out (360 samples) eliminates all edge clicks!
        apply_antipop_fades(&mut scaled, 288, 360);
        let _ = self.playback_tx.send(PlaybackCmd::Play(scaled));
    }
}

/// Persistent single-stream `aplay` feeder: streams 20 ms chunks continuously to MAX98357A
/// (digital silence when idle) so I2S `BCLK`/`LRCLK` stays continuously locked — ZERO pops!
#[cfg(target_os = "linux")]
fn run_persistent_aplay_loop(
    playback_device: &str,
    rx: std::sync::mpsc::Receiver<PlaybackCmd>,
) {
    const CHUNK_SAMPLES: usize = 480; // 20 ms at 24 kHz
    const FADE_STOP_SAMPLES: usize = 240; // 10 ms smooth ramp-down on interruption
    let silence_bytes = vec![0u8; CHUNK_SAMPLES * 2];

    let mut current: Vec<i16> = Vec::new();
    let mut cursor: usize = 0;
    let mut child: Option<(Child, std::process::ChildStdin)> = None;

    loop {
        // Drain any pending commands (latest command wins cleanly)
        while let Ok(cmd) = rx.try_recv() {
            match cmd {
                PlaybackCmd::Play(samples) => {
                    current = samples;
                    cursor = 0;
                }
                PlaybackCmd::FadeStop => {
                    if cursor < current.len() {
                        let remain = (current.len() - cursor).min(FADE_STOP_SAMPLES);
                        let mut tail = current[cursor..cursor + remain].to_vec();
                        apply_antipop_fades(&mut tail, 0, remain);
                        current = tail;
                        cursor = 0;
                    }
                }
            }
        }

        // Ensure persistent `aplay` stream is open (starts with 40 ms silent lead-in)
        if child.is_none() {
            if let Ok(mut proc_child) = Command::new("aplay")
                .args([
                    "-q",
                    "-D",
                    playback_device,
                    "-f",
                    "S16_LE",
                    "-r",
                    &SAMPLE_RATE_HZ.to_string(),
                    "-c",
                    "1",
                    "-t",
                    "raw",
                    "--buffer-time=80000",
                    "--period-time=20000",
                ])
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                && let Some(mut stdin) = proc_child.stdin.take()
            {
                let _ = stdin.write_all(&silence_bytes);
                let _ = stdin.write_all(&silence_bytes);
                child = Some((proc_child, stdin));
            } else {
                // Retry calmly if ALSA device isn't ready yet
                std::thread::sleep(std::time::Duration::from_millis(250));
                continue;
            }
        }

        let write_result = if let Some((_, ref mut stdin)) = child {
            if cursor < current.len() {
                let end = (cursor + CHUNK_SAMPLES).min(current.len());
                let mut bytes = Vec::with_capacity(CHUNK_SAMPLES * 2);
                for &s in &current[cursor..end] {
                    bytes.extend_from_slice(&s.to_le_bytes());
                }
                while bytes.len() < CHUNK_SAMPLES * 2 {
                    bytes.extend_from_slice(&[0u8, 0u8]);
                }
                cursor = end;
                if cursor >= current.len() {
                    current.clear();
                    cursor = 0;
                }
                stdin.write_all(&bytes)
            } else {
                stdin.write_all(&silence_bytes)
            }
        } else {
            Ok(())
        };

        if write_result.is_err() {
            if let Some((mut c, _)) = child.take() {
                let _ = c.kill();
                let _ = c.wait();
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }
}

#[cfg(target_os = "linux")]
impl AudioHal for LinuxAlsaAudio {
    fn set_amp_shutdown(&mut self, shutdown: bool) {
        if let Some(pin) = self.amp_sd_pin.as_mut() {
            if shutdown {
                pin.set_high();
            } else {
                pin.set_low();
            }
        }
    }

    fn start_recording(&mut self) {
        // Re-probe USB mic dynamically if not detected yet (supports hotplugging M305!)
        if self.capture_device.is_none() {
            self.capture_device = detect_usb_capture_device();
            if let Some(ref dev) = self.capture_device {
                println!(
                    "  [MIC] Hotplugged USB microphone detected: {} ({})",
                    dev.alsa_dev, dev.label
                );
                self.set_mic_status(format!("Actif ({} • {})", dev.alsa_dev, dev.label));
            }
        }
        let Some(dev) = self.capture_device.clone() else {
            self.set_mic_status("Non détecté (vérifiez le port USB)".into());
            self.active_record = None;
            return;
        };

        if let Ok(mut child) = Command::new("arecord")
            .args([
                "-q",
                "-D",
                &dev.alsa_dev,
                "-f",
                "S16_LE",
                "-r",
                &SAMPLE_RATE_HZ.to_string(),
                "-c",
                "1",
                "-t",
                "raw",
                "--period-time=40000",
                "--buffer-time=160000",
            ])
            .env("LC_ALL", "C")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            && let Some(mut stdout) = child.stdout.take()
            && let Some(mut stderr) = child.stderr.take()
        {
            // Continuously drain stdout (40 ms chunks) so the 64 KiB Linux pipe NEVER deadlocks.
            let stdout_reader = std::thread::spawn(move || {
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
            let stderr_reader = std::thread::spawn(move || {
                let mut err_str = String::new();
                let _ = stderr.read_to_string(&mut err_str);
                err_str.trim().to_string()
            });
            self.active_record = Some(ActiveRecording {
                child,
                stdout_reader,
                stderr_reader,
                device: dev,
            });
        } else {
            self.set_mic_status(format!("Échec lancement arecord sur {}", dev.alsa_dev));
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
        let raw = rec.stdout_reader.join().unwrap_or_default();
        let err_msg = rec.stderr_reader.join().unwrap_or_default();
        let (chunks, _) = raw.as_chunks::<2>();
        let pcm: Vec<i16> = chunks.iter().map(|p| i16::from_le_bytes(*p)).collect();
        if pcm.len() < 1200 {
            let short_err = if err_msg.is_empty() {
                format!("0 échantillon sur {}", rec.device.alsa_dev)
            } else {
                err_msg.lines().next().unwrap_or(&err_msg).to_string()
            };
            println!(
                "  [MIC] Capture failed on '{}' ({} samples): {short_err}",
                rec.device.alsa_dev,
                pcm.len()
            );
            self.set_mic_status(format!("Erreur ({}) : {short_err}", rec.device.alsa_dev));
            self.capture_device = None;
            synthesize_fallback_voice_pcm()
        } else {
            let secs = pcm.len() as f32 / SAMPLE_RATE_HZ as f32;
            let peak = pcm.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0);
            println!(
                "  [MIC] Captured {} samples ({secs:.1} s, peak={peak}) from '{}'",
                pcm.len(),
                rec.device.alsa_dev
            );
            self.set_mic_status(format!(
                "Actif ({} • dernier {secs:.1} s)",
                rec.device.alsa_dev
            ));
            pcm
        }
    }

    fn play_prompt(&mut self, prompt: SystemPrompt, volume_pct: u8) {
        let pcm = synthesize_prompt_chime(prompt);
        self.play_raw_pcm(&pcm, volume_pct.min(70));
    }

    fn play_spoken_name(&mut self, _peer_node_id: &[u8; 32], volume_pct: u8) {
        let pcm = synthesize_notes(&[(587.33, 120), (880.0, 190)], 8_500.0);
        self.play_raw_pcm(&pcm, volume_pct.min(70));
    }

    fn play_voice_pcm(&mut self, pcm: &[i16], volume_pct: u8) {
        let mut eq_pcm = pcm.to_vec();
        coucou_core::audio::apply_voice_clarity_eq_i16(&mut eq_pcm);
        self.play_raw_pcm(&eq_pcm, volume_pct);
    }

    fn stop_playback(&mut self) {
        let _ = self.playback_tx.send(PlaybackCmd::FadeStop);
    }
}

#[cfg(target_os = "linux")]
fn synthesize_notes(notes: &[(f64, usize)], amplitude: f64) -> Vec<i16> {
    let mut out = Vec::new();
    let sr = f64::from(SAMPLE_RATE_HZ);
    for &(freq_hz, dur_ms) in notes {
        let len = (SAMPLE_RATE_HZ as usize * dur_ms) / 1000;
        let attack_len = (SAMPLE_RATE_HZ as usize * 22) / 1000; // smooth 22 ms cosine attack
        let release_len = (SAMPLE_RATE_HZ as usize * 35) / 1000; // smooth 35 ms cosine release
        for i in 0..len {
            let t = i as f64 / sr;
            let attack = if i < attack_len {
                0.5 * (1.0 - (std::f64::consts::PI * (i as f64) / (attack_len.max(1) as f64)).cos())
            } else {
                1.0
            };
            let release = if i + release_len >= len {
                let rem = len - 1 - i;
                0.5 * (1.0 - (std::f64::consts::PI * (rem as f64) / (release_len.max(1) as f64)).cos())
            } else {
                1.0
            };
            let decay = (1.0 - (i as f64 / len.max(1) as f64)).powf(1.2);
            let sample = (2.0 * std::f64::consts::PI * freq_hz * t).sin()
                * attack
                * release
                * decay
                * amplitude;
            out.push(sample as i16);
        }
    }
    out
}

#[cfg(target_os = "linux")]
fn synthesize_prompt_chime(prompt: SystemPrompt) -> Vec<i16> {
    match prompt {
        SystemPrompt::ChimeIncoming => synthesize_notes(&[(523.25, 140), (783.99, 220)], 10_000.0),
        SystemPrompt::ChimeStartTalk => synthesize_notes(&[(880.0, 110)], 8_000.0),
        SystemPrompt::ChimeSent => {
            synthesize_notes(&[(523.25, 100), (659.25, 100), (783.99, 180)], 9_000.0)
        }
        SystemPrompt::CarteAssociee | SystemPrompt::Connectee => {
            synthesize_notes(&[(659.25, 120), (1046.5, 200)], 9_500.0)
        }
        SystemPrompt::PoseUneCarte | SystemPrompt::PasDeMessage => {
            // Soft, warm wooden 2-note descending hum (zero harsh click!)
            synthesize_notes(&[(392.0, 150), (329.63, 210)], 6_500.0)
        }
        SystemPrompt::ModeReglageActive | SystemPrompt::PoseLaCartePourAssocier => {
            synthesize_notes(&[(440.0, 110), (554.37, 110), (659.25, 160)], 8_500.0)
        }
    }
}

#[cfg(target_os = "linux")]
fn synthesize_fallback_voice_pcm() -> Vec<i16> {
    synthesize_notes(
        &[
            (523.25, 220),
            (659.25, 220),
            (783.99, 260),
            (1046.5, 420),
        ],
        11_000.0,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_scaler_caps_at_100_percent() {
        let pcm = vec![10_000i16, -20_000];
        assert_eq!(scale_pcm_volume(&pcm, 100), vec![2_000, -4_000]);
        assert_eq!(scale_pcm_volume(&pcm, 200), vec![2_000, -4_000]);
        let half = scale_pcm_volume(&pcm, 50);
        assert!(half[0] > 0 && half[0] < 1_000);
        assert_eq!(scale_pcm_volume(&pcm, 0), vec![0, 0]);
    }

    #[test]
    fn proc_asound_and_arecord_parsers_return_numeric_plughw() {
        let proc_sample = "\
00-00: bcm2835-i2s-HiFi HiFi-0 : bcm2835-i2s-HiFi HiFi-0 : playback 1
01-00: MAI PCM i2s-hifi-0 : MAI PCM i2s-hifi-0 : playback 1
02-00: USB Audio : USB Audio : capture 1
";
        assert_eq!(
            parse_proc_asound_pcm(proc_sample).map(|d| (d.card_num, d.dev_num, d.alsa_dev)),
            Some((2, 0, "plughw:2,0".into()))
        );

        let arecord_sample = "\
**** List of CAPTURE Hardware Devices ****
card 2: USB Audio Device [Mini USB Mic M305], device 0: USB Audio [USB Audio]
  Subdevices: 1/1
  Subdevice #0: subdevice #0
";
        assert_eq!(
            parse_arecord_capture_device(arecord_sample).map(|d| d.alsa_dev),
            Some("plughw:2,0".into())
        );
    }

    #[test]
    fn antipop_fades_zero_endpoints_smoothly() {
        let mut buf = vec![10_000i16; 1000];
        apply_antipop_fades(&mut buf, 100, 100);
        assert_eq!(buf[0], 0);
        assert_eq!(buf[999], 0);
        assert_eq!(buf[500], 10_000);
    }
}
