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
if ! tail -n 10 "${CONFIG_TXT}" | grep -qxF "[all]"; then
    echo "" >> "${CONFIG_TXT}"
    echo "[all]" >> "${CONFIG_TXT}"
fi
for line in \
    "dtparam=i2c_arm=on" \
    "dtparam=spi=on" \
    "core_freq=250" \
    "dtoverlay=max98357a" \
    "dtparam=audio=off"; do
    grep -qxF "${line}" "${CONFIG_TXT}" || echo "${line}" >> "${CONFIG_TXT}"
done
echo "i2c-dev" > /etc/modules-load.d/coucou-i2c.conf

# Default system timezone to Europe/Zurich (automatically overridden per-box via /data/timezone from parent app)
if [[ -f /usr/share/zoneinfo/Europe/Zurich ]]; then
    ln -sf /usr/share/zoneinfo/Europe/Zurich /etc/localtime
    echo "Europe/Zurich" > /etc/timezone
fi

echo "==> 3. Preparing /data directory tree (dedicated ext4 partition mountpoint)"
mkdir -p /data/db /data/blobs/inbox /data/blobs/outbox /data/blobs/labels /data/identity /data/app/slot_a /data/app/slot_b /data/wifi
chown -R coucou:coucou /data
chmod 0700 /data/identity

echo "==> 4. Installing strict nftables firewall (zero inbound ports on wlan0 in prod)"
apt-get update
apt-get install -y --no-install-recommends nftables bluez network-manager i2c-tools alsa-utils parted
install -m 0644 "$(dirname "$0")/nftables.conf" /etc/nftables.conf
if [[ "${COUCOU_DEV_SSH:-0}" == "1" ]]; then
    echo "    (COUCOU_DEV_SSH=1: allowing SSH tcp/22 and mDNS udp/5353 for local bench bring-up)"
    sed -i '/ct state invalid drop/a \        tcp dport 22 accept\n        udp dport 5353 accept' /etc/nftables.conf
fi
systemctl enable nftables

echo "==> 5. Configuring SSH and Avahi (disabled in prod, enabled in dev workshop)"
if [[ "${COUCOU_DEV_SSH:-0}" != "1" ]]; then
    systemctl disable ssh || true
    systemctl disable avahi-daemon || true
    if [[ -d /run/systemd/system ]]; then
        systemctl stop ssh || true
        systemctl stop avahi-daemon || true
    fi
else
    systemctl enable ssh || true
    systemctl enable avahi-daemon || true
    if [[ -d /run/systemd/system ]]; then
        systemctl start ssh || true
        systemctl start avahi-daemon || true
    fi
fi

echo "==> 6. Installing BlueZ D-Bus policy for 'coucou', OTA guard, journald cap, and systemd service"
cat >/etc/dbus-1/system.d/coucou-ble.conf <<'EOF'
<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-BUS Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <policy user="coucou">
    <allow send_destination="org.bluez"/>
    <allow send_destination="org.bluez" send_interface="org.bluez.GattManager1"/>
    <allow send_destination="org.bluez" send_interface="org.bluez.LEAdvertisingManager1"/>
    <allow send_destination="org.bluez" send_interface="org.bluez.Adapter1"/>
    <allow send_destination="org.bluez" send_interface="org.freedesktop.DBus.Properties"/>
    <allow send_destination="org.bluez" send_interface="org.freedesktop.DBus.ObjectManager"/>
  </policy>
</busconfig>
EOF
systemctl reload dbus || true
mkdir -p /etc/polkit-1/rules.d
cat >/etc/polkit-1/rules.d/50-coucou-wifi.rules <<'EOF'
polkit.addRule(function(action, subject) {
    if (subject.user === "coucou") {
        var allowed = [
            "org.freedesktop.NetworkManager.wifi.scan",
            "org.freedesktop.NetworkManager.enable-disable-wifi",
            "org.freedesktop.NetworkManager.network-control",
            "org.freedesktop.NetworkManager.settings.modify.system",
            "org.freedesktop.NetworkManager.settings.modify.own"
        ];
        if (allowed.indexOf(action.id) !== -1) {
            return polkit.Result.YES;
        }
    }
});
EOF
chmod 0644 /etc/polkit-1/rules.d/50-coucou-wifi.rules
systemctl restart polkit 2>/dev/null || true

# Cap journald RAM usage so tmpfs under OverlayFS never exhausts Pi 3B memory
mkdir -p /etc/systemd/journald.conf.d
printf '[Journal]\nRuntimeMaxUse=32M\nSystemMaxUse=32M\n' >/etc/systemd/journald.conf.d/coucou.conf

# Standalone OTA A/B boot guard on rootfs: runs even if a staged binary in slot_a/slot_b is corrupt!
cat >/usr/local/sbin/coucou-ota-guard.sh <<'GUARD'
#!/usr/bin/env bash
set -euo pipefail
APP_DIR="${1:-/data/app}"
CUR_BIN="${APP_DIR}/current/coucou-device"
if [[ -x "${CUR_BIN}" ]] && "${CUR_BIN}" --ota-guard "${APP_DIR}"; then
    exit 0
fi
# Fallback pure-shell rollback if the staged binary itself crashed or failed to execute!
STATE="${APP_DIR}/ota_state.json"
if [[ -f "${STATE}" ]]; then
    CONFIRMED="$(sed -nE 's/.*"confirmed_slot"[[:space:]]*:[[:space:]]*"([^"]+)".*/\1/p' "${STATE}" | head -n1)"
    TARGET="slot_a"
    [[ "${CONFIRMED}" == "SlotB" ]] && TARGET="slot_b"
    echo "coucou-ota-guard.sh: staged binary failed — rolling back to ${TARGET}" >&2
    ln -sfn "${TARGET}" "${APP_DIR}/current"
    printf '{"confirmed_slot":"%s","active_slot":"%s","pending_boot_attempts":0}\n' \
        "${CONFIRMED:-SlotA}" "${CONFIRMED:-SlotA}" > "${STATE}.tmp"
    mv -f "${STATE}.tmp" "${STATE}"
    sync
fi
GUARD
chmod 0755 /usr/local/sbin/coucou-ota-guard.sh
mkdir -p /etc/NetworkManager/conf.d
printf '[connection]\nwifi.powersave = 2\n' >/etc/NetworkManager/conf.d/coucou-wifi-powersave.conf

# Ensure Bluetooth powers on automatically and neither wlan0 nor hci0 is disabled/rfkill-blocked on zero-config prod SDs
if [[ -f /etc/bluetooth/main.conf ]]; then
    sed -i -E 's/^#?[[:space:]]*AutoEnable[[:space:]]*=.*/AutoEnable=true/' /etc/bluetooth/main.conf
fi
mkdir -p /var/lib/NetworkManager
if [[ -f /var/lib/NetworkManager/NetworkManager.state ]]; then
    sed -i -E 's/^WirelessEnabled=.*/WirelessEnabled=true/' /var/lib/NetworkManager/NetworkManager.state
else
    printf '[main]\nWirelessEnabled=true\n' >/var/lib/NetworkManager/NetworkManager.state
fi
for f in /var/lib/systemd/rfkill/*:wlan; do
    [[ -e "$f" ]] && echo 0 >"$f"
done
systemctl enable bluetooth.service || true

cat >/etc/systemd/system/coucou-radio-init.service <<'EOF'
[Unit]
Description=Coucou Unblock Wi-Fi & Bluetooth Radios (Zero-Config Out-of-the-Box)
Before=bluetooth.target bluetooth.service NetworkManager.service coucou-device.service
DefaultDependencies=no
After=local-fs.target systemd-rfkill.service

[Service]
Type=oneshot
ExecStart=-/usr/sbin/rfkill unblock all
ExecStart=-/usr/sbin/iw reg set CH
RemainAfterExit=yes

[Install]
WantedBy=multi-user.target bluetooth.target
EOF
systemctl enable coucou-radio-init.service || true

install -m 0644 "$(dirname "$0")/coucou-device.service" /etc/systemd/system/coucou-device.service
systemctl daemon-reload
systemctl enable coucou-device.service

echo ""
echo "Provisioning complete! Next steps:"
echo "  1. Mount your dedicated /data ext4 partition in /etc/fstab with: defaults,noatime,nodiratime,commit=5"
echo "  2. Install signed coucou-device binary into /data/app/slot_a/ and symlink /data/app/current -> /data/app/slot_a"
echo "  3. Enable read-only OverlayFS on /: sudo raspi-config nonint do_overlayfs 0"
echo "  4. Reboot and follow hardware/WIRING.md bring-up checklist."
