# Coucou — Guide complet de fabrication, mise en production & maintenance

Ce manuel regroupe toutes les procédures reproductibles pour :
1. Créer une carte SD **100 % prête à l’emploi (Out-of-the-Box)** avec OS anti-corruption (`OverlayFS` lecture seule) + partition `/data` dédiée,
2. Appairer une boîte neuve **sans QR code ni SSH** (Bluetooth proximité + vérification visuelle 2 couleurs + bouton Vert),
3. Publier une **mise à jour OTA signée Ed25519** vers toutes les boîtes de la famille,
4. Distribuer l’app iOS via **TestFlight**,
5. Changer de Wi-Fi ou effectuer une **réinitialisation d’usine physique autonome** (sans ordinateur).

---

## 1. Préparer une carte SD 32 Go prête à l’emploi (`OverlayFS` + `/data`)

### Pourquoi 3 partitions ?
| Partition | Point de montage | Format | Rôle |
| :--- | :--- | :--- | :--- |
| `mmcblk0p1` | `/boot/firmware` | FAT32 | Firmware Pi + `config.txt` (`I2S`, `I2C`, `SPI`, `core_freq=250`) |
| `mmcblk0p2` | `/` | ext4 **OverlayFS (lecture seule)** | OS Raspberry Pi OS Lite figé — **immunisé contre les débranchements brutaux** |
| `mmcblk0p3` | `/data` | ext4 (`noatime,commit=5`) | SQLite WAL, vocaux chiffrés au repos, clés, slots OTA `slot_a` / `slot_b` |

> **Règle d’or :** l’image `.img.xz` ne contient **aucune clé secrète ni aucun mot de passe Wi-Fi**. Chaque boîte génère automatiquement sa propre identité cryptographique Ed25519/X25519 au premier démarrage.

### Construire l’image SD sur ton Mac (une seule fois par version)
Assure-toi que Docker Desktop est lancé, puis :
```bash
# Image production prête à offrir (par défaut : SSH/Avahi coupés + OverlayFS activé au 1er boot)
make build-image

# OU image banc de dev (SSH temporairement ouvert pour debug / tests matériels)
make build-image PROFILE=dev
```
Le fichier est créé dans `dist/images/coucou-pi3b-<profile>-v<version>.img.xz`.

### Flasher une nouvelle boîte (zéro configuration requise !)
1. Ouvre **Raspberry Pi Imager** → *Modèle : Raspberry Pi 3* → *OS : Utiliser une image personnalisée* → sélectionne `dist/images/coucou-pi3b-prod-v*.img.xz`.
2. **Ne configure rien** dans les options personnalisées (pas de Wi-Fi, pas de SSH) et flashe la carte MicroSD 32 Go.
3. Insère la carte SD dans le Raspberry Pi 3B câblé selon [hardware/WIRING.md](WIRING.md) *(PN532 en **3,3 V strict** + DIP `SEL0=1, SEL1=0` ; anneau LED sur `GPIO 10`)* et ferme le boîtier Teko 215P.5.
4. **C’est tout !** Au premier branchement, la boîte étend `/data` à toute la carte SD, verrouille `/` en lecture seule (`OverlayFS`), et est **100 % prête à être offerte**.

---

## 2. Premier allumage chez les parents (zéro QR, zéro ordinateur)

Le Bluetooth est **strictement coupé par défaut**, même sur une boîte neuve.

1. Les parents branchent la boîte sur secteur et ouvrent l’app **Coucou** (TestFlight).
2. Ils maintiennent les deux boutons **Rouge + Vert ensemble pendant 5 secondes** → l’anneau scintille doucement en **bleu** (mode réglage ouvert 3 minutes).
3. Dans l’app iPhone, ils sélectionnent la boîte détectée à proximité (`Coucou-XXXX`).
4. Les deux appareils négocient une session chiffrée X25519 et affichent un **duo de 2 couleurs distinctes** (6 LEDs + 6 LEDs parmi Rouge, Jaune, Vert, Bleu, Violet) :
   - Si les 2 couleurs sur l’anneau correspondent à l’écran de l’iPhone, le parent appuie sur le **bouton Vert** de la boîte pour confirmer (le bouton **Rouge** refuse ; 5 refus déclenchent un blocage anti-voisin de 60 s).
5. L’app configure le Wi-Fi 2,4 GHz, enregistre le parent comme **Admin** et coupe le Bluetooth.

> **Protection anti-prise de contrôle :** une fois un parent Admin enregistré, un futur maintien **Rouge + Vert 5 s** (par exemple pour connecter la boîte au Wi-Fi des vacances) permet **uniquement de changer de Wi-Fi** — il est cryptographiquement impossible d’ajouter ou d’écraser l’Admin sans réinitialisation d’usine physique.

---

## 3. Contrôle matériel optionnel en atelier (`PROFILE=dev`)

Si tu souhaites tester un exemplaire fraîchement soudé en SSH avant de le verrouiller :
1. Flashe `dist/images/coucou-pi3b-dev-v*.img.xz` avec un utilisateur SSH `pi` *(ne pas utiliser `coucou`, réservé au compte système `nologin`)* et branche un **câble Ethernet RJ45** (aucun Wi-Fi perso sur la SD).
2. Lance :
   ```bash
   ./scripts/manufacture-box.sh pi@coucou-proto-1.local
   ```
   Le script vérifie l’alimentation (`throttled=0x0`), les 5 self-tests, les périphériques (LEDs, HP, boutons, NFC), nettoie `/data`, puis te propose le verrouillage production final (`OverlayFS` + coupure SSH/Avahi).

---

## 4. Système d’auto-update OTA (A/B slots + Ed25519)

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

## 5. Distribuer l’app compagnon iOS via TestFlight

Le projet utilise directement le pipeline Helvet configuré pour Team **`7Q735N778K`** et Bundle ID **`ch.helvet.coucou.ios`**.

### Pré-requis App Store Connect (une seule fois)
1. Crée l’app (`ch.helvet.coucou.ios`, ex. *Coucou — Boîte vocale*) dans [App Store Connect](https://appstoreconnect.apple.com/apps).
2. Vérifie que ta clé API App Store Connect Helvet est en place (`~/.appstoreconnect/helvet.env` + `~/.appstoreconnect/private_keys/AuthKey_*.p8`) :
   ```bash
   make release-ios-check
   ```
3. **Export Compliance (`ITSAppUsesNonExemptEncryption = NO`) :** configuré pour éviter le blocage de conformité à chaque upload TestFlight privé familial (aligné avec les autres apps Helvet).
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

## 6. Dépannage terrain (100 % sans ordinateur)

- **Changer de Wi-Fi chez les parents (vacances, changement de box) :**
  Maintenir **Rouge + Vert pendant 5 secondes** → l’anneau scintille en **bleu** → ouvrir l’app Coucou → sélectionner la boîte → vérifier les **2 couleurs** et appuyer sur **Vert** → choisir le nouveau Wi-Fi 2,4 GHz. *(Contacts et messages intacts.)*
- **Réinitialisation d’usine physique autonome (changement de téléphone Admin ou don de la boîte) :**
  1. Maintenir **Rouge + Vert pendant 15 secondes** *(à partir de 6 s, une jauge rouge se remplit LED par LED jusqu’au carillon à 15 s)*.
  2. Relâcher les deux boutons : l’anneau clignote en rouge pendant 15 secondes.
  3. Appuyer dans l’ordre exact : **`Rouge → Vert → Vert → Rouge`** *(chaque bon appui éclaire un quart de l’anneau en blanc ; toute erreur ou expiration annule sans rien effacer)*.
  4. Au 4e appui, la boîte efface `/data` (contacts, messages, identité) tout en gardant le logiciel intact, et redémarre comme neuve en ~2 secondes.
- **Un enfant a perdu une carte photo NFC :**
  Dans l’app parent (**Mes boîtes → Contact → Associer une carte photo NFC**), poser simplement un nouvel autocollant NTAG215 vierge sur l’anneau : l’ancien tag est remplacé instantanément.
- **Coupure de courant brutale :**
  Rebrancher simplement la prise — l’OS est en lecture seule (`OverlayFS`) et SQLite est en mode WAL sur `/data`. La boîte redémarre en ~20 s et vide automatiquement sa file d’attente dès le retour du Wi-Fi.
