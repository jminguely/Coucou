# Guide de premier test matériel : iPhone physique & Raspberry Pi 3B

Ce guide rassemble l’ordre exact des étapes pour tester **dès aujourd’hui sur ton Raspberry Pi 3B nu** (avant même l’arrivée des boutons, HP, micro, PN532 et anneau LED), puis sur le montage complet.

---

## 0. Tester dès maintenant sur Raspberry Pi 3B nu (0 soudure, 0 périphérique)

Avec juste ton **Pi 3B + MicroSD (Raspberry Pi OS Lite 64-bit) + alim 5 V + Wi-Fi 2,4 GHz**, tu peux déjà valider en conditions réelles ~80 % du produit : noyau ARM64, chiffrement au repos lié au vrai serial `/proc/cpuinfo`, SQLite WAL, OTA A/B, Wi-Fi `nmcli`, et un **vrai échange vocal chiffré E2EE sur `iroh` QUIC entre ton Pi 3B et ton MacBook** !

### A. Lancer l’auto-diagnostic embarqué sur le Pi 3B
Une fois `coucou-device` déployé (via `make build-pi` puis `scp`, voir §1 & §3B) :
```bash
ssh pi@coucou.local '~/coucou-bundle/coucou-device --self-test'
```
Vérifie en 2 secondes sur le vrai ARM64 :
- `[1/5]` Lecture du vrai serial matériel `/proc/cpuinfo`
- `[2/5]` Crypto E2EE + SQLite WAL + audit disque zéro clair
- `[3/5]` Vrai bind `iroh` QUIC + livraison vocale sur le noyau Linux du Pi
- `[4/5]` Vérification signature Ed25519 OTA + rollback automatique après 3 boots
- `[5/5]` Scan Wi-Fi 2,4 GHz réel via `nmcli`

### B. Banc de test interactif SSH : vrai échange P2P `iroh` **Pi 3B ↔ MacBook** !
1. **Terminal 1 (sur ton Raspberry Pi 3B en SSH)** :
   ```bash
   ~/coucou-bundle/coucou-device --bench-mode --data-dir /tmp/pi-box
   ```
   Tape `invite` (génère une vraie invitation unique `coucou://invite/v1?p=...`) et `addr` (affiche l’adresse `iroh` du Pi).

2. **Terminal 2 (sur ton MacBook)** :
   ```bash
   cargo run -p coucou-device -- --bench-mode --data-dir /tmp/mac-peer
   ```
   Tape :
   ```text
   accept <coucou://invite/v1?p=...> <iroh_addr_json_du_Pi>
   card 04BENCH001
   talk
   flush <iroh_addr_json_du_Pi>
   ```
   → Ton MacBook chiffre un vocal E2EE et l’envoie **en vrai P2P `iroh` QUIC sur ton réseau Wi-Fi vers le Pi 3B** !

3. **De retour dans le Terminal 1 (sur le Pi 3B)** :
   - Tape `status` → **Unread : 1** !
   - Tape `listen` → le Pi déchiffre le fichier `/tmp/pi-box/blobs/inbox/...` avec la clé liée à son vrai serial CPU, simule la lecture HP et ouvre la fenêtre **Réponse rapide (15 s)** !
   - Tape `talk` → le Pi coupe l’ampli virtuel (`AMP SD MUTED`), enregistre et scelle un vocal E2EE dans son `outbox` !
   - Tape `audit` → confirme **zéro octet audio en clair** sur la MicroSD du Pi !
   - *(Côté MacBook, tape `pull <iroh_addr_json_du_Pi>` pour récupérer la réponse du Pi !)*

4. **Test du QR code réel avec ton iPhone physique** :
   ```bash
   ssh pi@coucou.local '~/coucou-bundle/coucou-device --print-setup-qr --data-dir /tmp/pi-box'
   ```
   Affiche l’URI `coucou://setup/v1?...` persistée sur le Pi, prête à être encodée en QR et scannée par la caméra de `CoucouIOS`.

---

## 1. Préparer la toolchain sur ton MacBook (une seule fois)

Vérifie ton environnement en 1 commande :
```bash
make doctor
```

Si `rustup` n’est pas encore installé (cas d’un `rustc` Homebrew par défaut) :
```bash
# 1. Installer rustup (ajoute ~/.cargo/bin devant Homebrew dans ton PATH)
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
source "$HOME/.cargo/env"

# 2. Ajouter les cibles iPhone + iOS Simulator + Raspberry Pi 3B (64-bit)
rustup target add aarch64-apple-ios-sim aarch64-apple-ios aarch64-unknown-linux-gnu

# 3. Cross-compilation ultra-simple vers Linux ARM64 depuis macOS
brew install zig
cargo install cargo-zigbuild
```

Puis génère les deux artefacts natifs :
```bash
make build-apple   # Construit CoucouFFI.xcframework (macOS + iOS Simulator + iOS Device)
make build-pi      # Construit dist/pi3b/coucou-device + scripts SD Pi 3B
```

---

## 2. Premier test sur ton iPhone physique (`CoucouIOS`)

1. Branche ton iPhone en USB et ouvre le projet :
   ```bash
   make dev-ios
   ```
2. Dans Xcode → cible **CoucouIOS** → onglet **Signing & Capabilities** :
   - Choisis ton **Apple Development Team** (celui déjà utilisé pour tes apps Helvet).
   - Vérifie que les permissions caméra, micro et Bluetooth sont bien dans Info.plist (déjà générées par `project.yml`).
3. Sélectionne ton **iPhone physique** dans la barre Xcode et appuie sur `⌘R`.
4. Vérifie dès le premier lancement :
   - Écran d’accueil **« Bienvenue sur Coucou »** en Clair et en Sombre (aucune popup système au lancement !).
   - Tape ton prénom → **« Installer une nouvelle boîte »** → Étape 2 → **« Ouvrir la caméra pour scanner le QR »** : la demande d’accès Caméra s’affiche *just-in-time* et scanne un QR `coucou://setup/v1?...`.
   - Dans une conversation, appuie sur le gros bouton **Rouge Parler** : la demande Micro s’affiche *just-in-time*, enregistre ta voix et la rejoue via **Vert Écouter**.

---

## 3. Premier test sur ton Raspberry Pi 3B (sur bureau, avant mise en boîtier)

### A. Flasher la MicroSD 32 Go
1. Avec **Raspberry Pi Imager**, flashe **Raspberry Pi OS Lite (64-bit)** (Bookworm/Trixie, sans bureau).
2. Dans les options avancées de Pi Imager (pour le bring-up dev uniquement) :
   - Hostname : `coucou`
   - Active **SSH** avec ta clé publique
   - Configure ton **Wi-Fi 2,4 GHz** de dev (le Pi 3B standard ne voit que le 2,4 GHz !)
3. Câble les composants selon [WIRING.md](WIRING.md) — **vérifie ces 3 points critiques avant d’alimenter** :
   - **PN532 V3** alimenté en **3,3 V** (Pin 1) avec switchs DIP sur **`SEL0=1, SEL1=0`**.
   - **WS2812B** sur **`GPIO 10` (Pin 19)** via résistance `330 Ω` + condensateur `470 µF` sur `5V/GND`.
   - **MAX98357A** sur `GPIO 18/19/21` (+ `GPIO 25` pour `SD` anti-larsen).

### B. Déployer `coucou-device` et durcir le Pi (en gardant SSH actif pendant tes tests)
Depuis ton MacBook :
```bash
scp -r dist/pi3b pi@coucou.local:~/coucou-bundle
ssh pi@coucou.local 'cd ~/coucou-bundle && sudo COUCOU_DEV_SSH=1 ./setup-pi3b.sh'
```
Puis copie le binaire dans `slot_a`, active le lien symbolique `current` et redémarre pour activer I2S/I2C/SPI + `core_freq=250` :
```bash
ssh pi@coucou.local '
  sudo install -m 0755 -o coucou -g coucou ~/coucou-bundle/coucou-device /data/app/slot_a/coucou-device
  sudo ln -sfn slot_a /data/app/current
  sudo reboot
'
```

### C. Tester chaque composant un par un (checklist matérielle)
Après redémarrage :
```bash
# 1. Vérifier zéro sous-tension (doit afficher throttled=0x0)
vcgencmd get_throttled

# 2. Vérifier la détection I2C du PN532 à l'adresse 0x24
sudo i2cdetect -y 1

# 3. Lancer les 4 tests intégrés de coucou-device :
sudo -u coucou /data/app/current/coucou-device --hw-test leds      # 8 couleurs Coucou à 35 % sur l'anneau WS2812B
sudo -u coucou /data/app/current/coucou-device --hw-test nfc       # Pose une carte NTAG215 -> affiche l'UID 7 octets
sudo -u coucou /data/app/current/coucou-device --hw-test buttons   # Appuie sur Rouge (GPIO 17) & Vert (GPIO 27)
sudo -u coucou /data/app/current/coucou-device --hw-test wifi      # Liste les réseaux 2,4 GHz vus par le Pi 3B

# 4. Générer et afficher le QR code unique à coller sous le boîtier Teko 215P.5 :
sudo -u coucou /data/app/current/coucou-device --print-setup-qr --data-dir /data
```

### D. Verrouillage final (avant d’offrir la boîte aux nièces & neveux)
Une fois tous les tests matériels validés :
1. Désactive SSH : `sudo systemctl disable --now ssh`
2. Monte ta partition dédiée `/data` dans `/etc/fstab` (`defaults,noatime,nodiratime,commit=5`)
3. Active `OverlayFS` en lecture seule sur `/` : `sudo raspi-config nonint do_overlayfs 0 && sudo reboot`
4. Vérifie le service : `systemctl status coucou-device` (doit afficher `active (running)` avec `STATUS=Coucou ... online`).
