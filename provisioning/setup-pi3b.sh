#!/usr/bin/env bash
# Reproducible Raspberry Pi 3B hardening & provisioning script for Coucou.
# Target OS: Raspberry Pi OS Lite 64-bit (Bookworm/Trixie, aarch64).
# Run as root once on a freshly flashed SD card BEFORE enabling OverlayFS.

set -euo pipefail

if [[ "${EUID}" -ne 0 ]]; then
    echo "Run as root: sudo $0" >&2
    exit 1
fi

echo "==> 1. Creating dedicated unprivileged user 'coucou'"
if ! id -u coucou >/dev/null 2>&1; then
    useradd --system --no-create-home --shell /usr/sbin/nologin \
        -G gpio,i2c,spi,audio,bluetooth coucou
fi

echo "==> 2. Configuring /boot/firmware/config.txt (I2S MAX98357A, I2C PN532, SPI WS2812 + core_freq=250)"
CONFIG_TXT="/boot/firmware/config.txt"
cp "${CONFIG_TXT}" "${CONFIG_TXT}.bak"
for line in \
    "dtparam=i2c_arm=on" \
    "dtparam=spi=on" \
    "core_freq=250" \
    "dtoverlay=max98357a" \
    "dtparam=audio=off"; do
    grep -qxF "${line}" "${CONFIG_TXT}" || echo "${line}" >> "${CONFIG_TXT}"
done

echo "==> 3. Preparing /data directory tree (dedicated ext4 partition mountpoint)"
mkdir -p /data/db /data/blobs/inbox /data/blobs/outbox /data/blobs/labels /data/identity /data/app/slot_a /data/app/slot_b /data/wifi
chown -R coucou:coucou /data
chmod 0700 /data/identity

echo "==> 4. Installing strict nftables firewall (zero inbound ports on wlan0)"
apt-get update
apt-get install -y --no-install-recommends nftables bluez network-manager i2c-tools alsa-utils
install -m 0644 "$(dirname "$0")/nftables.conf" /etc/nftables.conf
systemctl enable nftables

echo "==> 5. Disabling SSH and Avahi for family production images"
if [[ "${COUCOU_DEV_SSH:-0}" != "1" ]]; then
    systemctl disable --now ssh || true
fi
systemctl disable --now avahi-daemon || true

echo "==> 6. Installing coucou-device systemd service"
install -m 0644 "$(dirname "$0")/coucou-device.service" /etc/systemd/system/coucou-device.service
systemctl daemon-reload
systemctl enable coucou-device.service

echo ""
echo "Provisioning complete! Next steps:"
echo "  1. Mount your dedicated /data ext4 partition in /etc/fstab with: defaults,noatime,nodiratime,commit=5"
echo "  2. Install signed coucou-device binary into /data/app/slot_a/ and symlink /data/app/current -> /data/app/slot_a"
echo "  3. Enable read-only OverlayFS on /: sudo raspi-config nonint do_overlayfs 0"
echo "  4. Reboot and follow hardware/WIRING.md bring-up checklist."
