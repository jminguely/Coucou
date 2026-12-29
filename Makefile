.PHONY: help doctor dev-ios sim branding build-core build-apple build-pi build-image ota-keygen release-pi release-pi-dry manufacture-box test test-e2e qa qa-full sim-seed security-check clean release-ios-check release-ios release-ios-dry

.DEFAULT_GOAL := help
PROFILE ?= prod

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
	export PATH="$$HOME/.cargo/bin:$$PATH" && cargo build --workspace

## Build UniFFI Swift bindings & CoucouFFI.xcframework for macOS and iOS (device + simulator)
build-apple:
	./scripts/build-apple-ffi.sh

## Cross-compile coucou-device and build deployment bundle in dist/pi3b/ for Raspberry Pi 3B
build-pi:
	./scripts/build-pi3b.sh

## Build reproducible 3-partition Raspberry Pi 3B SD image (PROFILE=prod|dev)
build-image:
	./provisioning/build-image.sh $(PROFILE)

## Generate Ed25519 OTA signing key in ~/.config/coucou/ota-signing.key and pin public key
ota-keygen:
	./scripts/ota-keygen.sh

## Cross-compile, sign manifest.json, and verify OTA release locally without publishing (optional VERSION=X.Y.Z or BUMP=patch|minor|major)
release-pi-dry:
	./scripts/release-pi-ota.sh --dry-run $(if $(VERSION),--version $(VERSION)) $(if $(BUMP),--bump $(BUMP))

## Cross-compile, sign manifest.json, and publish Raspberry Pi 3B OTA release (auto-bumps patch if tag exists; optional VERSION=X.Y.Z or BUMP=patch|minor|major)
release-pi:
	./scripts/release-pi-ota.sh $(if $(VERSION),--version $(VERSION)) $(if $(BUMP),--bump $(BUMP))

## Run workshop QA, print A6 underside QR PDF sticker, and optionally lock down a new box
manufacture-box:
	./scripts/manufacture-box.sh

## Generate and open CoucouSimulator macOS app (linked to live Rust coucou-device)
sim: build-apple
	cd simulator/macos && xcodegen generate && open CoucouSimulator.xcodeproj

## Run fast deterministic unit tests (Rust workspace)
test:
	export PATH="$$HOME/.cargo/bin:$$PATH" && cargo test --workspace --lib

## Run multi-node E2E integration tests over real localhost iroh
test-e2e:
	export PATH="$$HOME/.cargo/bin:$$PATH" && cargo test --workspace --test e2e

## Run fast Visual QA & UI tour (iPhone Light + Dark) into dist/qa/latest/
qa:
	./scripts/qa.sh --fast $(if $(OPEN),--open)

## Run full Visual QA matrix (iPhone Light/Dark/XXL + iPad)
qa-full:
	./scripts/qa.sh --full $(if $(OPEN),--open)

## Boot iPhone Simulator with isolated stress-test seed data for manual inspection
sim-seed:
	./scripts/qa.sh --sim-seed

## Run strict clippy, adversarial Red Team security suite, and cargo audit (if installed)
security-check:
	export PATH="$$HOME/.cargo/bin:$$PATH" && cargo clippy --workspace --all-targets -- -D warnings
	export PATH="$$HOME/.cargo/bin:$$PATH" && cargo test --workspace --test security
	@if cargo audit --version >/dev/null 2>&1; then \
		cargo audit; \
	else \
		echo "Note: install cargo-audit ('cargo install cargo-audit') to enable CVE checks."; \
	fi

## Verify App Store Connect API key and prerequisites for iOS TestFlight releases
release-ios-check:
	./scripts/release-ios-check.sh

## Archive iOS locally without uploading to TestFlight (dry-run; optional VERSION=X.Y.Z or BUMP=patch|minor|major|none)
release-ios-dry:
	./scripts/release-ios.sh --no-publish --yes $(if $(VERSION),--version $(VERSION)) $(if $(BUMP),--bump $(BUMP))

## Upload a new iOS build to TestFlight (auto-bumps patch + build; optional VERSION=X.Y.Z or BUMP=patch|minor|major|none)
release-ios:
	./scripts/release-ios.sh $(if $(VERSION),--version $(VERSION)) $(if $(BUMP),--bump $(BUMP))

## Clean local build artifacts
clean:
	cargo clean
	rm -rf dist DerivedData companion/ios/Coucou.xcodeproj simulator/macos/CoucouSimulator.xcodeproj
