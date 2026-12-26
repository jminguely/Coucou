//! Raspberry Pi 3B Wi-Fi controller via NetworkManager (`nmcli`).
//!
//! Strictly filters scan results to **2.4 GHz (2400–2500 MHz)** because the standard
//! Raspberry Pi 3B (non-B+) Wi-Fi radio only supports 802.11n 2.4 GHz.

use coucou_core::ble::WifiNetworkInfo;

/// Parses `nmcli -t -f SSID,SIGNAL,SECURITY,FREQ dev wifi list` output,
/// keeping only 2.4 GHz networks (`2400..=2500 MHz`), deduplicating by SSID,
/// and sorting strongest-signal first.
pub fn parse_nmcli_wifi_24ghz(output: &str) -> Vec<WifiNetworkInfo> {
    let mut best_by_ssid: std::collections::BTreeMap<String, WifiNetworkInfo> =
        std::collections::BTreeMap::new();

    for line in output.lines() {
        let fields = split_nmcli_escaped(line);
        if fields.len() < 4 {
            continue;
        }
        let ssid = fields[0].trim();
        if ssid.is_empty() || ssid == "--" {
            continue;
        }

        // Parse frequency (e.g. "2437 MHz" or "5180 MHz")
        let freq_mhz: u32 = fields[3]
            .split_whitespace()
            .next()
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        if !(2400..=2500).contains(&freq_mhz) {
            continue;
        }

        // Convert nmcli 0..100 signal quality into approximate dBm (-95 .. -35)
        let signal_pct: i16 = fields[1].trim().parse().unwrap_or(0).clamp(0, 100);
        let rssi_dbm = (-95 + (signal_pct * 60) / 100) as i8;

        let sec = fields[2].trim();
        let secured = !sec.is_empty() && sec != "--";

        let info = WifiNetworkInfo {
            ssid: ssid.to_string(),
            rssi_dbm,
            secured,
        };
        match best_by_ssid.get(ssid) {
            Some(existing) if existing.rssi_dbm >= info.rssi_dbm => {}
            _ => {
                best_by_ssid.insert(ssid.to_string(), info);
            }
        }
    }

    let mut list: Vec<WifiNetworkInfo> = best_by_ssid.into_values().collect();
    list.sort_by(|a, b| b.rssi_dbm.cmp(&a.rssi_dbm).then_with(|| a.ssid.cmp(&b.ssid)));
    list
}

/// Maps raw `nmcli dev wifi connect` stderr into a calm plain-French error message.
pub fn humanize_nmcli_error(stderr: &str) -> String {
    let lower = stderr.to_ascii_lowercase();
    if lower.contains("not authorized") || lower.contains("permission denied") {
        "Autorisation réseau manquante sur la boîte (polkit).".into()
    } else if lower.contains("secrets were required")
        || lower.contains("no secrets")
        || lower.contains("802-11-wireless-security")
        || lower.contains("wrong password")
    {
        "Mot de passe Wi-Fi incorrect. Vérifiez-le et réessayez.".into()
    } else if lower.contains("no network with ssid") {
        "Réseau introuvable en 2,4 GHz. Vérifiez que votre box diffuse bien en 2,4 GHz.".into()
    } else if lower.contains("wifi is disabled") || lower.contains("wireless is disabled") {
        "Le Wi-Fi de la boîte est désactivé. Redémarrez la boîte et réessayez.".into()
    } else if lower.contains("timeout") {
        "La box met trop de temps à répondre. Rapprochez la boîte du routeur et réessayez.".into()
    } else {
        "Connexion Wi-Fi impossible. Vérifiez le réseau 2,4 GHz et le mot de passe.".into()
    }
}

/// Splits `nmcli -t` colon-delimited lines respecting `\:` escapes.
fn split_nmcli_escaped(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut current = String::new();
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(next) = chars.next() {
                current.push(next);
            }
        } else if c == ':' {
            fields.push(std::mem::take(&mut current));
        } else {
            current.push(c);
        }
    }
    fields.push(current);
    fields
}

#[cfg(target_os = "linux")]
pub fn scan_wifi_24ghz_linux() -> Vec<WifiNetworkInfo> {
    use std::process::Command;
    use std::time::Duration;

    // Ensure NetworkManager software Wi-Fi switch is ON (defense-in-depth on fresh SDs)
    let _ = Command::new("nmcli").args(["radio", "wifi", "on"]).output();

    for attempt in 0..2 {
        let Ok(out) = Command::new("nmcli")
            .args([
                "-t",
                "-f",
                "SSID,SIGNAL,SECURITY,FREQ",
                "dev",
                "wifi",
                "list",
                "--rescan",
                if attempt == 0 { "yes" } else { "auto" },
            ])
            .output()
        else {
            return Vec::new();
        };
        if out.status.success() {
            let nets = parse_nmcli_wifi_24ghz(&String::from_utf8_lossy(&out.stdout));
            if !nets.is_empty() || attempt == 1 {
                return nets;
            }
        } else {
            let err = String::from_utf8_lossy(&out.stderr);
            eprintln!("  [WIFI] nmcli scan stderr (attempt {}): {}", attempt + 1, err.trim());
        }
        std::thread::sleep(Duration::from_millis(1500));
    }
    Vec::new()
}

#[cfg(target_os = "linux")]
pub fn connect_wifi_linux(ssid: &str, passphrase: &str) -> Result<(), String> {
    use std::process::Command;

    let _ = Command::new("nmcli").args(["radio", "wifi", "on"]).output();

    // Stage into a temporary profile `coucou-wifi-next` so a password typo NEVER destroys
    // a previously working `coucou-wifi` profile!
    let _ = Command::new("nmcli")
        .args(["connection", "delete", "coucou-wifi-next"])
        .output();

    let mut args = vec![
        "connection",
        "add",
        "type",
        "wifi",
        "ifname",
        "wlan0",
        "con-name",
        "coucou-wifi-next",
        "autoconnect",
        "yes",
        "ssid",
        ssid,
    ];
    if !passphrase.is_empty() {
        args.extend_from_slice(&[
            "wifi-sec.key-mgmt",
            "wpa-psk",
            "wifi-sec.psk",
            passphrase,
        ]);
    }

    let add = Command::new("nmcli")
        .args(&args)
        .output()
        .map_err(|_| "Service Wi-Fi indisponible sur la boîte.".to_string())?;
    if !add.status.success() {
        let add_err = String::from_utf8_lossy(&add.stderr).trim().to_string();
        eprintln!("  [WIFI] nmcli connection add stderr: {add_err}");
        let _ = Command::new("nmcli")
            .args(["connection", "delete", "coucou-wifi-next"])
            .output();
        return Err(humanize_nmcli_error(&add_err));
    }

    let up = Command::new("nmcli")
        .args(["-w", "20", "connection", "up", "coucou-wifi-next"])
        .output()
        .map_err(|_| "Service Wi-Fi indisponible sur la boîte.".to_string())?;
    if up.status.success() {
        let _ = Command::new("nmcli")
            .args(["connection", "delete", "coucou-wifi"])
            .output();
        let _ = Command::new("nmcli")
            .args(["connection", "modify", "coucou-wifi-next", "connection.id", "coucou-wifi"])
            .output();
        Ok(())
    } else {
        let up_err = String::from_utf8_lossy(&up.stderr).trim().to_string();
        eprintln!("  [WIFI] nmcli connection up stderr: {up_err}");
        let _ = Command::new("nmcli")
            .args(["connection", "delete", "coucou-wifi-next"])
            .output();
        // Best-effort restore of the previous working Wi-Fi profile if present.
        let _ = Command::new("nmcli")
            .args(["-w", "10", "connection", "up", "coucou-wifi"])
            .output();
        Err(humanize_nmcli_error(&up_err))
    }
}

#[cfg(target_os = "linux")]
pub fn current_wifi_ssid_linux() -> Option<String> {
    use std::process::Command;
    let out = Command::new("nmcli")
        .args(["-t", "-f", "ACTIVE,SSID", "dev", "wifi"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        if let Some(ssid) = line.strip_prefix("yes:") {
            let trimmed = ssid.trim();
            if !trimmed.is_empty() && trimmed != "--" {
                return Some(trimmed.replace("\\:", ":"));
            }
        }
    }
    None
}

#[cfg(target_os = "linux")]
pub fn is_wifi_online_linux() -> bool {
    use std::process::Command;
    let Ok(out) = Command::new("nmcli")
        .args(["-t", "-f", "CONNECTIVITY", "general"])
        .output()
    else {
        return false;
    };
    let s = String::from_utf8_lossy(&out.stdout);
    s.trim().eq_ignore_ascii_case("full") || s.trim().eq_ignore_ascii_case("limited")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nmcli_parser_filters_5ghz_deduplicates_and_sorts_by_rssi() {
        let sample = "\
Maison-5G:90:WPA2:5180 MHz
Maison-2.4G:45:WPA2:2412 MHz
Maison-2.4G:80:WPA2:2437 MHz
Voisin\\:Box:60:WPA2 WPA3:2462 MHz
:75:WPA2:2412 MHz
Ouvert:30:--:2412 MHz
";
        let list = parse_nmcli_wifi_24ghz(sample);
        assert_eq!(list.len(), 3);
        // Strongest 2.4 GHz first, 5 GHz & hidden SSIDs excluded!
        assert_eq!(list[0].ssid, "Maison-2.4G");
        assert!(list[0].secured);
        assert_eq!(list[1].ssid, "Voisin:Box");
        assert_eq!(list[2].ssid, "Ouvert");
        assert!(!list[2].secured);
    }

    #[test]
    fn nmcli_errors_map_to_plain_french() {
        assert!(humanize_nmcli_error("Error: Secrets were required, but not provided.").contains("Mot de passe"));
        assert!(humanize_nmcli_error("Error: No network with SSID 'Foo' found.").contains("2,4 GHz"));
    }
}
