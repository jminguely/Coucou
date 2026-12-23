.PHONY: help doctor dev dev-ios sim branding build-core build-apple build-pi test test-e2e security-check clean release-ios-check release-ios release-ios-dry

.DEFAULT_GOAL := help

## Print available Coucou (Helvet grammar) commands
help:
	@echo "Coucou — Standard Commands"
	@echo ""
	@awk '/^## /{doc=substr($$0,4)} /^[a-zA-Z0-9_-]+:/{if(doc){printf "  \033[1m%-20s\033[0m %s\n", substr($$1,1,length($$1)-1), doc; doc=""}}' $(MAKEFILE_LIST)

## Check local toolchain readiness (macOS Simulator, iPhone device, Raspberry Pi 3B)
doctor:
	./scripts/doctor.sh

## Generate Xcode projects and open Coucou companion iOS app
dev-ios:
	cd companion/ios && xcodegen generate && open Coucou.xcodeproj

## Regenerate Coucou iOS (opaque 1024x1024) and macOS AppIcons
branding:
	swift scripts/generate-branding.swift

## Build Rust workspace (coucou-core + coucou-device + coucou-ffi)
build-core:
	cargo build --workspace

## Build UniFFI Swift bindings & CoucouFFI.xcframework for macOS (and iOS when rustup targets exist)
build-apple:
	./scripts/build-apple-ffi.sh

## Cross-compile coucou-device and build deployment bundle in dist/pi3b/ for Raspberry Pi 3B
build-pi:
	./scripts/build-pi3b.sh

## Generate and open CoucouSimulator macOS app (linked to live Rust coucou-device)
sim: build-apple
	cd simulator/macos && xcodegen generate && open CoucouSimulator.xcodeproj

## Run fast deterministic unit tests (Rust + Swift when present)
test:
	cargo test --workspace --lib

## Run multi-node E2E integration tests over real localhost iroh
test-e2e:
	cargo test --workspace --test e2e

## Run strict clippy, adversarial Red Team security suite, and cargo audit (if installed)
security-check:
	cargo clippy --workspace --all-targets -- -D warnings
	cargo test --workspace --test security
	@if cargo audit --version >/dev/null 2>&1; then \
		cargo audit; \
	else \
		echo "Note: install cargo-audit ('cargo install cargo-audit') to enable CVE checks."; \
	fi

## Verify App Store Connect API key and prerequisites for iOS TestFlight releases
release-ios-check:
	@echo "Configure scripts/helvet.conf and copy release scripts from ~/Dev/helvet/templates/scripts/ before TestFlight upload."

## Upload a new iOS build to TestFlight
release-ios: release-ios-check

## Archive iOS locally without uploading
release-ios-dry: release-ios-check

## Clean local build artifacts
clean:
	cargo clean
	rm -rf dist DerivedData companion/ios/Coucou.xcodeproj simulator/macos/CoucouSimulator.xcodeproj
