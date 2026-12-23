#!/usr/bin/env bash
# Workshop script to commission a newly assembled Coucou Box (Raspberry Pi 3B):
#   1) Runs on-device crypto/WAL/iroh/OTA/Wi-Fi self-tests + checks 5V PSU health (throttled=0x0)
#   2) Optionally runs interactive hardware checks (LEDs, speaker, buttons, NFC)
#   3) Wipes /data to a clean factory state and generates the box's unique device.key + setup_qr.secret
#   4) Renders & opens an A6 printable PDF sticker (underside QR + parent quick-start card)
#   5) Optionally locks down the box for family production (disables SSH/Avahi + enables OverlayFS)
#
# Usage:
#   ./scripts/manufacture-box.sh [coucou@coucou-proto-1.local]

set -euo pipefail

TARGET="${1:-coucou@coucou-proto-1.local}"
REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
STICKER_DIR="$REPO_ROOT/dist/stickers"
mkdir -p "$STICKER_DIR"

echo "============================================================"
echo " Coucou Workshop Commissioning — Target: $TARGET"
echo "============================================================"

echo ""
echo "==> [1/5] Verifying PSU health, /data partition, and 5/5 on-device self-tests..."
ssh -t "$TARGET" '
set -e
THROTTLED="$(vcgencmd get_throttled)"
echo "PSU status      : $THROTTLED"
if [[ "$THROTTLED" != "throttled=0x0" ]]; then
    echo "⚠️  WARNING: undervoltage/throttling detected ($THROTTLED). Check 5V / 2.5A PSU!"
fi
echo "Root mount      : $(findmnt -n -o SOURCE,FSTYPE /)"
echo "/data mount     : $(findmnt -n -o SOURCE,FSTYPE /data 2>/dev/null || echo "NOT A SEPARATE PARTITION")"
sudo modprobe i2c-dev || true
sudo -u coucou /data/app/current/coucou-device --self-test
'

echo ""
read -r -p "==> [2/5] Run interactive hardware check (LEDs, Speaker, Buttons, NFC)? [Y/n] " RUN_HW
if [[ ! "$RUN_HW" =~ ^[Nn]$ ]]; then
    ssh -t "$TARGET" '
    set -e
    echo "  -> Testing 12x WS2812B LED ring..."
    sudo -u coucou /data/app/current/coucou-device --hw-test leds
    echo "  -> Testing MAX98357A speaker..."
    speaker-test -D plughw:CARD=MAX98357A,DEV=0 -t wav -c 1 -l 1 || true
    echo "  -> Testing Red & Green buttons (press both within 10s, or Ctrl+C to skip)..."
    sudo -u coucou /data/app/current/coucou-device --hw-test buttons || true
    echo "  -> Testing PN532 NFC reader (tap a tag within 15s)..."
    sudo -u coucou /data/app/current/coucou-device --hw-test nfc || true
    '
fi

echo ""
echo "==> [3/5] Wiping /data to clean factory state & generating unique box identity..."
QR_BLOCK="$(ssh -t "$TARGET" '
set -e
sudo systemctl stop coucou-device || true
sudo rm -rf /data/db/* /data/blobs/inbox/* /data/blobs/outbox/* /data/blobs/labels/* /data/identity/*
sudo chown -R coucou:coucou /data
sudo chmod 0700 /data/identity
sudo -u coucou /data/app/current/coucou-device --print-setup-qr --data-dir /data | tee /tmp/coucou-mfg-qr.txt
sync
sudo systemctl restart coucou-device
')"
echo "$QR_BLOCK"

BLE_NAME="$(ssh "$TARGET" "grep '^BLE Name' /tmp/coucou-mfg-qr.txt | sed 's/^BLE Name : //' | tr -d '\r'")"
NODE_ID="$(ssh "$TARGET" "grep '^NodeId' /tmp/coucou-mfg-qr.txt | sed 's/^NodeId   : //' | tr -d '\r'")"
QR_URI="$(ssh "$TARGET" "grep '^QR URI' /tmp/coucou-mfg-qr.txt | sed 's/^QR URI   : //' | tr -d '\r'")"
ssh "$TARGET" 'rm -f /tmp/coucou-mfg-qr.txt'

echo ""
echo "==> [4/5] Generating print-ready A6 sticker PDF for $BLE_NAME..."
PDF_OUT="$STICKER_DIR/coucou-${BLE_NAME}.pdf"
swift "$REPO_ROOT/scripts/render-box-sticker.swift" "$BLE_NAME" "$NODE_ID" "$QR_URI" "$PDF_OUT"
open "$PDF_OUT"

echo ""
echo "==> [5/5] Production security lockdown (optional)"
echo "    Verify the PDF printed cleanly and the ring is glowing BLE Blue."
read -r -p "    Lock down box for family production (disable SSH/Avahi + enable OverlayFS)? [y/N] " LOCK_PROD
if [[ "$LOCK_PROD" =~ ^[Yy]$ ]]; then
    scp "$REPO_ROOT/provisioning/harden-existing-pi.sh" "$TARGET:/tmp/harden-existing-pi.sh"
    ssh -t "$TARGET" 'chmod +x /tmp/harden-existing-pi.sh && sudo /tmp/harden-existing-pi.sh && rm -f /tmp/harden-existing-pi.sh'
    echo "✓ Box $BLE_NAME is hardened and ready to gift!"
else
    echo "✓ Box $BLE_NAME ready in workshop mode (SSH still open; re-run hardening when ready)."
fi
