#!/usr/bin/env bash
# Runs inside the privileged linux/arm64 Docker image builder container.
# Assembles a 3-partition Raspberry Pi 3B image:
#   p1: bootfs      (FAT32)
#   p2: rootfs      (ext4 -> read-only OverlayFS on prod)
#   p3: coucou-data (ext4 -> /data, expands to fill full SD card on 1st boot)

set -euo pipefail

WORK_IMG="/tmp/coucou-build.img"
MNT="/tmp/mnt"
LOOP1=""
LOOP2=""
LOOP3=""

cleanup() {
    set +e
    umount -lf "$MNT/dev/pts" "$MNT/dev" "$MNT/proc" "$MNT/sys" "$MNT/data" "$MNT/boot/firmware" "$MNT" 2>/dev/null
    for l in "$LOOP3" "$LOOP2" "$LOOP1"; do
        [[ -n "$l" ]] && losetup -d "$l" 2>/dev/null
    done
    rm -f "$WORK_IMG"
}
trap cleanup EXIT

echo "  -> Decompressing base image..."
xz -dc "$BASE_XZ" > "$WORK_IMG"

echo "  -> Expanding rootfs (p2) by +512 MiB for apt packages & initramfs headroom..."
truncate -s +512M "$WORK_IMG"
parted -s "$WORK_IMG" resizepart 2 100%

get_part_geom() {
    local idx="$1"
    sfdisk -d "$WORK_IMG" | awk -v pat="coucou-build.img${idx}[[:space:]]*:" '
        $0 ~ pat {
            st = ""; sz = ""
            if (match($0, /start=[[:space:]]*([0-9]+)/, a)) st = a[1]
            if (match($0, /size=[[:space:]]*([0-9]+)/, b))  sz = b[1]
            print st, sz
        }'
}

read -r P2_ST P2_SZ < <(get_part_geom 2)
LOOP2="$(losetup --find --show -o $((P2_ST * 512)) --sizelimit $((P2_SZ * 512)) "$WORK_IMG")"
e2fsck -f -p "$LOOP2" || true
resize2fs -f "$LOOP2"
losetup -d "$LOOP2"
LOOP2=""

echo "  -> Appending 512 MiB for dedicated /data (p3) ext4 partition..."
truncate -s +512M "$WORK_IMG"
START_SECTOR="$(sfdisk -F "$WORK_IMG" | awk 'END { print $1 }')"
echo "${START_SECTOR},,83" | sfdisk --append "$WORK_IMG"

read -r P1_ST P1_SZ < <(get_part_geom 1)
read -r P2_ST P2_SZ < <(get_part_geom 2)
read -r P3_ST P3_SZ < <(get_part_geom 3)

echo "  -> Partition geometry (512 B sectors): p1=${P1_ST}+${P1_SZ}, p2=${P2_ST}+${P2_SZ}, p3=${P3_ST}+${P3_SZ}"
if [[ -z "$P1_ST" || -z "$P2_ST" || -z "$P3_ST" || "$P3_SZ" -lt 100000 ]]; then
    echo "ERROR: failed to parse partition geometry from sfdisk!" >&2
    sfdisk -d "$WORK_IMG" >&2
    exit 1
fi

LOOP1="$(losetup --find --show -o $((P1_ST * 512)) --sizelimit $((P1_SZ * 512)) "$WORK_IMG")"
LOOP2="$(losetup --find --show -o $((P2_ST * 512)) --sizelimit $((P2_SZ * 512)) "$WORK_IMG")"
LOOP3="$(losetup --find --show -o $((P3_ST * 512)) --sizelimit $((P3_SZ * 512)) "$WORK_IMG")"

echo "  -> Formatting dedicated /data partition ($LOOP3, 512 MiB)..."
mkfs.ext4 -F -q -L coucou-data "$LOOP3"

mkdir -p "$MNT"
mount "$LOOP2" "$MNT"
mkdir -p "$MNT/boot/firmware" "$MNT/data" "$MNT/dev" "$MNT/proc" "$MNT/sys"
mount "$LOOP1" "$MNT/boot/firmware"
mount "$LOOP3" "$MNT/data"

# Bind system dirs & temporary DNS for chroot apt-get
mount --bind /dev "$MNT/dev"
mount --bind /dev/pts "$MNT/dev/pts"
mount -t proc proc "$MNT/proc"
mount -t sysfs sysfs "$MNT/sys"

RESOLV_WAS_LINK=0
if [[ -L "$MNT/etc/resolv.conf" ]]; then
    RESOLV_WAS_LINK=1
    RESOLV_LINK_TARGET="$(readlink "$MNT/etc/resolv.conf")"
    rm -f "$MNT/etc/resolv.conf"
elif [[ -f "$MNT/etc/resolv.conf" ]]; then
    mv "$MNT/etc/resolv.conf" "$MNT/etc/resolv.conf.coucou-bak"
fi
cp /etc/resolv.conf "$MNT/etc/resolv.conf"

echo "  -> Provisioning Coucou hardware config, security policies & packages inside chroot..."
cp -r /work/provisioning "$MNT/tmp/provisioning"
cp /work/dist/pi3b/coucou-device "$MNT/tmp/coucou-device"

DEV_SSH_FLAG=0
[[ "$PROFILE" == "dev" ]] && DEV_SSH_FLAG=1

chroot "$MNT" /usr/bin/env DEBIAN_FRONTEND=noninteractive COUCOU_DEV_SSH="$DEV_SSH_FLAG" PROFILE="$PROFILE" bash -ceu '
bash /tmp/provisioning/setup-pi3b.sh

install -m 0755 -o coucou -g coucou /tmp/coucou-device /data/app/slot_a/coucou-device
ln -sfn slot_a /data/app/current

# Mount dedicated /data partition with power-cut-friendly options & persist NetworkManager Wi-Fi profiles on /data
mkdir -p /data/wifi/system-connections
chown root:root /data/wifi/system-connections
chmod 0700 /data/wifi/system-connections
if ! grep -q "LABEL=coucou-data" /etc/fstab; then
    echo "LABEL=coucou-data /data ext4 defaults,noatime,nodiratime,commit=5,nofail 0 2" >> /etc/fstab
fi
if ! grep -q "/etc/NetworkManager/system-connections" /etc/fstab; then
    echo "/data/wifi/system-connections /etc/NetworkManager/system-connections none bind,nofail,x-systemd.requires-mounts-for=/data 0 0" >> /etc/fstab
fi

# First-boot oneshot: expand p3 (/data) to fill entire SD card, then enable read-only OverlayFS on prod!
cat >/usr/local/sbin/coucou-firstboot.sh <<"FIRSTBOOT"
#!/usr/bin/env bash
set -euo pipefail
STAMP="/data/.coucou-firstboot-done"
[[ -f "$STAMP" ]] && exit 0

DATA_DEV="$(findmnt -n -o SOURCE /data || true)"
if [[ "$DATA_DEV" == /dev/mmcblk0p3 ]]; then
    parted -s /dev/mmcblk0 resizepart 3 100%
    partprobe /dev/mmcblk0 || true
    resize2fs /dev/mmcblk0p3
fi
touch "$STAMP"
sync

if [[ -f /etc/coucou-enable-overlayfs ]]; then
    if raspi-config nonint do_overlayfs 0; then
        rm -f /etc/coucou-enable-overlayfs
        sync
        reboot
    fi
fi
FIRSTBOOT
chmod 0755 /usr/local/sbin/coucou-firstboot.sh

cat >/etc/systemd/system/coucou-firstboot.service <<"UNIT"
[Unit]
Description=Coucou First-Boot /data Expansion & OverlayFS Lock
Before=coucou-device.service
After=local-fs.target

[Service]
Type=oneshot
ExecStart=/usr/local/sbin/coucou-firstboot.sh
RemainAfterExit=yes

[Install]
WantedBy=multi-user.target
UNIT
systemctl enable coucou-firstboot.service

if [[ "$PROFILE" == "prod" ]]; then
    systemctl disable userconfig.service || true
    touch /etc/coucou-enable-overlayfs
fi

# Strictly verify ZERO secrets or user data are baked into the image & trim apt caches
apt-get clean
rm -rf /var/lib/apt/lists/* /data/db/* /data/blobs/inbox/* /data/blobs/outbox/* /data/blobs/labels/* /data/identity/* /tmp/provisioning /tmp/coucou-device
chown -R coucou:coucou /data
chown root:root /data/wifi/system-connections
chmod 0700 /data/identity /data/wifi/system-connections
'

# Strip RPi OS default rootfs resize/firstboot hooks (we expand p3 /data instead) & set Wi-Fi regdom
if [[ -f "$MNT/boot/firmware/cmdline.txt" ]]; then
    sed -i -E 's/[[:space:]]+resize([[:space:]]|$)/\1/g; s/[[:space:]]+init=\/usr\/lib\/raspberrypi-sys-mods\/firstboot([[:space:]]|$)/\1/g' "$MNT/boot/firmware/cmdline.txt"
    if ! grep -q "cfg80211.ieee80211_regdom=" "$MNT/boot/firmware/cmdline.txt"; then
        sed -i 's/$/ cfg80211.ieee80211_regdom=CH/' "$MNT/boot/firmware/cmdline.txt"
    fi
fi

# Restore original resolv.conf
rm -f "$MNT/etc/resolv.conf"
if [[ "$RESOLV_WAS_LINK" -eq 1 ]]; then
    ln -s "$RESOLV_LINK_TARGET" "$MNT/etc/resolv.conf"
elif [[ -f "$MNT/etc/resolv.conf.coucou-bak" ]]; then
    mv "$MNT/etc/resolv.conf.coucou-bak" "$MNT/etc/resolv.conf"
fi

echo "  -> Syncing and compressing final image to $OUT_IMG..."
sync
umount -lf "$MNT/dev/pts" "$MNT/dev" "$MNT/proc" "$MNT/sys" "$MNT/data" "$MNT/boot/firmware" "$MNT"
losetup -d "$LOOP3" "$LOOP2" "$LOOP1"
LOOP1=""; LOOP2=""; LOOP3=""

xz -T0 -6 -c "$WORK_IMG" > "$OUT_IMG"
echo "✓ Built $OUT_IMG ($(du -h "$OUT_IMG" | awk '{print $1}'))"
