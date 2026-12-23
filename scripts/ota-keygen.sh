#!/usr/bin/env bash
# Generates the maintainer Ed25519 OTA signing key in ~/.config/coucou/ota-signing.key (chmod 600)
# and pins its public key into device/src/ota_updater.rs.
#
# IMPORTANT: Back up ~/.config/coucou/ota-signing.key in your password manager!
# Never commit the private key to git.

set -euo pipefail

export PATH="$HOME/.cargo/bin:$PATH"
REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
KEY_PATH="${COUCOU_OTA_KEY:-$HOME/.config/coucou/ota-signing.key}"
OTA_RS="$REPO_ROOT/device/src/ota_updater.rs"

PUBKEY="$(cargo run --quiet --manifest-path "$REPO_ROOT/Cargo.toml" -p coucou-device --bin coucou-ota-tool -- keygen "$KEY_PATH")"
if [[ ${#PUBKEY} -ne 64 ]]; then
    echo "Failed to generate/read 32-byte Ed25519 public key" >&2
    exit 1
fi

sed -i '' -E "s/\"[0-9a-fA-F]{64}\";/\"${PUBKEY}\";/" "$OTA_RS"

echo "✓ Maintainer OTA private key : $KEY_PATH (chmod 600, keep offline backup!)"
echo "✓ Pinned Ed25519 public key  : $PUBKEY"
echo "✓ Updated                    : device/src/ota_updater.rs"
