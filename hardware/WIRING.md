# Coucou Hardware Wiring & Bring-Up Guide (Raspberry Pi 3B)

Zero-conflict GPIO pinout, power budget, Pi 3B gotchas, mechanical placement tips for the **Teko 215P.5** enclosure, and step-by-step component bring-up checklist.

---

## 1. Bill of Materials (Per Coucou Box)

| Component | Exact Model / Spec | Interface |
| --- | --- | --- |
| SBC | Raspberry Pi 3B (1 GB RAM, 2.4 GHz Wi-Fi, BT 4.1, 32 GB MicroSD, 5 V / 2.5 A Micro-USB PSU) | — |
| Enclosure | Teko 215P.5 ABS console (`216 × 130 × 80.5 mm`, screenless) | — |
| Audio Amp | MAX98357A I2S 3 W Class-D mono amplifier | I2S (`GPIO 18/19/21`) + optional `SD` (`GPIO 25`) |
| Speaker | 5 W 4 Ω enclosed plastic speaker | Wired to MAX98357A `+` / `-` |
| Microphone | Sertronics USB mini microphone (UAC1) | USB-A port |
| NFC Reader | PN532 V3 module + NTAG215 photo cards | I2C1 (`GPIO 2/3`, **3.3 V**) |
| Buttons | 2× Arcade buttons (Red = **Parler**, Green = **Écouter**), microswitches only (internal LEDs unwired) | GPIO (`GPIO 17`, `GPIO 27`, internal pull-up) |
| Visual Ring | 12× WS2812B RGB LED ring | SPI0 MOSI (`GPIO 10`) |

### Recommended Small Passives (Strongly Advised Before Soldering)
- **1× `330 Ω` resistor** in series on WS2812B `DIN` (protects the first LED from ringing).
- **1× `470 µF` (≥ 10 V) electrolytic capacitor** across WS2812B `5V` and `GND` (absorbs LED current spikes).
- **Optional (if WS2812B flickers on 3.3 V data):** `74AHCT125` level shifter (or a single `1N4148` diode in series with the ring's `5V` supply to drop it to `~4.3 V`, bringing its logic-high threshold safely below `3.3 V`).
- **Optional (for hardware amp shutdown `SD`):** `1× 2N7000` / `BS170` MOSFET (or `2N2222` + `10 kΩ` base resistor) to pull MAX98357A `SD` cleanly to `GND` without exposing a `3.3 V` GPIO to `5 V`.

---

## 2. Exact Zero-Conflict GPIO Pinout (40-Pin Header)

> **Conflict Check:** `SPI0` reserves `GPIO 7, 8, 9, 10, 11`. `I2S` uses `GPIO 18, 19, 21`. `I2C1` uses `GPIO 2, 3`. Buttons use `GPIO 17, 27`. Amp shutdown uses `GPIO 25`. **Zero overlap across all buses.**

| Peripheral | Module Pin | Pi Physical Pin | BCM GPIO | Notes |
| --- | --- | :---: | :---: | --- |
| **PN532 V3 (NFC)** | `VCC` | **1** | `3.3V` | **Strictly 3.3 V** — do not power from 5 V on I2C! |
| | `SDA` | **3** | `GPIO 2` | I2C1 SDA (`SEL0=1, SEL1=0` on DIP switch!) |
| | `SCL` | **5** | `GPIO 3` | I2C1 SCL |
| | `GND` | **6** | `GND` | Common ground |
| **MAX98357A (I2S Amp)** | `VIN` | **2** | `5V` | Full 3 W headroom (never tie to 3.3 V) |
| | `GND` | **34** | `GND` | Common ground |
| | `BCLK` | **12** | `GPIO 18` | PCM_CLK (`dtoverlay=max98357a`) |
| | `LRC` | **35** | `GPIO 19` | PCM_FS / Word Select |
| | `DIN` | **40** | `GPIO 21` | PCM_DOUT |
| | `GAIN` | *(unconnected)* | — | Default `9 dB` gain (tie to `GND` via `100 kΩ` for `12 dB` or directly to `VIN` for `3 dB` if too loud in a bedroom) |
| | `SD` *(opt. anti-larsen)* | **22** | `GPIO 25` | See §3.3 — pulls `SD` to `GND` during recording to silence speaker 100% |
| **12× WS2812B Ring** | `5V` | **4** | `5V` | Add `470 µF` cap across `5V`/`GND` near the ring |
| | `GND` | **20** | `GND` | Common ground |
| | `DIN` | **19** | `GPIO 10` | SPI0 MOSI via `330 Ω` series resistor (avoids `GPIO 18` PWM/I2S clash!) |
| **Bouton Rouge (Parler)** | `NO` | **11** | `GPIO 17` | Internal pull-up enabled; active LOW on press |
| | `COM` | **9** | `GND` | Common ground |
| **Bouton Vert (Écouter)** | `NO` | **13** | `GPIO 27` | Internal pull-up enabled; active LOW on press |
| | `COM` | **14** | `GND` | Common ground |
| **Micro USB Sertronics** | USB-A | *(USB Port)* | — | Standard UAC1 capture device |

---

## 3. Critical Raspberry Pi 3B Hardware Gotchas

### 3.1 WS2812B over SPI (`GPIO 10`) — Mandatory `core_freq=250`
On the Raspberry Pi 3B, the SPI0 clock is derived from the VideoCore `core_freq`. If CPU frequency scaling changes `core_freq`, WS2812B bit timings break and the LEDs flash random colors.
You **must** include the following in `/boot/firmware/config.txt`:
```ini
dtparam=i2c_arm=on
dtparam=spi=on
core_freq=250
dtoverlay=max98357a
dtparam=audio=off
```
*(Note: `dtparam=audio=off` disables the Pi's noisy onboard 3.5 mm PWM audio so ALSA defaults cleanly to the MAX98357A I2S card + USB Mic.)*

### 3.2 Power Budget (`5 V / 2.5 A` Micro-USB PSU)
| Consumer | Typical | Peak | Mitigation |
| --- | :---: | :---: | --- |
| Raspberry Pi 3B (Wi-Fi + BT idle) | `450 mA` | `750 mA` | Headless Lite OS, no HDMI/desktop |
| MAX98357A + 4 Ω Speaker (voice) | `250 mA` | `600 mA` | Never active simultaneously with recording; software max volume cap |
| 12× WS2812B at 100% white *(UNSAFE)* | — | `720 mA` | **Hard software cap at 35–40% brightness (`~180–220 mA` peak)** |
| PN532 V3 + Sertronics USB Mic | `120 mA` | `180 mA` | — |
| **Total (with LED cap)** | **`~820 mA`** | **`~1.75 A`** | Safely inside `2.5 A` budget (zero undervoltage lightning bolts!) |

### 3.3 MAX98357A `SD` Shutdown Pin (Hardware Anti-Feedback)
- Pulling `SD` below `0.16 V` puts the MAX98357A in ultra-low-power shutdown (zero speaker hiss, zero acoustic feedback while the USB microphone records).
- Because many MAX98357A breakouts include a pull-up resistor from `SD` to `VIN (5 V)`, the cleanest electrical wiring is:
  - **Best practice:** Drive an N-channel MOSFET (`2N7000`/`BS170`) gate from `GPIO 25` (`HIGH` = pull `SD` to `GND` = MUTE; `LOW` = `SD` floats to normal `(L+R)/2` mono mix).
  - **Direct wire (check your board first):** If your breakout uses a `≥ 1 MΩ` pull-up (standard Adafruit schematic), driving `GPIO 25` in **open-drain mode** (`Output LOW` = Shutdown, `Input Hi-Z` = Normal Mix) leaks `< 1.5 µA`, or you can leave `SD` unwired and rely on software I2S zero-frame silence (slightly more idle hiss, still zero feedback). `coucou-device` supports both via config!

### 3.4 PN532 V3 DIP Switch Configuration
On the red/blue PN532 V3 board, set the tiny 2-pin DIP switch to **I2C mode**:
- **`SEL0 = 1` (ON / H)**
- **`SEL1 = 0` (OFF / L)**
Expected I2C address: **`0x24`**.

### 3.5 Teko 215P.5 Mechanical Placement
- **NFC Coil Clearance:** Mount the PN532 module flat right underneath the ABS lid (aim for `≤ 3 mm` air+plastic gap to the card) and **at least `5 cm` away from the speaker magnet and the Raspberry Pi PCB/metal shields** — metal detunes the 13.56 MHz coil and shrinks read range drastically.
- **Acoustic Isolation:** Position the Sertronics USB microphone away from the speaker grille (ideally facing slightly upward near the Red button, with a tiny foam sleeve around the capsule) to keep children's voices clear even at `20–40 cm` distance.
- **Physical QR Label:** Print and stick the box's unique onboarding QR code (`coucou://setup/v1?...`) **on the underside** of the Teko 215P.5 console (accessible when parents flip the box, invisible to kids).

---

## 4. Component-by-Component Bring-Up Checklist

Test each component **in isolation on a breadboard/desk** before drilling the Teko 215P.5 enclosure:

- [ ] **1. Power & Boot:** Flash Raspberry Pi OS Lite 64-bit, apply `config.txt` settings above, boot and verify zero undervoltage (`vcgencmd get_throttled` returns `0x0`).
- [ ] **2. PN532 NFC (I2C):** Run `sudo i2cdetect -y 1` → verify device appears at **`0x24`**. Tap an NTAG215 card through a `3 mm` plastic/cardboard spacer (simulating the Teko lid) and verify reliable 7-byte UID reads.
- [ ] **3. MAX98357A Speaker (I2S):** Run `aplay -l` (verify `sndrpihifiberry` / `max98357a` card) and `speaker-test -t wav -c 1 -l 1` → verify clear sound, no distortion, comfortable max bedroom loudness (adjust `GAIN` pin if too loud).
- [ ] **4. Sertronics USB Mic (UAC1):** Run `arecord -l` → record a 5 s clip (`arecord -D plughw:CARD=...,DEV=0 -f S16_LE -r 24000 -c 1 -d 5 test.wav`) and play it back through the MAX98357A → verify clear voice level at `30 cm` and zero electrical hum.
- [ ] **5. Arcade Buttons (GPIO 17 & 27):** Press/release Red and Green buttons while monitoring `gpiomon gpiochip0 17 27` → verify clean active-LOW transitions and test simultaneous 5-second hold.
- [ ] **6. 12× WS2812B LED Ring (SPI `GPIO 10`):** Verify `/dev/spidev0.0` exists, run `coucou-device --hw-test leds` → verify smooth rotation through all 8 calibrated contact colors at 35% brightness without flicker (`vcgencmd get_throttled` still `0x0` while LEDs + speaker run together!).
- [ ] **7. Anti-Feedback Check:** Trigger simultaneous playback + press Red button → confirm speaker silences instantly (`SD` pin LOW + ALSA stop) and the recorded `.wav` contains zero speaker echo.
- [ ] **8. 2.4 GHz Wi-Fi & BLE Check:** Verify `nmcli dev wifi list` sees home 2.4 GHz SSID and `bluetoothctl show` shows the Pi 3B Bluetooth controller powered & controllable.
