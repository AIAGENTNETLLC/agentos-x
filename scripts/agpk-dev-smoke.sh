#!/usr/bin/env bash
# AGPK dev-tree smoke — no pre-seeded catalog.d
#
# Proves default catalog discovery from the repo deploy tree:
#   1. Empty $AGENTX_HOME/agpk/catalog.d
#   2. list-options surfaces official samples (demo.unsigned / demo.signed)
#   3. agpk install demo.unsigned -y works via catalog rewrite of sample paths
#   4. remove cleans up
#
# Usage (from agentos-x repo root or worktree):
#   bash scripts/agpk-dev-smoke.sh
#   AGENTX_BIN=/path/to/agentx bash scripts/agpk-dev-smoke.sh
#
# Env:
#   AGENTX_HOME       temp home (default: mktemp)
#   AGENTX_BIN        agentx binary
#   AGPK_SAMPLES_DIR  optional override (default: $ROOT/deploy/agpk-samples)
#   KEEP_HOME=1       keep temp AGENTX_HOME

set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
SAMPLES="${AGPK_SAMPLES_DIR:-$ROOT/deploy/agpk-samples}"
CATALOG_JSON="$ROOT/deploy/agpk-catalog/official.json"

if [[ ! -d "$SAMPLES/demo.unsigned" || ! -f "$SAMPLES/demo.unsigned/agpk.json" ]]; then
  echo "FAIL: missing sample at $SAMPLES/demo.unsigned" >&2
  exit 2
fi
if [[ ! -f "$CATALOG_JSON" ]]; then
  echo "FAIL: missing $CATALOG_JSON" >&2
  exit 2
fi

CLEANUP_HOME=0
if [[ -z "${AGENTX_HOME:-}" ]]; then
  AGENTX_HOME="$(mktemp -d /tmp/agpk-dev-smoke.XXXXXX)"
  CLEANUP_HOME=1
fi
export AGENTX_HOME
if [[ "${KEEP_HOME:-0}" == "1" ]]; then
  CLEANUP_HOME=0
fi
if [[ $CLEANUP_HOME -eq 1 ]]; then
  trap 'rm -rf "$AGENTX_HOME"' EXIT
fi

# Intentionally do NOT seed catalog.d — discovery must fill official samples.
mkdir -p "$AGENTX_HOME/agpk"
rm -rf "$AGENTX_HOME/agpk/catalog.d"
mkdir -p "$AGENTX_HOME/agpk/catalog.d"

# Point samples explicitly so smoke is robust even if cwd is not repo root.
export AGPK_SAMPLES_DIR="$SAMPLES"
# Ensure we don't accidental-load extra catalogs from the environment.
unset AGPK_CATALOG_PATHS || true
unset AGPK_CATALOG_URLS || true

run_agentx() {
  if [[ -n "${AGENTX_BIN:-}" ]]; then
    "$AGENTX_BIN" "$@"
  elif [[ -x "$ROOT/target/release/agentx" ]]; then
    "$ROOT/target/release/agentx" "$@"
  elif [[ -x "$ROOT/target/debug/agentx" ]]; then
    "$ROOT/target/debug/agentx" "$@"
  else
    cargo run -q -p agentx-cli --manifest-path "$ROOT/Cargo.toml" -- "$@"
  fi
}

echo "== AGPK dev-smoke (no catalog.d seed) =="
echo "AGENTX_HOME=$AGENTX_HOME"
echo "AGPK_SAMPLES_DIR=$AGPK_SAMPLES_DIR"
echo "ROOT=$ROOT"
echo "catalog.d entries: $(ls -A "$AGENTX_HOME/agpk/catalog.d" 2>/dev/null | wc -l | tr -d ' ')"

echo
echo "-- 1) list-options (must find official samples via discovery) --"
OUT="$(run_agentx agpk list-options --query demo --locale zh-CN)"
echo "$OUT" | head -n 50
echo "$OUT" | grep -q "demo.unsigned" || { echo "FAIL: list-options missing demo.unsigned" >&2; exit 1; }
echo "$OUT" | grep -q "demo.signed" || { echo "FAIL: list-options missing demo.signed" >&2; exit 1; }
echo "PASS list-options discovers official samples"

echo
echo "-- 2) install demo.unsigned without -y (must fail) --"
set +e
FAIL_OUT="$(run_agentx agpk install demo.unsigned --approve 2>&1)"
RC=$?
set -e
echo "$FAIL_OUT" | head -n 30
if echo "$FAIL_OUT" | grep -q '"ok": true'; then
  echo "FAIL: unsigned install without -y succeeded" >&2
  exit 1
fi
if [[ $RC -eq 0 ]] && ! echo "$FAIL_OUT" | grep -Eqi 'unsigned|ack_unsigned|unsigned_ack'; then
  echo "FAIL: expected unsigned_ack failure" >&2
  exit 1
fi
echo "PASS unsigned without -y fails"

echo
echo "-- 3) install demo.unsigned -y (bare id via discovered catalog) --"
OK_OUT="$(run_agentx agpk install demo.unsigned --approve -y)"
echo "$OK_OUT" | head -n 40
echo "$OK_OUT" | grep -q '"ok": true' || { echo "FAIL: install demo.unsigned -y failed" >&2; exit 1; }
LIST_OUT="$(run_agentx agpk list)"
echo "$LIST_OUT" | grep -q "demo.unsigned" || { echo "FAIL: list missing demo.unsigned" >&2; exit 1; }
echo "PASS install demo.unsigned -y"

echo
echo "-- 4) remove --"
RM_OUT="$(run_agentx agpk remove demo.unsigned --approve -y)"
echo "$RM_OUT" | head -n 20
echo "$RM_OUT" | grep -q '"ok": true' || { echo "FAIL: remove failed" >&2; exit 1; }
echo "PASS remove"

echo
echo "ALL PASS · AGPK dev-smoke (catalog.d empty → deploy discovery)"
echo "evidence: AGENTX_HOME was $AGENTX_HOME (cleaned=$CLEANUP_HOME)"
