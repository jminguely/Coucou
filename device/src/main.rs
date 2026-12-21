//! Entrypoint for the `coucou-device` Raspberry Pi 3B embedded daemon & hardware test CLI.
//!
//! Supported invocations:
//! - `coucou-device --version`
//! - `coucou-device --ota-guard <app_dir>` (systemd `ExecStartPre` rollback guard)
//! - `coucou-device --hw-test leds|nfc|buttons` (matches `hardware/WIRING.md` bring-up checklist)
//! - `coucou-device --data-dir /data` (runs the embedded daemon)

use std::env;
use std::path::PathBuf;
use std::process::ExitCode;

use coucou_device::ota_guard::run_ota_guard;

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
         \x20 coucou-device --ota-guard /data/app\n\
         \x20 coucou-device --hw-test leds|nfc|buttons\n\
         \x20 coucou-device --data-dir /data",
        env!("CARGO_PKG_VERSION")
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
        _ => {
            eprintln!("Unknown --hw-test target '{target}'. Use: leds | nfc | buttons");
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
