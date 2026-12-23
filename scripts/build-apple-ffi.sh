#!/usr/bin/env bash
# Builds Rust `coucou-ffi` UniFFI Swift bindings and `CoucouFFI.xcframework`
# for macOS (`CoucouSimulator.app`) and, when iOS Rust targets are installed,
# for iOS Simulator & iOS Device (`CoucouIOS`).

set -euo pipefail
export PATH="$HOME/.cargo/bin:$PATH"

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
cd "${ROOT_DIR}"

OUT_DIR="${ROOT_DIR}/target/apple-ffi"
BINDINGS_DIR="${OUT_DIR}/bindings"
HEADERS_DIR="${OUT_DIR}/headers"
XCFRAMEWORK_PATH="${OUT_DIR}/CoucouFFI.xcframework"

rm -rf "${OUT_DIR}"
mkdir -p "${BINDINGS_DIR}" "${HEADERS_DIR}"

echo "==> 1. Building coucou-ffi for macOS (aarch64-apple-darwin)"
MACOSX_DEPLOYMENT_TARGET=14.0 cargo build -p coucou-ffi --lib --release

MACOS_LIB="${ROOT_DIR}/target/release/libcoucou_ffi.a"
MACOS_DYLIB="${ROOT_DIR}/target/release/libcoucou_ffi.dylib"

echo "==> 2. Generating Swift UniFFI bindings"
cargo run -p coucou-ffi --bin uniffi-bindgen -- generate \
    --library "${MACOS_DYLIB}" \
    --language swift \
    --out-dir "${BINDINGS_DIR}"

cp "${BINDINGS_DIR}/coucou_ffiFFI.h" "${HEADERS_DIR}/"
cp "${BINDINGS_DIR}/coucou_ffiFFI.modulemap" "${HEADERS_DIR}/module.modulemap"

XC_ARGS=(-library "${MACOS_LIB}" -headers "${HEADERS_DIR}")

# Detect whether iOS Rust stdlib targets are installed (via rustup)
SYSROOT="$(rustc --print sysroot)"
HAS_IOS_SIM=0
HAS_IOS_DEV=0

if [[ -d "${SYSROOT}/lib/rustlib/aarch64-apple-ios-sim" ]]; then
    echo "==> 3a. Building coucou-ffi for iOS Simulator (aarch64-apple-ios-sim)"
    IPHONEOS_DEPLOYMENT_TARGET=17.0 cargo build -p coucou-ffi --lib --release --target aarch64-apple-ios-sim
    XC_ARGS+=(-library "${ROOT_DIR}/target/aarch64-apple-ios-sim/release/libcoucou_ffi.a" -headers "${HEADERS_DIR}")
    HAS_IOS_SIM=1
fi

if [[ -d "${SYSROOT}/lib/rustlib/aarch64-apple-ios" ]]; then
    echo "==> 3b. Building coucou-ffi for iOS Device (aarch64-apple-ios)"
    IPHONEOS_DEPLOYMENT_TARGET=17.0 cargo build -p coucou-ffi --lib --release --target aarch64-apple-ios
    XC_ARGS+=(-library "${ROOT_DIR}/target/aarch64-apple-ios/release/libcoucou_ffi.a" -headers "${HEADERS_DIR}")
    HAS_IOS_DEV=1
fi

echo "==> 4. Creating CoucouFFI.xcframework"
xcodebuild -create-xcframework "${XC_ARGS[@]}" -output "${XCFRAMEWORK_PATH}"

echo "==> 5. Installing bindings & XCFramework into simulator/macos"
mkdir -p "${ROOT_DIR}/simulator/macos/Frameworks" "${ROOT_DIR}/simulator/macos/Sources/Generated"
rm -rf "${ROOT_DIR}/simulator/macos/Frameworks/CoucouFFI.xcframework"
cp -R "${XCFRAMEWORK_PATH}" "${ROOT_DIR}/simulator/macos/Frameworks/"
cp "${BINDINGS_DIR}/coucou_ffi.swift" "${ROOT_DIR}/simulator/macos/Sources/Generated/"

if [[ "${HAS_IOS_SIM}" -eq 1 || "${HAS_IOS_DEV}" -eq 1 ]]; then
    echo "==> 6. Installing bindings & XCFramework into companion/ios"
    mkdir -p "${ROOT_DIR}/companion/ios/Frameworks" "${ROOT_DIR}/companion/ios/Sources/Generated"
    rm -rf "${ROOT_DIR}/companion/ios/Frameworks/CoucouFFI.xcframework"
    cp -R "${XCFRAMEWORK_PATH}" "${ROOT_DIR}/companion/ios/Frameworks/"
    cp "${BINDINGS_DIR}/coucou_ffi.swift" "${ROOT_DIR}/companion/ios/Sources/Generated/"
else
    echo ""
    echo "Note: macOS CoucouFFI.xcframework is ready for CoucouSimulator.app!"
    echo "To also compile the native iOS slices for CoucouIOS, install rustup and run:"
    echo "  rustup target add aarch64-apple-ios-sim aarch64-apple-ios"
    echo "  make build-apple"
fi

echo "==> Done: ${XCFRAMEWORK_PATH}"
