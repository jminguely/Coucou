# Coucou Architecture

This document locks the system, network, storage, embedded state-machine, onboarding, OTA, and macOS simulation architecture for **Coucou**.

---

## 1. High-Level Topology

Coucou has **zero central storage servers**. Every voice message, contact, and spoken name lives strictly on the participating Coucou boxes and family smartphones.

```mermaid
flowchart LR
    subgraph HouseA["Foyer A (NAT domestique, 0 port ouvert)"]
        BoxA["Boîte Coucou A\n(Pi 3B · coucou-device)\nSQLite + /data chiffré"]
        PhoneA["iPhone Parent A\n(Coucou.app + coucou-core)\nSQLite + Keychain"]
    end

    subgraph HouseB["Foyer B (NAT domestique, 0 port ouvert)"]
        BoxB["Boîte Coucou B\n(Pi 3B · coucou-device)\nSQLite + /data chiffré"]
        PhoneB["iPhone Mamie / Parent B\n(Coucou.app + coucou-core)\nSQLite + Keychain"]
    end

    Relay["iroh-relay stateless\n(RAM uniquement, 0 stockage,\nrepli si NAT strict)"]

    BoxA <-->|"QUIC P2P direct (iroh)\nTLS 1.3 + E2EE ChaCha20"| BoxB
    BoxA <-->|"QUIC P2P direct (pull / admin)"| PhoneA
    BoxA <-->|"QUIC P2P direct (pull)"| PhoneB
    BoxB <-->|"QUIC P2P direct"| PhoneB
    BoxA -.->|"Fallback NAT strict uniquement"| Relay
    BoxB -.->|"Fallback NAT strict uniquement"| Relay
    PhoneA -.->|"Fallback 4G/CGNAT"| Relay
```

### Core Architectural Decisions
1. **Shared Rust Core (`coucou-core`)**: All cryptography, `iroh` P2P networking, CBOR wire protocol, SQLite persistence, and Opus audio encoding/decoding live in one Rust crate compiled to:
   - Raspberry Pi 3B (`aarch64-unknown-linux-gnu`) inside `coucou-device`
   - iOS 17+ (`XCFramework` via **UniFFI**) inside `companion/ios`
   - macOS 14+ (`XCFramework` via **UniFFI**) inside `simulator/macos`
   - *(V2)* Android (`JNI` via **UniFFI**)
2. **Autonomous Per-Box Governance**: Each Coucou box is the authoritative source of truth for its own admins (`1..N` parents), contacts, NFC cards, spoken labels, max volume, and quiet hours.
3. **Strictly 1-to-1 Messaging in V1**: 1 NFC card maps to 1 authorized peer (`NodeId`), paired solely on the box's PN532 reader. *(SQLite schema uses a join-friendly contact model so multi-recipient group cards can be added cleanly in V2 via an additive migration.)*

---

## 2. Monorepo Layout

```text
Coucou/
├── PRODUCT.md              # Product truth (impeccable schema 1)
├── DESIGN.md               # "Jouet Tactile" visual system (impeccable schema 1)
├── ARCHITECTURE.md         # This specification
├── SECURITY.md             # Threat model, crypto invariants, hardening & Red Team matrix
├── Makefile                # Helvet command grammar (help, test, test-e2e, security-check, sim, dev-ios, release-ios)
├── Cargo.toml              # Rust workspace root (core + device)
├── core/                   # coucou-core (crypto, iroh, protocol, sqlite, opus, uniffi)
├── device/                 # coucou-device (HAL traits, state machine, Pi 3B drivers, OTA, BLE, sim bridge)
├── fuzz/                   # cargo-fuzz harnesses (wire protocol + BLE GATT parsers)
├── companion/ios/          # Native SwiftUI iOS companion app (XcodeGen + TestFlight scripts)
├── simulator/macos/        # Native SwiftUI CoucouSimulator.app driving real Rust coucou-device via UniFFI
├── hardware/               # Exact GPIO wiring (WIRING.md), BOM, bring-up test checklist
└── provisioning/           # Reproducible Raspberry Pi OS Lite 64-bit SD build & hardening scripts
```

---

## 3. Transport & Wire Protocol (`coucou/v1`)

### 3.1 Identity & Connection Gatekeeping
- Each device (box or phone) generates a persistent **Ed25519** identity keypair on first boot:
  - Its `iroh::NodeId` **is** its Ed25519 public key.
  - A companion **X25519** static encryption keypair is signed by the Ed25519 identity key (`PeerIdentityCard`).
- `iroh` listens on ALPN `b"coucou/v1"`.
- **Default-deny accept gate**:
  - When a remote `NodeId` connects, the handler immediately checks local SQLite:
    1. If `remote_node_id` is in `peers` with `status == Active`: accept and route frames according to `role` (`Contact` vs `Admin`).
    2. If unknown: **only** allow a single `InviteAccept` frame (max 4 KiB, 5 s timeout) carrying a valid, unexpired, unconsumed one-time `invite_token` hash. Any other frame or invalid token immediately closes the QUIC connection with `UNAUTHORIZED`.

### 3.2 Framing & Message Types
All streams use length-prefixed canonical **CBOR** (`u32` big-endian length prefix, hard cap **`1 MiB` per frame** to prevent memory-exhaustion DoS).

| Frame | Direction | Purpose |
| --- | --- | --- |
| `VoiceEnvelope` | Peer → Peer | Delivers an E2EE voice message (`msg_id: UUIDv7`, `sender_id`, `recipient_id`, `created_at_utc`, `duration_ms`, `ephemeral_x25519_pk`, `nonce_24`, `ciphertext`, `ed25519_sig`). Ciphertext decrypts to `{ audio_opus_bytes, waveform_peaks[32], format_version }`. |
| `DeliveryAck` | Peer → Peer | Signed receipt (`msg_id`, `status: Received \| Played`, `timestamp_utc`, `ed25519_sig`). Causes sender to purge the sealed blob from `outbox` on `Received`, and updates UI tick on `Played`. |
| `PullRequest` / `PullBatch` | Phone → Box | Triggered immediately on iOS app open and `BGAppRefreshTask`. Requests all undelivered `VoiceEnvelope`s and `DeliveryAck`s queued for this phone's `NodeId`, plus lightweight box status summary. |
| `InviteAccept` | Invitee → Inviter | Exchanges signed `PeerIdentityCard` + one-time `invite_token` to complete bilateral cryptographic whitelisting. |
| `AdminCommand` / `AdminResult` | Admin Phone → Box | Strictly restricted to `role == Admin` peers. Subcommands: `GetBoxState`, `SetSettings` (name, max_volume, quiet_hours), `CreateInvite`, `UpsertContact` (name, color_id, spoken_label_opus), `RevokePeer`, `StartNfcPairing(contact_id, timeout_s=30)`, `CancelNfcPairing`, `PreviewLedColor(color_id)`, `AuthorizeCoAdmin`. |

### 3.3 Asynchronous Delivery & Notifications
- **Sender Outbox (`outbox_queue`)**:
  - Every outgoing message is sealed E2EE for the recipient's X25519 public key and persisted atomically before any network send.
  - Background delivery worker retries unreachable peers with capped exponential backoff (`2s → 5s → 15s → 60s → 5min`) plus immediate retry on network reachability change.
  - **Idempotency**: Receivers deduplicate strictly by `msg_id` (`UUIDv7`). Re-deliveries return `DeliveryAck(Received)` without duplicating inbox rows.
- **Mobile Wake Strategy**:
  - **V1**: 100% autonomous (`PullRequest` on foreground + iOS `BGAppRefreshTask` + local `UNUserNotificationCenter` alerts).
  - **V2 Hook**: `peers` table includes an optional nullable `wake_url` column (`TEXT NULL`) so a stateless blind APNs/FCM wake ping (zero payload, zero metadata) can be enabled later without breaking wire compatibility.

---

## 4. Local Storage, SQLite Schema & At-Rest Encryption

### 4.1 Raspberry Pi 3B Filesystem Partitioning (Anti-Corruption)
- **`/` (Root OS)**: Mounted **read-only via `OverlayFS`** (`raspi-config` overlayroot / initramfs hook). Abrupt power unplugs cannot corrupt the OS.
- **`/data` (Dedicated `ext4` Partition)**: Mounted `noatime,nodiratime,commit=5,errors=remount-ro`.
  ```text
  /data/
  ├── db/
  │   └── coucou.sqlite         # SQLite WAL, synchronous=FULL, foreign_keys=ON
  ├── blobs/
  │   ├── outbox/<msg_id>.enc   # Sealed E2EE for recipient PK; deleted on Received ACK
  │   ├── inbox/<msg_id>.enc    # ChaCha20-Poly1305 encrypted with device-bound key
  │   └── labels/<peer_id>.opus # Spoken contact names (normalized Opus)
  ├── identity/
  │   └── device.key            # chmod 0600, owned by user `coucou`
  └── app/
      ├── slot_a/coucou-device
      ├── slot_b/coucou-device
      ├── current -> slot_a     # Atomic symlink flipped by OTA manager
      └── ota_state.json
  ```
- **Atomic File Writes**: Every blob and JSON state file is written to `<path>.tmp`, `fsync()`ed, atomically `rename()`d, and the parent directory is `fsync()`ed.

### 4.2 Core SQLite Tables (Shared Across Pi & iOS)
- `local_identity`: `node_id`, `x25519_pk`, `display_name`, `device_kind` (`Box | Phone`), `created_at`.
- `box_settings` *(Pi only)*: `box_name`, `max_volume_pct` (default `75`), `quiet_start_min` (`20:00`), `quiet_end_min` (`07:30`), `quiet_led_pct` (`8`), `active_led_pct` (`35`), `timezone`.
- `peers`: `node_id PK`, `x25519_pk`, `display_name`, `role` (`Admin | Contact`), `peer_kind` (`Box | Phone`), `color_id`, `spoken_label_path`, `status` (`Active | Revoked`), `wake_url NULL`, `last_seen_at`, `created_at`.
- `nfc_cards` *(Pi only)*: `card_uid PK`, `peer_node_id UNIQUE FK → peers(node_id)`, `assigned_at`. *(Strictly 1-to-1 in V1.)*
- `invites`: `token_hash PK`, `intended_role`, `label_hint`, `expires_at`, `consumed_at NULL`.
- `messages`: `msg_id PK`, `peer_node_id FK`, `direction` (`In | Out`), `blob_path`, `duration_ms`, `waveform_blob`, `state` (`Queued | Sent | Received | Played`), `created_at`, `played_at NULL`.

### 4.3 Retention Janitor (Raspberry Pi Only)
Runs at boot and every hour:
- **Never** deletes unread incoming messages (`direction = 'In' AND played_at IS NULL`).
- **Always** keeps at least the **most recent read message per contact** (so tapping a card + pressing **Écouter** always has something to replay).
- Purges older read messages beyond **7 days** (and enforces a `256 MiB` storage ceiling on `/data/blobs/` by pruning oldest read messages first).
- Purges `outbox` blobs immediately upon `DeliveryAck(Received)` (or expires undelivered outbox blobs after 14 days).

---

## 5. Child Box State Machine (`coucou-device`)

```mermaid
stateDiagram-v2
    [*] --> Booting
    Booting --> BleOnboarding : No admin paired
    Booting --> Idle : Provisioned

    Idle --> BleOnboarding : Hold Red+Green 5s
    BleOnboarding --> Idle : Provisioned or 3min timeout

    Idle --> CardSelected : NFC card detected\n(speak name + contact LED)
    CardSelected --> CardSelected : Same card present\n(refresh 20s grace)
    CardSelected --> Idle : 20s after card removed

    CardSelected --> Recording : Hold Red (Parler)\n[amp_shutdown=true FIRST]
    QuickReplyWindow --> Recording : Hold Red within 15s\n[amp_shutdown=true FIRST]
    Idle --> Idle : Press Red without target\n(play "Pose une carte !")

    Recording --> Sending : Release Red (>= 0.8s)\nor 60s cap reached
    Recording --> CardSelected : Release Red (< 0.8s)\n(accidental tap ignored)
    Sending --> CardSelected : Enqueued in outbox\n(whoosh chime + LED confirm)

    Idle --> Playing : Press Green (Écouter)\n[unread oldest-first, else last msg]
    CardSelected --> Playing : Press Green\n[contact unread, else contact last msg]
    Playing --> QuickReplyWindow : Playback ends\n(15s reply window for sender)
    QuickReplyWindow --> Idle : 15s elapsed

    Idle --> NfcPairingMode : Admin StartNfcPairing (30s)
    NfcPairingMode --> Idle : Card UID captured or timeout
```

### Critical Behavioral Invariants
1. **Hardware Anti-Feedback**: `AudioIO::set_amp_shutdown(true)` (`GPIO 25` LOW on MAX98357A) **must** execute before `AudioIO::start_recording()` — verified by unit tests.
2. **Card Bump Immunity**: Removing or bumping the NFC card **during** `Recording` never cancels recording; the active `target_peer` is latched on Red button press.
3. **Audio Normalization**: Recorded PCM (24 kHz mono) passes through a DC-offset filter + loudness normalizer (target `-16 LUFS`, peak limiter `-1 dBFS`) before **Opus 24 kbps** encoding (`~180 KB` for 60 s).
4. **Quiet Hours**: When local time is inside `[quiet_start, quiet_end]`, incoming message chimes are muted (only a soft 8% brightness breathing LED indicates unread messages); pressing **Écouter** still plays messages at capped gentle volume.
5. **Pre-Recorded French Prompts**: System voice prompts (*« Pose une carte pour parler ! »*, *« Coucou ! Je suis connectée ! »*, *« Mode réglage activé »*, *« Pose la carte sur le boîtier ! »*) are bundled as clean pre-recorded Opus assets — zero robotic TTS, zero network calls.

---

## 6. BLE GATT Onboarding Protocol (Zero Permanent Exposure)

- **Activation Gate**: BlueZ BLE peripheral advertising is **completely off** during normal operation. It starts strictly when:
  1. `peers` has 0 `Admin` entries (factory-fresh box), **or**
  2. The user physically holds **Red + Green for 5 seconds** (LED ring pulses `bleBlue`, automatic shutoff after **180 seconds**).
- **Physical Anti-Neighbor Authentication**:
  - Each box ships with a unique QR code printed underneath:
    `coucou://setup/v1?ble=Coucou-XXXX&pk=<box_x25519_pk_b64>&secret=<16B_b64>`
  - Over GATT Service UUID `C0C00001-...` (`RX` write, `TX` notify):
    1. Phone sends `BleHello(phone_ephemeral_x25519_pk, hmac_sha256(secret, transcript))`.
    2. Box verifies `hmac` (max **5 failed attempts → 60 s lockout**) and derives a session key via HKDF-SHA256 over `X25519(box_sk, phone_eph_pk) || secret`.
    3. All subsequent GATT payloads are **ChaCha20-Poly1305** encrypted with monotonic counters:
       - `ScanWifi` → returns visible **2.4 GHz** SSIDs + RSSI + security type.
       - `ConfigureWifi { ssid, psk }` → writes NetworkManager / `wpa_supplicant` profile on `/data/wifi/`, connects, reports live progress (`Connecting | Connected | AuthFailed | Timeout`).
       - `EnrollAdmin { phone_identity_card, box_name }` → inserts first `Admin` peer in SQLite, returns signed `BoxIdentityCard` (`NodeId` + `X25519` pk).
       - `FinishSetup` → stops BLE advertising and powers off the BLE service immediately.

---

## 7. Signed A/B OTA Updates (`OverlayFS`-Safe)

1. **Manifest Check**: Once every 24 h (only while `Idle` and outside active playback/recording), `coucou-device` fetches `https://<release-host>/coucou-device/latest.json` containing `{ version, aarch64_url, sha256, ed25519_sig }`.
2. **Cryptographic Verification**:
   - Verifies `ed25519_sig` against the maintainer's **pinned public key compiled into the binary**.
   - Verifies `SemVer(new) > SemVer(current)` (strict anti-downgrade).
3. **Atomic A/B Staging**:
   - Downloads binary into inactive slot (`/data/app/slot_b/coucou-device.tmp`), validates `sha256`, `fsync`, `chmod 0755`, atomic `rename`.
   - Marks `pending_slot = slot_b` in `/data/app/ota_state.json`, atomically swaps `/data/app/current`, and triggers `systemctl restart coucou-device`.
4. **Automatic Rollback Watchdog**:
   - `coucou-device.service` uses `Type=notify` with `WatchdogSec=30s`.
   - The new binary runs self-checks (SQLite open, identity load, HAL init) before calling `sd_notify(READY=1)` and marking `confirmed_slot = slot_b`.
   - If the unit fails 3 times within 60 s before confirmation, `ExecStartPre` / `OnFailure` helper `coucou-ota-guard` flips `/data/app/current` back to the last confirmed slot and clears the failed candidate.

---

## 8. HAL Abstraction & macOS Simulation (`CoucouSimulator.app`)

Every hardware interaction in `coucou-device` sits behind Rust async/sync traits:

```rust
pub trait NfcReader { /* poll UID / presence */ }
pub trait ButtonInput { /* Red & Green debounced press/release */ }
pub trait LedRing { /* set_pixels([RGB; 12]), set_brightness(u8) */ }
pub trait AudioIO { /* set_amp_shutdown(bool), record_pcm(), play_pcm() */ }
pub trait WifiController { /* scan_24ghz(), connect(ssid, psk), is_online() */ }
pub trait BleOnboarding { /* start_advertising(timeout), stop(), recv/send */ }
pub trait Clock { /* now_utc(), local_minutes_since_midnight() */ }
```

### Three Runtime Backends
1. **Raspberry Pi 3B (`--target aarch64-unknown-linux-gnu`)**: Real Linux drivers (`rppal` GPIO/I2C/SPI, `alsa`, `bluer` BlueZ GATT, `NetworkManager` D-Bus).
2. **macOS Simulator (`CoucouSimulator.app` via `coucou-device-sim` UniFFI)**:
   - Native macOS SwiftUI app spawning 1..N independent simulated boxes (separate temp/app-support `/data` directories + real `iroh` localhost endpoints).
   - SwiftUI renders the 12-LED ring in real time, sends button & virtual NFC card events into the **real Rust state machine**, pipes MacBook `AVAudioEngine` mic/speaker into Rust Opus, and provides fault-injection toggles (*« Couper Wi-Fi »*, *« Débrancher brutalement »*).
   - **iOS Simulator BLE Bridge**: Since Xcode's iOS Simulator lacks `CoreBluetooth` and a live Camera, `companion/ios` abstracts `OnboardingTransport`:
     - **Release / Real iPhone**: `CoreBluetoothTransport` + real `AVFoundation` QR scanner.
     - **`#if DEBUG && targetEnvironment(simulator)` ONLY**: `SimLoopbackTransport` discovers `CoucouSimulator.app` via local Bonjour/TCP and exchanges the **exact same encrypted GATT binary frames**, plus a debug button to paste/pick the simulated box QR payload. Zero simulation code compiles into TestFlight/Release binaries.
3. **Headless Automated Tests (`cargo test`)**: Deterministic `MockClock`, synthetic Opus audio, in-memory/tempdir `/data`, and real localhost `iroh` sockets for E2E and Red Team security suites.
