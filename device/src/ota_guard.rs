//! Atomic A/B OTA pre-start watchdog guard (`/data/app/ota_state.json` + `current` symlink).
//!
//! Invoked by `systemd` `ExecStartPre=/usr/local/bin/coucou-device --ota-guard /data/app`.
//! If a newly staged slot fails to confirm within 3 boots, flips `current` back to `confirmed_slot`.

use std::fs;
use std::path::Path;

use coucou_core::{
    CoucouError, Result,
    ota::{OtaSlot, OtaState},
    storage::write_file_atomic,
};

pub const MAX_PENDING_BOOTS: u8 = 3;

/// Runs one pre-start check in `app_dir` (e.g., `/data/app`).
/// Returns `(active_slot, rolled_back)`.
pub fn run_ota_guard(app_dir: &Path) -> Result<(OtaSlot, bool)> {
    fs::create_dir_all(app_dir)?;
    let state_path = app_dir.join("ota_state.json");
    let mut state: OtaState = if state_path.exists() {
        let raw = fs::read_to_string(&state_path)?;
        serde_json::from_str(&raw).unwrap_or_default()
    } else {
        OtaState::default()
    };

    let rolled_back = state.record_boot_attempt_or_rollback(MAX_PENDING_BOOTS);
    let json = serde_json::to_vec_pretty(&state)
        .map_err(|e| CoucouError::Storage(format!("serialize ota_state: {e}")))?;
    write_file_atomic(&state_path, &json)?;

    // Ensure `current` symlink atomically points to `state.active_slot`.
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let target_dir = app_dir.join(state.active_slot.dir_name());
        fs::create_dir_all(&target_dir)?;
        let tmp_link = app_dir.join(".current.tmp");
        let final_link = app_dir.join("current");
        let _ = fs::remove_file(&tmp_link);
        symlink(state.active_slot.dir_name(), &tmp_link)?;
        fs::rename(&tmp_link, &final_link)?;
    }

    Ok((state.active_slot, rolled_back))
}

/// Marks the currently active slot as healthy after boot self-checks pass.
pub fn confirm_healthy_boot(app_dir: &Path) -> Result<()> {
    let state_path = app_dir.join("ota_state.json");
    let mut state: OtaState = if state_path.exists() {
        let raw = fs::read_to_string(&state_path)?;
        serde_json::from_str(&raw).unwrap_or_default()
    } else {
        OtaState::default()
    };
    state.confirm_current_slot();
    let json = serde_json::to_vec_pretty(&state)
        .map_err(|e| CoucouError::Storage(format!("serialize ota_state: {e}")))?;
    write_file_atomic(&state_path, &json)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn ota_guard_rolls_back_symlink_after_three_unconfirmed_boots() -> Result<()> {
        let dir = TempDir::new()?;
        let mut st = OtaState::default();
        assert_eq!(st.stage_next_slot(), OtaSlot::SlotB);
        let raw = serde_json::to_vec_pretty(&st)
            .map_err(|e| CoucouError::Storage(e.to_string()))?;
        write_file_atomic(&dir.path().join("ota_state.json"), &raw)?;

        // Boots 1..=3 attempt SlotB
        for _ in 0..3 {
            let (slot, rolled_back) = run_ota_guard(dir.path())?;
            assert_eq!(slot, OtaSlot::SlotB);
            assert!(!rolled_back);
        }

        // Boot 4 triggers automatic rollback to SlotA and updates symlink!
        let (slot, rolled_back) = run_ota_guard(dir.path())?;
        assert_eq!(slot, OtaSlot::SlotA);
        assert!(rolled_back);

        #[cfg(unix)]
        {
            let link_target = fs::read_link(dir.path().join("current"))?;
            assert_eq!(link_target.to_string_lossy(), "slot_a");
        }
        Ok(())
    }
}
