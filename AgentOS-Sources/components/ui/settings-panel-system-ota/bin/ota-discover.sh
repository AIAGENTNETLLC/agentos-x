#!/bin/sh
# AgentOS · OTA discover (T11+) — user-space + system notify bus.
# 1) Prefer system bus: agentx notify poll → $AGENTX_HOME/notify/inbox.json
# 2) Fallback: CDN compare + notify-send (when agentx not yet on PATH)
# UI reads GET /api/v1/ax/notify — not this script.
set -eu
export PATH="/usr/local/bin:/usr/bin:/bin:${PATH:-}"
export AGENTX_HOME="${AGENTX_HOME:-/opt/agentx}"

# ── 主路径：系统通知总线 ──────────────────────────────────────
if command -v agentx >/dev/null 2>&1; then
  if agentx notify poll >/tmp/agentos-notify-poll.json 2>/tmp/agentos-notify-poll.err; then
    # 可选桌面 toast：有未读 system_update 时提醒（总线已有条目，UI 应订阅 API）
    UNREAD=$(python3 -c 'import json;print(json.load(open("/tmp/agentos-notify-poll.json")).get("unread_count",0))' 2>/dev/null || echo 0)
    ENQ=$(python3 -c 'import json;d=json.load(open("/tmp/agentos-notify-poll.json"));print(int(d.get("runtime_enqueued") or d.get("base_enqueued") or 0))' 2>/dev/null || echo 0)
    if [ "${ENQ:-0}" != "0" ] || [ "${UNREAD:-0}" != "0" ]; then
      TITLE="系统更新"
      BODY="有可用更新。打开 设置 → 系统更新，或查看通知中心。"
      if command -v notify-send >/dev/null 2>&1; then
        notify-send -a AgentOS -u normal -i software-update-available \
          "$TITLE" "$BODY" 2>/dev/null || true
      fi
    fi
    exit 0
  fi
fi

# ── 回落：无 agentx 时的 CDN 探测 + toast（不写 inbox）────────
BASE="${AGENTOS_OTA_BASE_URL:-https://downloads.aiagentnet.cloud/ota}"
PRODUCT="${AGENTOS_OTA_PRODUCT:-agentx-runtime}"
CHANNEL="${AGENTOS_OTA_CHANNEL:-stable}"
INDEX_URL="${BASE}/${PRODUCT}/${CHANNEL}/latest.json"
STAMP_DIR="${XDG_CACHE_HOME:-$HOME/.cache}/agentos-ota"
STAMP="$STAMP_DIR/last-notified-version"
mkdir -p "$STAMP_DIR"

LOCAL=""
for vf in /opt/agentx/version /etc/agentx/version; do
  if [ -f "$vf" ]; then
    LOCAL=$(tr -d ' \n\r\t' <"$vf" 2>/dev/null || true)
    [ -n "$LOCAL" ] && break
  fi
done

TMP=$(mktemp)
if ! curl -fsSL --max-time 25 -o "$TMP" "$INDEX_URL" 2>/dev/null; then
  rm -f "$TMP"
  exit 0
fi
REMOTE=$(python3 -c 'import json,sys;print(json.load(open(sys.argv[1])).get("version",""))' "$TMP" 2>/dev/null || true)
rm -f "$TMP"
[ -n "$REMOTE" ] || exit 0
[ -n "$LOCAL" ] || exit 0
[ "$REMOTE" = "$LOCAL" ] && exit 0

if [ -f "$STAMP" ] && [ "$(cat "$STAMP" 2>/dev/null)" = "$REMOTE" ]; then
  exit 0
fi

TITLE="系统更新"
BODY="有可用更新 ${REMOTE}（本机 ${LOCAL}）。打开 设置 → 系统更新。"
if command -v notify-send >/dev/null 2>&1; then
  notify-send -a AgentOS -u normal -i software-update-available \
    "$TITLE" "$BODY" 2>/dev/null || true
fi
printf '%s\n' "$REMOTE" >"$STAMP"
exit 0
