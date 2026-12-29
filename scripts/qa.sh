#!/usr/bin/env bash
set -euo pipefail

# Helvet Unified Visual QA & Simulator/Preview Seeding Harness
#
# Supports all 4 Apple target shapes via scripts/helvet.conf:
#   1. Universal iOS + native macOS (IOS_SCHEME + MAC_SCHEME)
#   2. iOS-only (IOS_SCHEME, empty MAC_SCHEME)
#   3. iOS + Mac Catalyst (IOS_SCHEME + MAC_SCHEME + MAC_IS_CATALYST=1)
#   4. macOS-only (IOS_SCHEME="", MAC_SCHEME)
#
# Modes:
#   ./scripts/qa.sh              Fast inner-loop QA (iPhone Light+Dark, or macOS Light+Dark for macOS-only)
#   ./scripts/qa.sh --fast       Same as default
#   ./scripts/qa.sh --full       Full matrix (iPhone Light/Dark/XXL + iPad + macOS, or macOS Light/Dark/XXL)
#   ./scripts/qa.sh --sim-seed   Boot iOS Simulator (or launch macOS app) interactively with --helvet-qa-seed
#   ./scripts/qa.sh --open       Also open dist/qa/latest/index.html in the default browser after completion

source "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/_common.sh"

MODE="fast"
OPEN_REPORT=0
while [[ $# -gt 0 ]]; do
  case "$1" in
    --fast) MODE="fast"; shift ;;
    --full) MODE="full"; shift ;;
    --sim-seed) MODE="sim-seed"; shift ;;
    --open) OPEN_REPORT=1; shift ;;
    -h|--help) sed -n '3,16p' "$0"; exit 0 ;;
    *) die "Unknown option: $1" ;;
  esac
done

cd "$REPO_ROOT"

command -v xcodegen >/dev/null || die "xcodegen not found"
command -v xcodebuild >/dev/null || die "xcodebuild not found"
command -v python3 >/dev/null || die "python3 not found"

IS_MAC_ONLY=0
if [[ -z "$IOS_SCHEME" ]]; then
  IS_MAC_ONLY=1
  [[ -n "$MAC_SCHEME" ]] || die "Neither IOS_SCHEME nor MAC_SCHEME is set in scripts/helvet.conf"
else
  command -v xcrun >/dev/null || die "xcrun not found"
fi

QA_UI_TEST_TARGET="${QA_UI_TEST_TARGET:-${APP_NAME}UITests}"
QA_IOS_BUNDLE_ID="${QA_IOS_BUNDLE_ID:-ch.helvet.${APP_SLUG}.ios}"
QA_DERIVED_IOS="$DERIVED_DATA/qa-ios"
QA_DERIVED_MAC="$DERIVED_DATA/qa-mac"

run_pre_build_hook

# Ensure Xcode project is up to date
info "Regenerating $IOS_PROJECT with xcodegen..."
(cd "$IOS_ROOT" && xcodegen generate >/dev/null)

pick_simulator() {
  local family="$1"
  local preferred_name="${2:-}"
  python3 - "$family" "$preferred_name" <<'PY'
import json, subprocess, sys

family = sys.argv[1].lower()
preferred = sys.argv[2].strip().lower()
raw = subprocess.check_output(["xcrun", "simctl", "list", "devices", "available", "-j"], text=True)
data = json.loads(raw)

candidates = []
for runtime, devices in data.get("devices", {}).items():
    if "iOS" not in runtime:
        continue
    parts = [int(p) for p in runtime.split("iOS-")[-1].split("-") if p.isdigit()]
    for d in devices:
        if not d.get("isAvailable", True):
            continue
        name = d.get("name", "")
        lname = name.lower()
        if family == "iphone" and not lname.startswith("iphone"):
            continue
        if family == "ipad" and not lname.startswith("ipad"):
            continue
        score = 0
        if preferred and preferred in lname:
            score += 1000
        if d.get("state") == "Booted":
            score += 200
        if family == "iphone" and "pro" in lname and "max" not in lname:
            score += 50
        if family == "ipad" and ("air" in lname or "pro 11" in lname):
            score += 50
        candidates.append((score, parts, name, d["udid"]))

if not candidates:
    sys.exit(1)
candidates.sort(key=lambda x: (x[0], x[1], x[2]), reverse=True)
print(f"{candidates[0][3]}\t{candidates[0][2]}")
PY
}

boot_and_prep_sim() {
  local udid="$1"
  xcrun simctl boot "$udid" >/dev/null 2>&1 || true
  xcrun simctl bootstatus "$udid" -b >/dev/null 2>&1
  xcrun simctl status_bar "$udid" override \
    --time "9:41" \
    --dataNetwork wifi \
    --wifiMode active \
    --wifiBars 3 \
    --cellularMode active \
    --cellularBars 4 \
    --batteryState charged \
    --batteryLevel 100 >/dev/null 2>&1 || true
}

configure_sim_appearance() {
  local udid="$1"
  local appearance="$2"
  local content_size="$3"
  xcrun simctl ui "$udid" appearance "$appearance" >/dev/null 2>&1 || true
  xcrun simctl ui "$udid" content_size "$content_size" >/dev/null 2>&1 || true
}

restore_sim_defaults() {
  local udid="$1"
  xcrun simctl ui "$udid" appearance light >/dev/null 2>&1 || true
  xcrun simctl ui "$udid" content_size large >/dev/null 2>&1 || true
}

build_mac_debug() {
  local log_file="$1"
  local mac_dest="platform=macOS"
  local mac_sign_flags=(CODE_SIGNING_ALLOWED=NO)
  if [[ "$MAC_IS_CATALYST" -eq 1 ]]; then
    mac_dest="platform=macOS,variant=Mac Catalyst"
    mac_sign_flags=(CODE_SIGNING_ALLOWED=YES CODE_SIGN_IDENTITY="-" CODE_SIGN_ENTITLEMENTS="")
  fi

  info "Building $MAC_SCHEME (Debug) for $mac_dest..."
  if ! xcodebuild \
    -project "$IOS_ROOT/$IOS_PROJECT" \
    -scheme "$MAC_SCHEME" \
    -configuration Debug \
    -destination "$mac_dest" \
    -derivedDataPath "$QA_DERIVED_MAC" \
    "${mac_sign_flags[@]}" \
    build >"$log_file" 2>&1; then
    grep -E "error:|BUILD FAILED" "$log_file" | tail -n 35 >&2 || tail -n 35 "$log_file" >&2
    return 1
  fi
  return 0
}

mac_app_bundle_path() {
  local subdir="Debug"
  if [[ "$MAC_IS_CATALYST" -eq 1 ]]; then
    subdir="Debug-maccatalyst"
  fi
  echo "$QA_DERIVED_MAC/Build/Products/$subdir/${MAC_PRODUCT_NAME}.app"
}

run_mac_capture() {
  local run_dir="$1"
  local results_tsv="$2"
  local include_xxl="$3"

  local mac_build_log="$run_dir/build-mac.log"
  if ! build_mac_debug "$mac_build_log"; then
    warn "macOS QA build failed (log: $mac_build_log)"
    printf "mac_light\tmacOS · Light\tfail\t0\n" >> "$results_tsv"
    printf "mac_dark\tmacOS · Dark\tfail\t0\n" >> "$results_tsv"
    [[ "$include_xxl" -eq 1 ]] && printf "mac_xxl\tmacOS · Light · XXL\tfail\t0\n" >> "$results_tsv"
    return 1
  fi

  local mac_app
  mac_app="$(mac_app_bundle_path)"
  local mac_bin="$mac_app/Contents/MacOS/${MAC_PRODUCT_NAME}"
  if [[ ! -x "$mac_bin" ]]; then
    warn "macOS binary not found at $mac_bin"
    printf "mac_light\tmacOS · Light\tfail\t0\n" >> "$results_tsv"
    return 1
  fi

  local capture_args=(--helvet-qa-capture "$run_dir")
  if [[ "$include_xxl" -eq 1 ]]; then
    capture_args+=(--helvet-qa-full)
    info "Running self-driving macOS capture (Light, Dark, XXL)..."
  else
    info "Running self-driving macOS capture (Light & Dark)..."
  fi

  local mac_ok=0
  if [[ "$MAC_IS_CATALYST" -eq 1 ]]; then
    if open -W -n "$mac_app" --args "${capture_args[@]}" >"$run_dir/mac_capture.log" 2>&1; then
      mac_ok=1
    fi
  else
    if "$mac_bin" "${capture_args[@]}" >"$run_dir/mac_capture.log" 2>&1; then
      mac_ok=1
    fi
  fi

  if [[ "$mac_ok" -eq 1 ]]; then
    local ml_count md_count mx_count
    ml_count="$(find "$run_dir/mac_light" -maxdepth 1 -name '*.png' 2>/dev/null | wc -l | tr -d ' ')"
    md_count="$(find "$run_dir/mac_dark" -maxdepth 1 -name '*.png' 2>/dev/null | wc -l | tr -d ' ')"
    ok "macOS Light captured ($ml_count screenshots)"
    ok "macOS Dark captured ($md_count screenshots)"
    printf "mac_light\tmacOS · Light\tpass\t%s\n" "$ml_count" >> "$results_tsv"
    printf "mac_dark\tmacOS · Dark\tpass\t%s\n" "$md_count" >> "$results_tsv"
    if [[ "$include_xxl" -eq 1 ]]; then
      mx_count="$(find "$run_dir/mac_xxl" -maxdepth 1 -name '*.png' 2>/dev/null | wc -l | tr -d ' ')"
      ok "macOS Light · XXL captured ($mx_count screenshots)"
      printf "mac_xxl\tmacOS · Light · XXL\tpass\t%s\n" "$mx_count" >> "$results_tsv"
    fi
    return 0
  else
    warn "macOS capture failed (log: $run_dir/mac_capture.log)"
    tail -n 30 "$run_dir/mac_capture.log" >&2 || true
    printf "mac_light\tmacOS · Light\tfail\t0\n" >> "$results_tsv"
    printf "mac_dark\tmacOS · Dark\tfail\t0\n" >> "$results_tsv"
    [[ "$include_xxl" -eq 1 ]] && printf "mac_xxl\tmacOS · Light · XXL\tfail\t0\n" >> "$results_tsv"
    return 1
  fi
}

# --- Interactive Seeded Mode (`make sim-seed`) -------------------------------------------------
if [[ "$MODE" == "sim-seed" ]]; then
  if [[ "$IS_MAC_ONLY" -eq 1 ]]; then
    mkdir -p "$REPO_ROOT/dist/qa"
    build_mac_debug "$REPO_ROOT/dist/qa/build-sim-seed.log" || die "macOS Debug build failed"
    MAC_APP="$(mac_app_bundle_path)"
    [[ -d "$MAC_APP" ]] || die "Built macOS app not found at $MAC_APP"
    info "Launching $APP_NAME interactively with --helvet-qa-seed..."
    open -n "$MAC_APP" --args --helvet-qa-seed
    ok "$APP_NAME launched with isolated QA stress-test seed data."
    exit 0
  fi

  IFS=$'\t' read -r IPHONE_UDID IPHONE_NAME < <(pick_simulator iphone "${QA_IPHONE_SIM:-}")
  info "Booting $IPHONE_NAME ($IPHONE_UDID)..."
  boot_and_prep_sim "$IPHONE_UDID"
  open -a Simulator --args -CurrentDeviceUDID "$IPHONE_UDID" >/dev/null 2>&1 || true

  info "Building $IOS_SCHEME (Debug) for Simulator..."
  xcodebuild \
    -project "$IOS_ROOT/$IOS_PROJECT" \
    -scheme "$IOS_SCHEME" \
    -configuration Debug \
    -destination "platform=iOS Simulator,id=$IPHONE_UDID" \
    -derivedDataPath "$QA_DERIVED_IOS" \
    CODE_SIGNING_ALLOWED=NO \
    build >/dev/null

  APP_PATH="$QA_DERIVED_IOS/Build/Products/Debug-iphonesimulator/${IOS_PRODUCT_NAME}.app"
  [[ -d "$APP_PATH" ]] || die "Built simulator app not found at $APP_PATH"

  info "Installing and launching $APP_NAME with --helvet-qa-seed..."
  xcrun simctl terminate "$IPHONE_UDID" "$QA_IOS_BUNDLE_ID" >/dev/null 2>&1 || true
  xcrun simctl install "$IPHONE_UDID" "$APP_PATH"
  xcrun simctl launch "$IPHONE_UDID" "$QA_IOS_BUNDLE_ID" --helvet-qa-seed >/dev/null
  ok "$APP_NAME is running in $IPHONE_NAME with isolated QA seed data (real database untouched)."
  exit 0
fi

# --- Automated Visual QA Mode (`--fast` / `--full`) --------------------------------------------
STAMP="$(date +%Y%m%d-%H%M%S)"
RUN_DIR="$REPO_ROOT/dist/qa/$STAMP"
LATEST_LINK="$REPO_ROOT/dist/qa/latest"
mkdir -p "$RUN_DIR"

RESULTS_TSV="$RUN_DIR/.results.tsv"
: > "$RESULTS_TSV"
OVERALL_FAILED=0

if [[ "$IS_MAC_ONLY" -eq 1 ]]; then
  INCLUDE_MAC_XXL=0
  [[ "$MODE" == "full" ]] && INCLUDE_MAC_XXL=1
  if ! run_mac_capture "$RUN_DIR" "$RESULTS_TSV" "$INCLUDE_MAC_XXL"; then
    OVERALL_FAILED=1
  fi
else
  IFS=$'\t' read -r IPHONE_UDID IPHONE_NAME < <(pick_simulator iphone "${QA_IPHONE_SIM:-}")
  info "Selected iPhone Simulator: $IPHONE_NAME ($IPHONE_UDID)"
  boot_and_prep_sim "$IPHONE_UDID"

  # Build iOS test bundle ONCE for all iOS/iPadOS matrix variants
  info "Building $IOS_SCHEME + $QA_UI_TEST_TARGET once for Simulator..."
  BUILD_LOG="$RUN_DIR/build-ios.log"
  if ! xcodebuild \
    -project "$IOS_ROOT/$IOS_PROJECT" \
    -scheme "$IOS_SCHEME" \
    -configuration Debug \
    -destination "platform=iOS Simulator,id=$IPHONE_UDID" \
    -derivedDataPath "$QA_DERIVED_IOS" \
    CODE_SIGNING_ALLOWED=NO \
    build-for-testing >"$BUILD_LOG" 2>&1; then
    grep -E "error:|BUILD FAILED" "$BUILD_LOG" | tail -n 30 >&2 || tail -n 30 "$BUILD_LOG" >&2
    die "iOS QA build-for-testing failed (log: $BUILD_LOG)"
  fi
  ok "Built iOS UI test runner"

  run_ios_variant() {
    local variant_key="$1"
    local variant_label="$2"
    local udid="$3"
    local appearance="$4"
    local content_size="$5"

    local out_dir="$RUN_DIR/$variant_key"
    local log_file="$RUN_DIR/${variant_key}.log"
    mkdir -p "$out_dir"

    info "Running UI tour: $variant_label..."
    configure_sim_appearance "$udid" "$appearance" "$content_size"

    if TEST_RUNNER_HELVET_QA_OUT_DIR="$out_dir" xcodebuild \
      -project "$IOS_ROOT/$IOS_PROJECT" \
      -scheme "$IOS_SCHEME" \
      -configuration Debug \
      -destination "platform=iOS Simulator,id=$udid" \
      -derivedDataPath "$QA_DERIVED_IOS" \
      -only-testing:"$QA_UI_TEST_TARGET" \
      CODE_SIGNING_ALLOWED=NO \
      test-without-building >"$log_file" 2>&1; then
      local count
      count="$(find "$out_dir" -maxdepth 1 -name '*.png' | wc -l | tr -d ' ')"
      ok "$variant_label passed ($count screenshots)"
      printf "%s\t%s\tpass\t%s\n" "$variant_key" "$variant_label" "$count" >> "$RESULTS_TSV"
    else
      warn "$variant_label FAILED (log: $log_file)"
      grep -E "failed|Assertion Failure|error:" "$log_file" | tail -n 15 >&2 || true
      local count
      count="$(find "$out_dir" -maxdepth 1 -name '*.png' | wc -l | tr -d ' ')"
      printf "%s\t%s\tfail\t%s\n" "$variant_key" "$variant_label" "$count" >> "$RESULTS_TSV"
      OVERALL_FAILED=1
    fi
  }

  # Fast tier: iPhone Light + Dark
  run_ios_variant "iphone_light" "$IPHONE_NAME · Light" "$IPHONE_UDID" "light" "large"
  run_ios_variant "iphone_dark" "$IPHONE_NAME · Dark" "$IPHONE_UDID" "dark" "large"

  if [[ "$MODE" == "full" ]]; then
    # iPhone XXL Dynamic Type
    run_ios_variant "iphone_xxl" "$IPHONE_NAME · Light · XXL" "$IPHONE_UDID" "light" "extra-extra-large"

    # iPad Light + Dark
    if IFS=$'\t' read -r IPAD_UDID IPAD_NAME < <(pick_simulator ipad "${QA_IPAD_SIM:-}"); then
      info "Selected iPad Simulator: $IPAD_NAME ($IPAD_UDID)"
      boot_and_prep_sim "$IPAD_UDID"
      run_ios_variant "ipad_light" "$IPAD_NAME · Light" "$IPAD_UDID" "light" "large"
      run_ios_variant "ipad_dark" "$IPAD_NAME · Dark" "$IPAD_UDID" "dark" "large"
      restore_sim_defaults "$IPAD_UDID"
    else
      warn "No iPad Simulator available; skipping iPad matrix."
    fi

    # Optional macOS Light + Dark (native or Mac Catalyst)
    if [[ -n "$MAC_SCHEME" ]]; then
      if ! run_mac_capture "$RUN_DIR" "$RESULTS_TSV" 0; then
        OVERALL_FAILED=1
      fi
    fi
  fi

  restore_sim_defaults "$IPHONE_UDID"
fi

# --- Generate Helvet 2.0 HTML Contact Sheet & summary.json -------------------------------------
GIT_SHA="$(git rev-parse --short HEAD 2>/dev/null || echo "dev")"
VERSION="$(project_setting MARKETING_VERSION || echo "0.0.0")"
BUILD_NUM="$(project_setting CURRENT_PROJECT_VERSION || echo "0")"
CARD_MIN_WIDTH=290
[[ "$IS_MAC_ONLY" -eq 1 ]] && CARD_MIN_WIDTH=420

python3 - "$RUN_DIR" "$APP_NAME" "$MODE" "$VERSION" "$BUILD_NUM" "$GIT_SHA" "$ACCENT_HEX" "$CARD_MIN_WIDTH" <<'PY'
import html, json, sys
from pathlib import Path

run_dir = Path(sys.argv[1])
app_name, mode, version, build_num, git_sha, accent_hex, card_min_width = sys.argv[2:9]

variants = []
results_tsv = run_dir / ".results.tsv"
if results_tsv.exists():
    for line in results_tsv.read_text().splitlines():
        if not line.strip():
            continue
        key, label, status, count = line.split("\t")
        variants.append({
            "key": key,
            "label": label,
            "status": status,
            "count": int(count),
            "files": sorted([p.name for p in (run_dir / key).glob("*.png")]) if (run_dir / key).exists() else []
        })

all_screens = sorted({f for v in variants for f in v["files"]})

summary = {
    "app": app_name,
    "mode": mode,
    "version": version,
    "build": build_num,
    "git_sha": git_sha,
    "variants": variants,
    "screens": all_screens,
    "passed": all(v["status"] == "pass" for v in variants) and len(variants) > 0,
}
(run_dir / "summary.json").write_text(json.dumps(summary, indent=2))

def pretty_name(filename: str) -> str:
    stem = Path(filename).stem
    return stem.replace("_", " ").title()

pills_html = []
for v in variants:
    dot_cls = "dot-pass" if v["status"] == "pass" else "dot-fail"
    pills_html.append(
        f'<span class="pill"><span class="dot {dot_cls}"></span>'
        f'{html.escape(v["label"])} <span class="muted">({v["count"]})</span></span>'
    )

sections_html = []
for screen in all_screens:
    cards = []
    for v in variants:
        img_rel = f'{v["key"]}/{screen}'
        if screen in v["files"]:
            cards.append(f'''
            <figure class="card" data-src="{html.escape(img_rel)}?v={html.escape(run_dir.name)}" data-caption="{html.escape(pretty_name(screen))} — {html.escape(v["label"])}">
              <div class="card-head">
                <span>{html.escape(v["label"])}</span>
                <span class="tag">{html.escape(v["key"])}</span>
              </div>
              <div class="img-wrap">
                <img src="{html.escape(img_rel)}?v={html.escape(run_dir.name)}" loading="lazy" alt="{html.escape(screen)}">
              </div>
            </figure>''')
    sections_html.append(f'''
    <section class="screen-group">
      <div class="screen-title">
        <h2>{html.escape(pretty_name(screen))}</h2>
        <code>{html.escape(screen)}</code>
      </div>
      <div class="grid">
        {"".join(cards)}
      </div>
    </section>''')

doc = f'''<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{html.escape(app_name)} — Helvet Visual QA ({html.escape(mode)})</title>
<style>
  :root {{
    --canvas: #FFFFFF;
    --surface: #F5F4F1;
    --subtle: #ECEAE5;
    --ink: #161614;
    --ink2: #62615D;
    --ink3: #75746F;
    --line: #EEECE8;
    --accent: {html.escape(accent_hex)};
    --pass: #168A52;
    --fail: #D63B22;
  }}
  body.dark-backdrop {{
    --canvas: #0B0B0C;
    --surface: #19191B;
    --subtle: #232326;
    --ink: #F5F4F1;
    --ink2: #9E9D98;
    --ink3: #85847F;
    --line: #242428;
  }}
  * {{ box-sizing: border-box; }}
  body {{
    margin: 0;
    font-family: ui-rounded, -apple-system, BlinkMacSystemFont, "SF Pro Rounded", system-ui, sans-serif;
    background: var(--canvas);
    color: var(--ink);
    -webkit-font-smoothing: antialiased;
  }}
  header {{
    position: sticky; top: 0; z-index: 20;
    background: var(--canvas);
    border-bottom: 1px solid var(--line);
    padding: 16px 24px;
    display: flex; flex-wrap: wrap; align-items: center; gap: 14px; justify-content: space-between;
  }}
  .brand {{ display: flex; align-items: baseline; gap: 10px; }}
  .brand h1 {{ margin: 0; font-size: 20px; font-weight: 700; letter-spacing: -0.02em; }}
  .meta {{ font-size: 12px; color: var(--ink2); font-variant-numeric: tabular-nums; }}
  .pills {{ display: flex; flex-wrap: wrap; gap: 8px; align-items: center; }}
  .pill {{
    display: inline-flex; align-items: center; gap: 6px;
    font-size: 12px; font-weight: 600;
    padding: 5px 12px; border-radius: 999px;
    background: var(--surface);
    font-variant-numeric: tabular-nums;
  }}
  .dot {{ width: 6px; height: 6px; border-radius: 2px; display: inline-block; }}
  .dot-pass {{ background: var(--pass); }}
  .dot-fail {{ background: var(--fail); }}
  .muted {{ color: var(--ink3); }}
  .btn {{
    appearance: none; border: none; background: var(--surface); color: var(--ink);
    padding: 7px 14px; border-radius: 999px; font-size: 12px; font-weight: 600; cursor: pointer;
  }}
  .btn:hover {{ background: var(--subtle); }}
  main {{ max-width: 1720px; margin: 0 auto; padding: 24px; }}
  .screen-group {{ margin-bottom: 40px; }}
  .screen-title {{
    display: flex; align-items: baseline; justify-content: space-between;
    padding-bottom: 10px; margin-bottom: 16px; border-bottom: 1px solid var(--line);
  }}
  .screen-title h2 {{ margin: 0; font-size: 17px; font-weight: 700; }}
  .screen-title code {{ font-size: 12px; color: var(--ink3); }}
  .grid {{
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax({html.escape(card_min_width)}px, 1fr));
    gap: 18px;
    align-items: start;
  }}
  .card {{
    margin: 0; background: var(--surface);
    border-radius: 20px; overflow: hidden; cursor: zoom-in;
    transition: transform 0.12s ease;
  }}
  .card:hover {{ transform: translateY(-2px); }}
  .card-head {{
    padding: 12px 16px 8px; font-size: 12px; font-weight: 600;
    display: flex; justify-content: space-between; align-items: center;
  }}
  .tag {{ font-family: ui-monospace, SFMono-Regular, monospace; font-size: 11px; color: var(--ink3); }}
  .img-wrap {{ padding: 0 12px 12px; display: flex; justify-content: center; }}
  .img-wrap img {{
    max-width: 100%; max-height: 540px; width: auto; height: auto;
    border-radius: 12px; display: block;
  }}
  #lightbox {{
    position: fixed; inset: 0; z-index: 50; display: none;
    background: rgba(11, 11, 12, 0.90); backdrop-filter: blur(8px);
    flex-direction: column; align-items: center; justify-content: center; padding: 24px;
  }}
  #lightbox.open {{ display: flex; }}
  #lightbox img {{ max-width: 94vw; max-height: 84vh; border-radius: 14px; box-shadow: 0 20px 60px rgba(0,0,0,0.45); }}
  #lightbox-caption {{ color: #F5F4F1; margin-top: 14px; font-size: 13px; }}
</style>
</head>
<body>
<header>
  <div>
    <div class="brand">
      <h1>{html.escape(app_name)} · Visual QA</h1>
      <span class="meta">v{html.escape(version)} ({html.escape(build_num)}) · {html.escape(git_sha)} · {html.escape(mode)}</span>
    </div>
  </div>
  <div class="pills">
    {"".join(pills_html)}
    <button class="btn" id="toggle-bg">Toggle Backdrop</button>
  </div>
</header>
<main>
  {"".join(sections_html) if sections_html else "<p class='meta'>No screenshots captured.</p>"}
</main>
<div id="lightbox">
  <img id="lightbox-img" src="" alt="">
  <div id="lightbox-caption"></div>
</div>
<script>
  document.getElementById('toggle-bg').addEventListener('click', () => {{
    document.body.classList.toggle('dark-backdrop');
  }});
  const lb = document.getElementById('lightbox');
  const lbImg = document.getElementById('lightbox-img');
  const lbCap = document.getElementById('lightbox-caption');
  document.querySelectorAll('.card').forEach(card => {{
    card.addEventListener('click', () => {{
      lbImg.src = card.dataset.src;
      lbCap.textContent = card.dataset.caption;
      lb.classList.add('open');
    }});
  }});
  lb.addEventListener('click', () => lb.classList.remove('open'));
  document.addEventListener('keydown', e => {{ if (e.key === 'Escape') lb.classList.remove('open'); }});
</script>
</body>
</html>
'''
(run_dir / "index.html").write_text(doc)
PY

rm -f "$LATEST_LINK"
ln -s "$RUN_DIR" "$LATEST_LINK"

info "Contact sheet: $LATEST_LINK/index.html"
if [[ "$OPEN_REPORT" -eq 1 ]]; then
  open "$LATEST_LINK/index.html" >/dev/null 2>&1 || true
fi

if [[ "$OVERALL_FAILED" -ne 0 ]]; then
  die "Visual QA completed with failures. Inspect $LATEST_LINK/index.html"
fi
ok "Visual QA passed! Contact sheet ready at $LATEST_LINK/index.html"
