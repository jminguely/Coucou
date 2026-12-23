# Product

<!-- impeccable:product-schema 1 -->

## Platform

ios

## Stack

- **Companion App (V1):** Native iOS SwiftUI + Swift Concurrency + `XcodeGen` (`project.yml`), distributed to family via Apple TestFlight (Android Kotlin + optional Web client planned for V2 sharing the same core protocol).
- **Shared Core (`coucou-core`):** Rust crate compiled to Raspberry Pi 3B (`aarch64-unknown-linux-gnu`) and Apple `XCFramework` via **UniFFI** (E2EE crypto, `iroh` P2P QUIC transport, wire protocol, SQLite storage, Opus audio).
- **Embedded Box (`coucou-device`):** Single static Rust binary running on Raspberry Pi OS Lite 64-bit (`OverlayFS` read-only OS + dedicated `/data` partition).
- **macOS Simulator (`CoucouSimulator.app`):** Native macOS SwiftUI hardware shell driving the real Rust `coucou-device` state machine via UniFFI for multi-box testing and fault injection on macOS.

## Users

1. **Children (ages ~3–10, nieces and nephews):** Use the physical screenless Coucou box in their bedroom on mains power. They select a recipient with a physical photo NFC card, hold the big red **Parler** button to record/send, and press the big green **Écouter** button to listen. They never touch the companion app.
2. **Parents (Box Admins):** Non-technical adults who unbox and set up a Coucou box at home (BLE + Wi-Fi 2.4 GHz), invite family members, pair physical NFC photo cards, record spoken contact names, adjust max volume and quiet hours, and exchange voice messages with children from their iPhone.
3. **Extended Family (Aunts, Uncles, Grandparents):** Non-technical adults across households who join via a one-time invitation link or QR code to send and receive voice messages with their nieces, nephews, or grandchildren — zero accounts, zero passwords, zero technical setup.
4. **Other Families (Future Plug-and-Play Adoption):** Independent families who can deploy their own Coucou boxes and connect with relatives or friends without hosting a VPN or central server.

## Product Purpose

Coucou lets young children independently send and receive real voice messages with siblings, cousins, parents, aunts, uncles, and grandparents — **without a screen, without an account, and without a single byte of voice audio or personal data ever stored on an external server**.

Success means:
- A non-technical parent can unbox a Coucou box, connect it to home Wi-Fi via Bluetooth, and hear their first test voice message in **under 3 minutes**.
- A grandparent can accept an invitation link in **one tap** and exchange voice messages immediately.
- A 4-year-old can pick up a photo card, hold the red button, say goodnight, and press green when the ring pulses — with zero confusion and zero accidental drops.
- Every voice message stays strictly on the participating Coucou boxes and family smartphones, end-to-end encrypted, resilient to power unplugs and temporary Wi-Fi outages.

## Positioning

Unlike commercial kids' audio messengers and smart speakers (which require cloud accounts, store children's voices on third-party servers, or depend on subscriptions), Coucou is **100% local-first, zero-server-storage, peer-to-peer (`iroh` QUIC by Ed25519 public key) with double encryption and autonomous per-box family governance** — yet feels as effortless as a physical toy and an Apple-grade native app.

## Operating Context

### Physical Hardware (Per Box — Already Ordered)
- **SBC:** Raspberry Pi 3B (1 GB RAM, 2.4 GHz Wi-Fi, Bluetooth 4.1, 32 GB MicroSD, 5 V / 2.5 A Micro-USB PSU).
- **Enclosure:** Teko 215P.5 ABS console (`216 × 130 × 80.5 mm`, screenless).
- **Audio Output:** I2S MAX98357A (3 W) + 5 W 4 Ω enclosed speaker + hardware `SD` shutdown pin (anti-feedback during recording).
- **Audio Input:** Sertronics USB mini microphone (UAC1).
- **NFC Reader:** PN532 V3 (I2C, 3.3 V) + NTAG215 photo cards.
- **Controls & Visual Feedback:** 2 arcade buttons (Red = **Parler**, Green = **Écouter**), 12× WS2812B RGB LED ring (SPI0).

### Core Companion App Journeys (Zero-Jargon Onboarding & Daily Use)
1. **First Launch (1 Screen, Zero Account):** Plain-language privacy promise → enter first name + optional photo (generates local cryptographic identity silently in Keychain) → two clear actions: *"Installer une nouvelle boîte Coucou"* or *"J’ai reçu une invitation"*.
2. **Unbox & Set Up a Box (< 3 min to "Aha Moment"):** Plug in box (breathing blue ring) → scan QR code printed under the box (authenticates BLE automatically, zero iOS Bluetooth settings detour) → if already connected to Wi-Fi, shows a calm green card (*"Déjà connectée à [SSID]"*) with primary *"Continuer"* + secondary *"Changer de réseau Wi-Fi"*; otherwise pick home 2.4 GHz Wi-Fi from networks seen by the Pi → box speaks *"Coucou ! Je suis connectée !"* → name the box → immediate guided first voice message test to hear the box chime and play live.
3. **Invite a Relative, Co-Parent, or Another Box:** Choose role in plain French (*"Un proche (vocaux uniquement)"* vs *"Un autre parent de cette boîte"*) → displays both an in-person QR code and a one-time shareable link (`coucou://invite/...`, 24 h expiry). Recipient accepts in 1 tap.
4. **Pair an NFC Photo Card (Box-Only Pairing in V1):** From a contact's sheet → record spoken name (*"Dites « Mamie »"*) with instant replay → pick one of 8 LED-calibrated contact colors (live preview on the box ring when nearby) → place blank NTAG215 card on the box → box chimes and announces *"Mamie !"* → duplicate card reassignment guard.
5. **Reconfigure Wi-Fi & Human Error States:** Guided 2-step animation (*"Maintenez Rouge + Vert 5 secondes jusqu’à l’anneau bleu"*) for vacations or router changes; calm amber offline indicator (*"Vos messages partiront dès son retour"*) with zero technical error codes.

## Capabilities and Constraints

### Confirmed V1 Capabilities
- Strictly **1-to-1 messaging** in V1 (1 NFC card = 1 person or 1 Coucou box); NFC card pairing strictly via the box's PN532 reader.
- **Forgiving child state machine:** Card placed or tapped remains active while present + 20 s grace period (never cut off while holding **Parler**); 15 s quick-reply window after **Écouter**; 0.8 s minimum hold (anti-accidental tap); 60 s max duration; pre-recorded French system prompts (zero robotic TTS). On incoming voice (outside quiet hours), box plays a gentle chime and pulses the LED comet in the oldest unread sender's color (FIFO). Pressing **Écouter** without a card plays 1 message at a time, seamlessly prepending the sender's recorded spoken name + 250 ms pause (never repeated when that contact's card was just placed). Placing an unassigned/blank NFC card shows a gentle amber glow + chime and blocks Green/Red until lifted so another contact's message is never played by surprise.
- **Direct P2P transport (`iroh`) + local queues:** Outbox with exponential backoff on sender; on iOS, immediate pull on app open + `BGAppRefreshTask` + local notifications (zero push server in V1, optional `wake_url` protocol hook reserved for V2 blind APNs/FCM wake).
- **Autonomous per-box governance:** Each box is source of truth for its config, admins (1..N parents), contacts, NFC cards, max volume, and quiet hours (chime muted + LEDs dimmed at night).
- **Strict security & retention:** Double encryption in transit (QUIC/TLS 1.3 mutual auth + X25519/ChaCha20-Poly1305/Ed25519 E2EE envelope); sealed outbox purged on ACK; Pi inbox encrypted at rest + short retention (all unread + last read per contact / 7 days max); read-only `OverlayFS` OS + signed Ed25519 A/B OTA updates with automatic `systemd` rollback; BLE disabled outside first boot or 5 s Red+Green physical combo.
- **Full macOS simulation & adversarial testing:** `CoucouSimulator.app` (multi-box Xcode simulator) + `#if DEBUG && targetEnvironment(simulator)` encrypted loopback for BLE onboarding + deterministic unit, localhost `iroh` E2E, and Red Team security suites.

### Deliberately Deferred to V2
- Android companion app (Kotlin + UniFFI) and optional Web client.
- Multi-recipient / group NFC cards (e.g., *"Papa & Maman"*).
- Blind stateless APNs/FCM real-time wake relay (hooked via `wake_url`).
- iPhone CoreNFC card pairing.

## Brand Commitments

- **Name:** Coucou.
- **Language:** French UI by default across the companion app and box voice prompts, structured cleanly for future localization (FR / EN / DE).
- **Tone of Voice:** Warm, plain, reassuring, family-first French. Never expose technical jargon (*NodeId*, *Ed25519*, *GATT*, *P2P*, *OverlayFS*) in user-facing copy.
- **Visual World (User-Pinned):** Warm, tactile, playful family aesthetic (*« Jouet Tactile » — Dieter Rams × Brio*) deliberately departing from the strict monochrome Helvet chassis while preserving Helvet's engineering rigor, calm hierarchy, tabular durations/timestamps, and first-class Light + Dark mode craft.
- **Engineering Heritage:** Adopts Helvet conventions (`~/Dev/helvet/docs/ENGINEERING.md`) for local-first SQLite hygiene, `Makefile` grammar, `XcodeGen`, just-in-time OS permissions, and TestFlight release discipline.

## Evidence on Hand

- Confirmed hardware BOM ordered by the user (Pi 3B, Teko 215P.5, MAX98357A, Sertronics USB mic, PN532 V3, NTAG215, 2× arcade buttons, 12× WS2812B ring).
- Reference engineering conventions in `~/Dev/helvet/docs/ENGINEERING.md` and `~/Dev/helvet/docs/ANTI_PATTERNS.md`.
- **Absences (do not fabricate):** No final box photography, no pre-recorded French voice prompt audio files yet, no App Store marketing copy, pricing, or commercial claims (this is a private family & open-hobbyist hardware/software project).

## Product Principles

1. **Zero Cloud Storage, Zero Compromise:** Personal data and children's voices never rest on any third-party or central server — ever.
2. **Physical Toy Simplicity, Cryptographic Rigor Underneath:** All P2P, key exchange, and E2EE complexity is completely invisible behind physical rituals (plug in, scan QR, tap photo card, hold red, press green).
3. **Graceful Under Real Family Chaos:** Survives abrupt power unplugs, 2.4 GHz Wi-Fi hiccups, sleeping iPhones, and toddlers bumping the box mid-sentence.
4. **Adult Calm, Child Joy:** The companion app respects busy parents and grandparents with fast, unmistakable native iOS ergonomics while echoing the colorful warmth of the physical Coucou box.
5. **Test Everything Before Soldering:** Every cryptographic invariant, state-machine edge case, and onboarding failure path is provable locally on macOS via simulation and automated adversarial tests.

## Accessibility & Inclusion

- **Grandparent-friendly legibility:** Full iOS Dynamic Type support (never hard-coded small labels), minimum `44×44 pt` touch targets (larger `56–72 pt` for primary voice record/play controls), clear plain-French labels alongside icons.
- **Color is never the sole indicator:** Contact LED colors and online/offline states always pair color with names, photos, shapes, or explicit status text (WCAG AA contrast ≥ 4.5:1 in both Light and Dark Mode).
- **Just-in-time permissions & Reduce Motion:** Request Microphone, Camera, Bluetooth, and Notifications strictly at the moment of use with plain-French rationale; honor iOS Reduce Motion across LED-ring previews and voice waveform animations.
