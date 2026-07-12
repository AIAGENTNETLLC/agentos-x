#!/usr/bin/env bash
# I1 · AGPK share 全链冒烟（统一部署后执行）
#
# 覆盖：匿名登记 →（工人探活扫描）→ 列表可见 → AgentOS list-options / install share:
# 以及：内网 URI 被拒、登录工具路径需会话（由网站侧另测）。
#
# Env:
#   AGPK_API_BASE     默认 https://api.agentnet.ink  或 http://127.0.0.1:18143
#   MARKETING_BASE    默认 https://www.aiagentnet.cloud （走网站代理时）
#   USE_WEBSITE=1     经 /api/agpk/sources 代理而非直连 share
#   AGENTX_BIN        agentx 二进制
#   AGENTX_HOME       临时 home
#   SKIP_INSTALL=1    只测登记/列表
#   OUT_DIR           证据目录
#
# 退出码：0 全过 · 1 失败 · 2 环境未就绪（诚实 blocked）

set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUT_DIR="${OUT_DIR:-}"
if [[ -z "$OUT_DIR" ]]; then
  OUT_DIR="$(mktemp -d /tmp/agpk-share-e2e.XXXXXX)"
fi
mkdir -p "$OUT_DIR"
echo "OUT_DIR=$OUT_DIR"

AGPK_API_BASE="${AGPK_API_BASE:-https://api.agentnet.ink}"
MARKETING_BASE="${MARKETING_BASE:-https://www.aiagentnet.cloud}"
USE_WEBSITE="${USE_WEBSITE:-0}"

if [[ "$USE_WEBSITE" == "1" ]]; then
  REG_URL="${MARKETING_BASE}/api/agpk/sources"
  LIST_URL="${MARKETING_BASE}/api/agpk/sources"
else
  REG_URL="${AGPK_API_BASE}/share/v1/agpk/sources"
  LIST_URL="${AGPK_API_BASE}/share/v1/agpk/sources"
fi

log() { echo "$*" | tee -a "$OUT_DIR/run.log"; }
fail() { log "FAIL: $*"; exit 1; }
blocked() { log "BLOCKED: $*"; exit 2; }

# health
if ! curl -fsS --max-time 5 "${AGPK_API_BASE%/}/health" -o "$OUT_DIR/health.txt" 2>/dev/null \
  && ! curl -fsS --max-time 5 "${AGPK_API_BASE}/share/v1/agpk/health" -o "$OUT_DIR/health.txt" 2>/dev/null; then
  if [[ "$USE_WEBSITE" == "1" ]]; then
    log "share direct health skip; using website proxy only"
  else
    blocked "AGPK public API not reachable at $AGPK_API_BASE (deploy first)"
  fi
fi

SHA="$(printf 'a%.0s' {1..64})"
# SSRF
SSRF_CODE="$(curl -sS -o "$OUT_DIR/ssrf.json" -w '%{http_code}' -X POST "$REG_URL" \
  -H 'content-type: application/json' \
  -d "{\"package_id\":\"ssrf.test\",\"name\":\"ssrf\",\"version\":\"0.0.1\",\"summary\":\"x\",\"vendor_name\":\"x\",\"download_uri\":\"http://127.0.0.1/x\",\"sha256\":\"$SHA\"}" || true)"
echo "$SSRF_CODE" >"$OUT_DIR/ssrf_http_code.txt"
if [[ "$SSRF_CODE" == "200" || "$SSRF_CODE" == "201" ]]; then
  fail "SSRF local URI must not register (got $SSRF_CODE)"
fi
log "OK ssrf rejected HTTP $SSRF_CODE"

# 良性登记需要公网可达工件；无则 blocked 而非假 PASS
SAMPLE_URI="${AGPK_SMOKE_DOWNLOAD_URI:-}"
SAMPLE_SHA="${AGPK_SMOKE_SHA256:-}"
if [[ -z "$SAMPLE_URI" || -z "$SAMPLE_SHA" ]]; then
  blocked "set AGPK_SMOKE_DOWNLOAD_URI + AGPK_SMOKE_SHA256 for full e2e install chain (coding done; need hosted artifact after deploy)"
fi

REG_BODY="$(curl -sS -X POST "$REG_URL" -H 'content-type: application/json' -d "{
  \"package_id\": \"org.agentnet.smoke.share\",
  \"name\": \"Share Smoke\",
  \"version\": \"1.0.0\",
  \"summary\": \"I1 e2e\",
  \"vendor_name\": \"AgentNet\",
  \"download_uri\": \"$SAMPLE_URI\",
  \"sha256\": \"$SAMPLE_SHA\"
}")"
echo "$REG_BODY" >"$OUT_DIR/register.json"
RID="$(echo "$REG_BODY" | python3 -c "import sys,json; d=json.load(sys.stdin); print(d.get('registration_id') or d.get('source',{}).get('registration_id') or '')" 2>/dev/null || true)"
[[ -n "$RID" ]] || fail "no registration_id in register response"

log "registered $RID — wait worker probe+scan (up to 180s)"
DEADLINE=$((SECONDS + 180))
VISIBLE=0
while (( SECONDS < DEADLINE )); do
  LIST="$(curl -sS "$LIST_URL" || true)"
  echo "$LIST" >"$OUT_DIR/list.json"
  if echo "$LIST" | grep -q "$RID"; then
    VISIBLE=1
    break
  fi
  sleep 5
done
[[ "$VISIBLE" -eq 1 ]] || fail "registration not discoverable after probe window: $RID"

if [[ "${SKIP_INSTALL:-0}" == "1" ]]; then
  log "SKIP_INSTALL=1 — list OK"
  exit 0
fi

export AGENTX_HOME="${AGENTX_HOME:-$(mktemp -d /tmp/agpk-share-home.XXXXXX)}"
export AGPK_SHARE_SOURCES_URL="$LIST_URL"
mkdir -p "$AGENTX_HOME/agpk"

if [[ -n "${AGENTX_BIN:-}" ]]; then
  AX=("$AGENTX_BIN")
else
  AX=(cargo run -q -p agentx-cli --manifest-path "$ROOT/Cargo.toml" --)
fi

"${AX[@]}" agpk list-options >"$OUT_DIR/list-options.txt" 2>&1 || true
grep -q "$RID\|Share Smoke\|org.agentnet.smoke.share" "$OUT_DIR/list-options.txt" \
  || fail "list-options missing share source"

if [[ "${SKIP_INSTALL:-0}" != "1" ]]; then
  "${AX[@]}" agpk install "share:agpk/${RID}@1.0.0" -y --local-prompt >"$OUT_DIR/install.txt" 2>&1 \
    || fail "install share: failed (see install.txt)"
  log "OK install share:agpk/${RID}@1.0.0"
fi

log "I1 PASS"
echo PASS >"$OUT_DIR/RESULT.txt"
exit 0
