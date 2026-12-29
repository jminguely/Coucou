# Coucou — Audit & Roadmap (`v0.4.0`)

> **Dernière mise à jour :** 26 décembre 2026 — **Sprint P0 complété (`v0.4.0`, 55/55 tests Rust OK, `clippy -D warnings` propre, `CoucouIOS.app` OK, OTA Pi `v0.4.0` signée et vérifiée).**

---

## Vue d'ensemble des phases

| Phase | Objectif | Statut |
|---|---|---|
| **P0 — Stabilisation & Sécurité « Prêt pour la famille »** | Audio 60 s compact (`CCAD` + `serde_bytes`), OTA A/B anti-brick, `/data` auto-expand, Keychain/iCloud iOS, Wi-Fi Settings, BLE/SQLite/QUIC hardening | **✅ Terminé (`v0.4.0`)** |
| **P1 — Notifications instantanées & Vie quotidienne** | Relais APNs aveugle (Zero-Knowledge), mode Sieste 1 h/2 h, statut présence & RSSI, lecteur iOS avancé, favoris/export `.m4a` | ⬜ À planifier |
| **P2 — Hardware V2 (Pi Zero 2 WH + Audio Pro)** | Micro I2S `SPH0645`/`INMP441`, broche `SD` anti-pop configurable, `AudioQueue`, RTC DS3231 I2C, générateur PDF cartes NFC CR80 | ⬜ À planifier |
| **P3 — Industrialisation, Refactoring & Produit** | Découpage god-files (`ffi`, `BoxDetailView`, `CoucouAppStore`), `UserDefaults` → SQLite, CI GitHub Actions, multi-langue FR/EN/DE | ⬜ À planifier |

---

## Partie 1 — Statut de l'audit technique & sécurité

### 🔴 Critiques (`C1`–`C6`) — **6/6 résolus en `v0.4.0` ✅**

| # | Domaine | Problème | Statut `v0.4.0` |
|---|---|---|---|
| **C1** | **Protocole / Audio** | PCM brut 24 kHz + CBOR sans `serde_bytes` (>6,3 s cassé, `PullBatch` bloqué) | **✅ Résolu** — Encodage `CCAD` IMA-ADPCM 16 kHz wideband (~480 Ko / 60 s) + `serde_bytes` + pagination `PullBatch` (750 Ko/lot) + test `sec10` (`core/src/audio.rs`, `core/src/transport.rs`). |
| **C2** | **OTA / Fiabilité Pi** | Rollback OTA auto-bloquant (`ExecStartPre`, `StartLimitBurst=3`, confirm prématuré) | **✅ Résolu** — Guard autonome `/usr/local/sbin/coucou-ota-guard.sh`, `StartLimitBurst=6`, `confirm_healthy_boot` déplacé après init SPI/GPIO (`provisioning/coucou-device.service`, `provisioning/setup-pi3b.sh`, `device/src/daemon.rs`). |
| **C3** | **Image SD Pi** | Auto-expansion `/data` échoue (`parted` manquant) + OverlayFS avalé | **✅ Résolu** — `parted` ajouté au rootfs, `coucou-firstboot.sh` sans `\|\| true` silencieux, suppression flag OverlayFS uniquement après succès (`provisioning/setup-pi3b.sh`, `provisioning/build-image-inner.sh`). |
| **C4** | **Sécurité iOS** | `device.key` & SQLite sauvegardés sur iCloud, sel statique sans Keychain | **✅ Résolu** — Exclusion backup iCloud + `completeUntilFirstUserAuthentication` + secret aléatoire Keychain (`AfterFirstUnlockThisDeviceOnly`) avec migration transparente (`companion/ios/Sources/Hardware/CoucouKeychain.swift`, `companion/ios/Sources/Models/CoucouAppStore.swift`). |
| **C5** | **Sécurité Pi** | Politique D-Bus `Properties` / `ObjectManager` non scopée à `org.bluez` | **✅ Résolu** — Toutes les règles D-Bus strictement scopées à `send_destination="org.bluez"` (`provisioning/setup-pi3b.sh`, `scripts/factory-reset-pi.sh`). |
| **C6** | **UX iOS** | « Changer de réseau Wi-Fi » était un stub qui fermait juste la fenêtre | **✅ Résolu** — Ouvre désormais directement `BoxSetupWizardView` et rafraîchit l'état boîte à la fermeture (`companion/ios/Sources/Views/BoxDetailView.swift`). |

---

### 🟠 Haute priorité (`H1`–`H19`) — **17/19 résolus, 2 partiels (prévus en P2/P3)**

#### Sécurité & Protocole (`core/`)
- ✅ **H1 — AuthZ `pull_from_peer` & anti-IDOR `DeliveryAck`** : `apply_delivery_ack` filtré par `peer_node_id`, contrôle `Active` + `sender_id == remote_id` dans `pull_from_peer`, test `sec11` (`core/src/storage.rs`, `core/src/transport.rs`).
- ✅ **H2 — Timeouts QUIC & plafond connexions** : `Semaphore(32)` + timeouts 20 s (90 s OTA) sur toutes les opérations QUIC (`core/src/transport.rs`). *(Note : rate-limit dédié sur `InviteAccept` non authentifié à affiner en P3.)*
- ✅ **H3 — Contrôle `was_contributory()` X25519** : vérifié sur les 4 échanges DH (Voix & BLE) + test `sec10` (`core/src/crypto.rs`, `core/src/ble.rs`).
- ✅ **H4 — `device.key` en `0600`** : `OpenOptionsExt::mode(0o600)` atomique + `identity/` en `0700` + test `sec11` (`core/src/storage.rs`).
- ✅ **H5 — Signature BLE `ServerHello` complète & séparation directionnelle** : `protocol_version`, `box_name` et `palette_v3` signés, AAD `b'C'`/`b'S'`, `checked_add(1)` sur compteurs (`core/src/ble.rs`).

#### Firmware Pi & Matériel (`device/`, `provisioning/`, `scripts/`)
- ✅ **H6 — Cache `BoxSettings` en RAM + Watchdog dans boucle matérielle** : fin des 100 req SQLite/s, `MissedTickBehavior::Skip`, `WATCHDOG=1` dans `run_linux_hardware_loop`, `now_utc_secs_fast()` sans spawn `date` (`device/src/state_machine.rs`, `device/src/daemon.rs`).
- ✅ **H7 — OTA vérifiée avant téléchargement + streaming borné** : `verify_manifest_signature` avant HTTP GET binaire, cap 64 Mo en streaming, symlink temporaire unique + `fsync` dossier (`core/src/ota.rs`, `device/src/ota_updater.rs`).
- ✅ **H8 — `OutboxBackoff` branché + détection Wi-Fi `IdleOfflineAmber`** : retry exponentiel actif + polling `/sys/class/net/wlan0/operstate` toutes les 15 s (`device/src/daemon.rs`).
- 🟡 **H9 — Horloge Pi sans RTC (Partiel)** : timeout BLE basculé sur `Instant` monotone (`device/src/drivers/ble_bluez.rs`). La dérive absolue hors-ligne avant NTP sera réglée définitivement en **P2** par un module RTC DS3231 (~3 CHF sur le bus I2C existant).
- ✅ **H10 — Boot hors-ligne instantané** : `network-online.target` remplacé par `network.target` (`provisioning/coucou-device.service`).
- 🟡 **H11 — Audio Pi (Partiel)** : `Drop` sur `ActiveRecording`, arrêt propre `arecord` + `amp_shutdown(false)` sur combo 5 s/15 s, suppression du faux vocal « bip-bip » (`device/src/drivers/audio_alsa.rs`, `device/src/state_machine.rs`). *Reste pour **P2 (Hardware V2)** : polarité `SD` configurable + séquençage `ChimeStartTalk` → `SD=OFF` + `AudioQueue` pour ne plus écraser les clips consécutifs.*
- ✅ **H12 — Wi-Fi `nmcli` sûr** : profil temporaire `coucou-wifi-next` (l'ancien Wi-Fi est restauré si mot de passe faux) + support des réseaux ouverts (`device/src/drivers/wifi_nmcli.rs`).
- ✅ **H13 — Polkit scopé + hygiène scripts ops** : Polkit limité aux 5 actions Wi-Fi, `ota_state.json` + `/data/timezone` purgés dans `scripts/factory-reset-pi.sh`, vérification `PINNED_MAINTAINER_PK_HEX` dans `scripts/release-pi-ota.sh`, plafond `journald` 32 Mo (`provisioning/setup-pi3b.sh`).

#### App iOS (`companion/ios/`)
- ✅ **H14 — BLE `OnboardingTransport`** : tokens UUID par requête, rebasing sûr `rxBuffer`, `didDisconnectPeripheral`, état `.unsupported` géré (`companion/ios/Sources/Transport/OnboardingTransport.swift`). *(Note : backpressure `didWriteValueFor` à peaufiner en P3 si besoin.)*
- ✅ **H15 — Fin de la tempête main-thread 5 s** : chargement PCM paresseux à la lecture (`loadPcmForPlayback`), zéro redéchiffrement inutile toutes les 5 s (`companion/ios/Sources/Models/CoucouAppStore.swift`, `companion/ios/Sources/Views/ConversationView.swift`).
- ✅ **H16 — Purge & protection des vocaux envoyés** : `completeFileProtectionUntilFirstUserAuthentication` + purge auto plafonnée aux 40 derniers fichiers (`companion/ios/Sources/Models/CoucouAppStore.swift`). *(Migration complète vers stockage chiffré SQLite/blob en P3.)*
- ✅ **H17 — Enregistrement micro propre** : fin de la fuite micro sur permission / swipe-down, cap 10 s sur le prénom vocal, fin du fallback onde sinusoïdale 523 Hz (`companion/ios/Sources/Views/ConversationView.swift`, `companion/ios/Sources/Views/BoxDetailView.swift`, `companion/ios/Sources/Models/CoucouAppStore.swift`). *(Gestion `AVAudioSession.interruptionNotification` / appels entrants en P1.)*
- ✅ **H18 — `QRCodeScannerView`** : ne se fige plus après un QR non-Coucou (debounce 1,2 s) (`companion/ios/Sources/Hardware/QRCodeScannerView.swift`).
- ✅ **H19 — Statut en-ligne + FIFO notifications + format `1:00`** : statut `isOnline` mis à jour pour *tous* les pairs dans `syncAll()`, déduplication FIFO ordonnée (250 derniers), formatage `1:00` corrigé (`companion/ios/Sources/Models/CoucouAppStore.swift`, `companion/ios/Sources/Views/MainTabView.swift`, `companion/ios/Sources/Hardware/CoucouNotificationManager.swift`).

---

### 🟡 Dette technique restante (suivie pour P1–P3)

- [ ] **Découpage des gros fichiers :** `ffi/src/lib.rs` (2 760 l., isoler `simulator` derrière une feature Cargo), `BoxDetailView.swift` (1 760 l.), `CoucouAppStore.swift` (1 700 l.), `state_machine.rs` (1 980 l.).
- [ ] **Unification `UserDefaults` → SQLite** sur iOS (migrer `peerIrohAddrs`, `deletedPeerNodeIds`, `customBoxNames`, `notifiedMsgIds`) + chiffrement des vocaux envoyés via `AtRestCipher`.
- [ ] **Drivers Pi :** ne plus garder `state_arc.lock()` pendant les 20 s de `nmcli` dans `device/src/drivers/ble_bluez.rs`, file TX BLE sérialisée, retry boot PN532 I2C + gestion d'erreur poll I2C.
- [ ] **Sécurité image & scripts :** vérification SHA-256 de l'image Raspberry Pi OS dans `provisioning/build-image.sh`, création `0600` atomique dans `device/src/bin/coucou-ota-tool.rs`, permettre de ré-inviter un contact précédemment révoqué.
- [ ] **Accessibilité & UX finitions :** gestion des interruptions audio (`AVAudioSession.interruptionNotification`), afficher un bandeau discret sur `lastSyncError`, supprimer les derniers force-unwraps (`!`) dans `IOSVoiceAudioEngine`/`BoxDetailView`.

---

## Partie 2 — Prochaines phases de la Roadmap

### 🔔 Phase P1 — Notifications instantanées & Vie quotidienne (App + Boîte)
- [ ] **Relais Push APNs « aveugle » (Zero-Knowledge Wake-up — Cloudflare Worker gratuit)** : si le test `BGAppRefreshTask` montre des délais iOS trop longs (>15–30 min), ajouter un ping anonyme vide + `Notification Service Extension` iOS pour des notifs en **1–3 s** avec **zéro stockage serveur**.
- [ ] **Mode « Sieste » en 1 tap (1 h / 2 h)** : mise en silence temporaire depuis l'app en plus des heures calmes nocturnes fixes.
- [ ] **Présence & santé de la boîte** : dernière connexion (« Vue il y a 3 min »), qualité Wi-Fi (RSSI), bandeau d'erreur réseau discret pour tous les proches.
- [ ] **Lecteur vocal iOS enrichi** : scrubbing cliquable sur la forme d'onde, vitesse `1× / 1,5×`, bascule écouteur/haut-parleur (capteur de proximité) + gestion interruptions appel entrant.
- [ ] **Souvenirs favoris & export `.m4a`** : épingler des messages vocaux précieux sur l'iPhone (survivent aux 7 jours de la boîte) + export vers Fichiers/Photos.

### 🛠️ Phase P2 — Hardware V2 (Raspberry Pi Zero 2 WH + Audio Pro)
*(cf. [hardware/RASPI-ZERO.md](hardware/RASPI-ZERO.md) · Liste de courses & plan Teko 115P.5 : [hardware/Prototype-v2.md](hardware/Prototype-v2.md))*
- [ ] **Support micro I2S (`SPH0645LM4H` / `INMP441`)** : détection auto USB/I2S, overlay device-tree full-duplex, filtre passe-haut DC-offset dédié.
- [ ] **Zéro pop matériel via broche `SD` du MAX98357A (`GPIO 25`)** : polarité configurable (transistor NPN/MOSFET ou direct) + séquençage `ChimeStartTalk` → `SD=OFF` → `arecord`.
- [ ] **File d'attente audio (`AudioQueue`)** : enchaînement sans coupure (`CarteAssociee` + prénom vocal) et synchro exacte durée LED/QuickReply.
- [ ] **Module RTC matériel optionnel (`DS3231` sur I2C)** : heure exacte même sans Wi-Fi au démarrage (résout définitivement H9).
- [ ] **Générateur PDF de cartes photo NFC (format CR80)** : depuis l'app iOS, créer un PDF prêt à imprimer avec photo du proche + bandeau uni/duotone exact pour coller sur une carte NTAG215.

### 🧩 Phase P3 — Industrialisation, Qualité & Produit
- [ ] **Refactoring modulaire & séparation `simulator`** (`ffi/`, `BoxDetailView`, `CoucouAppStore`, `UserDefaults` → SQLite).
- [ ] **CI GitHub Actions** : `cargo test`, `cargo clippy -D warnings`, `cargo audit`, suite Red Team sécurité et build `CoucouIOS` automatiques.
- [ ] **Multi-langue (FR / EN / DE)** via catalogue `.xcstrings`.
- [ ] **Mode « Boîte ↔ Boîte » enrichi** & **Kit atelier `manufacture-box.sh`** avec vérif SHA-256 de l'image de base.
