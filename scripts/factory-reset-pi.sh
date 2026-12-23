#!/usr/bin/env bash
# Deploy latest Pi 3B binary, ensure BlueZ/Wi-Fi/I2C policies, wipe /data to factory state,
# restart coucou-device.service, and open the factory underside QR code PNG on macOS.
#
# Usage: ./scripts/factory-reset-pi.sh [coucou@coucou-proto-1.local]

set -euo pipefail

TARGET="${1:-coucou@coucou-proto-1.local}"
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
install -m 0755 -o coucou -g coucou /home/coucou/coucou-device.new /data/app/slot_a/coucou-device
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
    <allow send_interface="org.bluez.GattManager1"/>
    <allow send_interface="org.bluez.LEAdvertisingManager1"/>
    <allow send_interface="org.bluez.Adapter1"/>
    <allow send_interface="org.freedesktop.DBus.Properties"/>
    <allow send_interface="org.freedesktop.DBus.ObjectManager"/>
  </policy>
</busconfig>
DBUS_EOF

mkdir -p /etc/polkit-1/rules.d
cat >/etc/polkit-1/rules.d/50-coucou-wifi.rules <<'POLKIT_EOF'
polkit.addRule(function(action, subject) {
    if (subject.user === "coucou" && action.id.indexOf("org.freedesktop.NetworkManager.") === 0) {
        return polkit.Result.YES;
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
bluetoothctl list || true
rfkill list || true

rm -rf /data/db/* /data/blobs/inbox/* /data/blobs/outbox/* /data/blobs/labels/* /data/identity/*
chown -R coucou:coucou /data
chmod 0700 /data/identity

sudo -u coucou /data/app/current/coucou-device --print-setup-qr --data-dir /data | tee /tmp/coucou-setup-qr.txt
sync
systemctl restart coucou-device
sleep 3
journalctl -u coucou-device -n 15 --no-pager || true
REMOTE_EOF

echo "==> 1. Uploading coucou-device & factory reset helper to ${TARGET}..."
scp "${BIN}" "${TARGET}:~/coucou-device.new"
scp "${REMOTE_SCRIPT}" "${TARGET}:/tmp/coucou-reset.sh"

echo "==> 2. Running factory reset on Raspberry Pi 3B (enter Pi sudo password if prompted)..."
ssh -t "${TARGET}" 'chmod +x /tmp/coucou-reset.sh && sudo /tmp/coucou-reset.sh && rm -f /tmp/coucou-reset.sh'

echo "==> 3. Fetching factory QR URI & opening scannable QR image on macOS..."
QR_URI="$(ssh "${TARGET}" "grep '^QR URI' /tmp/coucou-setup-qr.txt | sed 's/^QR URI   : //'")"
if [[ -n "${QR_URI}" ]]; then
    echo "QR URI: ${QR_URI}"
    swift -e 'import CoreImage
import AppKit
let s = CommandLine.arguments[1]
let f = CIFilter(name: "CIQRCodeGenerator")!
f.setValue(s.data(using: .utf8), forKey: "inputMessage")
f.setValue("M", forKey: "inputCorrectionLevel")
let img = f.outputImage!.transformed(by: .init(scaleX: 10, y: 10))
let rep = NSBitmapImageRep(ciImage: img)
try! rep.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: "/tmp/coucou-qr.png"))' "${QR_URI}"
    open /tmp/coucou-qr.png
    echo "Done! Scan the opened QR code with your iPhone Coucou app (ring should be BLE Blue)."
else
    echo "Warning: could not extract QR URI from /tmp/coucou-setup-qr.txt" >&2
fi
