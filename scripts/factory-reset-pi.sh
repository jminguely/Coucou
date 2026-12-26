#!/usr/bin/env bash
# Deploy latest Pi 3B binary, ensure BlueZ/Wi-Fi/I2C policies, wipe /data to factory state,
# and restart coucou-device.service (zero-QR out-of-the-box mode).
#
# Usage: ./scripts/factory-reset-pi.sh [pi@coucou-proto-1.local]

set -euo pipefail

TARGET="${1:-pi@coucou-proto-1.local}"
REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
BIN="${REPO_ROOT}/dist/pi3b/coucou-device"

if [[ ! -f "${BIN}" ]]; then
    echo "Binary missing at ${BIN}. Run: make build-pi" >&2
    exit 1
fi

REMOTE_SCRIPT="$(mktemp)"
trap 'rm -f "${REMOTE_SCRIPT}"' EXIT

cat >"${REMOTE_SCRIPT}" <<'REMOTE_EOF'
#!/usr/bin/env bash
set -euo pipefail

systemctl stop coucou-device || true
install -m 0755 -o coucou -g coucou /tmp/coucou-device.new /data/app/slot_a/coucou-device
rm -f /tmp/coucou-device.new /data/app/ota_state.json
ln -sfn slot_a /data/app/current

raspi-config nonint do_i2c 0 || true
modprobe i2c-dev || true
echo "i2c-dev" >/etc/modules-load.d/coucou-i2c.conf

cat >/etc/dbus-1/system.d/coucou-ble.conf <<'DBUS_EOF'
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
DBUS_EOF

mkdir -p /etc/polkit-1/rules.d
cat >/etc/polkit-1/rules.d/50-coucou-wifi.rules <<'POLKIT_EOF'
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
POLKIT_EOF

chmod 0644 /etc/polkit-1/rules.d/50-coucou-wifi.rules
systemctl restart polkit 2>/dev/null || true

mkdir -p /etc/NetworkManager/conf.d
printf '[connection]\nwifi.powersave = 2\n' >/etc/NetworkManager/conf.d/coucou-wifi-powersave.conf
iw dev wlan0 set power_save off || true
rfkill unblock bluetooth || true

systemctl reload dbus || true
systemctl enable --now hciuart 2>/dev/null || true
systemctl restart bluetooth || true
sleep 2

rm -rf /data/db/* /data/blobs/inbox/* /data/blobs/outbox/* /data/blobs/labels/* /data/identity/* /data/timezone
chown -R coucou:coucou /data
chmod 0700 /data/identity

sudo -u coucou /data/app/current/coucou-device --print-id --data-dir /data
sync
systemctl restart coucou-device
sleep 2
journalctl -u coucou-device -n 15 --no-pager || true
REMOTE_EOF

echo "==> 1. Uploading coucou-device & factory reset helper to ${TARGET}..."
scp "${BIN}" "${TARGET}:/tmp/coucou-device.new"
scp "${REMOTE_SCRIPT}" "${TARGET}:/tmp/coucou-reset.sh"

echo "==> 2. Running factory reset on Raspberry Pi 3B (enter Pi sudo password if prompted)..."
ssh -t "${TARGET}" 'chmod +x /tmp/coucou-reset.sh && sudo /tmp/coucou-reset.sh && rm -f /tmp/coucou-reset.sh'

echo "Done! Hold Red + Green 5 seconds on the box, then pair from the Coucou iPhone app (zero QR!)."
