#!/usr/bin/env bash
# Checks local toolchain readiness for macOS Simulator, real iPhone device, and Raspberry Pi 3B builds.

set -euo pipefail

echo "=== Coucou Toolchain Doctor ==="
echo ""

check_cmd() {
    local name="$1"
    if command -v "$name" >/dev/null 2>&1; then
        printf "  [OK]   %-18s %s\n" "$name" "$(command -v "$name")"
    else
        printf "  [MISS] %-18s not installed\n" "$name"
    fi
}

check_cmd rustc
check_cmd cargo
check_cmd rustup
check_cmd xcodegen
check_cmd xcodebuild
check_cmd cargo-zigbuild
check_cmd cargo-audit

echo ""
echo "=== Installed Rust Targets ==="
SYSROOT="$(rustc --print sysroot)"
for tgt in aarch64-apple-darwin aarch64-apple-ios-sim aarch64-apple-ios aarch64-unknown-linux-gnu; do
    if [[ -d "${SYSROOT}/lib/rustlib/${tgt}" ]]; then
        printf "  [OK]   %s\n" "$tgt"
    else
        printf "  [MISS] %s\n" "$tgt"
    fi
done

echo ""
if ! command -v rustup >/dev/null 2>&1; then
    echo "Pour compiler les slices iPhone réel + binaire Raspberry Pi 3B depuis ton MacBook :"
    echo "  1. Installer rustup (recommandé à la place du rustc Homebrew seul) :"
    echo "     curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh"
    echo "  2. Ajouter les 3 cibles :"
    echo "     rustup target add aarch64-apple-ios-sim aarch64-apple-ios aarch64-unknown-linux-gnu"
    echo "  3. Pour cross-compiler facilement vers Pi 3B Linux depuis macOS :"
    echo "     brew install zig && cargo install cargo-zigbuild"
    echo "  4. Puis lancer : make build-apple && make build-pi"
fi
