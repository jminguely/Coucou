#!/usr/bin/env bash
# Optional workshop hardware QA & lockdown script for a dev-profile Coucou Box (Raspberry Pi 3B).
# Note: Production SD images (`make build-image`, PROFILE=prod) are 100% ready out-of-the-box
# with zero SSH or sticker needed — use this script only when bench-testing hardware over SSH.
#
# Usage:
#   ./scripts/manufacture-box.sh [pi@coucou-proto-1.local]

set -euo pipefail

TARGET="${1:-pi@coucou-proto-1.local}"
REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"

echo "============================================================"
echo " Coucou Workshop Hardware QA — Target: $TARGET"
echo "============================================================"

echo ""
echo "==> [1/4] Verifying PSU health, /data partition, and 5/5 on-device self-tests..."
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
read -r -p "==> [2/4] Run interactive hardware check (LEDs, Speaker, Buttons, NFC)? [Y/n] " RUN_HW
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
echo "==> [3/4] Wiping /data to clean factory state & generating fresh box identity..."
ssh -t "$TARGET" '
set -e
sudo systemctl stop coucou-device || true
sudo rm -rf /data/db/* /data/blobs/inbox/* /data/blobs/outbox/* /data/blobs/labels/* /data/identity/*
sudo chown -R coucou:coucou /data
sudo chmod 0700 /data/identity
sudo -u coucou /data/app/current/coucou-device --print-id --data-dir /data
sync
sudo systemctl restart coucou-device
'

echo ""
echo "==> [4/4] Production security lockdown (optional)"
echo "    Pairing is now 100% zero-QR: hold Red + Green 5s -> confirm 2 colors + Green button."
read -r -p "    Lock down box for family production (disable SSH/Avahi + enable OverlayFS)? [y/N] " LOCK_PROD
if [[ "$LOCK_PROD" =~ ^[Yy]$ ]]; then
    scp "$REPO_ROOT/provisioning/harden-existing-pi.sh" "$TARGET:/tmp/harden-existing-pi.sh"
    ssh -t "$TARGET" 'chmod +x /tmp/harden-existing-pi.sh && sudo /tmp/harden-existing-pi.sh && rm -f /tmp/harden-existing-pi.sh'
    echo "✓ Box is hardened and 100% ready out-of-the-box!"
else
    echo "✓ Box ready in workshop mode (SSH still open; re-run hardening when ready)."
fi
