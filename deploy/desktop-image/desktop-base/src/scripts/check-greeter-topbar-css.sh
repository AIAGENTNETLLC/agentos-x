#!/usr/bin/env bash
# Structural gate for greeter top-bar L/C/R (macOS-quiet finish).
# Reads the REAL shipped CSS + install recolor list — no hardcoded PASS.
set -euo pipefail

SELF="$(cd "$(dirname "$0")" && pwd)"
BASE="$(cd "$SELF/.." && pwd)"
CSS="$BASE/gdm/agentos-gdm.css"
INSTALL="$SELF/install-gdm-theme-agentos.sh"

fail() { echo "FAIL: $*" >&2; exit 1; }
pass() { echo "PASS: $*"; }

[[ -f "$CSS" ]] || fail "missing CSS source $CSS"
[[ -f "$INSTALL" ]] || fail "missing install script $INSTALL"

echo "check-greeter-topbar-css"
echo "  CSS=$CSS"
echo "  INSTALL=$INSTALL"

# --- Logo/stage must still exist (scope: we must not delete stage while editing top bar)
grep -q 'mark-greeter-stage' "$CSS" || fail "logo/stage rule mark-greeter-stage missing (must leave lockup path intact)"
pass "logo/stage lockup path still present"

# --- P1 left empty
grep -q 'panelActivities\|activities-label' "$CSS" || fail "P1 Activities kill rules missing"
pass "P1 left Activities kill rules present"

# --- P2 type-first clock
grep -q 'clock-display' "$CSS" || fail "P2 clock-display rules missing"
grep -q 'tabular-nums\|font-feature-settings' "$CSS" || fail "P2 tabular clock metrics missing"
pass "P2 type-first clock rules present"

# --- P3 no heavy island: transparent right defaults (anti GAP-pill-island)
if grep -E 'panelRight.*panel-button' -A6 "$CSS" | grep -q 'rgba(36, 39, 44'; then
  fail "P3 still paints heavy island rgba(36,39,44) on panelRight"
fi
grep -q 'GAP-pill-island\|spaced glyphs\|transparent default' "$CSS" \
  || grep -q '#panelRight .panel-button' "$CSS" || fail "P3 panelRight rules missing"
# require transparent default on panelRight buttons
grep -A20 '#panelRight .panel-button' "$CSS" | grep -q 'background-color: transparent' \
  || fail "P3 panelRight must default to transparent (not fused dark pill)"
pass "P3 right cluster transparent / no heavy island paint"

# --- P4 split finish / solid checked
grep -q 'quick-toggle-arrow:checked' "$CSS" || fail "P4 quick-toggle-arrow:checked missing"
grep -q 'background-gradient-direction: none' "$CSS" || fail "P4 gradient kill missing"
grep -q 'quick-toggle:checked' "$CSS" || fail "P4 quick-toggle:checked missing"
pass "P4 QS solid checked + no-wedge intent present"

# --- P5 dark type on mint
grep -q 'color: #0C0B0A' "$CSS" || fail "P5 dark type #0C0B0A on accent missing"
grep -q 'calendar-day.calendar-today' "$CSS" || fail "calendar-today rules missing"
pass "P5 dark type on accent + calendar-today present"

# --- brand mint present for today/checked
grep -q '#3DF59A' "$CSS" || fail "brand mint #3DF59A missing from greeter CSS"
pass "brand mint token present"

# --- install recolor covers known Yaru coral family (not just one hex)
for hex in ef8661 e54c17 e64c17 c54113 E95420; do
  grep -qi "$hex" "$INSTALL" || fail "install recolor missing coral token $hex"
done
pass "install recolor list covers Yaru coral family"

# --- must NOT reintroduce stock coral as target color in agentos append intent
if grep -E 'background-color:\s*#(e54c17|e64c17|c54113|ef8661|E95420)' "$CSS"; then
  fail "agentos-gdm.css still sets coral background-color"
fi
pass "no coral background-color in agentos-gdm.css"

echo "ALL STRUCTURE CHECKS PASSED"
exit 0
