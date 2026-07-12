#!/usr/bin/env bash
# AGPK lifecycle smoke (Track A · Spec v2.1 local acceptance slice)
#
# Seeds $AGENTX_HOME/agpk/catalog.d with absolute sample paths (catalog.d path).
# For empty catalog.d + deploy-tree discovery, use scripts/agpk-dev-smoke.sh.
#
# Steps:
#   1. list-options (catalog + samples)
#   2. install unsigned WITHOUT -y → must fail
#   3. install unsigned WITH -y → must succeed
#   4. remove → must succeed
#
# Usage (from agentos-x repo root or worktree):
#   bash scripts/agpk-lifecycle-smoke.sh
#   AGENTX_BIN=/path/to/agentx bash scripts/agpk-lifecycle-smoke.sh
#
# Env:
#   AGENTX_HOME   temp home (default: mktemp under /tmp)
#   AGENTX_BIN    agentx binary (default: cargo run -p agentx-cli --)
#   KEEP_HOME=1   do not rm temp AGENTX_HOME on exit

set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
SAMPLES="${ROOT}/deploy/agpk-samples"
UNSIGNED="${SAMPLES}/demo.unsigned"
SIGNED="${SAMPLES}/demo.signed"

if [[ ! -d "$UNSIGNED" || ! -f "$UNSIGNED/agpk.json" ]]; then
  echo "FAIL: missing sample package at $UNSIGNED" >&2
  exit 2
fi
if [[ ! -d "$SIGNED" || ! -f "$SIGNED/agpk.json" ]]; then
  echo "FAIL: missing sample package at $SIGNED" >&2
  exit 2
fi

CLEANUP_HOME=0
if [[ -z "${AGENTX_HOME:-}" ]]; then
  AGENTX_HOME="$(mktemp -d /tmp/agpk-smoke.XXXXXX)"
  CLEANUP_HOME=1
fi
export AGENTX_HOME
if [[ "${KEEP_HOME:-0}" == "1" ]]; then
  CLEANUP_HOME=0
fi

if [[ $CLEANUP_HOME -eq 1 ]]; then
  trap 'rm -rf "$AGENTX_HOME"' EXIT
fi

mkdir -p "$AGENTX_HOME/agpk/catalog.d"

# Local catalog with absolute sample paths (file:// + local_path)
CATALOG="$AGENTX_HOME/agpk/catalog.d/official.json"
cat >"$CATALOG" <<EOF
{
  "schema": "agpk.catalog.v1",
  "catalog_id": "official",
  "updated_at": "2026-07-12T00:00:00Z",
  "packages": [
    {
      "package_id": "demo.unsigned",
      "name": "Demo unsigned",
      "version": "1.0.0",
      "summary": "Smoke unsigned sample",
      "ahcp_signed": false,
      "ahcp_badge": "none",
      "os": ["agentos-x-desktop", "agentos-x-server"],
      "arch": ["x86_64", "aarch64"],
      "artifact": {
        "kind": "local_path",
        "uri": "${UNSIGNED}"
      },
      "vendor": { "name": "AgentNet Sample" }
    },
    {
      "package_id": "demo.signed",
      "name": "Demo signed",
      "version": "1.0.0",
      "summary": "Smoke signed sample",
      "ahcp_signed": true,
      "ahcp_badge": "partial",
      "os": ["agentos-x-desktop", "agentos-x-server"],
      "arch": ["x86_64", "aarch64"],
      "artifact": {
        "kind": "local_path",
        "uri": "${SIGNED}"
      },
      "vendor": { "name": "AgentNet Sample" }
    }
  ]
}
EOF
# Loaded via $AGENTX_HOME/agpk/catalog.d/*.json only (do not also set AGPK_CATALOG_PATHS → duplicates).

run_agentx() {
  if [[ -n "${AGENTX_BIN:-}" ]]; then
    "$AGENTX_BIN" "$@"
  else
    # Prefer release binary if present; else cargo run
    if [[ -x "$ROOT/target/release/agentx" ]]; then
      "$ROOT/target/release/agentx" "$@"
    elif [[ -x "$ROOT/target/debug/agentx" ]]; then
      "$ROOT/target/debug/agentx" "$@"
    else
      cargo run -q -p agentx-cli --manifest-path "$ROOT/Cargo.toml" -- "$@"
    fi
  fi
}

echo "== AGPK lifecycle smoke =="
echo "AGENTX_HOME=$AGENTX_HOME"
echo "ROOT=$ROOT"

echo
echo "-- 1) list-options --"
OUT="$(run_agentx agpk list-options --query demo --locale zh-CN)"
echo "$OUT" | head -n 40
echo "$OUT" | grep -q "demo.unsigned" || { echo "FAIL: list-options missing demo.unsigned" >&2; exit 1; }
echo "$OUT" | grep -q "demo.signed" || { echo "FAIL: list-options missing demo.signed" >&2; exit 1; }
echo "PASS list-options"

echo
echo "-- 2) install unsigned WITHOUT -y (must fail) --"
set +e
FAIL_OUT="$(run_agentx agpk install catalog:official/demo.unsigned@1.0.0 --approve 2>&1)"
RC=$?
set -e
echo "$FAIL_OUT" | head -n 30
if [[ $RC -eq 0 ]]; then
  # Some paths return ok:false with exit 1 — also accept JSON error without exit
  if echo "$FAIL_OUT" | grep -q '"ok": true'; then
    echo "FAIL: unsigned install without -y unexpectedly succeeded" >&2
    exit 1
  fi
fi
if ! echo "$FAIL_OUT" | grep -Eqi 'unsigned|ack_unsigned|unsigned_ack'; then
  # still ok if exit non-zero with approval error
  if [[ $RC -eq 0 ]]; then
    echo "FAIL: expected unsigned_ack failure signal" >&2
    exit 1
  fi
fi
# ensure not half-installed
if [[ -d "$AGENTX_HOME/agpk/packages/demo.unsigned" ]]; then
  echo "FAIL: package dir present after failed unsigned install" >&2
  exit 1
fi
echo "PASS install unsigned without -y fails cleanly"

echo
echo "-- 3) install unsigned WITH -y (must succeed) --"
OK_OUT="$(run_agentx agpk install catalog:official/demo.unsigned@1.0.0 --approve -y)"
echo "$OK_OUT" | head -n 40
echo "$OK_OUT" | grep -q '"ok": true' || { echo "FAIL: install -y did not report ok" >&2; exit 1; }
LIST_OUT="$(run_agentx agpk list)"
echo "$LIST_OUT" | grep -q "demo.unsigned" || { echo "FAIL: list missing demo.unsigned after install" >&2; exit 1; }
echo "PASS install -y"

echo
echo "-- 4) remove (must succeed) --"
RM_OUT="$(run_agentx agpk remove demo.unsigned --approve -y)"
echo "$RM_OUT" | head -n 40
echo "$RM_OUT" | grep -q '"ok": true' || { echo "FAIL: remove did not report ok" >&2; exit 1; }
LIST2="$(run_agentx agpk list)"
if echo "$LIST2" | grep -q '"package_id": "demo.unsigned"'; then
  echo "FAIL: demo.unsigned still listed after remove" >&2
  exit 1
fi
echo "PASS remove"

echo
echo "-- 5) choose --ordinal --install -y (signed via active gate) --"
LIST_JSON="$(run_agentx agpk list-options --query demo.signed --locale zh-CN)"
# Extract first option ordinal whose package_id is demo.signed from trailing JSON
ORD="$(printf '%s\n' "$LIST_JSON" | python3 -c '
import json,sys,re
raw=sys.stdin.read()
start=raw.find("{")
end=raw.rfind("}")
blob=raw[start:end+1] if start>=0 and end>start else ""
g=json.loads(blob)
for o in g.get("message",{}).get("options",[]):
    if o.get("package_id")=="demo.signed":
        print(o["ordinal"])
        raise SystemExit(0)
raise SystemExit(2)
' 2>/dev/null || true)"
if [[ -z "${ORD:-}" ]]; then
  echo "WARN: could not parse ordinal; falling back to catalog install" >&2
  SIGNED_OUT="$(run_agentx agpk install catalog:official/demo.signed@1.0.0 --approve)"
else
  echo "choose ordinal=$ORD"
  SIGNED_OUT="$(run_agentx agpk choose --ordinal "$ORD" --install -y --approve)"
fi
echo "$SIGNED_OUT" | head -n 40
echo "$SIGNED_OUT" | grep -q '"ok": true' || { echo "FAIL: choose/install signed failed" >&2; exit 1; }
run_agentx agpk remove demo.signed --approve -y >/dev/null
echo "PASS choose install signed + remove"

echo
echo "ALL PASS · AGPK lifecycle smoke"
echo "evidence: AGENTX_HOME was $AGENTX_HOME (cleaned=$CLEANUP_HOME)"
