#!/usr/bin/env bash
# Structural gate for DESKTOP session top bar L/C/R (not greeter).
# Reads real shipped CSS + gschema — no hardcoded PASS without file content.
set -euo pipefail

SELF="$(cd "$(dirname "$0")" && pwd)"
BASE="$(cd "$SELF/.." && pwd)"
CSS="$BASE/gnome-shell/theme/AgentOS/gnome-shell.css"
SCHEMA="$BASE/schemas/90_agentos-desktop.gschema.override"
GDM_CSS="$BASE/gdm/agentos-gdm.css"

fail() { echo "FAIL: $*" >&2; exit 1; }
pass() { echo "PASS: $*"; }

echo "check-desktop-topbar-css"
echo "  CSS=$CSS"
echo "  SCHEMA=$SCHEMA"

[[ -f "$CSS" ]] || fail "missing session CSS $CSS"
[[ -f "$SCHEMA" ]] || fail "missing gschema $SCHEMA"

# Must NOT be greeter-stage work
grep -q 'mark-greeter-stage\|login-dialog-logo' "$CSS" && fail "session CSS must not own greeter logo/stage"
pass "session CSS is not greeter logo/stage"

# L: leading Activities intentional — not forced empty
if grep -E 'panelActivities|#panelActivities' "$CSS" | grep -E 'opacity:\s*0|max-width:\s*0|width:\s*0' >/dev/null 2>&1; then
  fail "session CSS forces Activities empty (opacity/width 0)"
fi
grep -q 'panelActivities\|#panelActivities' "$CSS" || fail "no Activities/left leading rules"
grep -q 'workspace-dot' "$CSS" || fail "no workspace-dot sizing for Ubuntu Activities"
grep -q 'min-width: 3.2em\|min-width: 8px' "$CSS" || fail "left leading hit-target sizing missing"
pass "L leading Activities/workspace-dot rules present (not zeroed)"

# C: type-first clock defaults in schema
grep -q "clock-show-date=false" "$SCHEMA" || fail "schema must set clock-show-date=false"
grep -q "clock-show-weekday=true" "$SCHEMA" || fail "schema must set clock-show-weekday=true"
grep -q 'clock-display' "$CSS" || fail "session CSS missing clock-display"
grep -q 'calendar-day.calendar-today' "$CSS" || fail "session CSS missing calendar-today"
grep -q '#3DF59A' "$CSS" || fail "brand mint missing for today/checked"
pass "C type-first clock schema + calendar-today present"

# R + QS
grep -q '#panelRight' "$CSS" || fail "panelRight rules missing"
grep -q 'quick-toggle:checked' "$CSS" || fail "QS checked rules missing"
grep -q 'quick-toggle-arrow' "$CSS" || fail "QS split arrow rules missing"
grep -q 'barlevel-active-background-color: #3DF59A' "$CSS" || fail "volume mint track missing"
pass "R panel + QS solid checked + continuous slider present"

# Greeter file may still hide Activities — that's OK if scoped to greeter only;
# session CSS must restore visibility after inject order issues.
if [[ -f "$GDM_CSS" ]]; then
  if grep -q 'opacity: 0' "$GDM_CSS" && grep -q 'panelActivities' "$GDM_CSS"; then
    pass "note: greeter CSS still zeros Activities (greeter-only); session CSS must override for desktop"
  fi
fi

echo "ALL DESKTOP TOPBAR STRUCTURE CHECKS PASSED"
exit 0
