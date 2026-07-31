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

# L: leading control — extension (readable label) + CSS must not zero Activities
EXT="$BASE/gnome-shell/extensions/agentos-panel-leading@agentnet.ink"
[[ -f "$EXT/extension.js" ]] || fail "missing panel leading extension $EXT/extension.js"
[[ -f "$EXT/metadata.json" ]] || fail "missing panel leading metadata"
grep -q 'LeadingButton\|addToStatusArea' "$EXT/extension.js" || fail "extension does not add left status area button"
grep -q '活动\|Activities' "$EXT/extension.js" || fail "extension missing readable leading label text"
if grep -E 'panelActivities|#panelActivities' "$CSS" | grep -E 'opacity:\s*0|max-width:\s*0|width:\s*0' >/dev/null 2>&1; then
  fail "session CSS forces Activities empty (opacity/width 0)"
fi
pass "L leading extension + non-zero Activities CSS present"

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
# libst may drop entire rule-lists if one selector is invalid — :has() must not
# share a multi-selector block with top-level :checked mint rules.
# (":has(.quick-toggle:checked)" alone is OK — only sibling top-level is bad.)
if python3 - "$CSS" <<'PY'
import re, sys
css = open(sys.argv[1], encoding="utf-8", errors="replace").read()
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
then
  fail "QS :checked mint rules share a selector-list with :has() (libst can drop whole block)"
fi
pass "R panel + QS solid checked + continuous slider + :has isolated"

# Greeter file may still hide Activities — that's OK if scoped to greeter only;
# session CSS must restore visibility after inject order issues.
if [[ -f "$GDM_CSS" ]]; then
  if grep -q 'opacity: 0' "$GDM_CSS" && grep -q 'panelActivities' "$GDM_CSS"; then
    pass "note: greeter CSS still zeros Activities (greeter-only); session CSS must override for desktop"
  fi
fi

echo "ALL DESKTOP TOPBAR STRUCTURE CHECKS PASSED"
exit 0
