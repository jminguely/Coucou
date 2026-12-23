# Coucou — Guide complet de fabrication, mise en production & maintenance

Ce manuel regroupe toutes les procédures reproductibles pour :
1. Créer une carte SD **anti-corruption** (OS en lecture seule `OverlayFS` + partition `/data` dédiée),
2. Mettre en service une nouvelle boîte en atelier et **imprimer son autocollant QR unique**,
3. Publier une **mise à jour OTA signée Ed25519** vers toutes les boîtes de la famille,
4. Distribuer l’app iOS via **TestFlight**,
5. Dépanner ou remettre à zéro une boîte.

---

## 1. Préparer une carte SD 32 Go anti-corruption (`OverlayFS` + `/data`)

### Pourquoi 3 partitions ?
| Partition | Point de montage | Format | Rôle |
| :--- | :--- | :--- | :--- |
| `mmcblk0p1` | `/boot/firmware` | FAT32 | Firmware Pi + `config.txt` (`I2S`, `I2C`, `SPI`, `core_freq=250`) |
| `mmcblk0p2` | `/` | ext4 **OverlayFS (lecture seule)** | OS Raspberry Pi OS Lite figé — **immunisé contre les débranchements brutaux** |
| `mmcblk0p3` | `/data` | ext4 (`noatime,commit=5`) | SQLite WAL, vocaux chiffrés au repos, clés, slots OTA `slot_a` / `slot_b` |

> **Règle d’or :** l’image `.img.xz` ne contient **aucune clé secrète (`device.key`, `setup_qr.secret`) ni aucun mot de passe Wi-Fi**. Chaque boîte génère sa propre identité cryptographique au premier boot.

### Construire l’image SD sur ton Mac (une seule fois par version)
Assure-toi que Docker Desktop est lancé, puis :
```bash
# Image atelier (SSH temporairement ouvert pour lancer ./scripts/manufacture-box.sh, puis verrouillé en fin d’atelier)
make build-image PROFILE=dev

# OU image production directe (SSH/Avahi coupés + OverlayFS activé dès le 1er boot)
make build-image PROFILE=prod
```
Le fichier est créé dans `dist/images/coucou-pi3b-<profile>-v<version>.img.xz`.

### Flasher une nouvelle carte MicroSD 32 Go
1. Ouvre **Raspberry Pi Imager** → *Modèle : Raspberry Pi 3* → *OS : Utiliser une image personnalisée* → sélectionne `dist/images/coucou-pi3b-dev-v*.img.xz`.
2. Pour le mode atelier (`PROFILE=dev`), configure uniquement ton Wi-Fi d’atelier + l’utilisateur `coucou` dans les options avancées d’Imager (les réglages Wi-Fi seront remplacés par ceux des parents lors de l’installation BLE).
3. Insère la carte SD dans le Raspberry Pi 3B et allume-le : au premier démarrage, `coucou-firstboot.service` étend automatiquement `/data` (`p3`) à toute la capacité des 32 Go !

---

## 2. Assemblage & mise en service d’une nouvelle boîte (atelier)

1. Câble tous les composants selon [hardware/WIRING.md](WIRING.md) *(rappel PN532 : **3,3 V strict** + DIP `SEL0=1, SEL1=0` ; anneau LED sur `GPIO 10`)*.
2. Lance le script d’atelier depuis ton Mac :
   ```bash
   ./scripts/manufacture-box.sh coucou@coucou-proto-1.local
   ```
   Le script enchaîne automatiquement :
   - Vérification de l’alimentation (`vcgencmd get_throttled == 0x0`) et de la partition `/data`,
   - Les **5 self-tests** embarqués (`crypto`, `SQLite WAL`, `iroh QUIC`, `OTA rollback`, `Wi-Fi 2,4 GHz`),
   - Les **tests matériels interactifs** (anneau LED 8 couleurs, haut-parleur 5 W, boutons Rouge/Vert, lecteur NFC PN532),
   - Remise à zéro propre de `/data` et génération de l’identité unique de cette boîte (`Coucou-XXXX`),
   - Génération et ouverture de la **fiche A6 prête à imprimer** (`dist/stickers/coucou-Coucou-XXXX.pdf`) :
     - **Haut :** autocollant QR à découper et coller **sous le boîtier Teko 215P.5**,
     - **Bas :** carte mémo 3 étapes pour les parents à glisser dans la boîte cadeau.
   - Verrouillage production final sur confirmation (`y`) : coupe SSH/Avahi, active le pare-feu `nftables` zéro port entrant et active **`OverlayFS` en lecture seule sur `/`**.

> **Note sur le prototype actuel :** si ta carte SD prototype initiale n’a que 2 partitions (`/boot/firmware` et `/`), le script de verrouillage te protégera automatiquement en refusant d’activer `OverlayFS` (pour éviter que `/data` finisse en RAM). Il suffira de flasher l’image 3 partitions construite avec `make build-image PROFILE=dev` puis de lancer `./scripts/manufacture-box.sh`.

---

## 3. Système d’auto-update OTA (A/B slots + Ed25519)

### Configuration initiale (une seule fois)
Génère ta paire de clés Ed25519 de mainteneur et épingle la clé publique dans `device/src/ota_updater.rs` :
```bash
make ota-keygen
```
> **Sauvegarde immédiate :** copie le contenu de `~/.config/coucou/ota-signing.key` (`chmod 600`, hors git) dans ton gestionnaire de mots de passe (1Password / Trousseau). Si tu perds cette clé privée, les boîtes déjà distribuées n’accepteront plus de mises à jour OTA.

### Publier une mise à jour vers toutes les boîtes de la famille
1. Teste localement sans publier :
   ```bash
   make release-pi-dry
   ```
2. Publie une nouvelle version (ex. `0.2.0`) sur GitHub Releases (`github.com/jminguely/Coucou`) :
   ```bash
   ./scripts/release-pi-ota.sh --version 0.2.0
   ```
   *(Nécessite GitHub CLI `gh auth login` et que les releases de `github.com/jminguely/Coucou` soient accessibles en HTTPS public.)*

### Comment chaque boîte se met à jour sans jamais couper un enfant
1. Toutes les **6 heures** (+ jitter aléatoire), `coucou-device` récupère `releases/latest/download/manifest.json` en HTTPS (`rustls`).
2. Si `SemVer(manifest.version) > version_actuelle`, il télécharge `coucou-device`, vérifie **la signature Ed25519 épinglée + le SHA-256 + l’architecture `aarch64-unknown-linux-gnu`**.
3. Il écrit le binaire de façon atomique (`fsync`) dans le **slot inactif** (`/data/app/slot_a` ou `slot_b`) et bascule le lien `/data/app/current`.
4. Il attend que la boîte soit en **veille `Idle` ininterrompue pendant ≥ 5 minutes**, puis quitte proprement : `systemd` redémarre la nouvelle version en **~2 secondes** (sans reboot OS).
5. Au démarrage, `--ota-guard` surveille le boot : si la nouvelle version échoue 3 fois avant de confirmer `confirm_healthy_boot()`, **rollback automatique instantané vers le slot précédent !**

---

## 4. Distribuer l’app compagnon iOS via TestFlight

Le projet utilise directement le pipeline Helvet configuré pour Team **`7Q735N778K`** et Bundle ID **`ch.helvet.coucou.ios`**.

### Pré-requis App Store Connect (une seule fois)
1. Crée l’app **`Coucou`** (`ch.helvet.coucou.ios`) dans [App Store Connect](https://appstoreconnect.apple.com/apps).
2. Vérifie que ta clé API App Store Connect Helvet est en place (`~/.appstoreconnect/helvet.env` + `~/.appstoreconnect/private_keys/AuthKey_*.p8`) :
   ```bash
   make release-ios-check
   ```
3. **Export Compliance (`ITSAppUsesNonExemptEncryption = YES`) :** lors du premier upload TestFlight, App Store Connect te demandera de confirmer le chiffrement — indique que l’app utilise uniquement du chiffrement standard open-source / échange privé de bout en bout (selon ton statut France/Suisse/US BIS, généralement exempté ou auto-déclaration annuelle standard).
4. Crée un groupe TestFlight **« Famille »** et ajoute les e-mails Apple ID des parents, grands-parents, oncles et tantes.

### Publier une nouvelle build TestFlight
```bash
# 1. Toujours regénérer le XCFramework si du Rust a changé
make build-apple

# 2. Validation locale (archive sans uploader)
make release-ios-dry

# 3. Upload officiel sur TestFlight (après commit/push sur main)
make release-ios
# Ou pour incrémenter la version marketing :
./scripts/release-ios.sh --bump patch
```

---

## 5. Dépannage terrain (sans ordinateur)

- **Changer de Wi-Fi chez les parents (vacances, changement de box) :**
  Maintenir les boutons **Rouge + Vert ensemble pendant 5 secondes** → l’anneau passe au **bleu** pendant 3 minutes → scanner le QR sous la boîte depuis l’app Coucou → choisir le nouveau Wi-Fi 2,4 GHz.
- **Un enfant a perdu une carte photo NFC :**
  Dans l’app parent (**Mes boîtes → Contact → Associer une carte photo NFC**), poser simplement un nouvel autocollant NTAG215 vierge sur l’anneau : l’ancien tag est remplacé instantanément.
- **Coupure de courant brutale :**
  Rebrancher simplement la prise — l’OS est en lecture seule (`OverlayFS`) et SQLite est en mode WAL sur `/data`. La boîte redémarre en ~20 s et vide automatiquement sa file d’attente dès le retour du Wi-Fi.
- **Re-flasher complètement une boîte :**
  Flasher une carte SD neuve avec `make build-image`, puis refaire `./scripts/manufacture-box.sh` et recoller le nouvel autocollant QR sous le boîtier.
