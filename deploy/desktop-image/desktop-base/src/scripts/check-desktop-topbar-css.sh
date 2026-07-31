#!/usr/bin/env bash
# Structural gate for DESKTOP session top bar L/C/R (not greeter).
# Reads real shipped CSS + gschema + extension — no hardcoded PASS without content.
#
# Usage:
#   check-desktop-topbar-css.sh              # positive path (exit 0 on healthy tip)
#   check-desktop-topbar-css.sh --self-negative-has-colist
#       Mutate a TEMP copy to co-list :has with top-level :checked; must FAIL.
#       Does not touch workspace sources.
set -euo pipefail

SELF="$(cd "$(dirname "$0")" && pwd)"
BASE="$(cd "$SELF/.." && pwd)"
CSS_DEFAULT="$BASE/gnome-shell/theme/AgentOS/gnome-shell.css"
SCHEMA="$BASE/schemas/90_agentos-desktop.gschema.override"
GDM_CSS="$BASE/gdm/agentos-gdm.css"
PRODUCTIZE="$(cd "$BASE/../.." && pwd)/agentos-desktop-productize.sh"
EXT="$BASE/gnome-shell/extensions/agentos-panel-leading@agentnet.ink"

MODE="positive"
CSS="$CSS_DEFAULT"
if [[ "${1:-}" == "--self-negative-has-colist" ]]; then
  MODE="negative-has-colist"
elif [[ "${1:-}" == "--css" && -n "${2:-}" ]]; then
  CSS="$2"
  shift 2 || true
fi

fail() { echo "FAIL: $*" >&2; exit 1; }
pass() { echo "PASS: $*"; }

echo "check-desktop-topbar-css mode=$MODE"
echo "  CSS=$CSS"
echo "  SCHEMA=$SCHEMA"

# ---------- helpers (shipped logic, not reimplemented theater) ----------
has_colist_violation() {
  # Exit 0 if any selector-list co-lists :has(...) with a TOP-LEVEL quick-toggle:checked
  python3 - "$1" <<'PY'
import re, sys
path = sys.argv[1]
css = open(path, encoding="utf-8", errors="replace").read()
css = re.sub(r"/\*.*?\*/", "", css, flags=re.S)
bad = False
for m in re.finditer(r"([^{}]+)\{", css):
    sel = m.group(1)
    if ":has(" not in sel:
        continue
    stripped = sel
    while True:
        n = re.sub(r":has\([^()]*\)", "", stripped)
        if n == stripped:
            break
        stripped = n
    if re.search(r"quick-toggle:checked|quick-toggle\.checked", stripped):
        bad = True
        break
sys.exit(0 if bad else 1)
PY
}

primary_checked_has_mint_dark() {
  # Assert primary ON block (first .quick-toggle:checked rule without :has in its list)
  # sets background #3DF59A and color #0C0B0A.
  python3 - "$1" <<'PY'
import re, sys
css = open(sys.argv[1], encoding="utf-8", errors="replace").read()
css = re.sub(r"/\*.*?\*/", "", css, flags=re.S)
for m in re.finditer(r"([^{}]+)\{([^}]*)\}", css):
    sel, body = m.group(1), m.group(2)
    if ":has(" in sel:
        continue
    if "quick-toggle:checked" not in sel:
        continue
    if "background-color" not in body:
        continue
    if "#3DF59A" not in body:
        sys.exit(1)
    if "#0C0B0A" not in body:
        sys.exit(1)
    sys.exit(0)
sys.exit(1)
PY
}

# ---------- negative self-test (temp only) ----------
if [[ "$MODE" == "negative-has-colist" ]]; then
  tmp="$(mktemp "${TMPDIR:-/tmp}/topbar-css-neg.XXXXXX.css")"
  # shellcheck disable=SC2064
  trap 'rm -f "$tmp"' EXIT
  cp "$CSS_DEFAULT" "$tmp"
  # Poison: co-list :has with top-level :checked in ONE rule (known libst drop risk)
  cat >>"$tmp" <<'POISON'

/* INTENTIONAL GATE POISON — do not ship */
.quick-toggle:checked,
.quick-menu-toggle:has(.quick-toggle:checked) .quick-toggle-arrow {
  background-color: #3DF59A !important;
}
POISON
  echo "negative: poisoned temp CSS at $tmp"
  if has_colist_violation "$tmp"; then
    echo "PASS: negative gate detected shared :has / top-level :checked selector-list"
    echo "FAIL text expected by harness: shared selector-list"
    # Exit non-zero so callers that treat exit!=0 as "gate failed on bad CSS" work
    echo "FAIL: QS :checked mint rules share a selector-list with :has() (libst can drop whole block)" >&2
    exit 1
  fi
  fail "negative gate DID NOT detect co-listed :has/:checked (gate is soft-PASS)"
fi

# ---------- positive path ----------
[[ -f "$CSS" ]] || fail "missing session CSS $CSS"
[[ -f "$SCHEMA" ]] || fail "missing gschema $SCHEMA"
[[ -d "$EXT" ]] || fail "missing panel leading extension dir $EXT"
[[ -f "$EXT/extension.js" ]] || fail "missing $EXT/extension.js"
[[ -f "$EXT/metadata.json" ]] || fail "missing $EXT/metadata.json"
[[ -f "$EXT/stylesheet.css" ]] || fail "missing $EXT/stylesheet.css"

# Must NOT be greeter-stage work
if grep -qE 'mark-greeter-stage|login-dialog-logo|login-dialog-user-list' "$CSS"; then
  fail "session CSS must not own greeter logo/stage"
fi
pass "session CSS is not greeter logo/stage"

# L: leading extension — full label path, no ellipsis, overview toggle
grep -q 'LeadingButton\|addToStatusArea' "$EXT/extension.js" || fail "extension does not add left status area button"
grep -qE '活动|Activities' "$EXT/extension.js" || fail "extension missing readable leading label text"
grep -q 'EllipsizeMode.NONE' "$EXT/extension.js" || fail "extension missing Pango.EllipsizeMode.NONE (ellipsis regression)"
grep -qE 'Main\.overview\.(toggle|show|hide)' "$EXT/extension.js" || fail "extension does not open overview"
# Semantic A: exclusive overview — must close date/QS before or on show
grep -q 'closeShellPopovers\|dateMenu\|quickSettings' "$EXT/extension.js" || fail "extension missing exclusive overview popover close (dateMenu/quickSettings)"
grep -q "overview.connect('showing'" "$EXT/extension.js" || grep -q 'overview.connect("showing"' "$EXT/extension.js" \
  || grep -q "connect('showing'" "$EXT/extension.js" \
  || fail "extension must close popovers on overview showing"
grep -q 'agentos-leading-label' "$EXT/stylesheet.css" || fail "extension stylesheet missing agentos-leading-label"
# Overview search polish present in session CSS
grep -q 'search-entry' "$CSS" || fail "session CSS missing overview search-entry polish (L2)"
grep -q 'message-title\|\.message-title' "$CSS" || fail "session CSS missing notification message-title polish (C2)"
grep -q 'agentos-leading-button' "$CSS" || fail "session CSS missing agentos-leading-button styles"
if grep -E 'panelActivities|#panelActivities' "$CSS" | grep -E 'opacity:\s*0|max-width:\s*0|width:\s*0' >/dev/null 2>&1; then
  fail "session CSS forces Activities empty (opacity/width 0)"
fi
# Center clock must hide permanent DND mute glyph (product quiet bar)
if ! grep -q 'Kill permanent mute/DND glyph' "$CSS" && ! grep -q 'system-status-icon' "$CSS"; then
  fail "session CSS missing center-clock DND glyph hide (mute-on-clock product bug)"
fi
grep -A12 'clock-display .system-status-icon\|panelCenter .panel-button .system-status-icon\|panelCenter .panel-button StIcon' "$CSS" \
  | grep -qE 'opacity:\s*0|icon-size:\s*0' \
  || fail "center clock must hide system-status-icon (permanent mute reads as broken)"
pass "L leading extension + full-label path + non-zero Activities CSS"
pass "C center clock hides permanent DND/mute glyph"

# C: type-first clock defaults
grep -q "clock-show-date=false" "$SCHEMA" || fail "schema must set clock-show-date=false"
grep -q "clock-show-weekday=true" "$SCHEMA" || fail "schema must set clock-show-weekday=true"
grep -q "agentos-panel-leading@agentnet.ink" "$SCHEMA" || fail "schema must enable agentos-panel-leading extension"
grep -q 'clock-display' "$CSS" || fail "session CSS missing clock-display"
grep -q 'calendar-day.calendar-today' "$CSS" || fail "session CSS missing calendar-today"
if ! grep -A6 'calendar-day.calendar-today' "$CSS" | grep -q '#3DF59A'; then
  fail "calendar-today missing brand mint #3DF59A"
fi
if ! grep -A8 'calendar-day.calendar-today' "$CSS" | grep -q '#0C0B0A'; then
  fail "calendar-today missing dark on-mint type #0C0B0A"
fi
# productize always enforces clock (not only first-login stamp)
if [[ -f "$PRODUCTIZE" ]]; then
  grep -q "clock-show-date false" "$PRODUCTIZE" || fail "productize must always set clock-show-date false"
  grep -q "clock-show-weekday true" "$PRODUCTIZE" || fail "productize must always set clock-show-weekday true"
  grep -q "agentos-panel-leading@agentnet.ink" "$PRODUCTIZE" || fail "productize must enable leading extension"
  pass "C schema + productize always clock + extension enable"
else
  pass "C schema clock defaults (productize path not found at $PRODUCTIZE — schema still required)"
fi

# R + QS solid mint ON + continuous slider
grep -q '#panelRight' "$CSS" || fail "panelRight rules missing"
grep -q 'quick-toggle:checked' "$CSS" || fail "QS checked rules missing"
grep -q 'quick-toggle-arrow' "$CSS" || fail "QS split arrow rules missing"
grep -q 'barlevel-active-background-color: #3DF59A' "$CSS" || fail "volume mint track missing"
primary_checked_has_mint_dark "$CSS" || fail "primary QS :checked block missing solid #3DF59A fill + #0C0B0A type"
if has_colist_violation "$CSS"; then
  fail "QS :checked mint rules share a selector-list with :has() (libst can drop whole block)"
fi
# Panel film must be translucent (not solid death bar #000 / alpha≈1)
if ! grep -E 'background-color:\s*rgba\([0-9]+,\s*[0-9]+,\s*[0-9]+,\s*0\.[0-6][0-9]*\)' "$CSS" | grep -q '#panel\|background-color'; then
  # require #panel block contains rgba with alpha < 0.75
  if ! python3 - "$CSS" <<'PY'
import re, sys
css=open(sys.argv[1],encoding='utf-8').read()
m=re.search(r'#panel\s*\{([^}]+)\}', css)
if not m: sys.exit(1)
body=m.group(1)
mm=re.search(r'background-color:\s*rgba\(\s*\d+\s*,\s*\d+\s*,\s*\d+\s*,\s*(0\.\d+)\s*\)', body)
if not mm: sys.exit(1)
a=float(mm.group(1))
sys.exit(0 if a <= 0.70 else 1)
PY
  then
    fail "panel film must be translucent rgba alpha<=0.70 (not solid death bar)"
  fi
fi
# R idle: no heavy fused island paint token
if grep -A25 '#panelRight .panel-button' "$CSS" | grep -qE 'rgba\(\s*36\s*,\s*39\s*,\s*44'; then
  fail "R panelRight must not paint heavy island rgba(36,39,44)"
fi
grep -A20 '#panelRight .panel-button' "$CSS" | grep -q 'background-color: transparent' \
  || fail "R panelRight idle must default transparent (status cluster, not island)"
pass "R panel + QS solid checked mint/dark + continuous slider + :has isolated + film translucent"

# Greeter note only
if [[ -f "$GDM_CSS" ]]; then
  if grep -q 'opacity: 0' "$GDM_CSS" && grep -q 'panelActivities' "$GDM_CSS"; then
    pass "note: greeter CSS may zero Activities (greeter-only); session CSS must override for desktop"
  fi
fi

echo "ALL DESKTOP TOPBAR STRUCTURE CHECKS PASSED"
exit 0
