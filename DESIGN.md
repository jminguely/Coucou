# Coucou Design System

<!-- impeccable:design-schema 1 -->

## Visual World

**« Jouet Tactile » (Dieter Rams × Brio)** — an intentionally warm, tactile, family-centered departure from the strict monochrome Helvet chassis, while preserving Helvet's calm structure, native Apple craft, tabular figures, and zero-clutter ergonomics.

- **Cultural & Physical Anchor:** Braun industrial clarity meeting wooden toy warmth — anchored directly in the physical Coucou console (rounded Teko ABS desk body, twin tactile **Rouge Parler** and **Vert Écouter** arcade buttons, printed photo NFC cards, and the 12-LED RGB halo).
- **Mode:** `Operate` (iOS HIG governs navigation, sheets, grouped lists, Dynamic Type, and standard controls; the visual world contributes **type, palette, density, and one signature move**).
- **Signature Move:** **The Tactile Button Duo & Live LED Ring Halo** — every contact and Coucou box carries a clean 12-segment halo in its real WS2812B LED color, and voice messaging revolves around physical-feeling **Rouge Parler** (hold-to-talk) and **Vert Écouter** (play/pause) controls that feel unmistakably connected to the child's physical box.
- **Platforms:** iOS 17+ (V1 primary companion app, SwiftUI) + macOS 14+ (`CoucouSimulator.app`, SwiftUI hardware shell).
- **Appearance:** Adaptive **Light Mode** (warm paper/chalk) and **Dark Mode** (cozy bedtime slate) — both first-class, WCAG AA verified.
- **UI Language:** Warm, plain French by default (structured via String Catalogs `Localizable.xcstrings` for FR / EN / DE).

---

## Color Tokens

> **Rule:** Never fall back to stock iOS system blue (`Color.accentColor` default). Global interactive tint is controlled explicitly via semantic tokens. All text/surface pairs meet **WCAG AA ≥ 4.5:1**; all interactive icons/boundaries meet **≥ 3:1**.

### 1. Tactile Surfaces & Ink

| Token | Light Mode | Dark Mode | Usage |
| --- | --- | --- | --- |
| `canvas` | `#FAF8F4` | `#141312` | Warm paper / cozy bedtime slate main background |
| `surface` | `#FFFFFF` | `#1F1D1B` | Elevated cards, inset grouped rows, sheets |
| `surfaceSubtle` | `#F2EFE9` | `#2A2724` | Waveform tracks, quiet pills, recessed inputs |
| `hairline` | `#E5DFD5` | `#35312D` | `0.5–1pt` warm borders and dividers |
| `inkPrimary` | `#1D1B18` | `#F7F4EE` | Headings, names, body copy (≥ 16:1 contrast) |
| `inkSecondary` | `#5A544B` | `#B8B0A4` | Subtitles, timestamps, metadata (≥ 7:1 contrast) |
| `inkTertiary` | `#756E63` | `#91897D` | Section headers, quiet hints (≥ 4.8:1 AA) |

### 2. Hardware Action Accents (Mirroring the Physical Box)

| Token | Light Fill (White Ink) | Dark Fill (White Ink) | Light Glyph/Ring | Dark Glyph/Ring | Usage |
| --- | --- | --- | --- | --- | --- |
| `talkRed` | `#D93829` | `#D93829` | `#D93829` | `#FF695B` | **Parler** push-to-talk / record CTA, active recording pulse |
| `listenGreen` | `#1A7F46` | `#1E8A4D` | `#1A7F46` | `#3DD67C` | **Écouter** play button, unread voice indicator, online status |
| `bleBlue` | `#1E66B8` | `#1E66B8` | `#1E66B8` | `#5CA4F6` | Strictly reserved for physical breathing-blue BLE setup / Wi-Fi pairing |

### 3. Semantic States

| Token | Light | Dark | Usage |
| --- | --- | --- | --- |
| `statusOnline` | `#1A7F46` | `#3DD67C` | Box connected and reachable |
| `statusOffline` | `#A65E00` | `#F2A93B` | Calm amber for unplugged/offline box or queued message (never anxious red!) |
| `statusQuiet` | `#6E44C4` | `#A98BFF` | Quiet hours active (moon icon + muted chime) |
| `critical` | `#C92A1D` | `#FF695B` | Destructive actions only (revoke contact, remove card, factory reset) |

### 4. Contact Palette (Synchronized UI ↔ WS2812B LED Ring)

Parents pick one of 8 vivid, colorblind-distinguishable colors per contact. Each entry stores both an **AA-safe UI token** and a **gamma-calibrated WS2812B hardware RGB value** (already tuned for the 35–40% max brightness cap):

| ID | French Name | UI Light | UI Dark | WS2812B Hardware RGB |
| --- | --- | --- | --- | --- |
| `coquelicot` | Coquelicot | `#D93829` | `#FF695B` | `0xFF2810` |
| `mandarine` | Mandarine | `#C85A0E` | `#FF9642` | `0xFF7000` |
| `tournesol` | Tournesol | `#9E7200` | `#F5C542` | `0xFFC000` |
| `prairie` | Prairie | `#1A7F46` | `#3DD67C` | `0x18D848` |
| `lagon` | Lagon | `#0E7C86` | `#35D0DC` | `0x00C8C0` |
| `ciel` | Ciel | `#1E66B8` | `#5CA4F6` | `0x1870FF` |
| `lavande` | Lavande | `#6E44C4` | `#B08CFF` | `0x8830FF` |
| `framboise` | Framboise | `#C22B78` | `#FF6EB4` | `0xFF1880` |

> **Accessibility rule:** Color is never the sole cue — every contact combines its LED halo color with their name and photo/initials; every status combines color with an SF Symbol and plain-French text.

---

## Typography

- **Display, Navigation Titles & Contact Names:** System **SF Pro Rounded** (`.fontDesign(.rounded)` with `.semibold` / `.bold`) — warm and approachable while remaining 100% native iOS Dynamic Type.
- **Body, Descriptions, Settings & Inputs:** System **SF Pro** (`.default`) — effortless scanning for parents and grandparents at any Dynamic Type size.
- **Durations, Timestamps, Quiet Hours & Counters:** Mandatory `.monospacedDigit()` on every voice duration (`0:14`), timestamp (`17:42`), quiet-hour range (`20:00 – 07:30`), and unread badge.
- **Dynamic Type:** Strictly use system text styles (`.largeTitle`, `.title2`, `.headline`, `.body`, `.subheadline`, `.footnote`, `.caption`). Minimum floor `11pt`; never hard-code fixed heights that clip at Accessibility Large sizes.

---

## Layout, Navigation & iOS HIG Structure

### Adaptive Shell (Zero Clutter for Grandparents)
- **Parent / Box Admin (manages ≥ 1 Coucou box):** Native 2-tab iOS `TabView`:
  1. **Messages** (`bubble.left.and.bubble.right.fill`) — chronological list of boxes and contacts, unread voice messages first.
  2. **Mes boîtes** (`radio.fill`) — managed Coucou boxes with live status, contacts/NFC cards, volume cap, quiet hours, and Wi-Fi settings.
- **Invited Relative Only (e.g., Mamie / Tonton with 0 managed boxes):** Clean single-stack **Messages** navigation view (no empty "Mes boîtes" tab!) with a top-right gear menu for Profile, *"Rejoindre une invitation"*, and *"Installer une nouvelle boîte"*.

### Touch Targets & Density
- Standard interactive rows/buttons: minimum **`44×44 pt`** (prefer `48–52 pt` for grandparent comfort).
- Primary tactile **Parler** (Push-to-Talk) button in conversations: **`72×72 pt`** circular tactile control with subtle physical bevel + haptic feedback (`UIImpactFeedbackGenerator(.medium)` on press, `.light` on release/send).
- **Écouter** voice message play button: **`48×48 pt`** circular green control inside each voice bubble alongside a clean bar waveform and tabular duration.
- Card corners: continuous `16pt` on primary cards, `12pt` on grouped controls, full capsule on pills and tactile voice buttons.
- Shadows: warm ultra-subtle elevation in Light Mode only (`rgba(29, 27, 24, 0.06)`, radius `10`, y `3`); zero drop shadows in Dark Mode (rely on surface luminance + warm `hairline`).

---

## Signature Components

1. **LED Halo Avatar (`CoucouHaloAvatar`)**
   - Circular photo or rounded initials framed by a crisp 12-dot ring (or smooth solid ring at ≤ 36pt) in the contact's LED color.
   - Gently breathes when a box is online/active or when an unread message is waiting (static ring when iOS **Reduce Motion** is enabled).
2. **Tactile Voice Bubble (`VoiceMessageRow`)**
   - Left/right aligned card (`surface` for received, subtle warm tint for sent) with **`Vert Écouter`** play/pause button, crisp amplitude bar waveform (scrubbable), tabular duration (`0:18`), timestamp, and clear delivery state:
     - *En attente* (amber dot + clock icon — queued in local outbox)
     - *Reçu par la boîte* (subtle checkmark — ACK received)
     - *Écouté* (double check / green dot — child pressed Écouter!)
3. **Push-to-Talk Dock (`TalkControlBar`)**
   - Anchored cleanly above the home indicator safe area.
   - Big tactile **`Rouge Parler`** button: **hold to record, release to send** (slide left to cancel, with clear *"Glisser pour annuler"* cue + live tabular timer up to `1:00`).
   - Optional accessibility fallback toggle for users with motor difficulty: tap to start / tap to send.
4. **Hardware-Synced Guided Stepper (`GuidedBoxSheet`)**
   - Used for Box Setup, NFC Card Pairing, and Change Wi-Fi.
   - Top area shows a clean vector illustration of the physical Teko console's **12-LED ring** in the exact color/animation the user should see on their real box right now (breathing blue, solid green, contact color preview).
   - Never uses progress carousels or walls of text: 1 instruction, 1 visual cue, 1 primary button, 1 calm *"Besoin d'aide ?"* disclosure.

---

## Onboarding, Empty & Error States (Zero Technical Jargon)

| Situation | Copy & Visual Treatment |
| --- | --- |
| **First Launch (No Profile)** | Warm 1-screen welcome: *"Vos messages vocaux restent uniquement dans votre famille, sur vos boîtes et vos téléphones."* First name field + 2 large cards: *"Installer une nouvelle boîte Coucou"* and *"J’ai reçu une invitation"*. |
| **Just-in-Time Permissions** | Inline explanation card immediately before iOS system alert (e.g., *"Coucou a besoin de la caméra pour scanner le QR code sous la boîte"* / *"Autorisez le micro pour enregistrer votre coucou"*). Never stacked on launch. |
| **Wi-Fi 2.4 GHz Guidance** | Shows only SSIDs scanned directly by the Pi 3B; quiet footnote: *"La boîte utilise le Wi-Fi 2,4 GHz. Si votre réseau n’apparaît pas, choisissez la bande 2,4 GHz de votre box."* |
| **Box Offline** | Calm amber pill (`statusOffline`): *"La boîte de Léo semble débranchée ou sans Wi-Fi. Vos messages partiront dès son retour."* + secondary button *"Aide connexion"*. |
| **No Messages Yet** | Friendly empty state with the contact's LED halo + *"Aucun message pour l’instant. Maintenez le bouton rouge ci-dessous pour envoyer votre premier coucou !"* |
| **No NFC Card Paired Yet** | In contact detail: *"Pas encore de carte photo"* + primary CTA *"Préparer sa carte photo"* (3-step wizard: record voice name → pick LED color with live preview → tap card on box). |

---

## App Icon & Brand Mark

- **Concept:** Tactile anodized warm-ivory & charcoal console medallion framing a joyful **12-dot subtle halo** around the twin **Rouge Parler** and **Vert Écouter** physical buttons — recognizable at `16pt` and immediately distinct from Helvet's monochrome productivity icons.
- **Export Rules (Inherited from Helvet Iconography):**
  - **iOS (`Coucou.app`):** Full-bleed **opaque `1024×1024` RGB** PNG (zero transparency, zero outer squircle/margin so iOS never renders a white border).
  - **macOS (`CoucouSimulator.app`):** Centered `824 / 1024` squircle with transparent margin and subtle drop shadow, exported to all 10 HIG iconset sizes, featuring a subtle simulator badge corner mark to distinguish it from the companion app.
