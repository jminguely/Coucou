#!/usr/bin/env bash
# Cross-compiles `coucou-device` for Raspberry Pi 3B (64-bit Raspberry Pi OS Lite, aarch64)
# and assembles a ready-to-copy deployment bundle in `dist/pi3b/`.

set -euo pipefail
export PATH="$HOME/.cargo/bin:$PATH"

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
cd "${ROOT_DIR}"

TARGET="aarch64-unknown-linux-gnu"
OUT_DIR="${ROOT_DIR}/dist/pi3b"
SYSROOT="$(rustc --print sysroot)"

if [[ ! -d "${SYSROOT}/lib/rustlib/${TARGET}" ]]; then
    echo "Cible Rust '${TARGET}' non installée sur ce MacBook." >&2
    echo "" >&2
    echo "Option A (recommandée — cross-compile rapide depuis ton MacBook) :" >&2
    echo "  rustup target add ${TARGET}" >&2
    echo "  brew install zig && cargo install cargo-zigbuild" >&2
    echo "  make build-pi" >&2
    echo "" >&2
    echo "Option B (compilation directe sur le Raspberry Pi 3B via SSH) :" >&2
    echo "  Copie le repo sur le Pi et lance : cargo build -p coucou-device --release" >&2
    exit 1
fi

echo "==> Building coucou-device for ${TARGET}"
if command -v cargo-zigbuild >/dev/null 2>&1; then
    # Target glibc 2.36 (Raspberry Pi OS Bookworm/Trixie compatible)
    cargo zigbuild -p coucou-device --bin coucou-device --release --target "${TARGET}.2.36"
else
    cargo build -p coucou-device --bin coucou-device --release --target "${TARGET}"
fi

rm -rf "${OUT_DIR}"
mkdir -p "${OUT_DIR}"
cp "${ROOT_DIR}/target/${TARGET}/release/coucou-device" "${OUT_DIR}/"
cp "${ROOT_DIR}/provisioning/setup-pi3b.sh" "${OUT_DIR}/"
cp "${ROOT_DIR}/provisioning/nftables.conf" "${OUT_DIR}/"
cp "${ROOT_DIR}/provisioning/coucou-device.service" "${OUT_DIR}/"
cp "${ROOT_DIR}/hardware/WIRING.md" "${OUT_DIR}/"

echo ""
echo "Bundle Raspberry Pi 3B prêt dans : ${OUT_DIR}"
echo "Déploiement sur ton Pi (en mode dev SSH) :"
echo "  scp -r ${OUT_DIR} pi@coucou.local:~/coucou-bundle"
echo "  ssh pi@coucou.local 'cd ~/coucou-bundle && sudo COUCOU_DEV_SSH=1 ./setup-pi3b.sh'"
