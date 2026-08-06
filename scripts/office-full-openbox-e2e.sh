#!/usr/bin/env bash
# Full Office pack e2e: L0 + L1 write→list + entitlement matrix.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
export AX_DATABASE_URL="${AX_DATABASE_URL:-${OFFICE_L0_PG_URL:-}}"
[[ -n "${AX_DATABASE_URL}" ]] || { echo "ERR: set AX_DATABASE_URL" >&2; exit 2; }
OUT="${OFFICE_FULL_E2E_OUT:-.}"
mkdir -p "$OUT"
echo "[full-e2e] dispatch harness..."
cargo run -p office-suite-api --bin office-full-e2e --quiet | tee "$OUT/office-full-e2e-run.json"
python3 -c "import json,sys; d=json.load(open(sys.argv[1])); assert d.get('ok') is True, d; print('FULL_E2E_OK')" "$OUT/office-full-e2e-run.json"
echo "[full-e2e] cargo suite + L1 crates..."
cargo test -p office-suite-api -p office-finance -p office-hr -p office-project -p office-asset -p office-recruiting -p office-customerservice -p office-governance -p office-fapiao -p office-mail -p office-form -p office-approval --quiet
echo "OFFICE_FULL_OPENBOX_E2E_PASS"
