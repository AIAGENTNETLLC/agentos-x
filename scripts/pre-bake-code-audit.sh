#!/usr/bin/env bash
# 烤盘前代码审计（AgentOS X + 关联 monorepo 指针）
# 不冒充安全认证；输出可复现命令与结果，供部署/烤盘门禁。
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUT="${OUT_DIR:-$ROOT/../project/delivery/evidence/agentos-x/$(date +%Y-%m-%d)-pre-bake-audit}"
# fallback local
if [[ ! -d "$(dirname "$OUT")" ]]; then
  OUT="/tmp/agentos-x-pre-bake-audit-$(date +%Y%m%d%H%M%S)"
fi
mkdir -p "$OUT"
export PATH="${HOME}/.cargo/bin:/usr/local/bin:$PATH"

log() { echo "$*" | tee -a "$OUT/run.log"; }
log "ROOT=$ROOT"
log "OUT=$OUT"
log "UTC=$(date -u +%Y-%m-%dT%H:%M:%SZ)"

cd "$ROOT"
{
  echo "# git"
  git rev-parse HEAD 2>/dev/null || true
  git status -sb 2>/dev/null || true
} >"$OUT/01-git.txt"

log "=== cargo test agpk ==="
set +e
cargo test -p product-agentx --lib agpk:: >"$OUT/02-agpk-tests.txt" 2>&1
EC_AGPK=$?
set -e
log "agpk tests exit=$EC_AGPK"

log "=== cargo check agentx-cli (short) ==="
set +e
cargo check -p agentx-cli >"$OUT/03-agentx-cli-check.txt" 2>&1
EC_CLI=$?
set -e
log "cli check exit=$EC_CLI"

log "=== AGPK firstparty / samples layout ==="
{
  find deploy/agpk-firstparty deploy/agpk-samples -name agpk.json | sort
  echo "--- entitlement keys ---"
  grep -R "entitlement" deploy/agpk-firstparty --include='*.json' -n || true
} >"$OUT/04-agpk-packages.txt"

log "=== default share URL in tree ==="
{
  grep -Rn "DEFAULT_AGPK_SHARE_SOURCES_URL\|AGPK_SHARE_SOURCES_URL=https://api.agentnet.ink" \
    crates/product-agentx/src/agpk deploy/desktop-image 2>/dev/null | head -40
} >"$OUT/05-default-share-url.txt"

log "=== secret scan (heuristic) ==="
{
  # 不扫 node_modules/target
  rg -n --hidden -g '!target/**' -g '!**/node_modules/**' -g '!**/.git/**' \
    'sk_live|AKIA[0-9A-Z]{16}|BEGIN RSA PRIVATE KEY|password\s*=\s*["\x27][^"\x27]{8,}' \
    crates apps deploy 2>/dev/null | head -50 || echo "(no matches or rg missing)"
} >"$OUT/06-secret-heuristic.txt"

log "=== paid entitlement packages ==="
{
  for f in deploy/agpk-firstparty/*/agpk.json; do
    echo "== $f =="
    python3 -c "import json;d=json.load(open('$f'));print(d.get('id'), d.get('entitlement'))" 2>/dev/null || true
  done
} >"$OUT/07-entitlements.txt"

# monorepo share if present
MONO="${MONOREPO:-$HOME/project}"
if [[ -d "$MONO/横切共享平台/代码/share-world" ]]; then
  log "=== monorepo share-world tests ==="
  set +e
  (cd "$MONO/横切共享平台/代码" && cargo test -p share-world --lib) >"$OUT/08-share-world-tests.txt" 2>&1
  EC_SW=$?
  set -e
  log "share-world exit=$EC_SW"
else
  EC_SW=0
  log "monorepo not found at $MONO — skip share-world"
fi

{
  echo "agpk_tests=$EC_AGPK"
  echo "cli_check=$EC_CLI"
  echo "share_world=$EC_SW"
  if [[ $EC_AGPK -eq 0 && $EC_CLI -eq 0 ]]; then
    echo "RESULT=PASS_CODING_AUDIT_SLICE"
  else
    echo "RESULT=FAIL"
  fi
} | tee "$OUT/SUMMARY.txt"

log "done $OUT"
cat "$OUT/SUMMARY.txt"
