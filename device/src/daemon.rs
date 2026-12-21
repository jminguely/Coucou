//! Raspberry Pi 3B embedded daemon runtime:
//! - Reads Pi hardware CPU serial (`/proc/cpuinfo`) for at-rest key binding
//! - Opens `/data` SQLite WAL + `iroh` P2P node (`TransportMode::Internet`)
//! - Confirms healthy OTA A/B boot + sends `systemd` `READY=1` / `WATCHDOG=1`
//! - Runs hourly 7-day retention janitor + capped exponential outbox backoff
//! - On Linux, drives the 20 ms hardware event loop (GPIO 17/27, PN532 I2C, WS2812 SPI0, ALSA/SD)

use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use coucou_core::{
    Result,
    crypto::DeviceKind,
    storage::CoucouStore,
    transport::{CoucouNode, TransportMode},
};

use crate::hal::ClockHal;
use crate::ota_guard::confirm_healthy_boot;
use crate::sd_notify;

/// Capped exponential backoff schedule for outbox retries (`2s -> 5s -> 15s -> 60s -> 300s`).
pub const OUTBOX_BACKOFF_SECS: [u64; 5] = [2, 5, 15, 60, 300];

#[derive(Debug, Clone, Default)]
pub struct OutboxBackoff {
    failures: usize,
}

impl OutboxBackoff {
    pub fn next_delay(&mut self) -> Duration {
        let idx = self.failures.min(OUTBOX_BACKOFF_SECS.len() - 1);
        self.failures = self.failures.saturating_add(1);
        Duration::from_secs(OUTBOX_BACKOFF_SECS[idx])
    }

    pub fn reset(&mut self) {
        self.failures = 0;
    }
}

/// Parses the Raspberry Pi CPU serial from `/proc/cpuinfo` content.
pub fn parse_cpuinfo_serial(cpuinfo: &str) -> Option<String> {
    for line in cpuinfo.lines() {
        if let Some((k, v)) = line.split_once(':')
            && k.trim().eq_ignore_ascii_case("Serial")
        {
            let serial = v.trim();
            if !serial.is_empty() {
                return Some(serial.to_string());
            }
        }
    }
    None
}

/// Reads the hardware serial on Raspberry Pi Linux, falling back cleanly on non-Pi dev hosts.
pub fn read_hardware_serial() -> String {
    fs::read_to_string("/proc/cpuinfo")
        .ok()
        .and_then(|s| parse_cpuinfo_serial(&s))
        .unwrap_or_else(|| "coucou-generic-host".into())
}

/// Production wall + monotonic clock implementing `ClockHal`.
pub struct SystemClockHal {
    boot: Instant,
}

impl Default for SystemClockHal {
    fn default() -> Self {
        Self {
            boot: Instant::now(),
        }
    }
}

impl ClockHal for SystemClockHal {
    fn now_ms(&self) -> u64 {
        self.boot.elapsed().as_millis() as u64
    }

    fn now_utc_secs(&self) -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0)
    }

    fn local_minutes_since_midnight(&self) -> u16 {
        let secs = self.now_utc_secs().rem_euclid(86_400);
        (secs / 60) as u16
    }
}

/// Runs the production Coucou daemon rooted at `data_dir` (e.g., `/data`).
pub async fn run_daemon(data_dir: &Path, app_dir: &Path) -> Result<()> {
    let serial = read_hardware_serial();
    let (net_store, identity) = CoucouStore::open(data_dir, &serial, None)?;
    let settings = net_store.get_settings()?;
    let purged = net_store.run_retention_janitor(SystemClockHal::default().now_utc_secs())?;
    if purged > 0 {
        println!("coucou-device: retention janitor purged {purged} expired message(s)");
    }

    let net_store = Arc::new(Mutex::new(net_store));
    let node = CoucouNode::start(
        TransportMode::Internet,
        identity.clone(),
        settings.box_name.clone(),
        DeviceKind::Box,
        Arc::clone(&net_store),
    )
    .await?;

    // Confirm OTA slot healthy only AFTER SQLite + identity + iroh endpoint bind succeeded!
    let _ = confirm_healthy_boot(app_dir);
    sd_notify::notify_ready(&format!(
        "Coucou '{}' online (NodeId {}…)",
        settings.box_name,
        &identity.node_id_hex()[..8]
    ));
    println!(
        "coucou-device: '{}' online (NodeId {}…)",
        settings.box_name,
        &identity.node_id_hex()[..12]
    );

    // Spawn periodic systemd watchdog + hourly retention janitor
    let janitor_store = Arc::clone(&net_store);
    tokio::spawn(async move {
        let mut watchdog_tick = tokio::time::interval(Duration::from_secs(10));
        let mut janitor_tick = tokio::time::interval(Duration::from_secs(3600));
        loop {
            tokio::select! {
                _ = watchdog_tick.tick() => {
                    sd_notify::notify_watchdog();
                }
                _ = janitor_tick.tick() => {
                    if let Ok(st) = janitor_store.lock() {
                        let _ = st.run_retention_janitor(SystemClockHal::default().now_utc_secs());
                    }
                }
            }
        }
    });

    #[cfg(target_os = "linux")]
    run_linux_hardware_loop(data_dir, &serial, identity).await?;

    #[cfg(not(target_os = "linux"))]
    {
        println!("coucou-device: running headless network-only daemon (Ctrl-C to exit)");
        let _ = tokio::signal::ctrl_c().await;
    }

    sd_notify::notify_stopping();
    node.shutdown().await;
    Ok(())
}

#[cfg(target_os = "linux")]
async fn run_linux_hardware_loop(
    data_dir: &Path,
    serial: &str,
    identity: coucou_core::crypto::DeviceIdentity,
) -> Result<()> {
    use crate::drivers::{
        audio_alsa::LinuxAlsaAudio, gpio_buttons::LinuxGpioButtons, pn532_i2c::LinuxPn532I2c,
        ws2812_spi::LinuxWs2812Spi,
    };
    use crate::hal::BleHal;
    use crate::state_machine::{BoxEvent, CoucouBoxController};

    struct LinuxBleStub {
        advertising: bool,
    }
    impl BleHal for LinuxBleStub {
        fn start_advertising(&mut self, _timeout_secs: u64) {
            self.advertising = true;
        }
        fn stop_advertising(&mut self) {
            self.advertising = false;
        }
        fn is_advertising(&self) -> bool {
            self.advertising
        }
    }

    let (ctrl_store, _) = CoucouStore::open(data_dir, serial, Some(identity.clone()))?;
    let leds = LinuxWs2812Spi::open()?;
    let audio = LinuxAlsaAudio::new("default", "plughw:1,0");
    let ble = LinuxBleStub { advertising: false };
    let mut controller =
        CoucouBoxController::new(identity, ctrl_store, leds, audio, ble, SystemClockHal::default())?;

    let mut buttons = LinuxGpioButtons::open()?;
    let mut nfc = LinuxPn532I2c::open().ok();
    let mut last_uid: Option<String> = None;
    let mut tick_count: u64 = 0;

    let mut interval = tokio::time::interval(Duration::from_millis(20));
    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => break,
            _ = interval.tick() => {
                tick_count = tick_count.wrapping_add(1);
                let now_ms = tick_count * 20;

                // 1. Poll debounced arcade buttons every 20 ms
                let (red_edge, green_edge) = buttons.poll(now_ms);
                if let Some(pressed) = red_edge {
                    let _ = controller.handle(if pressed { BoxEvent::RedPressed } else { BoxEvent::RedReleased });
                }
                if let Some(pressed) = green_edge {
                    let _ = controller.handle(if pressed { BoxEvent::GreenPressed } else { BoxEvent::GreenReleased });
                }

                // 2. Poll PN532 I2C NFC reader every 200 ms
                if tick_count % 10 == 0
                    && let Some(reader) = nfc.as_mut()
                {
                    match reader.poll_uid() {
                        Ok(Some(uid)) => {
                            last_uid = Some(uid.clone());
                            let _ = controller.handle(BoxEvent::NfcCardPresent { uid });
                        }
                        Ok(None) => {
                            if last_uid.take().is_some() {
                                let _ = controller.handle(BoxEvent::NfcCardRemoved);
                            }
                        }
                        Err(_) => {}
                    }
                }

                // 3. Advance state machine timers every 200 ms
                if tick_count % 10 == 0 {
                    let _ = controller.handle(BoxEvent::Tick);
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpuinfo_serial_parser_extracts_pi3b_serial() {
        let sample = "Hardware\t: BCM2835\nRevision\t: a02082\nSerial\t\t: 000000001a2b3c4d\n";
        assert_eq!(parse_cpuinfo_serial(sample), Some("000000001a2b3c4d".into()));
        assert_eq!(parse_cpuinfo_serial("model name : Apple M3\n"), None);
    }

    #[test]
    fn outbox_backoff_caps_at_five_minutes_and_resets() {
        let mut b = OutboxBackoff::default();
        assert_eq!(b.next_delay(), Duration::from_secs(2));
        assert_eq!(b.next_delay(), Duration::from_secs(5));
        assert_eq!(b.next_delay(), Duration::from_secs(15));
        assert_eq!(b.next_delay(), Duration::from_secs(60));
        assert_eq!(b.next_delay(), Duration::from_secs(300));
        assert_eq!(b.next_delay(), Duration::from_secs(300));
        b.reset();
        assert_eq!(b.next_delay(), Duration::from_secs(2));
    }
}
