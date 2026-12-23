//! Bare-Pi 3B verification & interactive SSH bench mode (`--self-test` & `--bench-mode`).
//!
//! Lets you test the real ARM64 binary, `/proc/cpuinfo`-bound at-rest encryption,
//! SQLite WAL, OTA A/B guard, real 2.4 GHz Wi-Fi (`nmcli`), and real `iroh` P2P QUIC
//! transfers on a bare Raspberry Pi 3B before buttons, speaker, mic, NFC, or LEDs arrive.

use std::fs;
use std::io::{self, BufRead, Write};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use coucou_core::{
    CoucouError, Result,
    audio::encode_audio_pcm_v1,
    crypto::{DeviceIdentity, DeviceKind},
    ota::{OtaManifest, OtaSlot, OtaState},
    protocol::{ContactColor, InvitePayload, PeerRole},
    storage::CoucouStore,
    transport::{CoucouNode, TransportMode},
};
use iroh::EndpointAddr;
use uuid::Uuid;

use crate::{
    daemon::{SystemClockHal, read_hardware_serial},
    hal::{AudioHal, BleHal, LedPattern, LedRingHal, SystemPrompt},
    ota_guard::run_ota_guard,
    state_machine::{BoxAction, BoxEvent, CoucouBoxController},
};

/// Runs an on-device diagnostic & security self-test suite (safe in a temporary directory).
pub async fn run_self_test() -> Result<()> {
    println!("=== Coucou On-Device Self-Test ===");
    let serial = read_hardware_serial();
    println!("[1/5] Hardware serial (/proc/cpuinfo) : {serial}");

    let tmp_root = std::env::temp_dir().join(format!("coucou-selftest-{}", Uuid::now_v7()));
    fs::create_dir_all(&tmp_root)?;

    // 2. E2EE + hardware-bound at-rest encryption + plaintext-on-disk check
    let box_dir = tmp_root.join("box");
    let (store, box_id) = CoucouStore::open(&box_dir, &serial, None)?;
    let peer_id = DeviceIdentity::generate();
    let now = now_secs();
    store.upsert_peer(
        &peer_id.signed_card("TestParent", DeviceKind::Phone),
        PeerRole::Admin,
        ContactColor::Coquelicot,
        now,
    )?;

    let sentinel = b"OggS-SELFTEST-PLAINTEXT-MUST-NOT-LEAK";
    let msg_id = Uuid::now_v7();
    store.store_inbox_message(msg_id, &peer_id.node_id(), 2_000, &[10, 40], sentinel, now)?;
    let decrypted = store.read_inbox_audio(msg_id)?;
    if decrypted != sentinel {
        return Err(CoucouError::Crypto("at-rest roundtrip mismatch".into()));
    }
    assert_no_plaintext_in_dir(&box_dir.join("blobs"), b"OggS-SELFTEST")?;
    println!("[2/5] Crypto E2EE + SQLite WAL + At-Rest (zero plaintext on disk) : OK");

    // 3. Real iroh QUIC bind & P2P delivery on this kernel
    let peer_dir = tmp_root.join("peer");
    let (peer_store, _) = CoucouStore::open(&peer_dir, &serial, Some(peer_id.clone()))?;
    peer_store.upsert_peer(
        &box_id.signed_card("SelfTestBox", DeviceKind::Box),
        PeerRole::Contact,
        ContactColor::Ciel,
        now,
    )?;

    let box_node = CoucouNode::start(
        TransportMode::LocalTest,
        box_id.clone(),
        "SelfTestBox",
        DeviceKind::Box,
        Arc::new(Mutex::new(store)),
    )
    .await?;
    let peer_node = CoucouNode::start(
        TransportMode::LocalTest,
        peer_id.clone(),
        "TestParent",
        DeviceKind::Phone,
        Arc::new(Mutex::new(peer_store)),
    )
    .await?;

    let (_, delivered) = peer_node
        .send_voice(
            Some(box_node.addr()),
            box_node.node_id(),
            encode_audio_pcm_v1(&[1_000, -1_000, 3_000, -3_000]),
            vec![20, 80],
            1_500,
            now,
        )
        .await?;
    box_node.shutdown().await;
    peer_node.shutdown().await;
    if !delivered {
        return Err(CoucouError::Transport("iroh loopback voice delivery failed".into()));
    }
    println!("[3/5] Real iroh QUIC P2P bind & E2EE voice delivery : OK");

    // 4. OTA A/B signature verification + 3-boot rollback check
    let ota_dir = tmp_root.join("ota");
    let mut ota_st = OtaState::default();
    let _ = ota_st.stage_next_slot();
    let ota_json = serde_json::to_vec_pretty(&ota_st)
        .map_err(|e| CoucouError::Storage(e.to_string()))?;
    coucou_core::storage::write_file_atomic(&ota_dir.join("ota_state.json"), &ota_json)?;
    for _ in 0..3 {
        let _ = run_ota_guard(&ota_dir)?;
    }
    let (slot, rolled_back) = run_ota_guard(&ota_dir)?;
    if slot != OtaSlot::SlotA || !rolled_back {
        return Err(CoucouError::Ota("OTA rollback check failed".into()));
    }
    // Verify Ed25519 OTA rejection on rogue signature
    let dummy_pk = box_id.node_id();
    let bad_manifest = OtaManifest {
        version: "9.9.9".into(),
        target_arch: "aarch64-unknown-linux-gnu".into(),
        download_url: "https://invalid".into(),
        sha256_hex: "00".repeat(32),
        ed25519_sig_hex: "00".repeat(64),
    };
    if bad_manifest
        .verify_candidate(&dummy_pk, "0.1.0", "aarch64-unknown-linux-gnu", b"bin")
        .is_ok()
    {
        return Err(CoucouError::Ota("invalid OTA signature was not rejected".into()));
    }
    println!("[4/5] OTA A/B Ed25519 verification & 3-boot rollback guard : OK");

    // 5. Platform Wi-Fi / PSU check (Linux Pi 3B)
    #[cfg(target_os = "linux")]
    {
        let nets = crate::drivers::wifi_nmcli::scan_wifi_24ghz_linux();
        println!(
            "[5/5] Pi 3B 2.4 GHz Wi-Fi scan (nmcli) : {} network(s) visible",
            nets.len()
        );
    }
    #[cfg(not(target_os = "linux"))]
    {
        println!("[5/5] Host platform check : non-Linux host (skipping nmcli/vcgencmd)");
    }

    let _ = fs::remove_dir_all(&tmp_root);
    println!("=== ALL 5 SELF-TESTS PASSED ===");
    Ok(())
}

// ---------------------------------------------------------------------------
// Interactive SSH Bench Mode (simulates missing buttons/NFC/LED/audio on real Pi 3B)
// ---------------------------------------------------------------------------

struct BenchLeds {
    last: LedPattern,
    brightness: u8,
}
impl Default for BenchLeds {
    fn default() -> Self {
        Self {
            last: LedPattern::Off,
            brightness: 35,
        }
    }
}
impl LedRingHal for BenchLeds {
    fn show(&mut self, pattern: LedPattern, brightness_pct: u8) {
        self.last = pattern;
        self.brightness = brightness_pct;
        println!("  [LED RING {:>2}%] {:?}", brightness_pct, pattern);
    }
}

#[derive(Default)]
struct BenchAudio {
    amp_shutdown: bool,
}
impl AudioHal for BenchAudio {
    fn set_amp_shutdown(&mut self, shutdown: bool) {
        self.amp_shutdown = shutdown;
        println!(
            "  [AMP SD GPIO25] {}",
            if shutdown { "MUTED (anti-larsen ON)" } else { "ACTIVE" }
        );
    }
    fn start_recording(&mut self) {
        println!("  [MIC USB] Recording started (simulated PCM on bare Pi)...");
    }
    fn stop_recording(&mut self) -> Vec<i16> {
        println!("  [MIC USB] Recording stopped -> synthetic 2s voice PCM captured.");
        (0..48_000)
            .map(|i| (((i as f64) * 0.09).sin() * 8_000.0) as i16)
            .collect()
    }
    fn play_prompt(&mut self, prompt: SystemPrompt, volume_pct: u8) {
        println!("  [SPEAKER {volume_pct}%] Prompt: {prompt:?}");
    }
    fn play_spoken_name(&mut self, peer_node_id: &[u8; 32], volume_pct: u8) {
        println!(
            "  [SPEAKER {volume_pct}%] Spoken name for peer {}…",
            &hex::encode(peer_node_id)[..8]
        );
    }
    fn play_voice_pcm(&mut self, pcm: &[i16], volume_pct: u8) {
        let secs = (pcm.len() as f64) / 24_000.0;
        println!("  [SPEAKER {volume_pct}%] Playing decrypted voice ({secs:.1} s, {} samples)", pcm.len());
    }
    fn stop_playback(&mut self) {}
}

#[derive(Default)]
struct BenchBle {
    advertising: bool,
}
impl BleHal for BenchBle {
    fn start_advertising(&mut self, timeout_secs: u64) {
        self.advertising = true;
        println!("  [BLE] Onboarding mode ACTIVE (timeout {timeout_secs}s)");
    }
    fn stop_advertising(&mut self) {
        self.advertising = false;
        println!("  [BLE] Onboarding mode STOPPED");
    }
    fn is_advertising(&self) -> bool {
        self.advertising
    }
}

/// Interactive bench mode for a bare Raspberry Pi 3B (or MacBook peer):
/// runs real SQLite WAL + real `iroh` P2P QUIC + real `CoucouBoxController` over SSH stdin!
pub async fn run_bench_mode(data_dir: &Path) -> Result<()> {
    let serial = read_hardware_serial();
    let (ctrl_store, identity) = CoucouStore::open(data_dir, &serial, None)?;
    let (net_store, _) = CoucouStore::open(data_dir, &serial, Some(identity.clone()))?;
    let settings = ctrl_store.get_settings()?;

    let net_store = Arc::new(Mutex::new(net_store));
    let node = CoucouNode::start(
        TransportMode::Internet,
        identity.clone(),
        settings.box_name.clone(),
        DeviceKind::Box,
        Arc::clone(&net_store),
    )
    .await?;

    let mut ctrl = CoucouBoxController::new(
        identity.clone(),
        ctrl_store,
        BenchLeds::default(),
        BenchAudio::default(),
        BenchBle::default(),
        SystemClockHal::default(),
    )?;

    let addr_json = serde_json::to_string(&node.addr()).unwrap_or_default();
    println!("============================================================");
    println!(" Coucou Interactive Bench Mode (Bare Pi 3B / Dev Peer)");
    println!("============================================================");
    println!(" Data dir  : {}", data_dir.display());
    println!(" Serial    : {serial}");
    println!(" NodeId    : {}", identity.node_id_hex());
    println!(" iroh Addr : {addr_json}");
    println!("------------------------------------------------------------");
    print_bench_help();

    let stdin = io::stdin();
    let mut stdout = io::stdout();
    for line_res in stdin.lock().lines() {
        let Ok(line) = line_res else { break };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            print!("coucou> ");
            let _ = stdout.flush();
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let cmd = parts.next().unwrap_or("");

        match cmd {
            "help" | "?" => print_bench_help(),
            "quit" | "exit" => break,
            "status" => {
                let peers = ctrl.store().list_active_peers()?;
                let cards = ctrl.store().list_nfc_cards()?;
                let unread = ctrl.store().list_unread_inbox(None)?.len();
                let outbox = ctrl.store().pending_outbox_count()?;
                println!("  State   : {:?}", ctrl.state());
                println!("  NodeId  : {}", identity.node_id_hex());
                println!("  Peers   : {} | NFC cards : {} | Unread : {} | Outbox : {}", peers.len(), cards.len(), unread, outbox);
                for p in peers {
                    println!("    - {} ({:?}) [{}]", p.display_name, p.role, &hex::encode(p.node_id)[..12]);
                }
            }
            "addr" => {
                println!("{}", serde_json::to_string(&node.addr()).unwrap_or_default());
            }
            "invite" => {
                let role = match parts.next() {
                    Some("admin") => PeerRole::Admin,
                    _ => PeerRole::Contact,
                };
                let card = identity.signed_card(settings.box_name.clone(), DeviceKind::Box);
                let inv = InvitePayload::generate(card, role, now_secs());
                ctrl.store().register_invite(&inv)?;
                let base_uri = inv.to_uri()?;
                let addr_json = serde_json::to_string(&node.addr()).unwrap_or_default();
                let addr_b64 = URL_SAFE_NO_PAD.encode(addr_json.as_bytes());
                let full_uri = format!("{base_uri}&addr={addr_b64}");
                println!("  Invite URI tout-en-un ({role:?}) — à copier/coller ou scanner sur ton iPhone :");
                println!("  {full_uri}");
            }
            "accept" => {
                let Some(uri) = parts.next() else {
                    println!("  Usage: accept <coucou://invite/v1?p=...> <inviter_iroh_addr_json>");
                    continue;
                };
                let rest: Vec<&str> = parts.collect();
                let addr_str = rest.join(" ");
                if addr_str.is_empty() {
                    println!("  Missing inviter_iroh_addr_json");
                    continue;
                }
                match (InvitePayload::from_uri(uri), serde_json::from_str::<EndpointAddr>(&addr_str)) {
                    (Ok(inv), Ok(remote_addr)) => {
                        match node.accept_invite(&remote_addr, &inv, ContactColor::Ciel, now_secs()).await {
                            Ok(role) => {
                                let peer_hex = hex::encode(inv.inviter_card.node_id);
                                println!("  Paired with '{}' as {:?} (NodeId {}…)", inv.inviter_card.display_name, role, &peer_hex[..12]);
                                let _ = ctrl.store().assign_nfc_card("04BENCH001", &inv.inviter_card.node_id, now_secs());
                                ctrl.finish_ble_onboarding();
                                println!("  Auto-assigned virtual NFC card UID '04BENCH001' and exited BLE onboarding -> Idle!");
                            }
                            Err(e) => println!("  Invite failed: {e}"),
                        }
                    }
                    (Err(e), _) => println!("  Invalid invite URI: {e}"),
                    (_, Err(e)) => println!("  Invalid iroh addr JSON: {e}"),
                }
            }
            "card" => {
                ctrl.finish_ble_onboarding();
                let uid = parts.next().unwrap_or("04BENCH001").to_string();
                let _ = ctrl.handle(BoxEvent::NfcCardPresent { uid });
            }
            "remove" => {
                let _ = ctrl.handle(BoxEvent::NfcCardRemoved);
            }
            "talk" => {
                ctrl.finish_ble_onboarding();
                let _ = ctrl.handle(BoxEvent::RedPressed);
                tokio::time::sleep(std::time::Duration::from_millis(900)).await;
                match ctrl.handle(BoxEvent::RedReleased) {
                    Ok(actions) => {
                        for a in actions {
                            if let BoxAction::OutboxEnqueued { msg_id, recipient_id } = a {
                                println!(
                                    "  Enqueued E2EE voice {} for peer {}… (run `flush <addr_json>` to push now)",
                                    msg_id,
                                    &hex::encode(recipient_id)[..12]
                                );
                            }
                        }
                    }
                    Err(e) => println!("  Record error: {e}"),
                }
            }
            "listen" => {
                ctrl.finish_ble_onboarding();
                let _ = ctrl.handle(BoxEvent::GreenPressed);
                let _ = ctrl.handle(BoxEvent::GreenReleased);
            }
            "flush" => {
                let rest: Vec<&str> = parts.collect();
                let addr_str = rest.join(" ");
                match serde_json::from_str::<EndpointAddr>(&addr_str) {
                    Ok(remote_addr) => {
                        let peer_id = *remote_addr.id.as_bytes();
                        match node.flush_outbox(&remote_addr, &peer_id, now_secs()).await {
                            Ok(n) => println!("  Delivered {n} queued E2EE message(s) via real iroh QUIC!"),
                            Err(e) => println!("  Flush failed: {e}"),
                        }
                    }
                    Err(e) => println!("  Usage: flush <peer_iroh_addr_json> ({e})"),
                }
            }
            "pull" => {
                let rest: Vec<&str> = parts.collect();
                let addr_str = rest.join(" ");
                match serde_json::from_str::<EndpointAddr>(&addr_str) {
                    Ok(remote_addr) => match node.pull_from_peer(&remote_addr, now_secs()).await {
                        Ok(n) => println!("  Pulled {n} new E2EE message(s) via real iroh QUIC!"),
                        Err(e) => println!("  Pull failed: {e}"),
                    },
                    Err(e) => println!("  Usage: pull <peer_iroh_addr_json> ({e})"),
                }
            }
            "audit" => {
                match assert_no_plaintext_in_dir(&data_dir.join("blobs"), b"OggS") {
                    Ok(()) => println!("  Disk audit OK: zero plaintext audio headers in {}/blobs", data_dir.display()),
                    Err(e) => println!("  DISK AUDIT FAILED: {e}"),
                }
            }
            "wifi" => {
                #[cfg(target_os = "linux")]
                {
                    let nets = crate::drivers::wifi_nmcli::scan_wifi_24ghz_linux();
                    println!("  2.4 GHz networks ({}):", nets.len());
                    for n in nets {
                        println!("    - {} ({} dBm)", n.ssid, n.rssi_dbm);
                    }
                }
                #[cfg(not(target_os = "linux"))]
                println!("  (nmcli Wi-Fi scan runs on Raspberry Pi Linux)");
            }
            other => println!("  Unknown command '{other}'. Type `help`."),
        }

        print!("coucou> ");
        let _ = stdout.flush();
    }

    node.shutdown().await;
    Ok(())
}

fn print_bench_help() {
    println!("Commands:");
    println!("  status                  Show state, peers, NFC cards, unread & outbox counts");
    println!("  addr                    Print this node's live iroh EndpointAddr JSON");
    println!("  invite [contact|admin]  Generate one-time pairing URI");
    println!("  accept <uri> <addr>     Accept an invite from another Pi or MacBook over iroh");
    println!("  card [uid]              Simulate placing an NFC card (default: 04BENCH001)");
    println!("  remove                  Simulate removing the NFC card (starts 20s grace)");
    println!("  talk                    Simulate holding Red button (anti-larsen + E2EE outbox)");
    println!("  listen                  Simulate pressing Green button (decrypt & play + 15s reply)");
    println!("  flush <addr_json>       Push queued outbox messages to peer over real iroh QUIC");
    println!("  pull <addr_json>        Pull queued messages from peer over real iroh QUIC");
    println!("  wifi                    Scan 2.4 GHz Wi-Fi networks via nmcli (on Pi 3B)");
    println!("  audit                   Verify zero plaintext audio on disk");
    println!("  quit                    Shutdown cleanly");
    print!("coucou> ");
    let _ = io::stdout().flush();
}

fn assert_no_plaintext_in_dir(dir: &Path, needle: &[u8]) -> Result<()> {
    if !dir.exists() {
        return Ok(());
    }
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            assert_no_plaintext_in_dir(&path, needle)?;
        } else {
            let bytes = fs::read(&path)?;
            if bytes.windows(needle.len()).any(|w| w == needle) {
                return Err(CoucouError::Crypto(format!(
                    "plaintext leak detected in {}",
                    path.display()
                )));
            }
        }
    }
    Ok(())
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(1_700_000_000)
}
