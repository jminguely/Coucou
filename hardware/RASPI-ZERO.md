# Guide Matériel V2 : Raspberry Pi Zero 2 WH (Full-I2S & Zéro Pop)

Ce guide documente la **révision V2** de la boîte Coucou basée sur un **Raspberry Pi Zero 2 WH** avec micro MEMS I2S intégré (`SPH0645LM4H` ou `INMP441`) et coupure matérielle anti-pop de l’ampli `MAX98357A`.

---

## 1. Pourquoi le Raspberry Pi Zero 2 WH ?

- **100 % compatible binaire & OTA avec le Pi 3B** : même architecture **ARM64 Cortex-A53 quad-core** (puce RP3A0, VideoCore IV). Une seule image SD, un seul binaire `coucou-device` ARM64 et le même canal OTA GitHub Releases pour les boîtes V1 (Pi 3B) et V2 (Zero 2 WH).
- **Zéro port USB nécessaire** : le micro MEMS I2S se branche directement sur le bus I2S du header GPIO (`GPIO 20`), supprimant le micro USB encombrant.
- **2× moins de consommation & 3× plus compact** : ~150–250 mA au repos (au lieu de ~450 mA), moins de chaleur dans le boîtier fermé, et beaucoup plus d’espace libre pour éloigner le lecteur NFC `PN532` du métal et du haut-parleur.
- **Connectivité identique** : Wi-Fi 2,4 GHz + Bluetooth 4.2 BLE + header 40 pins strictement identique pin-à-pin au Pi 3B.

---

## 2. Liste de matériel complète (BOM pour 1 boîte V2)

### Carte mère, stockage & alimentation
| Qté | Composant | Spécification / Référence | Remarque |
| :---: | :--- | :--- | :--- |
| 1 | **Raspberry Pi Zero 2 WH** | Version **WH** (header GPIO 40 pins pré-soudé) | ~20 CHF, 512 Mo RAM, Wi-Fi 2,4 GHz + BT 4.2 |
| 1 | **Carte MicroSD 32 Go** | Classe A1 / A2 (SanDisk Ultra/Extreme, Samsung Evo) | 3 partitions (`bootfs` + `rootfs` OverlayFS RO + `/data` ext4) |
| 1 | **Alimentation 5,1 V / 2,5 A** | Alimentation officielle Raspberry Pi Micro-USB (ou 5 V / 3 A fiable) | Éviter les chargeurs bas de gamme |
| 1 | **Rallonge panneau Micro-USB** | **Delock D85245** (Micro-B femelle panneau → Micro-B mâle, 25 cm) | Se branche sur le port **`PWR IN`** (le plus à droite du Zero 2 WH), fixé par 2 vis M3 |

### Audio (Sortie I2S + Micro MEMS I2S + Circuit Anti-Pop `SD`)
| Qté | Composant | Spécification / Référence | Remarque |
| :---: | :--- | :--- | :--- |
| 1 | **Amplificateur DAC I2S** | **MAX98357A** 3 W Classe-D mono | I2S sur `GPIO 18 / 19 / 21` + coupure `SD` sur `GPIO 25` |
| 1 | **Haut-parleur** | **5 W 4 Ω** en boîtier plastique clos | Relié aux bornes `+` / `-` du MAX98357A |
| 1 | **Micro MEMS I2S** | **Adafruit SPH0645LM4H Breakout** *(ou `GY-INMP441`)* | Bottom-port plat avec 2 trous M2.5 : se plaque derrière un trou de Ø 2 mm dans le PVC |
| 1 | **Transistor de coupure `SD`** | **Option A : `BC547B`** (ou **`2N3904`**, NPN TO-92) **OU** **Option B : `2N7000`** (MOSFET-N TO-92) | Maintient l’ampli muet au boot, à l’arrêt OTA et pendant l’enregistrement (**zéro pop**) |
| 1 | **Résistance `10 kΩ`** | 1/4 W (0,25 W) | Pull-up vers `3,3 V` (garde le transistor passant = ampli muet au boot) |
| 1 | **Résistance `1 kΩ`** | 1/4 W (0,25 W) — *uniquement avec Option A (`BC547B` / `2N3904`)* | En série entre `GPIO 25` et la Base du transistor NPN *(inutile avec `2N7000`)* |

### Interface tactile, LEDs & NFC
| Qté | Composant | Spécification / Référence | Remarque |
| :---: | :--- | :--- | :--- |
| 1 | **Boîtier** | **Teko 215P.5** ABS (`216 × 130 × 80,5 mm`) | Ou **Teko 115P.5** compact (`161 × 95 × 64 mm`) — voir [Prototype-v2.md](Prototype-v2.md) |
| 2 | **Boutons arcade 33 mm** | 1× **Rouge** (Parler) + 1× **Vert** (Écouter) | Microswitches uniquement (LEDs internes 5–12 V non câblées) |
| 1 | **Anneau LED 12× WS2812B** | NeoPixel 12 LEDs RGB (5 V) | Piloté en SPI0 (`GPIO 10`), 12 trous directs dans le panneau PVC |
| 1 | **Résistance `220 Ω` à `330 Ω`** | 1/4 W (0,25 W) | En série sur la broche `DIN` de l’anneau WS2812B |
| 1 | **Condensateur électrolytique `470 µF`** | **16 V ou 25 V** (radial) | Entre `5 V` et `GND` au plus près de l’anneau LED (bande `-` côté `GND`) |
| 1 | **Module NFC PN532 V3** | I2C (`SEL0=1`, `SEL1=0`, adresse `0x24`) | Alimenté **strictement en 3,3 V**, antenne orientée vers le couvercle |
| 10+ | **Cartes / stickers NFC** | **NTAG215** (13,56 MHz) | 1 carte par proche ou par autre boîte Coucou (uni ou duotone) |

### Consommables & visserie
- Câbles Dupont F/F (20–30 cm) + **gaine thermorétractable** (Ø 2 à 6 mm) pour les dérivations en Y (`GPIO 18/19`, `3,3 V`, `GND`) et le circuit `SD`.
- Entretoises nylon M2 + 2 vis M3 & écrous (pour la bride Delock D85245) + 4 petits pieds silicone antidérapants.

---

## 3. Brochage GPIO 40 pins (Zéro conflit)

> **Vérification des bus** : `I2C1` (`GPIO 2, 3`), `SPI0` (`GPIO 7–11`), `I2S Full-Duplex` (`GPIO 18, 19, 20, 21`), `Boutons` (`GPIO 17, 27`), `Amp SD` (`GPIO 25`). **Aucun chevauchement.**

| Périphérique | Broche module | Pin physique Pi | BCM GPIO | Notes |
| :--- | :--- | :---: | :---: | :--- |
| **PN532 V3 (NFC)** | `VCC` | **1** | `3.3V` | **Strictement 3,3 V** (`SEL0=1, SEL1=0`) |
| | `SDA` | **3** | `GPIO 2` | I2C1 SDA |
| | `SCL` | **5** | `GPIO 3` | I2C1 SCL |
| | `GND` | **6** | `GND` | Masse commune |
| **MAX98357A (Ampli I2S)** | `VIN` | **2** | `5V` | Alimentation 5 V (ne pas brancher en 3,3 V) |
| | `GND` | **34** | `GND` | Masse commune |
| | `BCLK` | **12** | `GPIO 18` | Partagé en **Y** avec `BCLK` du micro I2S |
| | `LRC` | **35** | `GPIO 19` | Partagé en **Y** avec `LRCL` du micro I2S |
| | `DIN` | **40** | `GPIO 21` | `PCM_DOUT` (sortie audio vers HP) |
| | `SD` | *(via transistor)* | **`GPIO 25`** (Pin 22) | Voir circuit anti-pop ci-dessous |
| **Micro I2S (`SPH0645LM4H` / `INMP441`)** | `3V` / `VDD` | **17** | `3.3V` | **Strictement 3,3 V** |
| | `GND` | **39** | `GND` | Masse commune |
| | `SEL` / `L/R` | **39** | `GND` | Fixe le micro sur le canal gauche (mono) |
| | `BCLK` / `SCK` | **12** | `GPIO 18` | Partagé en **Y** avec `BCLK` du MAX98357A |
| | `LRCL` / `WS` | **35** | `GPIO 19` | Partagé en **Y** avec `LRC` du MAX98357A |
| | `DOUT` / `SD` | **38** | **`GPIO 20`** | `PCM_DIN` (entrée audio du micro) |
| **12× WS2812B Ring** | `5V` | **4** | `5V` | + condensateur **`470 µF`** entre `5V` (`+`) et `GND` (`-`) |
| | `GND` | **20** | `GND` | Masse commune |
| | `DIN` | **19** | `GPIO 10` | Via résistance **`220 Ω` (ou `330 Ω`)** en série |
| **Bouton Rouge (Parler)** | `NO` / `COM` | **11** / **9** | `GPIO 17` / `GND` | Pull-up interne actif (LOW à l’appui) |
| **Bouton Vert (Écouter)** | `NO` / `COM` | **13** / **14** | `GPIO 27` / `GND` | Pull-up interne actif (LOW à l’appui) |

### Circuit anti-pop `SD` (zéro pop au boot, à l’arrêt OTA et anti-larsen)

#### Option A — Avec transistor NPN `BC547B` ou `2N3904` (`1× 10 kΩ` + `1× 1 kΩ`)
- **Brochage TO-92** (face plate vers toi, pattes vers le bas, de gauche à droite) :
  - **`BC547B`** : **`C` – `B` – `E`**
  - **`2N3904`** : **`E` – `B` – `C`**
- **Connexions** :
  - **`E` (Émetteur)** → `GND`
  - **`C` (Collecteur)** → broche **`SD`** du MAX98357A
  - **`B` (Base)** → reliée à **`3,3 V`** via **`10 kΩ`** **ET** reliée à **`GPIO 25` (Pin 22)** via **`1 kΩ`**

#### Option B — Avec MOSFET canal N `2N7000` (`1× 10 kΩ` uniquement)
- **Brochage TO-92** (face plate vers toi, pattes vers le bas, de gauche à droite) : **`S` – `G` – `D`**
- **Connexions** :
  - **`S` (Source)** → `GND`
  - **`D` (Drain)** → broche **`SD`** du MAX98357A
  - **`G` (Gate)** → **`GPIO 25` (Pin 22)** **ET** reliée à **`3,3 V`** via **`10 kΩ`**

**Fonctionnement commun (Options A & B) :**
- **À la mise sous tension** (avant démarrage de Linux), la `10 kΩ` rend le transistor passant → `SD` est tiré à `0 V` (`< 0,16 V`) → **ampli 100 % muet, zéro pop**.
- **En fonctionnement**, une fois `aplay` lancé et stable, `coucou-device` passe `GPIO 25` à **`LOW`** → transistor bloqué → `SD` remonte → **ampli actif sans aucun bruit**.
- **Pendant l’enregistrement ou avant arrêt OTA**, `coucou-device` passe `GPIO 25` à **`HIGH`** → **coupure instantanée sans pop**.

---

## 4. Budget énergétique & mémoire (Pi Zero 2 WH)

| Ressource | Consommation typique | Pic max | Capacité Zero 2 WH |
| :--- | :---: | :---: | :---: |
| **Courant 5 V** (Pi + Wi-Fi + BT + PN532 + SPH0645 + LEDs ≤ 40 % + HP) | `~550 mA` | `~1,35 A` | Alim `2,5 A` (large marge !) |
| **RAM** (OS Lite 64-bit + `coucou-device` Rust + SQLite + `iroh` + OTA) | `~160 Mo` | `~220 Mo` | `512 Mo` (`MemoryMax=256M` sur le service) |

---

## 5. Checklist logicielle & image SD à faire avant le montage V2

Ces 4 petites évolutions permettront à **une seule image SD et un seul binaire `coucou-device`** de supporter à la fois les boîtes V1 (Pi 3B + micro USB) et V2 (Pi Zero 2 WH + micro I2S + `SD`) :

1. **Overlay I2S Full-Duplex dans `/boot/firmware/config.txt`** ([provisioning/setup-pi3b.sh](file:///Users/jminguely/Dev/Coucou/provisioning/setup-pi3b.sh)) :
   - Remplacer `dtoverlay=max98357a` par **`dtoverlay=googlevoicehat-soundcard`** (overlay standard Raspberry Pi OS qui active simultanément `GPIO 21` en sortie pour le MAX98357A et `GPIO 20` en entrée pour le SPH0645LM4H / INMP441).
   - Conserver `core_freq=250`, `dtparam=i2c_arm=on`, `dtparam=spi=on` et `dtparam=audio=off`.

2. **Auto-détection playback + capture I2S 32-bit dans [device/src/drivers/audio_alsa.rs](file:///Users/jminguely/Dev/Coucou/device/src/drivers/audio_alsa.rs)** :
   - **Playback** : détecter automatiquement la carte de sortie via `/proc/asound/pcm` (`MAX98357A` **ou** `sndrpigooglevoi`) au lieu de coder en dur `plughw:CARD=MAX98357A,DEV=0`.
   - **Capture `SPH0645LM4H` / `INMP441`** :
     - Lorsque la carte capture est `sndrpigooglevoi` (micro I2S), capturer en **`S32_LE`** (format matériel natif 18/24-bit sur 32 bits, 2 canaux ou mono via `plughw`), extraire les bits utiles vers `i16` et appliquer un **filtre anti-offset DC** (moyenne glissante / passe-haut) avant la normalisation `normalize_pcm_i16`.
     - Garder la détection USB (`M305`) en priorité ou fallback pour rester 100 % rétro-compatible avec les boîtes V1.

3. **Temporisation anti-pop matérielle sur `GPIO 25` (`SD`)** ([device/src/drivers/audio_alsa.rs](file:///Users/jminguely/Dev/Coucou/device/src/drivers/audio_alsa.rs)) :
   - Initialiser `GPIO 25` à **`HIGH` (muet)** au démarrage de `LinuxAlsaAudio`, attendre **~150 ms après l’ouverture d’`aplay`** (le temps que l’horloge I2S se stabilise), puis passer `GPIO 25` à **`LOW` (actif)**.
   - Dans `Drop` (arrêt propre / redémarrage OTA), repasser `GPIO 25` à **`HIGH` (muet)** **avant** de fermer `aplay` → silence absolu au démarrage et à l’extinction !

4. **Validation matérielle sur le Zero 2 WH** :
   - Flasher la nouvelle image `dev` ou `prod` (`make build-image PROFILE=dev` pour les premiers tests SSH, puis `PROFILE=prod`).
   - Vérifier sur le Pi Zero 2 WH :
     - `vcgencmd get_throttled` → `0x0` (zéro sous-tension, même avec le Delock D85245)
     - `cat /proc/asound/pcm` → `playback 1` et `capture 1` visibles sur `sndrpigooglevoi`
     - `sudo -u coucou /data/app/current/coucou-device --hw-test mic` (enregistrement 3 s + restitution claire sans souffle ni offset DC)
     - `sudo -u coucou /data/app/current/coucou-device --hw-test leds`, `nfc`, `buttons`
     - Redémarrage complet + OTA forcée depuis l’iPhone : confirmer **zéro pop** au boot et à l’extinction !
