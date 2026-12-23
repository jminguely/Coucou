#!/usr/bin/env bash
set -uo pipefail

# Helvet iOS — TestFlight release preflight. Verifies everything `make release-ios` needs.
#   ./scripts/release-ios-check.sh

source "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/_common.sh"

FAILED=0
check() { # check <label> <command...>
  local label="$1"; shift
  if "$@" >/dev/null 2>&1; then ok "$label"; else echo "✗ $label"; FAILED=1; fi
}

echo "$APP_NAME iOS (TestFlight) release preflight"
echo

for tool in xcodegen xcodebuild git; do
  check "tool: $tool" command -v "$tool"
done

if [[ -f "$PROJECT_YML" ]]; then
  ok "project.yml found ($IOS_DIR/project.yml)"
else
  echo "✗ project.yml not found at $PROJECT_YML"
  FAILED=1
fi

TEAM_ID="$(project_setting DEVELOPMENT_TEAM)"
if [[ -n "$TEAM_ID" ]]; then
  ok "DEVELOPMENT_TEAM set ($TEAM_ID)"
else
  echo "✗ DEVELOPMENT_TEAM missing in $IOS_DIR/project.yml"
  FAILED=1
fi

VERSION="$(project_setting MARKETING_VERSION)"
BUILD="$(project_setting CURRENT_PROJECT_VERSION)"
if [[ -n "$VERSION" && -n "$BUILD" ]]; then
  ok "Version configured ($VERSION build $BUILD)"
else
  echo "✗ MARKETING_VERSION or CURRENT_PROJECT_VERSION missing in $IOS_DIR/project.yml"
  FAILED=1
fi

load_asc_config

if [[ -n "$ASC_KEY_ID" ]]; then
  ok "ASC_KEY_ID configured ($ASC_KEY_ID via $ASC_CONFIG_FILE)"
else
  echo "✗ ASC_KEY_ID is not set."
  echo "    Create an App Store Connect API Key (App Manager) at:"
  echo "    https://appstoreconnect.apple.com/access/integrations/api"
  echo "    Then save credentials once for all Helvet apps in $HELVET_ASC_CONFIG:"
  echo "      ASC_KEY_ID=<KEY_ID>"
  echo "      ASC_ISSUER_ID=<ISSUER_ID>"
  FAILED=1
fi

if [[ -n "$ASC_ISSUER_ID" ]]; then
  ok "ASC_ISSUER_ID configured"
else
  echo "✗ ASC_ISSUER_ID is not set (add it to $HELVET_ASC_CONFIG)."
  FAILED=1
fi

if [[ -n "$ASC_KEY_ID" && -f "$ASC_KEY_PATH" ]]; then
  ok "App Store Connect API key found ($ASC_KEY_PATH)"
else
  echo "✗ App Store Connect API key (.p8) not found at: $ASC_KEY_PATH"
  echo "    Download AuthKey_<KEY_ID>.p8 into ~/.appstoreconnect/private_keys/ and chmod 600 it."
  FAILED=1
fi

echo
if [[ "$FAILED" -eq 0 ]]; then ok "Ready to release $APP_NAME iOS to TestFlight."; else die "Fix the items above, then re-run."; fi
