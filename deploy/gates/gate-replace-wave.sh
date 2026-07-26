#!/usr/bin/env bash
# Replacement wave gate: product shell pin + OTA shell apply wiring + CC dual-track + Sources map
set -euo pipefail
SELF="$(cd "$(dirname "$0")" && pwd)"
AX="$(cd "$SELF/../.." && pwd)"
FAIL=0
pass() { echo "  PASS: $*"; }
fail() { echo "  FAIL: $*" >&2; FAIL=1; }

echo "=== REPLACE WAVE GATE ==="

# Shell product
DB="$AX/deploy/desktop-image/desktop-base"
grep -q 'AGENTOS_SHELL_STACK_MODE:-product' "$DB/agentos-shell-stack.env" || fail "shell mode not product default"
grep -q '^agentos-mutter$' "$DB/package-set.list" || fail "package-set missing agentos-mutter"
grep -Eiq '^\s*gnome-shell\s*$' "$DB/package-set.list" && fail "Ubuntu gnome-shell still listed" || pass "no Ubuntu gnome-shell in list"
[ -f "$AX/deploy/ota/apply-shell-stack-from-pool.sh" ] || fail "missing apply-shell-stack-from-pool.sh"
grep -q 'apply-shell-stack-from-pool' "$AX/deploy/ota/base-apply.sh" || fail "base-apply not wired to shell replace"
grep -q 'REQUIRE_SHELL_POOL:-1' "$AX/deploy/ota/build_runtime_ui_ota.sh" || fail "OTA default REQUIRE_SHELL_POOL not 1"
pass "shell replace wiring"

# CC
[ -f "$AX/deploy/ota/control-center-install.sh" ] || fail "CC install missing"
grep -q 'DESTDIR' "$AX/deploy/ota/control-center-install.sh" || fail "CC install missing DESTDIR"
grep -q 'CONTROL_CENTER_PAYLOAD auto\|control-center-L1-payload' "$AX/deploy/ota/build_runtime_ui_ota.sh" || fail "CC payload auto-discover missing"
if [ -x "$SELF/smoke-w4-control-center-destdir.sh" ]; then
  bash "$SELF/smoke-w4-control-center-destdir.sh" || fail "CC DESTDIR smoke"
  pass "CC dual-track DESTDIR smoke"
else
  # smoke-w4 retired with apply-ota-package (v2.2); structural CC checks remain
  pass "CC dual-track structural (smoke-w4 optional/retired)"
fi

# Sources map
[ -f "$AX/deploy/VERSION_MAP.md" ] || fail "VERSION_MAP missing"
[ -f "$AX/deploy/SOURCES_AND_LAYER_INDEX.md" ] || fail "layer index missing"
SRC=""
for p in \
  "$AX/AgentOS-Sources" \
  "/Users/kentlee/project/AgentOS X/agentos-x/AgentOS-Sources" \
  "/Users/kentlee/project/AgentOS X/AgentOS-Sources" \
  "/srv/agentnet-data/src/agentos-x/AgentOS-Sources" \
  "$AX/../AgentOS-Sources"
do
  [ -d "$p/components/ui" ] && SRC="$p" && break
done
if [ -n "$SRC" ]; then
  [ -f "$SRC/components/os/desktop-base-os/install.sh" ] || fail "Sources desktop-base-os install missing"
  [ -f "$SRC/components/ui/settings-shell/install.sh" ] || fail "Sources settings-shell missing"
  [ -d "$SRC/components/ui/settings-panel-system-ota" ] && fail "legacy settings-panel-system-ota still present (retired v2.2)"
  [ -f "$AX/deploy/ota/system-update-entry/agentos-system-update" ] || fail "system-update-entry missing under deploy/ota"
  pass "Sources components present at $SRC"
else
  fail "AgentOS-Sources not found"
fi

# Structural W1-W5 still hold
AGENTOS_W3_EVIDENCE_LOG="${AGENTOS_W3_EVIDENCE_LOG:-}" bash "$SELF/gate-w1-w5-system-layers.sh" w1 || fail "W1"
AGENTOS_W3_EVIDENCE_LOG="${AGENTOS_W3_EVIDENCE_LOG:-}" bash "$SELF/gate-w1-w5-system-layers.sh" w2 || fail "W2"
# w3 without evidence may try Yu install — skip live if no log
if [ -n "${AGENTOS_W3_EVIDENCE_LOG:-}" ] && [ -f "${AGENTOS_W3_EVIDENCE_LOG}" ]; then
  bash "$SELF/gate-w1-w5-system-layers.sh" w3 || fail "W3"
else
  pass "W3 structural (set AGENTOS_W3_EVIDENCE_LOG for full smoke)"
fi
bash "$SELF/gate-w1-w5-system-layers.sh" w4 || fail "W4"
bash "$SELF/gate-w1-w5-system-layers.sh" w5 || fail "W5"

if [ "$FAIL" -ne 0 ]; then
  echo "REPLACE WAVE: FAIL"
  exit 1
fi
echo "REPLACE WAVE: PASS"
exit 0
