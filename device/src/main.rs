//! Entrypoint for the `coucou-device` Raspberry Pi 3B embedded daemon & hardware test CLI.
//!
//! Supported invocations:
//! - `coucou-device --version`
//! - `coucou-device --self-test` (runs full on-device crypto/WAL/iroh/OTA/Wi-Fi self-test on bare Pi 3B)
//! - `coucou-device --bench-mode --data-dir /tmp/coucou-bench` (interactive SSH bench simulating missing buttons/NFC/LED/audio)
//! - `coucou-device --ota-guard <app_dir>` (systemd `ExecStartPre` rollback guard)
//! - `coucou-device --print-setup-qr --data-dir /data` (persists & prints underside QR URI)
//! - `coucou-device --hw-test leds|nfc|buttons|wifi` (matches `hardware/WIRING.md` bring-up checklist)
//! - `coucou-device --data-dir /data` (runs the embedded daemon)

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;

use coucou_core::{
    ble::BoxSetupQr,
    storage::{CoucouStore, write_file_atomic},
};
use coucou_device::{daemon::read_hardware_serial, ota_guard::run_ota_guard};

fn main() -> ExitCode {
    let args: Vec<String> = env::args().collect();

    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("coucou-device v{}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }

    if let Some(pos) = args.iter().position(|a| a == "--ota-guard") {
        let app_dir = args
            .get(pos + 1)
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/data/app"));
        match run_ota_guard(&app_dir) {
            Ok((slot, rolled_back)) => {
                if rolled_back {
                    eprintln!(
                        "coucou-ota-guard: ROLLBACK triggered -> active slot is now {}",
                        slot.dir_name()
                    );
                } else {
                    println!("coucou-ota-guard: active slot {}", slot.dir_name());
                }
                return ExitCode::SUCCESS;
            }
            Err(e) => {
                eprintln!("coucou-ota-guard failed: {e}");
                return ExitCode::FAILURE;
            }
        }
    }

    if args.iter().any(|a| a == "--self-test") {
        let rt = match tokio::runtime::Runtime::new() {
            Ok(rt) => rt,
            Err(e) => {
                eprintln!("coucou-device: failed to start async runtime: {e}");
                return ExitCode::FAILURE;
            }
        };
        return match rt.block_on(coucou_device::bench::run_self_test()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("SELF-TEST FAILED: {e}");
                ExitCode::FAILURE
            }
        };
    }

    if args.iter().any(|a| a == "--bench-mode") {
        let data_dir = args
            .iter()
            .position(|a| a == "--data-dir")
            .and_then(|pos| args.get(pos + 1))
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/tmp/coucou-bench"));
        let rt = match tokio::runtime::Runtime::new() {
            Ok(rt) => rt,
            Err(e) => {
                eprintln!("coucou-device: failed to start async runtime: {e}");
                return ExitCode::FAILURE;
            }
        };
        return match rt.block_on(coucou_device::bench::run_bench_mode(&data_dir)) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("BENCH MODE ERROR: {e}");
                ExitCode::FAILURE
            }
        };
    }

    if args.iter().any(|a| a == "--print-setup-qr") {
        let data_dir = args
            .iter()
            .position(|a| a == "--data-dir")
            .and_then(|pos| args.get(pos + 1))
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/data"));
        return print_or_create_setup_qr(&data_dir);
    }

    if let Some(pos) = args.iter().position(|a| a == "--assign-nfc") {
        let uid = args.get(pos + 1).cloned().unwrap_or_default();
        let data_dir = args
            .iter()
            .position(|a| a == "--data-dir")
            .and_then(|p| args.get(p + 1))
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/data"));
        return assign_nfc_to_first_peer(&data_dir, &uid);
    }

    if let Some(pos) = args.iter().position(|a| a == "--hw-test") {
        let target = args.get(pos + 1).map(String::as_str).unwrap_or("help");
        return run_hw_test(target);
    }

    if let Some(pos) = args.iter().position(|a| a == "--data-dir") {
        let data_dir = args
            .get(pos + 1)
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/data"));
        let app_dir = data_dir.join("app");
        let rt = match tokio::runtime::Runtime::new() {
            Ok(rt) => rt,
            Err(e) => {
                eprintln!("coucou-device: failed to start async runtime: {e}");
                return ExitCode::FAILURE;
            }
        };
        return match rt.block_on(coucou_device::daemon::run_daemon(&data_dir, &app_dir)) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("coucou-device daemon error: {e}");
                ExitCode::FAILURE
            }
        };
    }

    println!(
        "coucou-device v{} — embedded daemon ready.\n\
         Usage:\n\
         \x20 coucou-device --self-test\n\
         \x20 coucou-device --bench-mode --data-dir /tmp/coucou-bench\n\
         \x20 coucou-device --ota-guard /data/app\n\
         \x20 coucou-device --print-setup-qr --data-dir /data\n\
         \x20 coucou-device --hw-test leds|nfc|buttons|wifi\n\
         \x20 coucou-device --data-dir /data",
        env!("CARGO_PKG_VERSION")
    );
    ExitCode::SUCCESS
}

/// Generates (once) or reloads `/data/identity/setup_qr.secret` and prints the underside QR URI.
fn print_or_create_setup_qr(data_dir: &PathBuf) -> ExitCode {
    let serial = read_hardware_serial();
    let (_store, identity) = match CoucouStore::open(data_dir, &serial, None) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("Failed to open Coucou store at {}: {e}", data_dir.display());
            return ExitCode::FAILURE;
        }
    };
    let secret_path = data_dir.join("identity/setup_qr.secret");
    let secret: [u8; 16] = if secret_path.exists() {
        match fs::read(&secret_path).ok().and_then(|b| b.try_into().ok()) {
            Some(s) => s,
            None => {
                eprintln!("Corrupt setup_qr.secret at {}", secret_path.display());
                return ExitCode::FAILURE;
            }
        }
    } else {
        let short = &identity.node_id_hex()[..4].to_ascii_uppercase();
        let fresh = BoxSetupQr::generate(format!("Coucou-{short}"), &identity);
        if let Err(e) = write_file_atomic(&secret_path, &fresh.secret) {
            eprintln!("Failed to save setup_qr.secret: {e}");
            return ExitCode::FAILURE;
        }
        fresh.secret
    };

    let short = &identity.node_id_hex()[..4].to_ascii_uppercase();
    let qr = BoxSetupQr {
        ble_name: format!("Coucou-{short}"),
        box_x25519_pk: identity.x25519_public_bytes(),
        secret,
    };
    println!("=== Coucou Box Setup QR (stick underneath Teko 215P.5) ===");
    println!("BLE Name : {}", qr.ble_name);
    println!("NodeId   : {}", identity.node_id_hex());
    println!("QR URI   : {}", qr.to_uri());
    ExitCode::SUCCESS
}

/// Binds a physical NFC card UID (e.g. `8995BEE6`) to the first paired peer in `data_dir`.
fn assign_nfc_to_first_peer(data_dir: &PathBuf, uid: &str) -> ExitCode {
    let uid = uid.trim().to_ascii_uppercase();
    if uid.is_empty() {
        eprintln!("Usage: coucou-device --assign-nfc <UID> --data-dir /data");
        return ExitCode::FAILURE;
    }
    let serial = read_hardware_serial();
    let (store, _identity) = match CoucouStore::open(data_dir, &serial, None) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("Failed to open Coucou store at {}: {e}", data_dir.display());
            return ExitCode::FAILURE;
        }
    };
    let peers = match store.list_active_peers() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("Failed to list peers: {e}");
            return ExitCode::FAILURE;
        }
    };
    // Prefer an Admin peer (e.g. parent iPhone), otherwise first active peer.
    let target = peers
        .iter()
        .find(|p| p.role == coucou_core::protocol::PeerRole::Admin)
        .or_else(|| peers.first());
    let Some(peer) = target else {
        eprintln!(
            "No paired peer found in {}. Pair your iPhone first using --bench-mode `invite admin`.",
            data_dir.display()
        );
        return ExitCode::FAILURE;
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(1_700_000_000);
    if let Err(e) = store.assign_nfc_card(&uid, &peer.node_id, now) {
        eprintln!("Failed to assign NFC card: {e}");
        return ExitCode::FAILURE;
    }
    println!(
        "NFC card '{}' assigned to '{}' ({:?}, color={})!",
        uid,
        peer.display_name,
        peer.role,
        peer.color.id()
    );
    ExitCode::SUCCESS
}

#[cfg(target_os = "linux")]
fn run_hw_test(target: &str) -> ExitCode {
    use coucou_core::protocol::ContactColor;
    use coucou_device::drivers::{
        gpio_buttons::LinuxGpioButtons,
        pn532_i2c::LinuxPn532I2c,
        ws2812_spi::{LinuxWs2812Spi, render_pattern_pixels},
    };
    use coucou_device::hal::LedPattern;
    use std::thread;
    use std::time::{Duration, Instant};

    match target {
        "leds" => match LinuxWs2812Spi::open() {
            Ok(mut ring) => {
                println!("Testing 12x WS2812B ring at 35% brightness across all 8 Coucou colors...");
                for color in ContactColor::ALL {
                    println!("  -> {}", color.id());
                    let px = render_pattern_pixels(LedPattern::CardSelected { color }, 0);
                    let _ = ring.write_pixels(&px, 35);
                    thread::sleep(Duration::from_millis(600));
                }
                let _ = ring.write_pixels(&render_pattern_pixels(LedPattern::Off, 0), 0);
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("LED test failed: {e}");
                ExitCode::FAILURE
            }
        },
        "nfc" => match LinuxPn532I2c::open() {
            Ok(mut nfc) => {
                println!("PN532 I2C initialized (0x24). Tap an NTAG215 card within 15 s...");
                let start = Instant::now();
                while start.elapsed() < Duration::from_secs(15) {
                    if let Ok(Some(uid)) = nfc.poll_uid() {
                        println!("Card detected! UID = {uid}");
                        return ExitCode::SUCCESS;
                    }
                    thread::sleep(Duration::from_millis(120));
                }
                eprintln!("No card detected within 15 s.");
                ExitCode::FAILURE
            }
            Err(e) => {
                eprintln!("PN532 NFC test failed: {e}");
                ExitCode::FAILURE
            }
        },
        "buttons" => match LinuxGpioButtons::open() {
            Ok(mut btns) => {
                println!("Monitoring Red (GPIO 17) & Green (GPIO 27) for 15 s...");
                let start = Instant::now();
                while start.elapsed() < Duration::from_secs(15) {
                    let ms = start.elapsed().as_millis() as u64;
                    let (r, g) = btns.poll(ms);
                    if let Some(pressed) = r {
                        println!("  Red (Parler): {}", if pressed { "PRESSED" } else { "RELEASED" });
                    }
                    if let Some(pressed) = g {
                        println!("  Green (Écouter): {}", if pressed { "PRESSED" } else { "RELEASED" });
                    }
                    thread::sleep(Duration::from_millis(5));
                }
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("GPIO button test failed: {e}");
                ExitCode::FAILURE
            }
        },
        "wifi" => {
            println!("Scanning 2.4 GHz Wi-Fi networks via nmcli...");
            let nets = coucou_device::drivers::wifi_nmcli::scan_wifi_24ghz_linux();
            for n in nets {
                println!(
                    "  - {} ({} dBm, {})",
                    n.ssid,
                    n.rssi_dbm,
                    if n.secured { "secured" } else { "open" }
                );
            }
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("Unknown --hw-test target '{target}'. Use: leds | nfc | buttons | wifi");
            ExitCode::FAILURE
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn run_hw_test(target: &str) -> ExitCode {
    println!(
        "Hardware test '{target}' requires Raspberry Pi Linux GPIO/I2C/SPI.\n\
         On macOS, run `make sim` to launch CoucouSimulator.app or `make test` for pure-Rust encoder tests."
    );
    ExitCode::SUCCESS
}
