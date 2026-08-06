#!/usr/bin/env bash
# AgentOS X · 线 B · L5 办公模块有码扫描 + 待验收矩阵
# 有 crate ≠ 可用。默认全部 ACCEPTANCE=PENDING。
#
# 用法:
#   ./scripts/mature-os/office-module-matrix.sh [--root REPO_ROOT] [--json] [--out FILE]
set -euo pipefail

ROOT=""
JSON=0
OUT=""

while [[ $# -gt 0 ]]; do
  case "$1" in
    --root)
      ROOT="${2:-}"
      shift 2
      ;;
    --json)
      JSON=1
      shift
      ;;
    --out)
      OUT="${2:-}"
      shift 2
      ;;
    -h|--help)
      sed -n '2,8p' "$0"
      exit 0
      ;;
    *)
      echo "unknown arg: $1" >&2
      exit 2
      ;;
  esac
done

if [[ -z "$ROOT" ]]; then
  SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
  ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
fi

CRATES_DIR="$ROOT/crates"
APPS_DIR="$ROOT/apps"

if [[ ! -d "$CRATES_DIR" ]]; then
  echo "ERROR: crates/ not found under ROOT=$ROOT" >&2
  exit 1
fi

# portable: no mapfile (macOS /bin/bash 3.2)
OFFICE_LIST="$(
  find "$CRATES_DIR" -maxdepth 1 -type d -name 'office-*' 2>/dev/null \
    | sed 's|.*/||' \
    | sort
)"

SUITE_API="missing"
if [[ -d "$APPS_DIR/office-suite-api" ]] || [[ -f "$APPS_DIR/office-suite-api/Cargo.toml" ]]; then
  SUITE_API="present"
fi

COUNT=0
if [[ -n "$OFFICE_LIST" ]]; then
  COUNT="$(printf '%s\n' "$OFFICE_LIST" | grep -c . || true)"
fi

emit_text() {
  echo "# AgentOS X office module matrix (code presence scan)"
  echo "# ROOT=$ROOT"
  echo "# UTC=$(date -u +%Y-%m-%dT%H:%M:%SZ 2>/dev/null || date)"
  echo "# RULE: crate present != customer-ready. M7 needs 3 real API main chains."
  echo
  printf '%-28s %-10s %-12s %s\n' "MODULE" "CODE" "ACCEPTANCE" "CUSTOMER_SCENARIO_TODO"
  printf '%-28s %-10s %-12s %s\n' "------" "----" "----------" "---------------------"
  if [[ -n "$OFFICE_LIST" ]]; then
    while IFS= read -r c; do
      [[ -z "$c" ]] && continue
      printf '%-28s %-10s %-12s %s\n' "$c" "present" "PENDING" "(fill: one customer main chain + API evidence)"
    done <<EOF
$OFFICE_LIST
EOF
  fi
  printf '%-28s %-10s %-12s %s\n' "apps/office-suite-api" "$SUITE_API" "PENDING" "HTTP 127.0.0.1:18200 health + auth"
  echo
  echo "count_office_crates=$COUNT"
  echo "office_suite_api=$SUITE_API"
  echo
  echo "## Suggested M7 picks (examples only)"
  echo "- office-approval"
  echo "- office-hr"
  echo "- office-calendar"
  echo
  echo "## Next commands (target host)"
  echo "systemctl is-active office-suite-api.service"
  echo "curl -sS -m 5 -w '\\n%{http_code}\\n' http://127.0.0.1:18200/health"
  echo "# then per-module real API; record in monorepo LAYER checklist L5-C3"
}

emit_json() {
  ROOT="$ROOT" SUITE_API="$SUITE_API" OFFICE_LIST="$OFFICE_LIST" python3 - <<'PY'
import json, os
mods = [l for l in os.environ.get("OFFICE_LIST", "").splitlines() if l.strip()]
out = {
    "root": os.environ.get("ROOT", ""),
    "rule": "crate present != customer-ready",
    "office_suite_api": os.environ.get("SUITE_API", "missing"),
    "modules": [
        {"name": m, "code": "present", "acceptance": "PENDING", "customer_scenario": None}
        for m in mods
    ],
    "m7_hint": ["office-approval", "office-hr", "office-calendar"],
}
print(json.dumps(out, indent=2, ensure_ascii=False))
PY
}

if [[ "$JSON" -eq 1 ]]; then
  BODY="$(emit_json)"
else
  BODY="$(emit_text)"
fi

if [[ -n "$OUT" ]]; then
  printf '%s\n' "$BODY" >"$OUT"
  echo "Wrote $OUT" >&2
else
  printf '%s\n' "$BODY"
fi

# --- L0 main-chain acceptance (2026-08-07 PLAN) ---
# Not auto-green: operators fill after e2e. Default FAIL until evidence.
echo ""
echo "=== L0 main chains (manual e2e) ==="
printf '%-28s %-12s %s\n' "chain" "acceptance" "note"
printf '%-28s %-12s %s\n' "A_collab_form_approval" "PENDING" "form.dispatch_automation must StartApproval"
printf '%-28s %-12s %s\n' "B_memory_mail_docs" "PENDING" "mail local archive + docs"
printf '%-28s %-12s %s\n' "C_finance_tax_fapiao" "PENDING" "ledger.record persist + tax_form US/DE + local fapiao"
