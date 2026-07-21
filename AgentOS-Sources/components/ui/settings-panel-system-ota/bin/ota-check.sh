#!/bin/sh
# AgentOS UI · OTA check 0.4.11
# User-space only — NO elevation, NO sudo -n true.
# Prefer CDN latest.json; compare local /opt|/etc/agentx/version.
# Exit: 0=ok, 2=blocked/source_missing, 1=hard error
set -eu
_script=$0
while [ -L "$_script" ]; do
  _dir=$(CDPATH= cd -- "$(dirname "$_script")" && pwd)
  _link=$(readlink "$_script")
  case "$_link" in
    /*) _script=$_link ;;
    *) _script=$_dir/$_link ;;
  esac
done
HERE=$(CDPATH= cd -- "$(dirname "$_script")" && pwd)
# shellcheck source=/dev/null
. "$HERE/ota-i18n.sh"
# shellcheck source=/dev/null
. "$HERE/ota-progress-lib.sh"

export PATH="/usr/local/bin:/usr/bin:/bin:${PATH:-}"
API="${AGENTX_API_BASE:-http://127.0.0.1:18086}"
BASE="${AGENTOS_OTA_BASE_URL:-https://downloads.aiagentnet.cloud/ota}"
PRODUCT="${AGENTOS_OTA_PRODUCT:-agentx-runtime}"
CHANNEL="${AGENTOS_OTA_CHANNEL:-stable}"
INDEX_URL="${BASE}/${PRODUCT}/${CHANNEL}/latest.json"
OUT_JSON="${AGENTOS_OTA_CHECK_JSON:-/tmp/agentos-ota-check.json}"
export AGENTOS_OTA_PROGRESS="${AGENTOS_OTA_PROGRESS:-/tmp/agentos-ota-progress.json}"
SESS_USER="${USER:-$(id -un 2>/dev/null || echo agentx)}"
export AGENTOS_OTA_PROGRESS_OWNER="$SESS_USER"

local_version() {
  for _vf in /opt/agentx/version /etc/agentx/version "${AGENTX_HOME:-/opt/agentx}/version"; do
    if [ -f "$_vf" ]; then
      tr -d ' \n\r\t' <"$_vf" 2>/dev/null && return 0
    fi
  done
  printf ''
}

if ! command -v curl >/dev/null 2>&1; then
  ota_msg curl_required >&2
  echo '{"error":"curl_required","human_message":"缺少 curl"}'
  exit 1
fi

ota_progress_write checking "正在检查更新…" 15 || true
LOCAL_V=$(local_version)

# 1) CDN first
if curl -fsSL --max-time 30 -o "$OUT_JSON" "$INDEX_URL" 2>/dev/null; then
  if command -v python3 >/dev/null 2>&1; then
    python3 - "$OUT_JSON" "$LOCAL_V" <<'PY'
import json,sys
path, local = sys.argv[1], sys.argv[2].strip()
d=json.load(open(path))
ver=str(d.get("version") or "?")
build=d.get("build","?")
notes=str(d.get("notes",""))[:80]
avail = bool(local) and ver != local and ver != "?"
if not local:
    avail = True  # unknown local → report remote as available to investigate
d["latest_version"]=ver
d["local_version"]=local or None
d["update_available"]=avail
d["source"]="cdn"
json.dump(d, open(path,"w"), ensure_ascii=False)
print("远端 %s build %s · %s"%(ver, build, notes))
if local:
    print("本机 %s"%local)
if avail:
    print("有可用更新")
else:
    print("已是最新")
print(d.get("download_url",""))
print(json.dumps({"ok":True,"version":ver,"local_version":local or None,"update_available":avail,"source":"cdn","human_message":("有可用更新" if avail else "已是最新")}, ensure_ascii=False))
PY
  else
    echo "远端索引已获取"
    cat "$OUT_JSON"
  fi
  ota_progress_write checking "已获取发布信息" 25 || true
  ota_msg check_ok >&2
  exit 0
fi

# 2) API fallback
code=$(curl -sS -o "$OUT_JSON" -w "%{http_code}" --max-time 20 \
  "${API}/api/v1/ax/ota/check" 2>/dev/null || echo "000")
case "$code" in
  200)
    if grep -q '"blocked"[[:space:]]*:[[:space:]]*true' "$OUT_JSON" 2>/dev/null; then
      ota_progress_write blocked "暂时无法检查更新" 0 false "source_missing" || true
      ota_msg source_missing >&2
      cat "$OUT_JSON"
      echo
      exit 2
    fi
    if command -v python3 >/dev/null 2>&1; then
      python3 - "$OUT_JSON" "$LOCAL_V" <<'PY' 2>/dev/null || true
import json,sys
d=json.load(open(sys.argv[1]))
local=sys.argv[2].strip()
ver=d.get("latest_version") or d.get("version") or (d.get("release") or {}).get("version")
build=d.get("build") or (d.get("release") or {}).get("build")
notes=d.get("notes") or d.get("message") or ""
if ver:
  print("远端 %s build %s · %s"%(ver, build if build is not None else "?", str(notes)[:80]))
if local:
  print("本机 %s"%local)
  d["update_available"] = str(ver) != local
else:
  d["update_available"] = d.get("update_available", True)
d["local_version"]=local or None
json.dump(d, open(sys.argv[1],"w"), ensure_ascii=False)
if d.get("update_available"):
  print("有可用更新")
else:
  print("已是最新")
PY
    fi
    cat "$OUT_JSON"
    echo
    ota_progress_write checking "已获取发布信息" 25 || true
    ota_msg check_ok >&2
    exit 0
    ;;
esac

ota_progress_write failed "暂时无法检查更新" 0 false "check_failed" || true
ota_msg check_err >&2
echo "{\"error\":\"check_failed\",\"api_http\":\"$code\",\"index\":\"$INDEX_URL\",\"human_message\":\"暂时无法检查更新\"}"
exit 1
