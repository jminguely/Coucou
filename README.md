# Coucou

**Boîtier de messagerie vocale fixe pour enfants, sans écran et strictement privé — zéro stockage sur serveur externe.**

Les enfants échangent des messages vocaux entre boîtes Coucou et avec leurs parents/proches via l’application compagnon iOS, en posant simplement une carte photo NFC sur un anneau lumineux et en appuyant sur deux gros boutons d’arcade (**Parler** / **Écouter**).

---

## Principes clés
- **Zéro cloud :** aucun message vocal, contact ni métadonnée n’est jamais stocké sur un serveur central. Transport P2P direct (`iroh` QUIC) + double chiffrement de bout en bout (`X25519` + `XChaCha20-Poly1305` + `Ed25519`).
- **Robuste aux coupures de courant :** Raspberry Pi 3B avec OS en lecture seule (`OverlayFS`) et partition `/data` ext4 dédiée (SQLite WAL + chiffrement au repos lié au numéro de série matériel).
- **Mises à jour OTA signées :** slots A/B atomiques, signature `Ed25519`, protection anti-downgrade SemVer et rollback automatique après 3 échecs de démarrage.
- **Simulation complète sur macOS :** simulateur matériel Teko 215P.5 (`CoucouSimulator.app`) relié au vrai cœur Rust (`UniFFI`) + suite de tests unitaires, E2E et Red Team.

---

## Structure du monorepo

| Dossier | Contenu |
| :--- | :--- |
| `core/` | Cœur Rust partagé (`coucou-core`) : crypto E2EE, protocole CBOR `coucou/v1`, transport `iroh`, stockage SQLite WAL chiffré au repos, BLE chiffré, OTA Ed25519, tests E2E & Red Team. |
| `device/` | Démon embarqué Raspberry Pi 3B (`coucou-device`) : machine à états enfant, drivers Linux (WS2812B SPI0, PN532 I2C, GPIO, ALSA MAX98357A, BlueZ GATT `zbus`, `nmcli` 2,4 GHz), OTA A/B & garde `systemd`. |
| `ffi/` | Pont UniFFI (`coucou-ffi`) générant `CoucouFFI.xcframework` (`ios-arm64`, `ios-arm64-simulator`, `macos-arm64`). |
| `companion/ios/` | Application compagnon iOS SwiftUI (`CoucouIOS`, `XcodeGen`) au design « Jouet Tactile » (Light & Dark Mode). |
| `simulator/macos/` | Simulateur matériel macOS (`CoucouSimulator.app`) pour tester le boîtier sans matériel. |
| `provisioning/` | Durcissement Pi 3B, pare-feu `nftables`, service `systemd` et générateur d’image SD 3 partitions (`build-image.sh`). |
| `hardware/` | Schéma de câblage GPIO sans conflit, checklist bring-up et manuel complet de fabrication. |
| `scripts/` | Build cross-compile Pi 3B, XCFramework Apple, signature OTA, atelier fabrication (PDF QR A6) et release TestFlight. |

---

## Documentation
- [PRODUCT.md](PRODUCT.md) — Vision produit, parcours parents/enfants et périmètre V1/V2.
- [DESIGN.md](DESIGN.md) — Système visuel « Jouet Tactile » et palette calibrée UI ↔ WS2812B.
- [ARCHITECTURE.md](ARCHITECTURE.md) — Protocole réseau, schéma SQLite, machine à états, BLE GATT et OTA A/B.
- [SECURITY.md](SECURITY.md) — Modèle de menace (T1–T8), invariants cryptographiques et tests Red Team.
- [hardware/WIRING.md](hardware/WIRING.md) — Câblage GPIO 40 pins sans conflit et budget alimentation `5 V / 2,5 A`.
- [hardware/BOX_MANUFACTURING.md](hardware/BOX_MANUFACTURING.md) — Guide complet : image SD anti-corruption, fabrication d’une boîte, autocollant QR A6, OTA et TestFlight.

---

## Commandes courantes (`Makefile`)

```bash
make doctor           # Vérifier l’environnement local (Rust, Zig, XcodeGen, iOS)
make test             # Tests unitaires Rust (core + device + ffi)
make test-e2e         # Test E2E P2P réel sur localhost iroh
make security-check   # Clippy -D warnings + suite Red Team sécurité
make build-apple      # Compiler CoucouFFI.xcframework + bindings Swift
make build-pi         # Cross-compiler coucou-device pour Raspberry Pi 3B
make build-image      # Générer une image SD 3 partitions (.img.xz) via Docker
make sim              # Lancer le simulateur matériel macOS
make dev-ios          # Régénérer et ouvrir companion/ios/Coucou.xcodeproj
make release-pi-dry   # Signer et vérifier une release OTA Pi 3B en local
make release-pi       # Publier une release OTA Pi 3B (auto-bump patch si le tag existe ; options BUMP=minor|major|patch ou VERSION=X.Y.Z)
make release-ios-dry  # Archiver l’app iOS localement sans uploader sur TestFlight
make release-ios      # Publier sur TestFlight (auto-bump patch + build ; options BUMP=minor|major|patch|none ou VERSION=X.Y.Z)
```
