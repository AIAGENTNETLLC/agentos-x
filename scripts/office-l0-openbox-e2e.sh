#!/usr/bin/env bash
# Office L0 open-box e2e — live PG + production dispatch harness (+ optional HTTP).
# Requires: AX_DATABASE_URL (or OFFICE_L0_PG_URL), cargo, network to PG.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
export AX_DATABASE_URL="${AX_DATABASE_URL:-${OFFICE_L0_PG_URL:-}}"
if [[ -z "${AX_DATABASE_URL}" ]]; then
  echo "ERR: set AX_DATABASE_URL=postgres://..." >&2
  exit 2
fi
OUT_DIR="${OFFICE_L0_E2E_OUT:-.}"
mkdir -p "$OUT_DIR"
echo "[1/2] in-process dispatch e2e (office-l0-e2e)..."
cargo run -p office-suite-api --bin office-l0-e2e --quiet | tee "$OUT_DIR/office-l0-e2e-run.json"
python3 - <<'PY'
import json,sys
from pathlib import Path
p=Path(sys.argv[1]) if len(sys.argv)>1 else None
PY
python3 -c "import json,sys; d=json.load(open(sys.argv[1])); assert d.get('ok') is True, d; print('E2E_DISPATCH_OK')" "$OUT_DIR/office-l0-e2e-run.json"
echo "[2/2] cargo package tests (finance/fapiao/mail/form/approval/suite-api)..."
cargo test -p office-finance -p office-fapiao -p office-mail -p office-form -p office-approval -p office-suite-api --quiet
echo "OFFICE_L0_OPENBOX_E2E_PASS"
