//! Embedded Coucou Box sound pack: Nintendo DS melodic jingles and French voice prompts.
//!
//! All source assets live in `device/assets/audio/src/*.wav` (24 kHz mono S16_LE) and can be
//! replaced at any time with human recordings, then re-encoded via:
//! `uv run --with numpy python3 scripts/generate-audio-assets.py --encode-only`.
//!
//! The compact `CCAD` (16 kHz IMA-ADPCM) blobs are embedded directly into the binary via
//! `include_bytes!` so Raspberry Pi 3B OTA updates, the macOS Simulator, and unit tests all
//! share the exact same audio data, durations, and waveform envelopes.

use std::sync::OnceLock;

use coucou_core::audio::{SAMPLE_RATE_HZ, decode_audio_pcm_v1, extract_waveform_peaks};

use crate::hal::SystemPrompt;

const CCAD_CHIME_STARTUP: &[u8] = include_bytes!("../assets/audio/ccad/chime_startup.ccad");
const CCAD_CHIME_INCOMING: &[u8] = include_bytes!("../assets/audio/ccad/chime_incoming.ccad");
const CCAD_CHIME_CARD_TAP: &[u8] = include_bytes!("../assets/audio/ccad/chime_card_tap.ccad");
const CCAD_CHIME_SPOKEN_FALLBACK: &[u8] =
    include_bytes!("../assets/audio/ccad/chime_spoken_fallback.ccad");
const CCAD_CHIME_START_TALK: &[u8] = include_bytes!("../assets/audio/ccad/chime_start_talk.ccad");
const CCAD_CHIME_SENT: &[u8] = include_bytes!("../assets/audio/ccad/chime_sent.ccad");
const CCAD_POSE_UNE_CARTE: &[u8] = include_bytes!("../assets/audio/ccad/prompt_pose_une_carte.ccad");
const CCAD_CARTE_INCONNUE: &[u8] = include_bytes!("../assets/audio/ccad/prompt_carte_inconnue.ccad");
const CCAD_PAS_DE_MESSAGE: &[u8] = include_bytes!("../assets/audio/ccad/prompt_pas_de_message.ccad");
const CCAD_ATTENDS_REPONSE: &[u8] =
    include_bytes!("../assets/audio/ccad/prompt_attends_reponse.ccad");
const CCAD_MICRO_ABSENT: &[u8] = include_bytes!("../assets/audio/ccad/prompt_micro_absent.ccad");
const CCAD_MODE_REGLAGE: &[u8] = include_bytes!("../assets/audio/ccad/prompt_mode_reglage.ccad");
const CCAD_POSE_CARTE_ASSOCIER: &[u8] =
    include_bytes!("../assets/audio/ccad/prompt_pose_carte_associer.ccad");
const CCAD_CARTE_ASSOCIEE: &[u8] = include_bytes!("../assets/audio/ccad/prompt_carte_associee.ccad");
const CCAD_CONNECTEE: &[u8] = include_bytes!("../assets/audio/ccad/prompt_connectee.ccad");
const CCAD_MODE_REINITIALISATION: &[u8] =
    include_bytes!("../assets/audio/ccad/prompt_mode_reinitialisation.ccad");

struct DecodedAsset {
    pcm: Vec<i16>,
    duration_ms: u64,
    peaks: Vec<u8>,
}

impl DecodedAsset {
    fn from_ccad(bytes: &[u8]) -> Self {
        let pcm = decode_audio_pcm_v1(bytes).unwrap_or_default();
        let duration_ms = ((pcm.len() as u64) * 1000 / u64::from(SAMPLE_RATE_HZ)).max(100);
        let bar_count = (duration_ms / 25).clamp(8, 200) as usize;
        let peaks = extract_waveform_peaks(&pcm, bar_count);
        Self {
            pcm,
            duration_ms,
            peaks,
        }
    }
}

fn asset_for(prompt: SystemPrompt) -> &'static DecodedAsset {
    match prompt {
        SystemPrompt::ChimeStartup => {
            static A: OnceLock<DecodedAsset> = OnceLock::new();
            A.get_or_init(|| DecodedAsset::from_ccad(CCAD_CHIME_STARTUP))
        }
        SystemPrompt::ChimeIncoming => {
            static A: OnceLock<DecodedAsset> = OnceLock::new();
            A.get_or_init(|| DecodedAsset::from_ccad(CCAD_CHIME_INCOMING))
        }
        SystemPrompt::ChimeCardTap => {
            static A: OnceLock<DecodedAsset> = OnceLock::new();
            A.get_or_init(|| DecodedAsset::from_ccad(CCAD_CHIME_CARD_TAP))
        }
        SystemPrompt::ChimeSpokenFallback => {
            static A: OnceLock<DecodedAsset> = OnceLock::new();
            A.get_or_init(|| DecodedAsset::from_ccad(CCAD_CHIME_SPOKEN_FALLBACK))
        }
        SystemPrompt::ChimeStartTalk => {
            static A: OnceLock<DecodedAsset> = OnceLock::new();
            A.get_or_init(|| DecodedAsset::from_ccad(CCAD_CHIME_START_TALK))
        }
        SystemPrompt::ChimeSent => {
            static A: OnceLock<DecodedAsset> = OnceLock::new();
            A.get_or_init(|| DecodedAsset::from_ccad(CCAD_CHIME_SENT))
        }
        SystemPrompt::PoseUneCarte => {
            static A: OnceLock<DecodedAsset> = OnceLock::new();
            A.get_or_init(|| DecodedAsset::from_ccad(CCAD_POSE_UNE_CARTE))
        }
        SystemPrompt::CarteInconnue => {
            static A: OnceLock<DecodedAsset> = OnceLock::new();
            A.get_or_init(|| DecodedAsset::from_ccad(CCAD_CARTE_INCONNUE))
        }
        SystemPrompt::PasDeMessage => {
            static A: OnceLock<DecodedAsset> = OnceLock::new();
            A.get_or_init(|| DecodedAsset::from_ccad(CCAD_PAS_DE_MESSAGE))
        }
        SystemPrompt::AttendsReponse => {
            static A: OnceLock<DecodedAsset> = OnceLock::new();
            A.get_or_init(|| DecodedAsset::from_ccad(CCAD_ATTENDS_REPONSE))
        }
        SystemPrompt::MicroAbsent => {
            static A: OnceLock<DecodedAsset> = OnceLock::new();
            A.get_or_init(|| DecodedAsset::from_ccad(CCAD_MICRO_ABSENT))
        }
        SystemPrompt::ModeReglageActive => {
            static A: OnceLock<DecodedAsset> = OnceLock::new();
            A.get_or_init(|| DecodedAsset::from_ccad(CCAD_MODE_REGLAGE))
        }
        SystemPrompt::PoseLaCartePourAssocier => {
            static A: OnceLock<DecodedAsset> = OnceLock::new();
            A.get_or_init(|| DecodedAsset::from_ccad(CCAD_POSE_CARTE_ASSOCIER))
        }
        SystemPrompt::CarteAssociee => {
            static A: OnceLock<DecodedAsset> = OnceLock::new();
            A.get_or_init(|| DecodedAsset::from_ccad(CCAD_CARTE_ASSOCIEE))
        }
        SystemPrompt::Connectee => {
            static A: OnceLock<DecodedAsset> = OnceLock::new();
            A.get_or_init(|| DecodedAsset::from_ccad(CCAD_CONNECTEE))
        }
        SystemPrompt::ModeReinitialisation => {
            static A: OnceLock<DecodedAsset> = OnceLock::new();
            A.get_or_init(|| DecodedAsset::from_ccad(CCAD_MODE_REINITIALISATION))
        }
    }
}

/// Returns decoded mono 24 kHz S16_LE PCM samples for `prompt`.
pub fn prompt_pcm(prompt: SystemPrompt) -> &'static [i16] {
    &asset_for(prompt).pcm
}

/// Returns the playback duration in milliseconds for `prompt` (clamped to `>= 100 ms`).
pub fn prompt_duration_ms(prompt: SystemPrompt) -> u64 {
    asset_for(prompt).duration_ms
}

/// Returns the ~25 ms amplitude envelope (`0..=255`) used to modulate LED animations live.
pub fn prompt_waveform_peaks(prompt: SystemPrompt) -> &'static [u8] {
    &asset_for(prompt).peaks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_embedded_prompts_decode_with_valid_duration_and_energy() {
        let all = [
            SystemPrompt::ChimeStartup,
            SystemPrompt::ChimeIncoming,
            SystemPrompt::ChimeCardTap,
            SystemPrompt::ChimeSpokenFallback,
            SystemPrompt::ChimeStartTalk,
            SystemPrompt::ChimeSent,
            SystemPrompt::PoseUneCarte,
            SystemPrompt::CarteInconnue,
            SystemPrompt::PasDeMessage,
            SystemPrompt::AttendsReponse,
            SystemPrompt::MicroAbsent,
            SystemPrompt::ModeReglageActive,
            SystemPrompt::PoseLaCartePourAssocier,
            SystemPrompt::CarteAssociee,
            SystemPrompt::Connectee,
            SystemPrompt::ModeReinitialisation,
        ];
        for prompt in all {
            let pcm = prompt_pcm(prompt);
            let dur = prompt_duration_ms(prompt);
            let peaks = prompt_waveform_peaks(prompt);
            assert!(!pcm.is_empty(), "{prompt:?} decoded empty PCM");
            assert!(dur >= 100, "{prompt:?} duration too short: {dur}");
            assert!(peaks.len() >= 8, "{prompt:?} peaks too short");
            let max_peak = peaks.iter().copied().max().unwrap_or(0);
            assert!(max_peak > 40, "{prompt:?} appears nearly silent (max_peak={max_peak})");
        }
        // Start-talk pip must stay super short so it finishes cleanly before amp mute!
        assert!(prompt_duration_ms(SystemPrompt::ChimeStartTalk) <= 130);
    }
}
