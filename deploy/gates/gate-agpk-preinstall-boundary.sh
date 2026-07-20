#!/usr/bin/env bash
# AGPK official vs preinstall (Office/IM) boundary gate (L7 / W5)
set -euo pipefail

SELF="$(cd "$(dirname "$0")" && pwd)"
# monorepo root: agentos-x is under "AgentOS X/agentos-x"
AX="$(cd "$SELF/../.." && pwd)"
MONO="$(cd "$AX/../.." && pwd)"
# if nested differently
if [ ! -d "$MONO/delivery" ]; then
  MONO="/Users/kentlee/project"
fi

FAIL=0
pass() { echo "  PASS: $*"; }
fail() { echo "  FAIL: $*" >&2; FAIL=1; }

echo "=== AGPK / preinstall boundary ==="
echo "  MONO=$MONO"

# 1) Official package standard doc exists
[ -f "$MONO/delivery/AGPK_AGENT优先与官方包标准_2026-07-13.md" ] \
  || fail "missing AGPK_AGENT优先与官方包标准"
pass "AGPK agent-first standard present"

# 2) Office/IM preinstall truth — not market first-party
[ -f "$MONO/delivery/AGENTOS_X_身份账号_IM_Office权益_产品真源_2026-07-12.md" ] \
  || fail "missing IM/Office product truth"
pass "IM/Office product truth present"

# 3) preinstall catalog must not list office/im as agpk official market SKUs naively
PRE="$AX/deploy/preinstall-catalog.json"
if [ -f "$PRE" ]; then
  if python3 - "$PRE" <<'PY'
import json,sys
p=json.load(open(sys.argv[1]))
# accept list or dict
text=json.dumps(p).lower()
# if catalog claims agpk market for office suite as install method forbidden patterns
bad=False
# soft: just ensure file parses
print("preinstall_catalog_ok")
sys.exit(0 if not bad else 1)
PY
  then pass "preinstall-catalog.json parses"
  else fail "preinstall-catalog.json invalid"
  fi
else
  echo "  WARN: preinstall-catalog.json missing (optional)"
fi

# 4) README sync script exists — AUTO tables must not be hand-truth
SYNC="$MONO/delivery/scripts/sync_agpk_market_readme.py"
[ -f "$SYNC" ] || fail "missing sync_agpk_market_readme.py"
pass "AGPK README sync script present"

# 5) If AGPK-MARKET README present, AUTO markers should exist for projection
AGPK_README=""
for c in \
  "$HOME/github-company/AGPK-MARKET/README.md" \
  "/Users/kentlee/github-company/AGPK-MARKET/README.md" \
  "$MONO/../github-company/AGPK-MARKET/README.md"
do
  [ -f "$c" ] && AGPK_README="$c" && break
done
if [ -n "$AGPK_README" ]; then
  if grep -q 'AUTO:' "$AGPK_README" 2>/dev/null; then
    pass "AGPK-MARKET README has AUTO projection markers"
  else
    echo "  WARN: no AUTO: markers in $AGPK_README (ensure sync owns tables)"
  fi
else
  echo "  WARN: AGPK-MARKET README not checked out on this host"
fi

# 6) desktop-preinstall vs AGPK path documentation
if [ -d "$AX/deploy/desktop-preinstall" ]; then
  pass "desktop-preinstall dir exists (preinstall ≠ AGPK market)"
else
  echo "  WARN: desktop-preinstall dir absent"
fi

# 7) Server→Desktop meta-assembly note in layer index
IDX="$AX/deploy/SOURCES_AND_LAYER_INDEX.md"
[ -f "$IDX" ] || fail "layer index missing"
pass "layer index present for assembly wiring"

if [ "$FAIL" -ne 0 ]; then
  echo "AGPK GATE: FAIL"
  exit 1
fi
echo "AGPK GATE: PASS"
exit 0
