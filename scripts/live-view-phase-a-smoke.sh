#!/usr/bin/env bash
# Phase A harness: list(table) → detail(markdown) via LiveViewStore path (library-equivalent CLI).
# Uses cargo test binary path + a small rustc-free driver through `cargo test` fixtures
# OR python writing graphs if agentx not running.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUT="${1:-}"
if [[ -z "$OUT" ]]; then
  echo "usage: $0 <output-dir>" >&2
  exit 2
fi
mkdir -p "$OUT"
export AGENTX_HOME="$OUT/agentx-home"
mkdir -p "$AGENTX_HOME"

# Drive shipped store via a one-shot cargo test harness filter is external;
# here we invoke the dedicated test that writes snapshots when LIVE_VIEW_SMOKE_OUT is set.
export LIVE_VIEW_SMOKE_OUT="$OUT"
cd "$ROOT"
cargo test -p product-agentx --lib live_view_phase_a_harness -- --nocapture 2>&1 | tee "$OUT/harness-cargo.log"
test -f "$OUT/scene-before.json"
test -f "$OUT/scene-after.json"
python3 - <<PY
import json,sys
from pathlib import Path
out=Path("$OUT")
b=json.loads((out/"scene-before.json").read_text())
a=json.loads((out/"scene-after.json").read_text())
assert b["rev"]==1, b
assert a["rev"]==2, a
assert b["graph"]["root"]["children"][0]["type"]=="table"
assert a["graph"]["root"]["children"][0]["type"]=="markdown"
print("HARNESS_OK", "rev", b["rev"], "->", a["rev"])
(out/"harness-ok.txt").write_text("OK\n")
PY
echo "wrote $OUT"
