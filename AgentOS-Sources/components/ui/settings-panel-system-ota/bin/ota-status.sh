#!/bin/sh
# AgentOS UI · OTA status 0.4.10 — human progress for settings panel
# Reads primary progress + user fallbacks (no sudo). Never needs elevation.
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

API="${AGENTX_API_BASE:-http://127.0.0.1:18086}"
BASE="${AGENTOS_OTA_BASE_URL:-https://downloads.aiagentnet.cloud/ota}"
PRODUCT="${AGENTOS_OTA_PRODUCT:-agentx-runtime}"
CHANNEL="${AGENTOS_OTA_CHANNEL:-stable}"
SESS_USER="${USER:-$(id -un 2>/dev/null || echo agentx)}"
export AGENTOS_OTA_PROGRESS_OWNER="$SESS_USER"

api_json=""
if command -v curl >/dev/null 2>&1; then
  api_json=$(curl -fsS --max-time 8 "${API}/api/v1/ax/ota/status" 2>/dev/null || true)
fi

prog_path=$(ota_progress_resolve_readable)
prog_json=""
if [ -n "$prog_path" ] && [ -f "$prog_path" ]; then
  prog_json=$(cat "$prog_path" 2>/dev/null || true)
fi

if command -v python3 >/dev/null 2>&1; then
  python3 - "$api_json" "$prog_json" "$BASE" "$PRODUCT" "$CHANNEL" "${prog_path:-}" <<'PY'
import json, sys
api_raw, prog_raw, base, product, channel, prog_path = sys.argv[1:7]

PHASE_ZH = {
  "idle": "空闲",
  "ready": "就绪",
  "starting": "正在准备更新…",
  "checking": "正在检查更新…",
  "downloading": "正在下载更新…",
  "elevating": "请输入管理员密码以继续…",
  "applying": "正在安装更新…",
  "verifying": "正在验证更新…",
  "restarting": "即将完成…",
  "completed": "更新完成",
  "failed": "更新未完成",
  "blocked": "暂时无法更新",
}

def is_tech(s: str) -> bool:
  if not s:
    return True
  low = s.lower()
  bad = (
    "sudo", "pkexec", "privileged", "/tmp/", "/usr/", "agentx-",
    "latest.json", "curl", "exit ", "http://", "https://", "elev:",
    "fetch ", "apply ", "log", "source_missing", "check_failed",
  )
  return any(b in low for b in bad)

out = {
  "source": {"base_url": base, "product": product, "channel": channel},
  "ui_mode": "progress_bar",
  "progress_path": prog_path or None,
}
if api_raw.strip():
  try:
    out["api"] = json.loads(api_raw)
  except Exception:
    pass
p = {}
if prog_raw.strip():
  try:
    p = json.loads(prog_raw)
    out["progress"] = p
  except Exception:
    p = {}

phase = p.get("phase") or "idle"
pct = p.get("percent")
try:
  pct = int(pct) if pct is not None else 0
except Exception:
  pct = 0
pct = max(0, min(100, pct))

raw_msg = (p.get("human_message") or p.get("message") or "").strip()
if is_tech(raw_msg):
  human = PHASE_ZH.get(phase, "正在更新…")
else:
  human = raw_msg or PHASE_ZH.get(phase, "正在更新…")

if p.get("ok") is True or phase == "completed":
  apply_state = "completed"
  human = human if human and not is_tech(human) else "更新完成"
  pct = 100
elif phase in ("failed", "blocked"):
  apply_state = phase
  if is_tech(human):
    human = "更新未完成" if phase == "failed" else "暂时无法更新"
elif phase in (None, "", "idle", "ready"):
  apply_state = "idle"
  human = "空闲"
  pct = 0
else:
  apply_state = "in_progress"

# update_available: for apply-button accent (suggested-action)
update_available = False
local_v = ""
remote_v = ""
try:
  import os
  for vf in (
    "/opt/agentx/version",
    "/etc/agentx/version",
    os.path.expanduser("~/.agentx/version"),
  ):
    if os.path.isfile(vf):
      local_v = open(vf).read().strip().replace("\n", "")
      if local_v:
        break
except Exception:
  pass
api = out.get("api") or {}
remote_v = (
  api.get("latest_version")
  or api.get("version")
  or (api.get("release") or {}).get("version")
  or ""
)
if not remote_v and isinstance(api.get("update_available"), bool):
  update_available = bool(api.get("update_available"))
elif remote_v and local_v and remote_v != local_v:
  update_available = True
elif remote_v and not local_v:
  update_available = True
if apply_state == "completed" or phase == "completed":
  update_available = False
if apply_state == "in_progress":
  update_available = False
# retry: failed/blocked → allow accent
if apply_state in ("failed", "blocked"):
  update_available = True

out["phase"] = phase
out["percent"] = pct
out["message"] = human
out["human_message"] = human
out["apply_state"] = apply_state
out["update_available"] = update_available
out["local_version"] = local_v or None
out["remote_version"] = remote_v or None
# UI: suggested-action only when update_available
out["apply_button"] = {
  "suggested_action": update_available,
  "sensitive": apply_state != "in_progress",
  "label": "立即更新" if update_available else "立即更新",
}
out["progress_bar"] = {
  "visible": apply_state == "in_progress" or phase in (
    "downloading", "applying", "elevating", "starting", "checking", "verifying"
  ),
  "value": pct / 100.0,
  "percent": pct,
  "text": human,
  "indeterminate": phase in ("elevating", "checking") and pct < 20,
}
# After completed: hide bar so UI is clean (not stuck full red progress)
if apply_state == "completed" or phase == "completed":
  out["progress_bar"]["visible"] = False
print(json.dumps(out, ensure_ascii=False))
PY
  ota_msg status_ok >&2 || true
  exit 0
fi

printf '{"phase":"idle","percent":0,"message":"空闲","human_message":"空闲","apply_state":"idle","ui_mode":"progress_bar","progress_bar":{"visible":false,"value":0,"percent":0,"text":"空闲"}}\n'
