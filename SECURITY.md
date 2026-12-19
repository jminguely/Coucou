# Coucou Security Architecture & Verification Plan

Coucou handles children's private voice recordings inside family bedrooms. Security is treated as a first-class engineering invariant verified continuously by automated adversarial tests — never as an afterthought.

---

## 1. Threat Model & Mitigations

| # | Threat | Realistic Attack Vector | Coucou Defense |
|---|---|---|---|
| **T1** | **Third-party cloud exposure / data breach** | Server compromise, subpoena, vendor shutdown, or analytics leak | **Zero central storage**: no server ever holds voice messages, contact lists, spoken names, or family graphs. Stateless `iroh-relay` forwards only double-encrypted QUIC packets in RAM. |
| **T2** | **Internet-facing box intrusion** | Port scanning, unauthenticated LAN/WAN APIs, SSH brute-force | **Zero open router ports** (`iroh` outbound hole-punching); `nftables` default-DROP on `wlan0`; SSH disabled in production images; unprivileged `coucou` service user. |
| **T3** | **Unauthorized peer / spoofed message** | Unknown `NodeId` connecting over `iroh` or replaying a captured frame | **Default-deny Ed25519 allowlist** at QUIC accept time; every `VoiceEnvelope` and `DeliveryAck` carries an `Ed25519` signature over `(msg_id, sender_id, recipient_id, created_at, ephemeral_pk, nonce, ciphertext)`; `msg_id` deduplication blocks replays. |
| **T4** | **Lost/stolen phone or revoked relative** | Former contact or stolen phone attempting to message or administer a box | Parent Admin revokes the peer in 1 tap (`status = Revoked`); box immediately drops active QUIC sessions from that `NodeId` and rejects all future messages and `AdminCommand`s. |
| **T5** | **Neighbor hijacking BLE onboarding** | Attacker within Bluetooth range during initial setup or Wi-Fi change | BLE is **completely disabled** outside factory first boot or explicit physical **Red + Green 5 s** gesture (180 s auto-timeout). Handshake requires the secret printed in the **physical QR code underneath the box** + rate-limiting (5 failures → 60 s lockout). |
| **T6** | **Malicious or downgraded OTA update** | Compromised release mirror, MITM, or rollback to vulnerable binary | Every OTA release requires a valid **Ed25519 signature** from the maintainer's offline signing key (public key pinned in binary) + strict `SemVer(new) > SemVer(current)` anti-downgrade check. |
| **T7** | **Casual SD card extraction / theft** | Someone removes the MicroSD card from a box and mounts `/data` on a PC | Outbox messages are sealed E2EE for the recipient's X25519 key (unreadable even by the box); inbox messages are encrypted per-file (`ChaCha20-Poly1305`, key HKDF-bound to Pi CPU serial + local secret); **7-day short retention** minimizes historical exposure. *(Explicit trade-off: Pi 3B lacks hardware Secure Boot/TPM, so automatic reboot after power loss is prioritized over interactive LUKS passphrases.)* |
| **T8** | **Malformed packet / DoS crash** | Crafted CBOR/GATT frame causing panic, OOM, or infinite loop | Strict `1 MiB` frame ceiling on `iroh` streams (`4 KiB` for unauthenticated `InviteAccept`), `4 KiB` BLE message cap, zero `unwrap()` in network/BLE parsers, validated by `cargo-fuzz`. |

---

## 2. Cryptographic Primitives & Invariants

All cryptography uses audited, standard RustCrypto / `iroh` primitives — **zero custom ciphers**:

- **Identity & Signing:** `Ed25519` (`ed25519-dalek`) — `NodeId` = Ed25519 public key.
- **Key Agreement:** `X25519` (`x25519-dalek`) — fresh ephemeral X25519 keypair generated **per voice message** (sender forward secrecy for sealed envelopes).
- **Authenticated Encryption:** `XChaCha20-Poly1305` (24-byte random nonce from OS CSPRNG `getrandom`) — eliminates nonce-collision risk across reboots.
- **Key Derivation:** `HKDF-SHA256` with explicit domain separation strings:
  - `"coucou-v1-voice-envelope"`
  - `"coucou-v1-ble-session"`
  - `"coucou-v1-inbox-at-rest"`
- **Key Storage:**
  - **iOS:** Keychain (`kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly`, never backed up to unencrypted iTunes backups or iCloud Keychain unless explicitly opted in).
  - **Raspberry Pi 3B:** `/data/identity/device.key` (`0600`, owned by `coucou:coucou`), zeroized in RAM on drop (`zeroize` crate).

---

## 3. Raspberry Pi 3B OS Hardening Checklist (`provisioning/`)

1. **Minimal Base OS:** Raspberry Pi OS Lite 64-bit (`aarch64`), no desktop, no Avahi/mDNS publication of services, no unused daemons.
2. **Read-Only Root (`OverlayFS`):** `/` locked read-only; writable state strictly confined to `/data`.
3. **Firewall (`nftables`):**
   - `input` chain: default `DROP` on `wlan0` (allow `lo`, allow `ct state established,related`). Zero inbound TCP/UDP ports opened on home LANs.
   - `output` chain: allow DNS (53), NTP (123 — required for TLS & quiet hours), HTTPS (443 — OTA & `iroh` relay fallback), and UDP ephemeral (`iroh` QUIC hole-punching).
   - *(Dev-only optional profile)*: SSH (`22/tcp`, pubkey-only, `PasswordAuthentication no`, `PermitRootLogin no`) bound **strictly** to the developer's private Headscale interface (`tailscale0`), never on `wlan0`, and completely omitted from family production images.
4. **Process Isolation (`systemd`):**
   - Dedicated unprivileged user `coucou` with only required hardware groups (`gpio`, `i2c`, `spi`, `audio`, `bluetooth`).
   - Hardened unit flags: `NoNewPrivileges=true`, `ProtectSystem=strict`, `ReadWritePaths=/data`, `PrivateTmp=true`, `CapabilityBoundingSet=CAP_NET_BIND_SERVICE` (empty if no privileged ports needed), `MemoryMax=256M`.

---

## 4. Automated Adversarial (« Red Team ») Test Suite

Executed locally via `make security-check` (and before any release):

| Test ID | Target | Adversarial Scenario & Assertion |
|---|---|---|
| `SEC-01` | `iroh` gatekeeper | Unpaired `NodeId` connects and sends `VoiceEnvelope` or `AdminCommand` → rejected immediately with `UNAUTHORIZED`, zero DB rows written. |
| `SEC-02` | Revocation | Previously paired peer is revoked (`RevokePeer`), then sends new message or `AdminCommand` → active connection dropped and new attempts rejected. |
| `SEC-03` | Replay attack | Valid captured `VoiceEnvelope` bytes are replayed twice → second delivery is deduplicated/ignored (no duplicate playback or DB row). |
| `SEC-04` | Ciphertext tampering | 1-bit flip in `ciphertext`, `nonce`, `ephemeral_pk`, or `ed25519_sig` → fails AEAD/signature verification before touching Opus decoder or disk. |
| `SEC-05` | Invite abuse | Expired (> 24 h) or already-consumed `invite_token` re-submitted → rejected cleanly. |
| `SEC-06` | Role escalation | `Contact`-role peer (e.g. Mamie) sends `AdminCommand(SetSettings / RevokePeer / StartNfcPairing)` → rejected with `FORBIDDEN`. |
| `SEC-07` | BLE neighbor attack | BLE client attempts handshake without box QR `secret` or with wrong HMAC → rejected; 6th consecutive failure triggers 60 s lockout. |
| `SEC-08` | OTA tampering & downgrade | OTA manifest signed with rogue Ed25519 key, corrupted SHA-256, or `version <= current` → rejected before touching inactive slot or symlink. |
| `SEC-09` | Plaintext-on-disk audit | After sending and receiving real Opus audio in E2E simulation, recursively scans simulated `/data` bytes → asserts **zero** `OggS` plaintext audio headers in `inbox/` or `outbox/` and zero raw Wi-Fi passwords in SQLite. |
| `SEC-10` | Hardware anti-feedback | Verifies state machine invariant: `AudioIO::set_amp_shutdown(true)` is strictly called **before** `AudioIO::start_recording()` on every recording transition. |
| `FUZZ-01` | `fuzz/wire_frame` | `cargo-fuzz` target feeding arbitrary bytes to CBOR + envelope parser → zero panics, zero OOM. |
| `FUZZ-02` | `fuzz/ble_gatt` | `cargo-fuzz` target feeding arbitrary bytes to BLE GATT state machine → zero panics. |

Additional static gates in `make security-check`:
- `cargo clippy --workspace --all-targets -- -D warnings`
- `cargo audit` (RustSec CVE advisory check)
- Verify zero `#if DEBUG` simulator transport symbols exist in Release iOS archive (`make release-ios-check`).

---

## 5. Apple App Store / TestFlight Export Compliance Note

Unlike pure-HTTPS Helvet apps where `ITSAppUsesNonExemptEncryption = false` applies directly, **Coucou bundles application-layer E2EE cryptography** (`iroh` QUIC/TLS 1.3 + X25519/XChaCha20-Poly1305).
- **Private family TestFlight distribution:** Declare standard encryption usage honestly in App Store Connect (standard open-source algorithms) when uploading builds.
- **Public App Store distribution (if ever released publicly):** Verify current US EAR / BIS self-classification reporting requirements for E2EE messaging apps before toggling `ITSAppUsesNonExemptEncryption`.
