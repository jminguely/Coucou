#!/usr/bin/env bash
# Builds a reproducible, power-cut-safe Raspberry Pi 3B `.img.xz` SD card image for Coucou.
#
# Partition layout:
#   p1: bootfs      (FAT32, 512 MiB) — Pi firmware + config.txt (I2S, I2C, SPI, core_freq=250)
#   p2: rootfs      (ext4, read-only OverlayFS on prod) — hardened OS, zero user data
#   p3: coucou-data (ext4, /data, auto-expands to fill 32 GB SD on 1st boot) — SQLite WAL, encrypted blobs, A/B OTA slots
#
# Security guarantee: ZERO keys, ZERO setup_qr.secret, ZERO Wi-Fi credentials are ever baked into the image.
#
# Usage:
#   ./provisioning/build-image.sh [prod|dev]

set -euo pipefail

PROFILE="${1:-prod}"
if [[ "$PROFILE" != "prod" && "$PROFILE" != "dev" ]]; then
    echo "Usage: $0 [prod|dev]" >&2
    exit 1
fi

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
VERSION="$(sed -nE 's/^version = "([^"]+)"/\1/p' "$REPO_ROOT/Cargo.toml" | head -n1)"
BASE_URL="${COUCOU_RPI_OS_URL:-https://downloads.raspberrypi.com/raspios_lite_arm64/images/raspios_lite_arm64-2025-12-04/2025-12-04-raspios-trixie-arm64-lite.img.xz}"
CACHE_DIR="$REPO_ROOT/dist/cache"
OUT_DIR="$REPO_ROOT/dist/images"
OUT_IMG="$OUT_DIR/coucou-pi3b-${PROFILE}-v${VERSION}.img.xz"

command -v docker >/dev/null || {
    echo "Docker is required to build the 3-partition Linux SD image on macOS." >&2
    exit 1
}

if [[ ! -f "$REPO_ROOT/dist/pi3b/coucou-device" ]]; then
    echo "==> Building coucou-device ARM64 binary first..."
    bash "$REPO_ROOT/scripts/build-pi3b.sh"
fi

mkdir -p "$CACHE_DIR" "$OUT_DIR"
BASE_XZ="$CACHE_DIR/$(basename "$BASE_URL")"
if [[ ! -f "$BASE_XZ" ]]; then
    echo "==> Downloading official Raspberry Pi OS Lite 64-bit base image..."
    curl -fL --progress-bar "$BASE_URL" -o "${BASE_XZ}.tmp"
    mv "${BASE_XZ}.tmp" "$BASE_XZ"
fi

echo "==> Building Docker image builder container (linux/arm64)..."
docker build --platform linux/arm64 -f "$REPO_ROOT/provisioning/Dockerfile.image" -t coucou-image-builder "$REPO_ROOT/provisioning"

echo "==> Assembling 3-partition Coucou image (PROFILE=${PROFILE}, v${VERSION})..."
docker run --rm --privileged --platform linux/arm64 \
    -v "$REPO_ROOT:/work" \
    -e "PROFILE=$PROFILE" \
    -e "BASE_XZ=/work/dist/cache/$(basename "$BASE_XZ")" \
    -e "OUT_IMG=/work/dist/images/$(basename "$OUT_IMG")" \
    coucou-image-builder \
    bash /work/provisioning/build-image-inner.sh
