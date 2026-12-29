//! Embedded Coucou Box software (`coucou-device`).
//!
//! Hardware-independent state machine driven by HAL traits so the exact same
//! logic runs on Raspberry Pi 3B, inside macOS `CoucouSimulator.app`, and in
//! deterministic unit/E2E tests.

pub mod bench;
pub mod daemon;
pub mod drivers;
pub mod hal;
pub mod ota_guard;
pub mod ota_updater;
pub mod sd_notify;
pub mod sound_pack;
pub mod state_machine;
