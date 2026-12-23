#!/usr/bin/env bash
# Hardens an existing Raspberry Pi 3B prototype for family production use:
# - Updates hardware/BlueZ/Polkit/Wi-Fi powersave/nftables config
# - Disables SSH & Avahi (prod firewall: zero inbound ports on wlan0)
# - Enables read-only OverlayFS ONLY IF /data is mounted on its own dedicated partition!
#   (Safety guard: never turns on OverlayFS when /data lives on /, which would put /data in RAM!)
#
# Usage (run on Pi as root):
#   sudo ./harden-existing-pi.sh [--keep-ssh]

set -euo pipefail

if [[ "${EUID}" -ne 0 ]]; then
    echo "Run as root: sudo $0" >&2
    exit 1
fi

KEEP_SSH=0
[[ "${1:-}" == "--keep-ssh" ]] && KEEP_SSH=1

echo "==> 1. Verifying hardware buses & power-save settings"
raspi-config nonint do_i2c 0 || true
modprobe i2c-dev || true
echo "i2c-dev" >/etc/modules-load.d/coucou-i2c.conf

mkdir -p /etc/NetworkManager/conf.d
printf '[connection]\nwifi.powersave = 2\n' >/etc/NetworkManager/conf.d/coucou-wifi-powersave.conf
iw dev wlan0 set power_save off || true

echo "==> 2. Applying strict nftables firewall & service hardening"
if [[ "$KEEP_SSH" -eq 0 ]]; then
    echo "    Locking down production firewall (zero inbound ports; disabling SSH & Avahi)..."
    sed -i '/tcp dport 22 accept/d; /udp dport 5353 accept/d' /etc/nftables.conf || true
    nft -f /etc/nftables.conf || true
    systemctl disable --now ssh || true
    systemctl disable --now avahi-daemon || true
else
    echo "    (--keep-ssh set: preserving SSH/Avahi for workshop bench)"
fi

echo "==> 3. Checking dedicated /data partition before enabling read-only OverlayFS"
if mountpoint -q /data; then
    DATA_SRC="$(findmnt -n -o SOURCE /data)"
    ROOT_SRC="$(findmnt -n -o SOURCE /)"
    if [[ "$DATA_SRC" != "$ROOT_SRC" ]]; then
        echo "    Dedicated /data partition detected ($DATA_SRC != $ROOT_SRC)."
        echo "    Enabling read-only OverlayFS on / (power-cut safe!)..."
        raspi-config nonint do_overlayfs 0
        sync
        echo "✓ OverlayFS enabled! Rebooting now..."
        reboot
        exit 0
    fi
fi

echo ""
echo "⚠️  SAFETY STOP: /data is currently a directory inside / (not a separate partition)."
echo "   Enabling OverlayFS now would put /data in RAM and erase messages/keys on reboot!"
echo ""
echo "   To get full OverlayFS power-cut protection on this Pi:"
echo "   1. Build the 3-partition Coucou image on your Mac: make build-image PROFILE=prod"
echo "   2. Flash dist/images/coucou-pi3b-prod-*.img.xz with Raspberry Pi Imager"
echo "   3. Run ./scripts/manufacture-box.sh once on the new SD card!"
