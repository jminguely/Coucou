#!/usr/bin/env bash
# Shared Helvet studio helpers for release scripts. Source this file; do not execute it.

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

# Load per-repo Helvet configuration
HELVET_CONF="$SCRIPT_DIR/helvet.conf"
if [[ -f "$HELVET_CONF" ]]; then
  # shellcheck disable=SC1090
  source "$HELVET_CONF"
fi

APP_NAME="${APP_NAME:-$(basename "$REPO_ROOT")}"
APP_SLUG="${APP_SLUG:-$(echo "$APP_NAME" | tr '[:upper:]' '[:lower:]')}"
IOS_DIR="${IOS_DIR:-.}"
IOS_ROOT="$(cd "$REPO_ROOT/$IOS_DIR" && pwd)"
IOS_PROJECT="${IOS_PROJECT:-${APP_NAME}.xcodeproj}"
IOS_SCHEME="${IOS_SCHEME:-$APP_NAME}"
PROJECT_YML="$IOS_ROOT/project.yml"
DERIVED_DATA="${DERIVED_DATA:-$IOS_ROOT/DerivedData}"
TEST_CMD="${TEST_CMD:-}"

# Shared studio App Store Connect config (with per-app fallback)
HELVET_ASC_CONFIG="${HELVET_ASC_CONFIG:-$HOME/.appstoreconnect/helvet.env}"
APP_ASC_CONFIG="$HOME/.appstoreconnect/${APP_SLUG}.env"

info() { echo "▸ $*"; }
ok()   { echo "✓ $*"; }
warn() { echo "! $*" >&2; }
die()  { echo "✗ $*" >&2; exit 1; }

# Loads App Store Connect API Key settings from ~/.appstoreconnect/helvet.env (or per-app fallback).
load_asc_config() {
  local prev_key_id="${ASC_KEY_ID:-}"
  local prev_issuer_id="${ASC_ISSUER_ID:-}"
  local prev_key_path="${ASC_KEY_PATH:-}"

  ASC_CONFIG_FILE="${ASC_CONFIG_FILE:-}"
  if [[ -z "$ASC_CONFIG_FILE" ]]; then
    if [[ -f "$APP_ASC_CONFIG" ]]; then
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

# Reads a `KEY: "value"` setting from project.yml.
project_setting() {
  sed -nE "s/^[[:space:]]*$1:[[:space:]]*\"?([^\"]*)\"?[[:space:]]*$/\1/p" "$PROJECT_YML" | head -n1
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
