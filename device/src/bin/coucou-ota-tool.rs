//! Maintainer CLI for Ed25519 OTA signing key generation and `manifest.json` signing/verification.
//!
//! Usage:
//! - `coucou-ota-tool keygen <key_path>`
//! - `coucou-ota-tool pubkey <key_path>`
//! - `coucou-ota-tool sign <key_path> <version> <download_url> <binary_path> <out_manifest_json>`
//! - `coucou-ota-tool verify <pubkey_hex> <current_version> <manifest_json> <binary_path>`

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;

use coucou_core::ota::OtaManifest;
use coucou_device::ota_updater::PI3B_TARGET_ARCH;
use ed25519_dalek::SigningKey;
use rand::rngs::OsRng;

fn main() -> ExitCode {
    let args: Vec<String> = env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("keygen") => cmd_keygen(args.get(2)),
        Some("pubkey") => cmd_pubkey(args.get(2)),
        Some("sign") => cmd_sign(&args[2..]),
        Some("verify") => cmd_verify(&args[2..]),
        _ => {
            eprintln!(
                "Usage:\n\
                 \x20 coucou-ota-tool keygen <key_path>\n\
                 \x20 coucou-ota-tool pubkey <key_path>\n\
                 \x20 coucou-ota-tool sign <key_path> <version> <download_url> <binary_path> <out_manifest_json>\n\
                 \x20 coucou-ota-tool verify <pubkey_hex> <current_version> <manifest_json> <binary_path>"
            );
            ExitCode::FAILURE
        }
    }
}

fn cmd_keygen(path_arg: Option<&String>) -> ExitCode {
    let Some(path_str) = path_arg else {
        eprintln!("Missing <key_path>");
        return ExitCode::FAILURE;
    };
    let path = PathBuf::from(path_str);
    if path.exists() {
        eprintln!("Key already exists at {} (refusing to overwrite).", path.display());
        return cmd_pubkey(Some(path_str));
    }
    if let Some(parent) = path.parent()
        && let Err(e) = fs::create_dir_all(parent)
    {
        eprintln!("Failed to create directory: {e}");
        return ExitCode::FAILURE;
    }
    let sk = SigningKey::generate(&mut OsRng);
    let hex_sk = hex::encode(sk.to_bytes());
    if let Err(e) = fs::write(&path, format!("{hex_sk}\n")) {
        eprintln!("Failed to write key: {e}");
        return ExitCode::FAILURE;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
    }
    println!("{}", hex::encode(sk.verifying_key().to_bytes()));
    ExitCode::SUCCESS
}

fn load_signing_key(path: &str) -> Result<SigningKey, String> {
    let raw = fs::read_to_string(path).map_err(|e| format!("read key {path}: {e}"))?;
    let bytes = hex::decode(raw.trim()).map_err(|e| format!("decode key hex: {e}"))?;
    let arr: [u8; 32] = bytes
        .try_into()
        .map_err(|_| "signing key must be exactly 32 bytes (64 hex chars)".to_string())?;
    Ok(SigningKey::from_bytes(&arr))
}

fn cmd_pubkey(path_arg: Option<&String>) -> ExitCode {
    let Some(path_str) = path_arg else {
        eprintln!("Missing <key_path>");
        return ExitCode::FAILURE;
    };
    match load_signing_key(path_str) {
        Ok(sk) => {
            println!("{}", hex::encode(sk.verifying_key().to_bytes()));
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

fn cmd_sign(rest: &[String]) -> ExitCode {
    if rest.len() < 5 {
        eprintln!("Usage: coucou-ota-tool sign <key_path> <version> <download_url> <binary_path> <out_manifest_json>");
        return ExitCode::FAILURE;
    }
    let (key_path, version, url, bin_path, out_path) =
        (&rest[0], &rest[1], &rest[2], &rest[3], &rest[4]);
    let sk = match load_signing_key(key_path) {
        Ok(k) => k,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    let bin = match fs::read(bin_path) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("Failed to read binary {bin_path}: {e}");
            return ExitCode::FAILURE;
        }
    };
    let manifest = OtaManifest::sign_new(&sk, version, PI3B_TARGET_ARCH, url, &bin);
    let json = match serde_json::to_string_pretty(&manifest) {
        Ok(j) => j,
        Err(e) => {
            eprintln!("Serialize manifest failed: {e}");
            return ExitCode::FAILURE;
        }
    };
    if let Err(e) = fs::write(out_path, format!("{json}\n")) {
        eprintln!("Failed to write {out_path}: {e}");
        return ExitCode::FAILURE;
    }
    println!(
        "Signed manifest v{} (sha256={}…)",
        manifest.version,
        &manifest.sha256_hex[..16]
    );
    ExitCode::SUCCESS
}

fn cmd_verify(rest: &[String]) -> ExitCode {
    if rest.len() < 4 {
        eprintln!("Usage: coucou-ota-tool verify <pubkey_hex> <current_version> <manifest_json> <binary_path>");
        return ExitCode::FAILURE;
    }
    let (pk_hex, cur_ver, manifest_path, bin_path) = (&rest[0], &rest[1], &rest[2], &rest[3]);
    let pk_bytes = match hex::decode(pk_hex.trim())
        .ok()
        .and_then(|v| <[u8; 32]>::try_from(v).ok())
    {
        Some(p) => p,
        None => {
            eprintln!("Invalid 32-byte pubkey hex");
            return ExitCode::FAILURE;
        }
    };
    let manifest_raw = match fs::read_to_string(manifest_path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("Read manifest failed: {e}");
            return ExitCode::FAILURE;
        }
    };
    let manifest: OtaManifest = match serde_json::from_str(&manifest_raw) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("Invalid manifest JSON: {e}");
            return ExitCode::FAILURE;
        }
    };
    let bin = match fs::read(bin_path) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("Read binary failed: {e}");
            return ExitCode::FAILURE;
        }
    };
    match manifest.verify_candidate(&pk_bytes, cur_ver, PI3B_TARGET_ARCH, &bin) {
        Ok(v) => {
            println!("VERIFIED OK: v{v} (arch={PI3B_TARGET_ARCH}, Ed25519 + SHA-256 valid)");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("VERIFICATION FAILED: {e}");
            ExitCode::FAILURE
        }
    }
}
