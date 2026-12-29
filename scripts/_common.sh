#!/usr/bin/env bash
# Shared Helvet studio helpers for QA and release scripts. Source this file; do not execute it.

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

# Preserve whether IOS_SCHEME was explicitly configured (including empty string "" for macOS-only apps).
_IOS_SCHEME_SET="${IOS_SCHEME+yes}"

# Load per-repo Helvet configuration
HELVET_CONF="$SCRIPT_DIR/helvet.conf"
if [[ -f "$HELVET_CONF" ]]; then
  # shellcheck disable=SC1090
  source "$HELVET_CONF"
  _IOS_SCHEME_SET="${IOS_SCHEME+yes}"
fi

APP_NAME="${APP_NAME:-$(basename "$REPO_ROOT")}"
APP_SLUG="${APP_SLUG:-$(echo "$APP_NAME" | tr '[:upper:]' '[:lower:]')}"
IOS_DIR="${IOS_DIR:-.}"
IOS_ROOT="$(cd "$REPO_ROOT/$IOS_DIR" && pwd)"
IOS_PROJECT="${IOS_PROJECT:-${APP_NAME}.xcodeproj}"
if [[ "$_IOS_SCHEME_SET" == "yes" ]]; then
  IOS_SCHEME="${IOS_SCHEME}"
else
  IOS_SCHEME="$APP_NAME"
fi
IOS_PRODUCT_NAME="${IOS_PRODUCT_NAME:-$APP_NAME}"
MAC_SCHEME="${MAC_SCHEME:-}"
MAC_PRODUCT_NAME="${MAC_PRODUCT_NAME:-$APP_NAME}"
MAC_IS_CATALYST="${MAC_IS_CATALYST:-0}"
PROJECT_YML="$IOS_ROOT/project.yml"
DERIVED_DATA="${DERIVED_DATA:-$IOS_ROOT/DerivedData}"
TEST_CMD="${TEST_CMD:-}"
PRE_BUILD_CMD="${PRE_BUILD_CMD:-}"
ACCENT_HEX="${ACCENT_HEX:-#161614}"

# macOS direct distribution / Sparkle defaults
RELEASE_REPO="${RELEASE_REPO:-jminguely/helvet}"
RELEASE_TAG_PREFIX="${RELEASE_TAG_PREFIX:-${APP_SLUG}-v}"
APPCAST_TAG="${APPCAST_TAG:-appcasts}"
APPCAST_ASSET="${APPCAST_ASSET:-${APP_SLUG}.xml}"
NOTARY_PROFILE="${NOTARY_PROFILE:-helvet-notary}"
SPARKLE_ACCOUNT="${SPARKLE_ACCOUNT:-ch.helvet.${APP_SLUG}}"
TEAM_XCCONFIG="${TEAM_XCCONFIG:-}"
SPARKLE_BIN="${SPARKLE_BIN:-$DERIVED_DATA/SourcePackages/artifacts/sparkle/Sparkle/bin}"

# Shared studio App Store Connect config (helvet.env takes precedence; per-app fallback if absent)
HELVET_ASC_CONFIG="${HELVET_ASC_CONFIG:-$HOME/.appstoreconnect/helvet.env}"
APP_ASC_CONFIG="$HOME/.appstoreconnect/${APP_SLUG}.env"

info() { echo "▸ $*"; }
ok()   { echo "✓ $*"; }
warn() { echo "! $*" >&2; }
die()  { echo "✗ $*" >&2; exit 1; }

# Loads App Store Connect API Key settings.
# Precedence: explicit ASC_CONFIG_FILE -> ~/.appstoreconnect/helvet.env -> ~/.appstoreconnect/<slug>.env
load_asc_config() {
  local prev_key_id="${ASC_KEY_ID:-}"
  local prev_issuer_id="${ASC_ISSUER_ID:-}"
  local prev_key_path="${ASC_KEY_PATH:-}"

  ASC_CONFIG_FILE="${ASC_CONFIG_FILE:-}"
  if [[ -z "$ASC_CONFIG_FILE" ]]; then
    if [[ -f "$HELVET_ASC_CONFIG" ]]; then
      ASC_CONFIG_FILE="$HELVET_ASC_CONFIG"
    elif [[ -f "$APP_ASC_CONFIG" ]]; then
      ASC_CONFIG_FILE="$APP_ASC_CONFIG"
    else
      ASC_CONFIG_FILE="$HELVET_ASC_CONFIG"
    fi
  fi

  if [[ -f "$ASC_CONFIG_FILE" ]]; then
    # shellcheck disable=SC1090
    source "$ASC_CONFIG_FILE"
  fi

  ASC_KEY_ID="${prev_key_id:-${ASC_KEY_ID:-}}"
  ASC_ISSUER_ID="${prev_issuer_id:-${ASC_ISSUER_ID:-}}"
  ASC_KEY_PATH="${prev_key_path:-${ASC_KEY_PATH:-$HOME/.appstoreconnect/private_keys/AuthKey_${ASC_KEY_ID}.p8}}"
}

# Runs optional per-repo pre-build hook (e.g. ./scripts/setup-deps.sh).
run_pre_build_hook() {
  if [[ -n "$PRE_BUILD_CMD" ]]; then
    info "Running pre-build hook ($PRE_BUILD_CMD)..."
    (cd "$REPO_ROOT" && eval "$PRE_BUILD_CMD")
  fi
}

# Reads a `KEY: "value"` setting from project.yml.
project_setting() {
  [[ -f "$PROJECT_YML" ]] || return 0
  sed -nE "s/^[[:space:]]*$1:[[:space:]]*\"?([^\"]*)\"?[[:space:]]*$/\1/p" "$PROJECT_YML" | head -n1
}

# Reads a key from an Info.plist file (returns empty if missing).
info_plist_setting() {
  local plist_path="$1"
  local key="$2"
  [[ -f "$plist_path" ]] || return 0
  /usr/libexec/PlistBuddy -c "Print :$key" "$plist_path" 2>/dev/null || true
}

# Reads DEVELOPMENT_TEAM from project.yml, falling back to TEAM_XCCONFIG / Config/Local.xcconfig.
read_team_id() {
  local team
  team="$(project_setting DEVELOPMENT_TEAM)"
  if [[ -n "$team" ]]; then
    echo "$team"
    return
  fi
  local xcconfig_path=""
  if [[ -n "$TEAM_XCCONFIG" ]]; then
    xcconfig_path="$REPO_ROOT/$TEAM_XCCONFIG"
  elif [[ -f "$REPO_ROOT/Config/Local.xcconfig" ]]; then
    xcconfig_path="$REPO_ROOT/Config/Local.xcconfig"
  fi
  if [[ -n "$xcconfig_path" && -f "$xcconfig_path" ]]; then
    sed -nE 's/^[[:space:]]*DEVELOPMENT_TEAM[[:space:]]*=[[:space:]]*([^[:space:]]+).*$/\1/p' "$xcconfig_path" | head -n1
  fi
}

# Prints the SHA-1 hash of the first "Developer ID Application" identity (or $DEVELOPER_ID if set).
find_developer_id() {
  if [[ -n "${DEVELOPER_ID:-}" ]]; then echo "$DEVELOPER_ID"; return; fi
  security find-identity -v -p codesigning 2>/dev/null \
    | awk '/Developer ID Application/ {print $2; exit}'
}

# Ensures Sparkle's command line tools (sign_update, generate_keys) are available.
ensure_sparkle_tools() {
  if [[ ! -x "$SPARKLE_BIN/sign_update" ]]; then
    info "Resolving Sparkle package dependencies..."
    run_pre_build_hook
    local scheme="${MAC_SCHEME:-${IOS_SCHEME:-$APP_NAME}}"
    (cd "$IOS_ROOT" && xcodegen generate >/dev/null \
      && xcodebuild -project "$IOS_PROJECT" -scheme "$scheme" \
           -derivedDataPath "$DERIVED_DATA" -resolvePackageDependencies >/dev/null 2>&1) || true
  fi
  [[ -x "$SPARKLE_BIN/sign_update" ]] || die "Sparkle tools not found in $SPARKLE_BIN"
}

# Prints the base64 EdDSA public key stored in Keychain for $SPARKLE_ACCOUNT (empty if missing).
sparkle_public_key() {
  [[ -x "$SPARKLE_BIN/generate_keys" ]] || return 0
  local out
  if out="$("$SPARKLE_BIN/generate_keys" --account "$SPARKLE_ACCOUNT" -p 2>/dev/null)"; then
    printf '%s' "$out" | tr -d '[:space:]'
  fi
}

# Reads SUPublicEDKey from project.yml first, then common macOS Info.plist locations.
read_sparkle_project_pubkey() {
  local key
  key="$(project_setting SUPublicEDKey)"
  if [[ -n "$key" ]]; then
    echo "$key"
    return
  fi
  for candidate in \
    "$IOS_ROOT/App/Resources/Info.plist" \
    "$IOS_ROOT/App/Info.plist" \
    "$IOS_ROOT/Targets/${APP_NAME}App/Info.plist"; do
    key="$(info_plist_setting "$candidate" "SUPublicEDKey")"
    if [[ -n "$key" ]]; then
      echo "$key"
      return
    fi
  done
}

# Bumps a semver string (X.Y or X.Y.Z) by patch, minor, or major.
bump_semver() {
  local current="$1"
  local kind="$2"
  current="${current#v}"
  local major minor patch
  IFS='.' read -r major minor patch <<< "$current"
  major="${major:-0}"
  minor="${minor:-0}"
  patch="${patch:-0}"
  case "$kind" in
    major) echo "$((major + 1)).0.0" ;;
    minor) echo "${major}.$((minor + 1)).0" ;;
    patch) echo "${major}.${minor}.$((patch + 1))" ;;
    *) die "Invalid bump kind: $kind (expected patch, minor, or major)" ;;
  esac
}
