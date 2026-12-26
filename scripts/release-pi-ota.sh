#!/usr/bin/env bash
# Signs and publishes a Raspberry Pi 3B OTA release (`coucou-device` + `manifest.json`)
# to GitHub Releases (`github.com/jminguely/Coucou`).
#
# Usage:
#   ./scripts/release-pi-ota.sh [--version X.Y.Z] [--dry-run]

set -euo pipefail

export PATH="$HOME/.cargo/bin:$PATH"
REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
KEY_PATH="${COUCOU_OTA_KEY:-$HOME/.config/coucou/ota-signing.key}"
GH_REPO="${COUCOU_GH_REPO:-jminguely/Coucou}"

DRY_RUN=0
NEW_VERSION=""
while [[ $# -gt 0 ]]; do
    case "$1" in
        --version) NEW_VERSION="${2#v}"; shift 2 ;;
        --dry-run) DRY_RUN=1; shift ;;
        -h|--help) sed -n '2,8p' "$0"; exit 0 ;;
        *) echo "Unknown option: $1" >&2; exit 1 ;;
    esac
done

[[ -f "$KEY_PATH" ]] || {
    echo "OTA signing key not found at $KEY_PATH." >&2
    echo "Run ./scripts/ota-keygen.sh first." >&2
    exit 1
}

if [[ -n "$NEW_VERSION" ]]; then
    echo "==> Bumping workspace version to $NEW_VERSION in Cargo.toml"
    sed -i '' -E "s/^version = \"[^\"]+\"/version = \"${NEW_VERSION}\"/" "$REPO_ROOT/Cargo.toml"
fi

VERSION="$(sed -nE 's/^version = "([^"]+)"/\1/p' "$REPO_ROOT/Cargo.toml" | head -n1)"
TAG="v${VERSION}"
DOWNLOAD_URL="https://github.com/${GH_REPO}/releases/download/${TAG}/coucou-device"

echo "==> 1. Running Rust unit + security tests before releasing $TAG..."
cargo test --manifest-path "$REPO_ROOT/Cargo.toml" --workspace --lib
cargo test --manifest-path "$REPO_ROOT/Cargo.toml" --workspace --test security

echo "==> 2. Cross-compiling coucou-device ($TAG, aarch64-unknown-linux-gnu)..."
bash "$REPO_ROOT/scripts/build-pi3b.sh"

BIN_PATH="$REPO_ROOT/dist/pi3b/coucou-device"
MANIFEST_PATH="$REPO_ROOT/dist/pi3b/manifest.json"
PUBKEY="$(cargo run --quiet --manifest-path "$REPO_ROOT/Cargo.toml" -p coucou-device --bin coucou-ota-tool -- pubkey "$KEY_PATH")"
PINNED_PK="$(sed -nE 's/^pub const PINNED_MAINTAINER_PK_HEX: &str = "([0-9a-fA-F]{64})";/\1/p' "$REPO_ROOT/device/src/ota_updater.rs" | head -n1)"
if [[ -n "$PINNED_PK" && "$PUBKEY" != "$PINNED_PK" ]]; then
    echo "ERROR: Signing key pubkey ($PUBKEY) does NOT match PINNED_MAINTAINER_PK_HEX ($PINNED_PK) in device/src/ota_updater.rs!" >&2
    exit 1
fi

echo "==> 3. Signing manifest.json with Ed25519 key ($KEY_PATH)..."
cargo run --quiet --manifest-path "$REPO_ROOT/Cargo.toml" -p coucou-device --bin coucou-ota-tool -- \
    sign "$KEY_PATH" "$VERSION" "$DOWNLOAD_URL" "$BIN_PATH" "$MANIFEST_PATH"

echo "==> 4. Self-verifying signed manifest (simulating upgrade from 0.0.1)..."
cargo run --quiet --manifest-path "$REPO_ROOT/Cargo.toml" -p coucou-device --bin coucou-ota-tool -- \
    verify "$PUBKEY" "0.0.1" "$MANIFEST_PATH" "$BIN_PATH"

if [[ "$DRY_RUN" -eq 1 ]]; then
    echo ""
    echo "✓ Dry-run complete! Artifacts ready in $REPO_ROOT/dist/pi3b/:"
    echo "    - $BIN_PATH"
    echo "    - $MANIFEST_PATH"
    exit 0
fi

command -v gh >/dev/null || {
    echo "GitHub CLI (gh) not found. Install with 'brew install gh' or upload dist/pi3b/{coucou-device,manifest.json} manually." >&2
    exit 1
}

echo "==> 5. Publishing GitHub Release $TAG on $GH_REPO..."
gh release create "$TAG" "$BIN_PATH" "$MANIFEST_PATH" \
    --repo "$GH_REPO" \
    --title "Coucou Box $TAG" \
    --notes "Signed Raspberry Pi 3B OTA release ($TAG). Verified via Ed25519 + SHA-256 + A/B automatic rollback."

echo "✓ Published $TAG — online Coucou boxes will auto-update cleanly on next Idle window!"
