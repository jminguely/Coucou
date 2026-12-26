//! Raspberry Pi 3B embedded daemon runtime:
//! - Reads Pi hardware CPU serial (`/proc/cpuinfo`) for at-rest key binding
//! - Opens `/data` SQLite WAL + `iroh` P2P node (`TransportMode::Internet`)
//! - Confirms healthy OTA A/B boot + sends `systemd` `READY=1` / `WATCHDOG=1`
//! - Runs hourly 7-day retention janitor + capped exponential outbox backoff
//! - On Linux, drives the 20 ms hardware event loop (GPIO 17/27, PN532 I2C, WS2812 SPI0, ALSA/SD)
//! - Handles autonomous physical factory reset (`15s Red+Green` then `R -> G -> G -> R`)

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicI64, AtomicU64, Ordering},
};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use coucou_core::{
    Result,
    crypto::DeviceKind,
    storage::CoucouStore,
    transport::{AdminHookEvent, CoucouNode, TransportMode},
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

/// Parses a `date +%z` offset string (e.g. `"+0100"`, `"+0200"`, `"-0500"`, `"+0530"`) into signed seconds.
pub fn parse_utc_offset_hhmm(raw: &str) -> Option<i64> {
    let s = raw.trim();
    if s.len() != 5 {
        return None;
    }
    let sign: i64 = match s.as_bytes()[0] {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let hours: i64 = s[1..3].parse().ok()?;
    let mins: i64 = s[3..5].parse().ok()?;
    if hours > 14 || mins >= 60 {
        return None;
    }
    Some(sign * (hours * 3600 + mins * 60))
}

fn read_configured_timezone(data_dir: Option<&Path>) -> Option<String> {
    let path = data_dir?.join("timezone");
    let raw = fs::read_to_string(path).ok()?;
    let tz = raw.trim();
    if tz.is_empty()
        || tz.len() > 64
        || tz.starts_with('/')
        || tz.contains("..")
        || !tz
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'_' | b'-' | b'+'))
    {
        return None;
    }
    Some(tz.to_string())
}

fn resolve_local_utc_offset_secs(data_dir: Option<&Path>) -> i64 {
    let mut cmd = std::process::Command::new("date");
    cmd.arg("+%z");
    if let Some(tz) = read_configured_timezone(data_dir) {
        cmd.env("TZ", tz);
    }
    cmd.output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| parse_utc_offset_hhmm(&s))
        .unwrap_or(0)
}

/// Production wall + monotonic clock implementing `ClockHal`.
/// Resolves real local time (respecting `/data/timezone` if synced by the parent app, else OS `/etc/localtime`)
/// with automatic winter/summer DST handling and a 60-second offset cache so the 50 Hz loop stays zero-overhead.
pub struct SystemClockHal {
    boot: Instant,
    data_dir: Option<PathBuf>,
    tz_offset_secs: AtomicI64,
    last_tz_refresh_ms: AtomicU64,
}

impl Default for SystemClockHal {
    fn default() -> Self {
        Self::new(None)
    }
}

impl SystemClockHal {
    pub fn new(data_dir: Option<PathBuf>) -> Self {
        let initial_offset = resolve_local_utc_offset_secs(data_dir.as_deref());
        Self {
            boot: Instant::now(),
            data_dir,
            tz_offset_secs: AtomicI64::new(initial_offset),
            last_tz_refresh_ms: AtomicU64::new(0),
        }
    }

    /// Forces an immediate timezone offset refresh (e.g. right after the parent app syncs `/data/timezone`).
    pub fn force_refresh_timezone(&self) {
        let offset = resolve_local_utc_offset_secs(self.data_dir.as_deref());
        self.tz_offset_secs.store(offset, Ordering::Relaxed);
        self.last_tz_refresh_ms
            .store(self.boot.elapsed().as_millis() as u64, Ordering::Relaxed);
    }

    fn cached_local_offset_secs(&self) -> i64 {
        let now_ms = self.boot.elapsed().as_millis() as u64;
        let last_ms = self.last_tz_refresh_ms.load(Ordering::Relaxed);
        if now_ms.saturating_sub(last_ms) >= 60_000 {
            let offset = resolve_local_utc_offset_secs(self.data_dir.as_deref());
            self.tz_offset_secs.store(offset, Ordering::Relaxed);
            self.last_tz_refresh_ms.store(now_ms, Ordering::Relaxed);
            offset
        } else {
            self.tz_offset_secs.load(Ordering::Relaxed)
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
        let offset = self.cached_local_offset_secs();
        let secs = (self.now_utc_secs() + offset).rem_euclid(86_400);
        (secs / 60) as u16
    }
}

fn now_utc_secs_fast() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(target_os = "linux")]
fn is_wlan0_online() -> bool {
    fs::read_to_string("/sys/class/net/wlan0/operstate")
        .map(|s| s.trim().eq_ignore_ascii_case("up"))
        .unwrap_or(true)
}

/// Computes the deterministic short BLE advertising name (`Coucou-XXXX`) from the box NodeId.
pub fn box_ble_name(identity: &coucou_core::crypto::DeviceIdentity) -> String {
    let short = &identity.node_id_hex()[..4].to_ascii_uppercase();
    format!("Coucou-{short}")
}

/// Wipes all user data (`db`, `blobs`, `identity`) under `data_dir` while strictly preserving `app/`.
pub fn wipe_user_data_for_factory_reset(data_dir: &Path) -> Result<()> {
    for rel in [
        "db",
        "blobs/inbox",
        "blobs/outbox",
        "blobs/labels",
        "identity",
    ] {
        let dir = data_dir.join(rel);
        if dir.exists() {
            for entry in fs::read_dir(&dir)? {
                let path = entry?.path();
                if path.is_dir() {
                    let _ = fs::remove_dir_all(&path);
                } else {
                    let _ = fs::remove_file(&path);
                }
            }
        }
    }
    #[cfg(target_os = "linux")]
    {
        // Also clear saved NetworkManager Wi-Fi profile via polkit on physical factory reset
        let _ = std::process::Command::new("nmcli")
            .args(["connection", "delete", "coucou-wifi"])
            .output();
    }
    Ok(())
}

/// Runs the production Coucou daemon rooted at `data_dir` (e.g., `/data`).
pub async fn run_daemon(data_dir: &Path, app_dir: &Path) -> Result<()> {
    let serial = read_hardware_serial();
    let (net_store, identity) = CoucouStore::open(data_dir, &serial, None)?;
    let ble_name = box_ble_name(&identity);
    let settings = net_store.get_settings()?;
    let purged = net_store.run_retention_janitor(now_utc_secs_fast())?;
    if purged > 0 {
        println!("coucou-device: retention janitor purged {purged} expired message(s)");
    }

    let (admin_tx, admin_rx) = tokio::sync::mpsc::unbounded_channel::<AdminHookEvent>();
    let mic_status = Arc::new(Mutex::new(String::from("Initialisation…")));
    let net_store = Arc::new(Mutex::new(net_store));
    let node = Arc::new(
        CoucouNode::start_with_admin_hook(
            TransportMode::Internet,
            identity.clone(),
            settings.box_name.clone(),
            DeviceKind::Box,
            Arc::clone(&net_store),
            Some(admin_tx),
            Some(Arc::clone(&mic_status)),
        )
        .await?,
    );

    println!(
        "coucou-device: '{}' online (NodeId {}…, BLE={})",
        settings.box_name,
        &identity.node_id_hex()[..12],
        ble_name
    );

    // Spawn hourly retention janitor (watchdog heartbeats live directly inside the hardware loop on Linux
    // so systemd `WatchdogSec=30` catches hardware-loop deadlocks!).
    let janitor_store = Arc::clone(&net_store);
    tokio::spawn(async move {
        let mut janitor_tick = tokio::time::interval(Duration::from_secs(3600));
        janitor_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            janitor_tick.tick().await;
            if let Ok(st) = janitor_store.lock() {
                let _ = st.run_retention_janitor(now_utc_secs_fast());
            }
        }
    });

    #[cfg(target_os = "linux")]
    {
        let ota_restart_pending = Arc::new(std::sync::atomic::AtomicBool::new(false));
        crate::ota_updater::spawn_ota_poller(
            app_dir.to_path_buf(),
            Arc::clone(&ota_restart_pending),
        );
        run_linux_hardware_loop(
            data_dir,
            app_dir,
            &serial,
            identity,
            ble_name,
            Arc::clone(&net_store),
            Arc::clone(&node),
            admin_rx,
            ota_restart_pending,
            mic_status,
        )
        .await?;
    }

    #[cfg(not(target_os = "linux"))]
    {
        let _ = confirm_healthy_boot(app_dir);
        sd_notify::notify_ready(&format!(
            "Coucou '{}' online (NodeId {}…)",
            settings.box_name,
            &identity.node_id_hex()[..8]
        ));
        let _ = (ble_name, admin_rx, mic_status);
        println!("coucou-device: running headless network-only daemon (Ctrl-C to exit)");
        let _ = tokio::signal::ctrl_c().await;
    }

    sd_notify::notify_stopping();
    if let Ok(owned_node) = Arc::try_unwrap(node) {
        owned_node.shutdown().await;
    }
    Ok(())
}

#[cfg(target_os = "linux")]
#[allow(clippy::too_many_arguments)]
async fn run_linux_hardware_loop(
    data_dir: &Path,
    app_dir: &Path,
    serial: &str,
    identity: coucou_core::crypto::DeviceIdentity,
    ble_name: String,
    net_store: Arc<Mutex<CoucouStore>>,
    node: Arc<CoucouNode>,
    mut admin_rx: tokio::sync::mpsc::UnboundedReceiver<AdminHookEvent>,
    ota_restart_pending: Arc<std::sync::atomic::AtomicBool>,
    mic_status: Arc<Mutex<String>>,
) -> Result<()> {
    use crate::drivers::{
        audio_alsa::LinuxAlsaAudio,
        ble_bluez::{BleControlCmd, BlePeripheralEvent, LinuxBluezBle},
        gpio_buttons::LinuxGpioButtons,
        pn532_i2c::LinuxPn532I2c,
        ws2812_spi::LinuxWs2812Spi,
    };
    use crate::state_machine::{BoxAction, BoxEvent, CoucouBoxController};

    let (ctrl_store, _) = CoucouStore::open(data_dir, serial, Some(identity.clone()))?;
    let leds = LinuxWs2812Spi::open()?;
    let audio = LinuxAlsaAudio::auto_capture_with_status("plughw:CARD=MAX98357A,DEV=0", mic_status);
    let node_for_ble = Arc::clone(&node);
    let addr_provider: Arc<dyn Fn() -> String + Send + Sync> = Arc::new(move || {
        serde_json::to_string(&node_for_ble.addr()).unwrap_or_default()
    });
    let (ble, ble_ctrl_tx, mut ble_events) = LinuxBluezBle::spawn(
        ble_name,
        identity.clone(),
        net_store,
        addr_provider,
    );
    let mut controller = CoucouBoxController::new(
        identity,
        ctrl_store,
        leds,
        audio,
        ble,
        SystemClockHal::new(Some(data_dir.to_path_buf())),
    )?;

    let mut buttons = LinuxGpioButtons::open()?;

    // Confirm OTA slot healthy + notify systemd READY=1 strictly AFTER SPI0 LEDs, SQLite,
    // controller, and GPIO buttons have all initialized cleanly!
    let _ = confirm_healthy_boot(app_dir);
    sd_notify::notify_ready("Coucou hardware loop active");
    let (nfc_tx, mut nfc_rx) = tokio::sync::mpsc::channel::<Option<String>>(8);
    match LinuxPn532I2c::open() {
        Ok(mut reader) => {
            println!("coucou-device: PN532 NFC reader ready (I2C 0x24, background polling)");
            std::thread::spawn(move || {
                loop {
                    if let Ok(uid_opt) = reader.poll_uid()
                        && nfc_tx.blocking_send(uid_opt).is_err()
                    {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(180));
                }
            });
        }
        Err(e) => {
            eprintln!("coucou-device: PN532 NFC unavailable ({e}) — continuing without NFC");
        }
    }
    let mut last_uid: Option<String> = None;
    let mut nfc_miss_streak: u8 = 0;
    const NFC_REMOVE_MISS_THRESHOLD: u8 = 4; // ~750 ms hysteresis prevents RF flutter through LED ring
    let mut seen_unread: std::collections::HashSet<uuid::Uuid> = controller
        .store()
        .list_unread_inbox(None)
        .unwrap_or_default()
        .into_iter()
        .map(|m| m.msg_id)
        .collect();
    let loop_start = Instant::now();
    let mut idle_since: Option<Instant> = None;
    let mut tick_count: u64 = 0;
    let mut factory_reset_requested = false;
    let ota_restart_now = Arc::new(std::sync::atomic::AtomicBool::new(false));

    println!(
        "coucou-device: hardware loop active (state={:?}, peers={}, nfc_cards={}, unread={})",
        controller.state(),
        controller.store().list_active_peers().map(|v| v.len()).unwrap_or(0),
        controller.store().list_nfc_cards().map(|v| v.len()).unwrap_or(0),
        seen_unread.len()
    );

    let peer_addrs_path = data_dir.join("identity/peer_addrs.json");
    let mut peer_addrs: std::collections::HashMap<String, String> = fs::read_to_string(&peer_addrs_path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();

    let dispatch_actions = |actions: Vec<BoxAction>,
                            ble_tx: &tokio::sync::mpsc::UnboundedSender<BleControlCmd>,
                            reset_flag: &mut bool,
                            node_ref: &Arc<CoucouNode>,
                            addrs: &std::collections::HashMap<String, String>| {
        for a in actions {
            println!("  [ACT] {a:?}");
            match a {
                BoxAction::BlePairingConfirmed => {
                    let _ = ble_tx.send(BleControlCmd::ConfirmPairing);
                }
                BoxAction::BlePairingRejected => {
                    let _ = ble_tx.send(BleControlCmd::RejectPairing);
                }
                BoxAction::OutboxEnqueued { recipient_id, .. } => {
                    let peer_hex = hex::encode(recipient_id);
                    let cached_addr = addrs
                        .get(&peer_hex)
                        .and_then(|json| serde_json::from_str::<iroh::EndpointAddr>(json).ok());
                    let target_addr = cached_addr.or_else(|| {
                        iroh::EndpointId::from_bytes(&recipient_id)
                            .ok()
                            .map(iroh::EndpointAddr::new)
                    });
                    if let Some(addr) = target_addr {
                        let n = Arc::clone(node_ref);
                        let now_utc = now_utc_secs_fast();
                        tokio::spawn(async move {
                            if let Ok(sent) = n.flush_outbox(&addr, &recipient_id, now_utc).await
                                && sent > 0
                            {
                                println!("  [OUTBOX] Pushed {sent} E2EE voice(s) directly to peer");
                            }
                        });
                    }
                }
                BoxAction::FactoryResetTriggered => {
                    *reset_flag = true;
                }
                _ => {}
            }
        }
    };

    let mut outbox_backoff = OutboxBackoff::default();
    let mut next_outbox_retry_at = Instant::now() + Duration::from_secs(15);
    let mut last_wifi_online = is_wlan0_online();
    let _ = controller.handle(BoxEvent::WifiStatusChanged {
        online: last_wifi_online,
    });

    let mut interval = tokio::time::interval(Duration::from_millis(20));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        if factory_reset_requested {
            println!("coucou-device: PHYSICAL FACTORY RESET confirmed (15s + R-G-G-R) — wiping /data user state!");
            let _ = wipe_user_data_for_factory_reset(data_dir);
            let _ = std::process::Command::new("sync").status();
            tokio::time::sleep(Duration::from_millis(400)).await;
            break;
        }
        if ota_restart_now.load(std::sync::atomic::Ordering::Acquire) {
            println!("coucou-ota: admin-triggered update ready — exiting cleanly so systemd boots new A/B slot!");
            break;
        }

        tokio::select! {
            _ = tokio::signal::ctrl_c() => break,
            Some(ble_ev) = ble_events.recv() => {
                match ble_ev {
                    BlePeripheralEvent::PairingRequested { left, right } => {
                        println!(
                            "  [BLE] Incoming pairing -> displaying 2-color SAS: {} & {} (press Green to confirm)",
                            left.french_name(),
                            right.french_name()
                        );
                        if let Ok(actions) = controller.handle(BoxEvent::BlePairingRequested { left, right }) {
                            dispatch_actions(actions, &ble_ctrl_tx, &mut factory_reset_requested, &node, &peer_addrs);
                        }
                    }
                    BlePeripheralEvent::AdminEnrolled { admin_name, box_name } => {
                        println!("  [BLE] Admin '{admin_name}' enrolled for '{box_name}'");
                    }
                    BlePeripheralEvent::SetupFinished => {
                        println!("  [BLE] Setup finished -> switching box to IdleOnline");
                        controller.finish_ble_onboarding();
                    }
                }
            }
            Some(admin_ev) = admin_rx.recv() => {
                match admin_ev {
                    AdminHookEvent::StartNfcPairing {
                        peer_node_id,
                        color,
                        secondary_color,
                    } => {
                        println!("  [ADMIN] Starting 30s NFC card pairing (color={}, sec={:?})", color.id(), secondary_color.map(coucou_core::protocol::ContactColor::id));
                        let _ = controller.handle(BoxEvent::AdminStartNfcPairing {
                            peer_node_id,
                            color,
                            secondary_color,
                        });
                    }
                    AdminHookEvent::CancelNfcPairing => {
                        println!("  [ADMIN] Cancelled NFC card pairing");
                        let _ = controller.handle(BoxEvent::AdminCancelNfcPairing);
                    }
                    AdminHookEvent::PreviewLedColor {
                        color,
                        secondary_color,
                    } => {
                        println!(
                            "  [ADMIN] Live 4s LED color preview (with smooth fade): {} + {:?}",
                            color.id(),
                            secondary_color.map(coucou_core::protocol::ContactColor::id)
                        );
                        let _ = controller.handle(BoxEvent::AdminPreviewColor {
                            color,
                            secondary_color,
                        });
                    }
                    AdminHookEvent::PeerAddrLearned { peer_node_id, addr_json } => {
                        let peer_hex = hex::encode(peer_node_id);
                        println!("  [ADMIN] Learned remote box iroh address for {}…", &peer_hex[..12]);
                        peer_addrs.insert(peer_hex, addr_json);
                        if let Ok(raw) = serde_json::to_vec_pretty(&peer_addrs) {
                            let _ = coucou_core::storage::write_file_atomic(&peer_addrs_path, &raw);
                        }
                    }
                    AdminHookEvent::TriggerOtaUpdate { reply_tx } => {
                        println!("  [ADMIN] Forced OTA update check requested by parent app");
                        let app_dir_buf = app_dir.to_path_buf();
                        let restart_flag = Arc::clone(&ota_restart_now);
                        tokio::spawn(async move {
                            let res = crate::ota_updater::trigger_ota_check_now(&app_dir_buf).await;
                            let should_restart = matches!(
                                &res,
                                coucou_core::protocol::AdminResult::OtaUpdateResult {
                                    status: coucou_core::protocol::OtaUpdateStatus::Updating,
                                    ..
                                }
                            );
                            let _ = reply_tx.send(res);
                            if should_restart {
                                // Let the iroh reply flush cleanly to the iPhone before restarting systemd unit.
                                tokio::time::sleep(Duration::from_millis(1500)).await;
                                restart_flag.store(true, std::sync::atomic::Ordering::Release);
                            }
                        });
                    }
                    AdminHookEvent::TimezoneUpdated(tz) => {
                        controller.clock_mut().force_refresh_timezone();
                        println!("  [ADMIN] Box timezone updated to '{tz}'");
                    }
                    AdminHookEvent::SettingsUpdated => {
                        controller.invalidate_settings_cache();
                    }
                }
            }
            Some(uid_opt) = nfc_rx.recv() => {
                match uid_opt {
                    Some(uid) => {
                        nfc_miss_streak = 0;
                        let is_new_tap = last_uid.as_deref() != Some(uid.as_str());
                        if is_new_tap {
                            match controller.store().resolve_nfc_card(&uid) {
                                Ok(Some(peer)) => {
                                    println!("  [NFC] Card placed: {uid} -> {} ({})", peer.display_name, peer.color.id());
                                }
                                _ => {
                                    println!("  [NFC] Unassigned card placed: {uid}");
                                }
                            }
                        }
                        last_uid = Some(uid.clone());
                        if let Ok(actions) = controller.handle(BoxEvent::NfcCardPresent { uid }) {
                            dispatch_actions(actions, &ble_ctrl_tx, &mut factory_reset_requested, &node, &peer_addrs);
                        }
                    }
                    None => {
                        if last_uid.is_some() {
                            nfc_miss_streak = nfc_miss_streak.saturating_add(1);
                            if nfc_miss_streak >= NFC_REMOVE_MISS_THRESHOLD
                                && let Some(old_uid) = last_uid.take()
                            {
                                nfc_miss_streak = 0;
                                println!("  [NFC] Card removed: {old_uid} (20s grace)");
                                let _ = controller.handle(BoxEvent::NfcCardRemoved);
                            }
                        }
                    }
                }
            }
            _ = interval.tick() => {
                tick_count = tick_count.wrapping_add(1);
                let now_ms = loop_start.elapsed().as_millis() as u64;

                // 1. Poll debounced arcade buttons every 20 ms
                let (red_edge, green_edge) = buttons.poll(now_ms);
                if let Some(pressed) = red_edge {
                    println!("  [BTN] Red (Parler): {}", if pressed { "PRESSED" } else { "RELEASED" });
                    if let Ok(actions) = controller.handle(if pressed { BoxEvent::RedPressed } else { BoxEvent::RedReleased }) {
                        dispatch_actions(actions, &ble_ctrl_tx, &mut factory_reset_requested, &node, &peer_addrs);
                    }
                }
                if let Some(pressed) = green_edge {
                    println!("  [BTN] Green (Écouter): {}", if pressed { "PRESSED" } else { "RELEASED" });
                    if let Ok(actions) = controller.handle(if pressed { BoxEvent::GreenPressed } else { BoxEvent::GreenReleased }) {
                        dispatch_actions(actions, &ble_ctrl_tx, &mut factory_reset_requested, &node, &peer_addrs);
                    }
                }

                // 2. Detect newly arrived E2EE voice messages every 400 ms -> chime + LED comet!
                if tick_count % 20 == 0
                    && let Ok(unread_msgs) = controller.store().list_unread_inbox(None)
                {
                    for msg in unread_msgs {
                        if seen_unread.insert(msg.msg_id) {
                            let color = controller
                                .store()
                                .get_peer(&msg.peer_node_id)
                                .ok()
                                .flatten()
                                .map(|p| p.color)
                                .unwrap_or(coucou_core::protocol::ContactColor::Prairie);
                            println!(
                                "  [INBOX] New E2EE voice {} from {}… (color={})",
                                msg.msg_id,
                                &hex::encode(msg.peer_node_id)[..12],
                                color.id()
                            );
                            let _ = controller.handle(BoxEvent::IncomingVoiceArrived {
                                sender_id: msg.peer_node_id,
                                color,
                            });
                        }
                    }
                }

                // 3. Advance state machine timers & silky 50 Hz LED animations every 20 ms!
                if let Ok(actions) = controller.handle(BoxEvent::Tick) {
                    dispatch_actions(actions, &ble_ctrl_tx, &mut factory_reset_requested, &node, &peer_addrs);
                }

                // 4. Pet systemd WATCHDOG=1 directly from the main hardware loop every 10 s (500 ticks)
                //    so a deadlock in GPIO/SPI/controller triggers automatic systemd recovery!
                if tick_count % 500 == 0 {
                    sd_notify::notify_watchdog();
                }

                // 5. Monitor wlan0 operstate every 15 s (750 ticks) so IdleOfflineAmber reflects Wi-Fi drops
                if tick_count % 750 == 0 {
                    let online = is_wlan0_online();
                    if online != last_wifi_online {
                        last_wifi_online = online;
                        println!("  [WIFI] Link state changed -> online={online}");
                        let _ = controller.handle(BoxEvent::WifiStatusChanged { online });
                    }
                }

                // 6. Capped exponential outbox retry for Box <-> Box / direct peers when online
                if last_wifi_online && Instant::now() >= next_outbox_retry_at {
                    let pending_count = controller.store().pending_outbox_count().unwrap_or(0);
                    if pending_count > 0
                        && let Ok(peers) = controller.store().list_active_peers()
                    {
                        let delay = outbox_backoff.next_delay();
                        next_outbox_retry_at = Instant::now() + delay;
                        let now_utc = now_utc_secs_fast();
                        for peer in peers {
                            let peer_hex = hex::encode(peer.node_id);
                            let target_addr = peer_addrs
                                .get(&peer_hex)
                                .and_then(|json| serde_json::from_str::<iroh::EndpointAddr>(json).ok())
                                .or_else(|| {
                                    iroh::EndpointId::from_bytes(&peer.node_id)
                                        .ok()
                                        .map(iroh::EndpointAddr::new)
                                });
                            if let Some(addr) = target_addr {
                                let n = Arc::clone(&node);
                                let pid = peer.node_id;
                                tokio::spawn(async move {
                                    let _ = n.flush_outbox(&addr, &pid, now_utc).await;
                                });
                            }
                        }
                    } else {
                        outbox_backoff.reset();
                        next_outbox_retry_at = Instant::now() + Duration::from_secs(15);
                    }
                }

                // Track continuous Idle duration (check every 100 ms) so staged OTA restarts only when untouched >= 5 min.
                if tick_count % 5 == 0 {
                    if matches!(controller.state(), crate::state_machine::BoxState::Idle) {
                        let since = *idle_since.get_or_insert_with(Instant::now);
                        if ota_restart_pending.load(std::sync::atomic::Ordering::Acquire)
                            && since.elapsed() >= Duration::from_secs(crate::ota_updater::OTA_IDLE_MIN_SECS)
                        {
                            println!(
                                "coucou-ota: box idle >= {} s — exiting cleanly so systemd boots new A/B slot!",
                                crate::ota_updater::OTA_IDLE_MIN_SECS
                            );
                            break;
                        }
                    } else {
                        idle_since = None;
                    }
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

    #[test]
    fn utc_offset_parser_handles_positive_negative_and_invalid_offsets() {
        assert_eq!(parse_utc_offset_hhmm("+0100\n"), Some(3600));
        assert_eq!(parse_utc_offset_hhmm("+0200"), Some(7200));
        assert_eq!(parse_utc_offset_hhmm("-0500"), Some(-18000));
        assert_eq!(parse_utc_offset_hhmm("+0530"), Some(19800));
        assert_eq!(parse_utc_offset_hhmm("+0000"), Some(0));
        assert_eq!(parse_utc_offset_hhmm("UTC"), None);
        assert_eq!(parse_utc_offset_hhmm("+2500"), None);
    }
}
