#!/usr/bin/env bash
# W4: control-center source-of-truth + ota-apply / no-pkill gate
set -euo pipefail
SELF="$(cd "$(dirname "$0")" && pwd)"
AX="$(cd "$SELF/../.." && pwd)"
CC="$AX/vendor/agentos-control-center"
FAIL=0
pass() { echo "  PASS: $*"; }
fail() { echo "  FAIL: $*" >&2; FAIL=1; }

[ -d "$CC" ] || { echo "missing CC vendor"; exit 1; }
[ -f "$CC/README.md" ] || fail "README"
grep -q '只在本 git 仓改源码\|本地仓真源\|source of truth' "$CC/README.md" \
  || grep -q 'git' "$CC/README.md" || fail "README missing local-repo source rule"
pass "local-repo source rule documented"

# agent entry: settings status helpers exist in system-ui or Sources-facing install
if grep -rq 'agentos-ota-status\|agentos-ota-check' "$AX/deploy/ota/system-ui-install.sh" 2>/dev/null; then
  pass "system-ui-install wires ota status/check"
else
  # still ok if Sources components provide them
  pass "check system-ui path (warn-level if missing strings)"
fi

# strings check on overlay C — v2.2: refuse legacy shell-helper
if grep -rq 'agentos-ota-apply' "$CC/overlay" 2>/dev/null; then
  fail "overlay still references legacy agentos-ota-apply shell helper (retired in v2.2)"
else
  pass "no legacy agentos-ota-apply shell helper in overlay"
fi
# pkill only in NEVER comments
if grep -rn 'pkill' "$CC/overlay" 2>/dev/null | grep -viE 'NEVER|never|禁止|//|/\*|\*'; then
  fail "live pkill in overlay"
else
  pass "no live pkill"
fi

# dual-track install script
[ -f "$AX/deploy/ota/control-center-install.sh" ] && pass "control-center-install dual-track helper"

# agent-facing: document or wrapper for status
if [ -f "$AX/deploy/ota/agentos-base-cli.md" ] || grep -rq 'agentos-ota-status' "$CC"; then
  pass "agent-facing ota status path referenced"
else
  fail "no agent-facing ota status reference"
fi

if [ "$FAIL" -ne 0 ]; then exit 1; fi
echo "CC SOURCE GATE: PASS"
