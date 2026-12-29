#!/usr/bin/env bash
# Signs and publishes a Raspberry Pi 3B OTA release (`coucou-device` + `manifest.json`)
# to GitHub Releases (`github.com/jminguely/Coucou`).
#
# Usage:
#   ./scripts/release-pi-ota.sh [--version X.Y.Z | --bump patch|minor|major] [--dry-run]
#
# When neither --version nor --bump is given, automatically bumps patch if the
# current Cargo.toml version tag already exists on GitHub Releases.

set -euo pipefail

export PATH="$HOME/.cargo/bin:$PATH"
# shellcheck disable=SC1091
source "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/_common.sh"

KEY_PATH="${COUCOU_OTA_KEY:-$HOME/.config/coucou/ota-signing.key}"
GH_REPO="${COUCOU_GH_REPO:-jminguely/Coucou}"

DRY_RUN=0
NEW_VERSION=""
BUMP_KIND=""
while [[ $# -gt 0 ]]; do
    case "$1" in
        --version) NEW_VERSION="${2:?--version requires a version}"; NEW_VERSION="${NEW_VERSION#v}"; shift 2 ;;
        --bump) BUMP_KIND="${2:?--bump requires patch|minor|major}"; shift 2 ;;
        --dry-run) DRY_RUN=1; shift ;;
        -h|--help) sed -n '2,9p' "$0"; exit 0 ;;
        *) die "Unknown option: $1" ;;
    esac
done

if [[ -n "$NEW_VERSION" && -n "$BUMP_KIND" ]]; then
    die "Cannot combine --version and --bump."
fi

[[ -f "$KEY_PATH" ]] || {
    echo "OTA signing key not found at $KEY_PATH." >&2
    echo "Run ./scripts/ota-keygen.sh first." >&2
    exit 1
}

CARGO_TOML="$REPO_ROOT/Cargo.toml"
CUR_VERSION="$(sed -nE 's/^version = "([^"]+)"/\1/p' "$CARGO_TOML" | head -n1)"
[[ -n "$CUR_VERSION" ]] || die "Could not read version from $CARGO_TOML"

if [[ -n "$NEW_VERSION" ]]; then
    VERSION="$NEW_VERSION"
elif [[ -n "$BUMP_KIND" ]]; then
    VERSION="$(bump_semver "$CUR_VERSION" "$BUMP_KIND")"
else
    VERSION="$CUR_VERSION"
    if [[ "$DRY_RUN" -eq 0 ]] && command -v gh >/dev/null; then
        while gh release view "v${VERSION}" --repo "$GH_REPO" >/dev/null 2>&1; do
            NEXT_VERSION="$(bump_semver "$VERSION" patch)"
            echo "==> Release v${VERSION} already exists on $GH_REPO — auto-bumping to v${NEXT_VERSION}"
            VERSION="$NEXT_VERSION"
        done
    fi
fi

TAG="v${VERSION}"

# Fail fast before running tests / cross-compiling if an explicit tag already exists.
if [[ "$DRY_RUN" -eq 0 ]] && command -v gh >/dev/null; then
    if gh release view "$TAG" --repo "$GH_REPO" >/dev/null 2>&1; then
        die "Release $TAG already exists on $GH_REPO. Pick a newer version with VERSION=X.Y.Z or BUMP=patch|minor|major."
    fi
fi

CARGO_TOML_BAK=""
restore_cargo_toml() {
    if [[ -n "$CARGO_TOML_BAK" && -f "$CARGO_TOML_BAK" ]]; then
        cp "$CARGO_TOML_BAK" "$CARGO_TOML"
        rm -f "$CARGO_TOML_BAK"
    fi
}
trap restore_cargo_toml EXIT

if [[ "$VERSION" != "$CUR_VERSION" ]]; then
    CARGO_TOML_BAK="$(mktemp)"
    cp "$CARGO_TOML" "$CARGO_TOML_BAK"
    echo "==> Bumping workspace version $CUR_VERSION -> $VERSION in Cargo.toml"
    sed -i '' -E "s/^version = \"[^\"]+\"/version = \"${VERSION}\"/" "$CARGO_TOML"
fi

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
    restore_cargo_toml
    echo ""
    echo "✓ Dry-run complete for $TAG! Artifacts ready in $REPO_ROOT/dist/pi3b/:"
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

# Keep the bumped version in Cargo.toml once the GitHub release succeeds.
if [[ -n "$CARGO_TOML_BAK" && -f "$CARGO_TOML_BAK" ]]; then
    rm -f "$CARGO_TOML_BAK"
    CARGO_TOML_BAK=""
fi

echo "✓ Published $TAG — online Coucou boxes will auto-update cleanly on next Idle window!"
