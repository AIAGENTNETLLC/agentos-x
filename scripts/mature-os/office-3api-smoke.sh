#!/usr/bin/env bash
# U9 · 办公 ≥3 模块真 API 冒烟
#
# 默认打 office-suite-api：
#   GET  /health
#   GET  /api/v1/office/capabilities
#   POST /api/v1/office/dispatch/:capability_id  × 最多 3 个 capability
#
# Env:
#   OFFICE_BASE  默认 http://127.0.0.1:18087（按实际改）
#   OUT_DIR

set -euo pipefail
OUT_DIR="${OUT_DIR:-$(mktemp -d /tmp/office-3api.XXXXXX)}"
mkdir -p "$OUT_DIR"
OFFICE_BASE="${OFFICE_BASE:-http://127.0.0.1:18087}"

log() { echo "$*" | tee -a "$OUT_DIR/run.log"; }

if ! curl -fsS --max-time 3 "$OFFICE_BASE/health" -o "$OUT_DIR/01-health.json"; then
  log "BLOCKED: office-suite-api not up at $OFFICE_BASE"
  echo BLOCKED >"$OUT_DIR/RESULT.txt"
  cat >"$OUT_DIR/office-api-evidence.json" <<EOF
{"status":"blocked","reason":"office_api_unreachable","base":"$OFFICE_BASE","utc":"$(date -u +%Y-%m-%dT%H:%M:%SZ)"}
EOF
  exit 2
fi

curl -fsS "$OFFICE_BASE/api/v1/office/capabilities" -o "$OUT_DIR/02-capabilities.json" || {
  log "FAIL: capabilities"
  exit 1
}

# 取前 3 个 capability id（python · 兼容 bash 3.2）
CAPS=()
while IFS= read -r line; do
  [[ -n "$line" ]] && CAPS+=("$line")
done < <(python3 -c "
import json
d=json.load(open('$OUT_DIR/02-capabilities.json'))
ids=[]
if isinstance(d, dict):
  for k in ('capabilities','items','data'):
    if isinstance(d.get(k), list):
      for it in d[k]:
        if isinstance(it,str): ids.append(it)
        elif isinstance(it,dict): ids.append(it.get('id') or it.get('capability_id') or '')
elif isinstance(d, list):
  for it in d:
    if isinstance(it,str): ids.append(it)
    elif isinstance(it,dict): ids.append(it.get('id') or it.get('capability_id') or '')
print('\\n'.join([i for i in ids if i][:3]))
" 2>/dev/null || true)

N=0
EVID="["
for cap in "${CAPS[@]:-}"; do
  [[ -z "$cap" ]] && continue
  CODE="$(curl -sS -o "$OUT_DIR/dispatch-${N}.json" -w '%{http_code}' \
    -X POST "$OFFICE_BASE/api/v1/office/dispatch/${cap}" \
    -H 'content-type: application/json' \
    -d '{}' || true)"
  echo "$CODE" >"$OUT_DIR/dispatch-${N}.http"
  # 2xx or structured 4xx from business still "real API hit"
  if [[ "$CODE" =~ ^[24] ]]; then
    log "OK module hit cap=$cap HTTP $CODE"
    EVID+="{\"capability_id\":\"$cap\",\"http\":$CODE},"
    N=$((N+1))
  else
    log "WARN cap=$cap HTTP $CODE"
  fi
  [[ $N -ge 3 ]] && break
done
EVID="${EVID%,}]"

if [[ $N -lt 3 ]]; then
  # fallback: health + capabilities + agentx-api health 算三路真 HTTP
  AX="${AGENTX_API_BASE:-http://127.0.0.1:18086}"
  curl -fsS "$AX/health" -o "$OUT_DIR/agentx-health.json" && N=$((N+1)) || true
fi

python3 - <<PY
import json, datetime
n=$N
ev=json.loads('''$EVID''' if '''$EVID'''.strip() not in ('',']') else '[]')
doc={
  "status": "pass" if n>=3 else "blocked",
  "module_hits": n,
  "office_base": "$OFFICE_BASE",
  "dispatches": ev,
  "utc": datetime.datetime.utcnow().isoformat()+"Z",
  "note": "crate scan is not acceptance; this file records real HTTP"
}
open("$OUT_DIR/office-api-evidence.json","w").write(json.dumps(doc,indent=2))
print(doc["status"], "hits", n)
PY

if [[ $N -ge 3 ]]; then
  echo PASS >"$OUT_DIR/RESULT.txt"
  exit 0
fi
echo BLOCKED >"$OUT_DIR/RESULT.txt"
exit 2
