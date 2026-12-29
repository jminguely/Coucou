# Prototype V2 — Liste de courses & Plan mécanique (`Pi Zero 2 WH` + `Teko 115P.5`)

> **Phase P2 (révision compacte)** — Ce document fournit la liste de courses complète **« from scratch »** (pour conserver le prototype V1 fonctionnel en parallèle), le double sourcing (Suisse rapide / budget AliExpress & EU), le plan d’implantation mécanique dans le **Teko 115P.5** et le delta de câblage par rapport à [RASPI-ZERO.md](RASPI-ZERO.md).

---

## 1. Synthèse des évolutions (V1 → V2)

| Élément | Prototype V1 ([WIRING.md](WIRING.md)) | Prototype V2 (ce document) | Gain principal |
| :--- | :--- | :--- | :--- |
| **Carte mère** | Raspberry Pi 3B (`85 × 56 mm`) | **Raspberry Pi Zero 2 WH** (`65 × 30 mm`) | 3× plus compact, ~2× moins de conso, même binaire ARM64 & OTA |
| **Boîtier** | Teko 215P.5 (`216 × 130 × 80,5 mm`) | **Teko 115P.5** (`161 × 95 × 64 mm`) | Volume réduit de ~55 %, format table de chevet enfant |
| **Boutons (×2)** | Arcade 33 mm (profonds) | **Sanwa OBSN-24** (Ø 24 mm, à écrou) + cosses coudées `2,8 mm` | Profondeur sous panneau réduite à **`~24–25 mm`**, toucher jouet fiable |
| **Alimentation ext.** | Micro-USB panneau (`Delock D85245`) | **Embase USB-C femelle (`2× 5,1 kΩ` Rd)** → Micro-USB coudé 90° | Compatible avec n’importe quel chargeur USB-C 5 V / 3 A |
| **Micro** | Micro USB `Sertronics` (UAC1) | **MEMS I2S `GY-INMP441`** (Ø 14 mm, `GPIO 20`) | Zéro port USB utilisé, I2S 24-bit standard, discret derrière Ø 2 mm |
| **Haut-parleur** | 5 W 4 Ω clos (encombrant) | **HP clos compact 3 W 4 Ω** (`70 × 30 × 17 mm`) | Garde de la place pour l’éloignement NFC ≥ 5 cm |
| **Anti-pop ampli** | Optionnel | **MOSFET `2N7000` + `10 kΩ`** sur `SD` (`GPIO 25`) | Zéro pop au boot, à l’arrêt OTA et zéro larsen |
| **Horloge hors-ligne** | Aucune (dérive avant NTP, **H9**) | **Module RTC `DS3231` mini** sur I2C1 (`0x68`) | Heure exacte même sans Wi-Fi au démarrage |

> **Rappel compatibilité logicielle :** le Pi Zero 2 WH partage la même architecture **ARM64 Cortex-A53** que le Pi 3B — une seule image SD et un seul canal OTA `coucou-device` servent aux boîtes V1 et V2.

---

## 2. Liste de courses complète (BOM V2 « from scratch »)

> *Les prix ci-dessous sont des **estimations indicatives en CHF** (hors frais de port) à vérifier au moment de la commande. La colonne « Déjà en stock ? » signale les pièces que tu peux éventuellement piocher dans ton atelier.*

### A. Boîtier & Interface tactile

| Qté | Composant | Référence / Spécification | Déjà en stock ? | Prix est. CH | Prix est. Ali / EU |
| :---: | :--- | :--- | :---: | :---: | :---: |
| 1 | **Boîtier pupitre ABS compact** | **Teko 115P.5** (`161 × 95 × 64 mm`, gris clair RAL 9018, pente 15°, **panneau plastique** ~1,5–2,0 mm). Réf. Grieder : `NTK.115P.5` (art. `24354`) | Non | ~16–22 CHF | ~13–18 CHF |
| 2 | **Mini-boutons arcade 24 mm à écrou** | **Sanwa OBSN-24** — 1× **Rouge** (Parler) + 1× **Vert** (Écouter). Ø perçage `24 mm`, écrou serrable `1–8 mm`, corps `18 mm` (`32 mm` avec cosses droites → **`~24–25 mm` avec cosses coudées**) | Non | ~8–12 CHF (EU) | ~4–6 CHF (Ali) / ~6 CHF (EU) |

> [!WARNING]
> **Suffixe `P` obligatoire sur le boîtier Teko :** commande bien **`115P.5`** (panneau tout plastique ABS). Évite le `115.5` (panneau aluminium) et le `115TP.5` (plaque aluminium sous polycarbonate) — le métal bloque le champ NFC 13,56 MHz !

> [!TIP]
> **Pourquoi `OBSN-24` (à écrou) plutôt que `OBSF-24` (snap-in) ?** Les deux partagent le même microswitch `SW-68` et la même profondeur, mais les clips plastique du `OBSF-24` prennent du jeu sur 1,5–2 mm d’ABS sollicité par des enfants. L’écrou du `OBSN-24` verrouille fermement le bouton.

---

### B. Carte mère, stockage & alimentation externe USB-C

| Qté | Composant | Référence / Spécification | Déjà en stock ? | Prix est. CH | Prix est. Ali / EU |
| :---: | :--- | :--- | :---: | :---: | :---: |
| 1 | **Raspberry Pi Zero 2 WH** | Version **WH** (header GPIO 40 pins pré-soudé, `65 × 30 mm`). Ex. `BerryBase.ch` réf. `RPIZ-2WH` | Non | ~22–30 CHF | ~20–26 CHF |
| 1 | **Carte MicroSD 32 Go** | Classe **A1 ou A2** (SanDisk Ultra/Extreme, Samsung Evo) | *Peut-être* | ~7–10 CHF | ~5–8 CHF |
| 1 | **Embase panneau USB-C femelle (`5,1 kΩ`)** | Embase USB-C femelle étanche/bride vissable **avec résistances `2× 5,1 kΩ` (Rd) intégrées sur `CC1` et `CC2` indépendants** (ou embase nue + 2× résistances `5,1 kΩ` CMS/1/4 W à souder) | Non | ~6–10 CHF | ~2–4 CHF |
| 1 | **Câble/fiche Micro-USB mâle coudé 90°** | Fiche courte (≤ 15 cm) pour le port **`PWR IN`** du Zero 2 WH, fils `VBUS`/`GND` ≥ **`22 AWG`** *(ou adaptateur court USB-C→Micro-USB 90° PD-compatible vérifié au multimètre)* | *Peut-être* | ~5–8 CHF | ~2–3 CHF |
| 1 | **Chargeur secteur USB-C** | **5 V / 3 A** fiable (ex. alim officielle Raspberry Pi 4 `5,1 V / 3 A` ou chargeur USB-C PD ≥ 15 W de marque) | *Peut-être* | ~10–15 CHF | ~8–12 CHF |

> [!CAUTION]
> **Sans résistances `5,1 kΩ` sur `CC1` et `CC2`, un chargeur USB-C PD envoie `0 V` !** Un câble USB-A → Micro-USB fonctionnera sans, mais dès qu’un parent branchera un câble USB-C ↔ USB-C moderne, la boîte ne s’allumera pas. Vérifie au multimètre (voir §5.1) que tu mesures bien `~5,1 kΩ` entre `CC1`↔`GND` et `CC2`↔`GND` **indépendamment**.

---

### C. Audio I2S Full-Duplex & Circuit Anti-Pop `SD`

| Qté | Composant | Référence / Spécification | Déjà en stock ? | Prix est. CH | Prix est. Ali / EU |
| :---: | :--- | :--- | :---: | :---: | :---: |
| 1 | **Amplificateur DAC I2S** | **MAX98357A** 3 W Classe-D mono (`~19 × 18 mm`, `GPIO 18/19/21` + `SD` sur `GPIO 25`) | Non | ~8–12 CHF | ~2–4 CHF |
| 1 | **Haut-parleur clos compact** | **3 W 4 Ω format barre (`70 × 30 × 17 mm`)** — **Adafruit 3351** (`ADA3351`, câble JST-PH à dénuder) ou **Adafruit 4445** (fils nus), dispo `BerryBase.ch`, ou équivalent générique | Non | ~7–10 CHF | ~3–5 CHF |
| 1 | **Micro MEMS I2S** | **`GY-INMP441`** (Ø ~14 mm, bottom-port, I2S 24-bit standard, `3,3 V`) | Non | ~5–8 CHF | ~2–3 CHF |
| 1 | **MOSFET canal N (anti-pop `SD`)** | **`2N7000`** (boîtier TO-92) | *Peut-être* | ~0,50–1 CHF | ~0,20 CHF |
| 1 | **Résistance `10 kΩ`** | 1/4 W (pull-up de la Gate du `2N7000` vers `3,3 V`) | *Peut-être* | ~0,20 CHF | ~0,10 CHF |

> **Pourquoi `GY-INMP441` plutôt que `SPH0645LM4H` ?** Sous l’overlay `googlevoicehat-soundcard` de Raspberry Pi OS, le `SPH0645` présente un décalage de timing 1-bit et une propension aux forts offsets DC / saturations. L’**`INMP441`** respecte le framing I2S standard, est plus compact (Ø 14 mm vs PCB rectangulaire), moins cher et nettement plus stable au boot. *(Prévoir tout de même un filtre passe-haut / retrait de moyenne DC dans le firmware, cf. [RASPI-ZERO.md](RASPI-ZERO.md#5-checklist-logicielle--image-sd-à-faire-avant-le-montage-v2).)*

---

### D. Anneau LED, NFC & Horloge RTC (P2)

| Qté | Composant | Référence / Spécification | Déjà en stock ? | Prix est. CH | Prix est. Ali / EU |
| :---: | :--- | :--- | :---: | :---: | :---: |
| 1 | **Anneau LED RGB** | **12× WS2812B** (5 V, Ø ext. `~37 mm`, piloté en SPI0 `GPIO 10`) | Non | ~5–8 CHF | ~2–3 CHF |
| 1 | **Résistance `330 Ω`** | 1/4 W (en série sur `DIN` des LEDs ; `220 Ω` accepté) | *Peut-être* | ~0,20 CHF | ~0,10 CHF |
| 1 | **Condensateur électrolytique** | **`470 µF` 16 V ou 25 V** radial (entre `5 V` et `GND` au plus près de l’anneau LED) | *Peut-être* | ~0,50–1 CHF | ~0,20 CHF |
| 1 | **Module NFC** | **`PN532 V3`** (`~43 × 40 mm`, I2C `0x24`, **`3,3 V` strict**, DIP `SEL0=1, SEL1=0`) | Non | ~8–12 CHF | ~3–5 CHF |
| 10+ | **Cartes / stickers NFC** | **`NTAG215`** (13,56 MHz, format CR80 `85,6 × 54 mm` ou stickers) | *Peut-être* | ~6–10 CHF | ~3–5 CHF |
| 1 | **Module RTC I2C (P2 — H9)** | **`DS3231` mini pour Raspberry Pi** (`~14 × 14 mm`, 3,3 V, adresse `0x68`, pile incluse ou soudée) | Non | ~6–10 CHF | ~2–4 CHF |

> [!WARNING]
> **Pile RTC (`DS3231`) — vigilance sur les modules `ZS-042` :** préfère le **mini-module `DS3231` conçu pour Raspberry Pi** (`~14 × 14 mm`, compact et alimenté en 3,3 V sans circuit de charge dangereux). Si tu utilises un module générique `ZS-042` (plus grand), ne mets **jamais** une pile `CR2032` non rechargeable tant que la diode/résistance du circuit de charge n’est pas dessoudée (utilise une `LIR2032` rechargeable ou coupe le circuit de charge).

---

### E. Quincaillerie & Consommables

| Qté | Composant | Référence / Spécification | Déjà en stock ? | Prix est. CH | Prix est. Ali / EU |
| :---: | :--- | :--- | :---: | :---: | :---: |
| 4 (lot) | **Cosses plates coudées 90°** | **`2,8 mm` (.110")** non isolées ou isolées (pour les Sanwa `OBSN-24`) — *ou soudure directe + gaine thermo* | *Peut-être* | ~3–5 CHF | ~1–2 CHF |
| 1 lot | **Câbles Dupont F/F + fil `22 AWG`** | Dupont courts (`10–20 cm`) pour signaux + fil souple rouge/noir `22 AWG` pour le rail `5 V` | *Peut-être* | ~5–8 CHF | ~2–3 CHF |
| 1 lot | **Gaine thermorétractable** | Assortiment Ø `2–6 mm` (dérivations en Y, MOSFET `2N7000`, cosses) | *Peut-être* | ~4–6 CHF | ~2 CHF |
| 1 lot | **Entretoises & visserie** | Entretoises nylon **M2 / M2.5** (`5–6 mm`) + vis/écrous M2 (fixation Pi Zero 2 WH) + 2× vis/écrous M3 (bride USB-C) | *Peut-être* | ~4–6 CHF | ~2–3 CHF |
| 1 | **Mousse EVA / joint acoustique** | Fine (`1–2 mm`, double-face) pour plaquer et étanchéifier le `GY-INMP441` derrière le trou Ø 2 mm | *Peut-être* | ~2–4 CHF | ~1–2 CHF |
| 4 | **Pieds silicone antidérapants** | Ø `8–10 mm`, épaisseur `2–3 mm` (si absents / à renforcer sous le Teko) | *Peut-être* | ~2–3 CHF | ~1 CHF |

---

## 3. Stratégie de commande & Budget estimé (CHF)

### Panier A — Rapide Suisse (~105–135 CHF complet | ~80–105 CHF si consommables en stock)
- **Grieder Bauteile** (`griederbauteile.ch`) : `Teko 115P.5` (`NTK.115P.5`, art. `24354`). *(Alternative : Distrelec.ch / Reichelt.)*
- **BerryBase.ch** *(et/ou **Bastelgarage.ch**)* : `Raspberry Pi Zero 2 WH` (`RPIZ-2WH`), `MAX98357A`, `Adafruit 3351` (`ADA3351`), `GY-INMP441`, `PN532 V3`, `12× WS2812B`, `DS3231` mini, passifs & quincaillerie.
- **Boutique arcade EU** (`Arcade Express` / `SmallCab`) : `2× Sanwa OBSN-24` (Rouge + Vert) + cosses `2,8 mm` coudées.
- **AliExpress / Amazon / Distrelec** : embase panneau USB-C femelle avec `2× 5,1 kΩ` intégrées (vérifier les avis/photos PCB ou prévoir `2×` résistances `5,1 kΩ`).

### Panier B — Budget optimisé (~65–90 CHF complet)
- **Grieder Bauteile** : `Teko 115P.5` (en Suisse pour éviter le port/délai).
- **BerryBase.ch** : `Raspberry Pi Zero 2 WH` (`RPIZ-2WH`).
- **AliExpress** : `2× Sanwa OBSN-24`, `GY-INMP441`, `MAX98357A`, HP clos `70 × 30 × 17 mm`, `PN532 V3`, `12× WS2812B`, `DS3231` mini, embase USB-C `5,1 kΩ`, cosses coudées `2,8 mm`, consommables. *(Délai ~10–21 jours.)*

---

## 4. Vérification mécanique & Plan d’implantation (`Teko 115P.5`)

### Enveloppe interne réelle du Teko 115P.5
- **Dimensions extérieures :** `161 mm` (L) × `95 mm` (P) × `64 mm` (H arrière) / `~38,5 mm` (H avant), pente `15°`.
- **Volume interne utile estimé** *(parois `~1,5–2 mm` + nervures)* : **`153 mm` (L) × `81 mm` (P)**, hauteur interne libre de **`~33 mm` à l’avant** jusqu’à **`~57 mm` à l’arrière**.
- **Hauteur libre à `Y = 30 mm` (ligne des boutons)** : `38,5 + 34 × tan(15°) ≈ 47,6 mm` ext. → **`~42–43 mm` utiles sous panneau**.

### Face supérieure inclinée (pente 15°, vue de dessus `~150 × 80 mm`)

```text
  Y = 81 (Arrière — zone la plus haute ~57 mm int.)
  ┌──────────────────────────────────────────────────────────┐
  │                                                          │
  │    ╭─────────────╮                                       │
  │    │  ◯ ◯ ◯ ◯   │  Anneau 12× WS2812B                   │
  │    │ ◯  NFC   ◯  │  (Ø 37 mm, centre X≈35, Y≈45)         │
  │    │ ◯ (PN532) ◯ │  [Zone carte CR80 85,6×54 mm]         │
  │    │  ◯ ◯ ◯ ◯   │                                       │
  │    ╰─────────────╯       (● ROUGE)       (● VERT)        │
  │                         Parler Ø24      Écouter Ø24      │
  │                          X≈96, Y≈30      X≈132, Y≈30     │
  │                      · ← Trou micro Ø2 mm                │
  │                        (INMP441, X≈76, Y≈18)             │
  └──────────────────────────────────────────────────────────┘
  Y = 0 (Avant — zone la plus basse ~33 mm int.)
     X = 0                                               X = 153 mm
```

### Fond du boîtier & face arrière (`153 × 81 mm`, vue de dessus interne)

```text
  Face arrière (Y = 81) — Grille HP (droite) + Embase USB-C (gauche/centre)
  ┌──────────────[USB-C]─────────────[::: GRILLE HP :::]─────┐
  │                                 ┌──────────────────────┐ │
  │  ┌─────────────────────┐        │   HP clos 3 W 4 Ω    │ │
  │  │  Pi Zero 2 WH       │        │   70 × 30 × 17 mm    │ │
  │  │  (65 × 30 mm)       │        │   (X≈80..150,        │ │
  │  │  sur entretoises M2 │        │    Y≈50..80)         │ │
  │  │  [PWR IN vers arr.] │        └──────────────────────┘ │
  │  └─────────────────────┘                                 │
  │    [MAX98357A + 2N7000]         (Zone libre sous les     │
  │    [DS3231 mini]                 boutons OBSN-24 :       │
  │                                  ~17–18 mm libres)       │
  └──────────────────────────────────────────────────────────┘
  Face avant (Y = 0)
```

> *Le **PN532 V3** (`43 × 40 mm`) est fixé **sous le couvercle gauche** (au plus près de l’ABS, ≤ 3 mm d’entrefer avec la carte NTAG215), orienté à l’opposé de l’aimant du haut-parleur.*

### Tableau de vérification des dégagements

| Composant | Encombrement | Position (X, Y interne) | Hauteur / Écart dispo | Marge |
| :--- | :--- | :--- | :--- | :--- |
| **Sanwa OBSN-24** + cosses 90° | Collerette `Ø 27 mm`, prof. **`~24–25 mm`** | Centres `(96, 30)` & `(132, 30)` | Hauteur int. `~42–43 mm` | **`+17–18 mm` ✅** |
| **Écart entre collerettes** | 2× `Ø 27 mm` | Entraxe `36 mm` | `9 mm` entre bords | Confortable enfant ✅ |
| **HP clos `70 × 30 × 17 mm`** | Hauteur `17 mm` | Arrière-droite `(80..150, 50..80)` | Zone haute `~52–57 mm`, hors axe boutons | Large marge ✅ |
| **Pi Zero 2 WH** sur M2 (`5 mm`) | `65 × 30 × ~16 mm` (avec fiches Dupont coudées/basses) | Arrière-gauche (`PWR IN` vers arrière) | `~50–55 mm` (`~34–38 mm` sous `PN532`) | OK (tester NFC avant perçage) |
| **Distance NFC ↔ Aimant HP** | `PN532` (`X≈13..56`) vs centre HP (`X≈115`) | Couvercle gauche vs fond droite | **`~64 mm`** centre-aimant (`≥ 29 mm` bord boîtier HP) | **≥ 5 cm respectés ✅** |
| **Anneau LED `12× WS2812B`** | `Ø 37 mm`, ép. `~4 mm` | Couvercle gauche `(35, 45)` | Écart `29 mm` avec bouton Rouge | OK *(vérifier portée NFC si superposé au PN532)* |
| **Trou micro `GY-INMP441`** | `Ø 14 mm`, ép. `~5 mm` | Couvercle avant-centre `(76, 18)` | Hauteur int. `~38 mm`, loin de la grille HP | Anti-larsen optimal ✅ |

> **Point d’attention (superposition anneau LED / PN532) :** les pistes cuivre d’un anneau `WS2812B` placé pile devant l’antenne `PN532` peuvent réduire légèrement la portée NFC (de ~30 mm à ~10–15 mm). **Teste systématiquement la lecture d’une carte `NTAG215` à travers une cale plastique de 3 mm avec l’anneau LED en place avant de percer le Teko !** Si la portée est juste, décale légèrement l’anneau `WS2812B` ou utilise un anneau `PN532` collé juste à côté.

---

## 5. Delta câblage & configuration vs [RASPI-ZERO.md](RASPI-ZERO.md)

Le brochage de base (`GPIO 10` LED, `GPIO 17/27` boutons, `GPIO 18/19/20/21` I2S Full-Duplex, `GPIO 25` anti-pop) reste strictement identique à [RASPI-ZERO.md](RASPI-ZERO.md#3-brochage-gpio-40-pins-zéro-conflit). Voici uniquement les **4 deltas / confirmations spécifiques à ce Prototype V2** :

### 5.1 Embase panneau USB-C PD (`2× 5,1 kΩ` Rd) → `PWR IN` Zero 2 WH

| Broche USB-C femelle | Signal | Connexion interne | Note |
| :--- | :--- | :--- | :--- |
| **`VBUS`** | `+5 V` | Pin 1 (**`VBUS`**) du Micro-USB mâle 90° | Fil rouge **`22 AWG`**, court (≤ 15 cm) |
| **`GND`** | Masse | Pin 5 (**`GND`**) du Micro-USB mâle 90° | Fil noir **`22 AWG`**, court (≤ 15 cm) |
| **`CC1`** | Config 1 | Résistance **`5,1 kΩ` → `GND`** | **Indépendante** de `CC2` (ne pas shunter ensemble !) |
| **`CC2`** | Config 2 | Résistance **`5,1 kΩ` → `GND`** | **Indépendante** de `CC1` (compatibilité câbles e-marked) |
| `D+` / `D-` | Data | Non connectées | Port `PWR IN` uniquement (zéro data) |

**Vérification au multimètre (avant de fermer) :**
1. En ohmmètre, hors tension : mesurer **`~5,1 kΩ`** entre `CC1` et `GND`, puis entre `CC2` et `GND` (pas `2,55 kΩ` !).
2. Brancher un vrai chargeur **USB-C PD** avec câble **C ↔ C** : vérifier **`5,0–5,2 V`** stables sur la fiche Micro-USB.

### 5.2 Bus I2C1 partagé (`PN532` `0x24` + `DS3231` `0x68`)

Aucun conflit d’adresse (`0x24` vs `0x68`) ni de tension (`3,3 V` strict pour les deux modules). Réaliser des dérivations en **Y** propres et gainées thermorétractables :

| Broche Pi Zero 2 WH | `PN532 V3` (DIP `SEL0=1, SEL1=0`) | `DS3231` mini RTC |
| :--- | :--- | :--- |
| **Pin 1 (`3,3 V`)** | `VCC` (**jamais 5 V !**) | `VCC` (`3,3 V`) |
| **Pin 3 (`GPIO 2` / `SDA`)** | `SDA` | `SDA` |
| **Pin 5 (`GPIO 3` / `SCL`)** | `SCL` | `SCL` |
| **Pin 6 (`GND`)** | `GND` | `GND` |

**Ajout dans `/boot/firmware/config.txt`** (en complément de `dtoverlay=googlevoicehat-soundcard`, `dtparam=i2c_arm=on`, `dtparam=spi=on`, `core_freq=250`, `dtparam=audio=off`) :
```ini
dtoverlay=i2c-rtc,ds3231
```
*(Au boot, `sudo i2cdetect -y 1` doit afficher `0x24` pour le PN532 et **`UU`** à l’adresse `0x68`, signe que le noyau a pris le contrôle du DS3231. Désactiver ensuite `fake-hwclock` si tu veux une persistance matérielle pure.)*

### 5.3 Micro MEMS I2S `GY-INMP441`

| Broche `GY-INMP441` | Pin physique Pi | BCM GPIO | Note |
| :--- | :---: | :---: | :--- |
| `VDD` | **17** | `3,3 V` | **Strictement 3,3 V** |
| `GND` | **39** | `GND` | Masse commune |
| **`L/R`** | **39** | `GND` | Fixe le micro sur le **canal gauche** (mono) |
| `SCK` | **12** | `GPIO 18` | Partagé en **Y** avec `BCLK` du MAX98357A |
| `WS` | **35** | `GPIO 19` | Partagé en **Y** avec `LRC` du MAX98357A |
| `SD` | **38** | **`GPIO 20`** | `PCM_DIN` (entrée audio) |

### 5.4 Anti-pop `2N7000` & Boutons `Sanwa OBSN-24`
- **Circuit `SD` (`GPIO 25`, Pin 22) :** appliquer l’**Option B (`2N7000` + `10 kΩ`)** documentée dans [RASPI-ZERO.md](RASPI-ZERO.md#option-b--avec-mosfet-canal-n-2n7000-1-10-kω-uniquement) : `S`→`GND`, `D`→`SD` du MAX98357A, `G`→`GPIO 25` + `10 kΩ` vers `3,3 V`.
- **Boutons `Sanwa OBSN-24` :** cosses plates `2,8 mm` coudées à 90° (non polarisées) → **Rouge** sur `GPIO 17` (Pin 11) / `GND` (Pin 9), **Vert** sur `GPIO 27` (Pin 13) / `GND` (Pin 14), pull-up interne actif.

---

## 6. Checklist de validation sur bureau (avant perçage du Teko 115P.5)

- [ ] **1. Test USB-C PD & alimentation :** brancher le chargeur USB-C via câble **C ↔ C** sur l’embase `5,1 kΩ` + câble Micro-USB 90° → boot complet et **`vcgencmd get_throttled` = `0x0`** (aucune sous-tension, même LEDs à 35 % + audio actif).
- [ ] **2. Test bus I2C1 double (`PN532` + `DS3231`) :** `sudo i2cdetect -y 1` affiche **`0x24`** et **`0x68`** (ou **`UU`** une fois l’overlay activé). Débrancher 30 s sans Wi-Fi, rebrancher : `date` et `sudo hwclock -r` restent à l’heure exacte.
- [ ] **3. Test audio I2S Full-Duplex & zéro pop :** `cat /proc/asound/pcm` liste `playback 1` et `capture 1` sur `sndrpigooglevoi`. Tester enregistrement `GY-INMP441` (3 s à 30 cm) + restitution sur `Adafruit 3351` : voix claire, zéro souffle, **zéro pop** au boot et à l’arrêt.
- [ ] **4. Gabarit carton du couvercle (dry-fit) :** découper un rectangle `150 × 80 mm` en carton, positionner les 2 `OBSN-24`, l’anneau `12× WS2812B` et le trou micro `Ø 2 mm` ; vérifier qu’une **carte CR80 (`85,6 × 54 mm`)** se pose confortablement sur la zone NFC sans gêner les boutons.
- [ ] **5. Test NFC en conditions réelles :** placer le `PN532 V3` sous une cale ABS/carton de **`3 mm`** avec l’anneau LED au-dessus/à proximité et le **HP à ~6 cm** ; vérifier une détection fiable et rapide des cartes `NTAG215`.
- [ ] **6. Validation mécanique à sec dans le `Teko 115P.5` :** poser `Pi Zero 2 WH`, HP, `OBSN-24` (avec cosses 90°) et câblage interne sans forcer à la fermeture avant de serrer les 4 vis du boîtier (et coller le QR code d’onboarding sous le boîtier).
