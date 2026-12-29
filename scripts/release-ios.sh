#!/usr/bin/env bash
set -euo pipefail

# Helvet iOS — one-command TestFlight release:
#   test → Visual QA gate → bump version & build → xcodegen → archive (iOS) → upload to TestFlight → commit & push.
#
#   ./scripts/release-ios.sh [options]
#   Options:
#     --bump patch|minor|major|none   bump MARKETING_VERSION (default: patch; 'none' bumps build only)
#     --version X.Y[.Z]               set explicit MARKETING_VERSION
#     --yes                           skip the confirmation prompt
#     --skip-tests                    skip running TEST_CMD
#     --skip-qa                       skip Visual QA pre-release gate
#     --no-publish                    archive into dist/ without uploading or committing/pushing

source "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/_common.sh"

ASSUME_YES=0; RUN_TESTS=1; RUN_QA=1; PUBLISH=1
BUMP_KIND=""; EXPLICIT_VERSION=""

while [[ $# -gt 0 ]]; do
  case "$1" in
    --bump) BUMP_KIND="${2:?--bump requires patch|minor|major|none}"; shift 2 ;;
    --version) EXPLICIT_VERSION="${2:?--version requires a version}"; shift 2 ;;
    --yes) ASSUME_YES=1; shift ;;
    --skip-tests) RUN_TESTS=0; shift ;;
    --skip-qa) RUN_QA=0; shift ;;
    --no-publish) PUBLISH=0; shift ;;
    -h|--help) sed -n '3,14p' "$0"; exit 0 ;;
    *) die "Unknown option: $1" ;;
  esac
done

if [[ -n "$EXPLICIT_VERSION" && -n "$BUMP_KIND" ]]; then
  die "Cannot combine --version and --bump."
fi
if [[ -n "$BUMP_KIND" ]]; then
  case "$BUMP_KIND" in
    patch|minor|major|none) ;;
    *) die "Invalid bump kind: $BUMP_KIND (expected patch, minor, major, or none)" ;;
  esac
fi

cd "$REPO_ROOT"
load_asc_config

# --- 1. Preflight ------------------------------------------------------------------------------
if [[ "$PUBLISH" -eq 1 ]]; then
  "$SCRIPT_DIR/release-ios-check.sh"
  [[ -z "$(git status --porcelain)" ]] || die "Working tree is not clean. Commit or stash changes first."
  [[ "$(git rev-parse --abbrev-ref HEAD)" == "main" ]] || die "Releases must be cut from the main branch."
  git fetch origin main --quiet
  [[ "$(git rev-parse HEAD)" == "$(git rev-parse origin/main)" ]] || die "main is not in sync with origin/main (pull/push first)."
else
  command -v xcodegen >/dev/null || die "xcodegen not found"
  command -v xcodebuild >/dev/null || die "xcodebuild not found"
fi

TEAM_ID="$(read_team_id)"
[[ -n "$TEAM_ID" ]] || die "Could not read DEVELOPMENT_TEAM from $IOS_DIR/project.yml"

# --- 2. Version & Build ------------------------------------------------------------------------
CUR_VERSION="$(project_setting MARKETING_VERSION)"
CUR_BUILD="$(project_setting CURRENT_PROJECT_VERSION)"
[[ -n "$CUR_VERSION" && -n "$CUR_BUILD" ]] || die "Could not read MARKETING_VERSION / CURRENT_PROJECT_VERSION from $IOS_DIR/project.yml"

if [[ -n "$EXPLICIT_VERSION" ]]; then
  VERSION="${EXPLICIT_VERSION#v}"
elif [[ "$BUMP_KIND" == "none" ]]; then
  VERSION="$CUR_VERSION"
elif [[ -n "$BUMP_KIND" ]]; then
  VERSION="$(bump_semver "$CUR_VERSION" "$BUMP_KIND")"
else
  VERSION="$(bump_semver "$CUR_VERSION" patch)"
fi
BUILD=$((CUR_BUILD + 1))

info "Releasing $APP_NAME iOS $CUR_VERSION ($CUR_BUILD) → $VERSION ($BUILD) to TestFlight"
if [[ "$ASSUME_YES" -ne 1 ]]; then
  read -r -p "Proceed with iOS TestFlight build $VERSION ($BUILD)? [y/N] " ANSWER
  [[ "$ANSWER" =~ ^[Yy]$ ]] || die "Aborted."
fi

DIST="$REPO_ROOT/dist/ios-$VERSION-$BUILD"
rm -rf "$DIST"; mkdir -p "$DIST"

# --- 3. Tests & Visual QA Gate -----------------------------------------------------------------
if [[ "$RUN_TESTS" -eq 1 && -n "$TEST_CMD" ]]; then
  info "[1/5] Running tests ($TEST_CMD)..."
  eval "$TEST_CMD"
else
  info "[1/5] Skipping tests"
fi

if [[ "$RUN_QA" -eq 1 && -x "$SCRIPT_DIR/qa.sh" ]]; then
  info "[1.5/5] Running Visual QA gate (pass SKIP_QA=1 to skip)..."
  "$SCRIPT_DIR/qa.sh" --fast
else
  info "[1.5/5] Skipping Visual QA gate"
fi

# --- 4. Bump version/build & regenerate Xcode project ------------------------------------------
info "[2/5] Bumping version ($CUR_VERSION → $VERSION, build $CUR_BUILD → $BUILD) in $IOS_DIR/project.yml..."
PROJECT_YML_BAK="$DIST/.project.yml.bak"
cp "$PROJECT_YML" "$PROJECT_YML_BAK"
restore_project_yml() {
  if [[ -f "$PROJECT_YML_BAK" ]]; then
    cp "$PROJECT_YML_BAK" "$PROJECT_YML"
    rm -f "$PROJECT_YML_BAK"
    (cd "$IOS_ROOT" && xcodegen generate >/dev/null 2>&1) || true
  fi
}
trap restore_project_yml EXIT

sed -i '' -E "s/^([[:space:]]*MARKETING_VERSION:).*/\1 \"$VERSION\"/" "$PROJECT_YML"
sed -i '' -E "s/^([[:space:]]*CURRENT_PROJECT_VERSION:).*/\1 \"$BUILD\"/" "$PROJECT_YML"
run_pre_build_hook
(cd "$IOS_ROOT" && xcodegen generate >/dev/null)

# --- 5. Archive --------------------------------------------------------------------------------
info "[3/5] Archiving $IOS_SCHEME (Release, iOS)..."
ARCHIVE_PATH="$DIST/$IOS_SCHEME.xcarchive"
ARCHIVE_LOG="$DIST/archive.log"

ASC_AUTH_ARGS=()
if [[ -n "$ASC_KEY_ID" && -n "$ASC_ISSUER_ID" && -f "$ASC_KEY_PATH" ]]; then
  ASC_AUTH_ARGS=(
    -allowProvisioningUpdates
    -authenticationKeyPath "$ASC_KEY_PATH"
    -authenticationKeyID "$ASC_KEY_ID"
    -authenticationKeyIssuerID "$ASC_ISSUER_ID"
  )
fi

if ! xcodebuild \
  -project "$IOS_ROOT/$IOS_PROJECT" -scheme "$IOS_SCHEME" -configuration Release \
  -destination "generic/platform=iOS" -derivedDataPath "$DERIVED_DATA" \
  -archivePath "$ARCHIVE_PATH" \
  ${ASC_AUTH_ARGS[@]+"${ASC_AUTH_ARGS[@]}"} \
  archive >"$ARCHIVE_LOG" 2>&1; then
  grep -E "error:|ARCHIVE FAILED" "$ARCHIVE_LOG" | tail -n 30 >&2 || tail -n 30 "$ARCHIVE_LOG" >&2
  die "Archive failed (log: $ARCHIVE_LOG)"
fi
ok "Archived $ARCHIVE_PATH"

# --- 6. Export / Upload to App Store Connect ---------------------------------------------------
EXPORT_PLIST="$DIST/ExportOptions.plist"
EXPORT_DEST="upload"
[[ "$PUBLISH" -ne 1 ]] && EXPORT_DEST="export"

cat >"$EXPORT_PLIST" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>method</key>
	<string>app-store-connect</string>
	<key>destination</key>
	<string>${EXPORT_DEST}</string>
	<key>teamID</key>
	<string>${TEAM_ID}</string>
	<key>signingStyle</key>
	<string>automatic</string>
	<key>stripSwiftSymbols</key>
	<true/>
	<key>uploadSymbols</key>
	<true/>
	<key>manageAppVersionAndBuildNumber</key>
	<false/>
</dict>
</plist>
EOF

if [[ "$PUBLISH" -ne 1 ]]; then
  if [[ ${#ASC_AUTH_ARGS[@]} -gt 0 ]]; then
    info "[4/5] Exporting IPA locally (dry-run, no upload)..."
    EXPORT_LOG="$DIST/export.log"
    if ! xcodebuild -exportArchive \
      -archivePath "$ARCHIVE_PATH" \
      -exportOptionsPlist "$EXPORT_PLIST" \
      -exportPath "$DIST/export" \
      ${ASC_AUTH_ARGS[@]+"${ASC_AUTH_ARGS[@]}"} >"$EXPORT_LOG" 2>&1; then
      grep -E "error:|EXPORT FAILED" "$EXPORT_LOG" | tail -n 30 >&2 || tail -n 30 "$EXPORT_LOG" >&2
      die "Export failed (log: $EXPORT_LOG)"
    fi
    ok "Exported IPA to $DIST/export"
  else
    info "[4/5] Skipping IPA export in dry-run (App Store Connect API key not configured yet)"
  fi
  restore_project_yml
  ok "Dry-run complete (not published). Artifacts in $DIST"
  exit 0
fi

info "[4/5] Uploading to App Store Connect / TestFlight..."
EXPORT_LOG="$DIST/upload.log"
if ! xcodebuild -exportArchive \
  -archivePath "$ARCHIVE_PATH" \
  -exportOptionsPlist "$EXPORT_PLIST" \
  ${ASC_AUTH_ARGS[@]+"${ASC_AUTH_ARGS[@]}"} >"$EXPORT_LOG" 2>&1; then
  grep -E "error:|EXPORT FAILED" "$EXPORT_LOG" | tail -n 30 >&2 || tail -n 30 "$EXPORT_LOG" >&2
  die "Upload failed (log: $EXPORT_LOG)"
fi
ok "Uploaded $APP_NAME iOS $VERSION ($BUILD) to App Store Connect"

# --- 7. Commit & push version/build bump -------------------------------------------------------
rm -f "$PROJECT_YML_BAK"
info "[5/5] Committing and pushing version bump ($VERSION build $BUILD) to main..."
git add "$PROJECT_YML"
git commit -m "chore(ios): TestFlight $VERSION ($BUILD)"
git push origin main

ok "TestFlight build $VERSION ($BUILD) uploaded."
echo "  Check processing & distribute to testers at: https://appstoreconnect.apple.com/apps"
