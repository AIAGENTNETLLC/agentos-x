#!/bin/bash
# AgentOS X · Office vault 装机/首启收口（FIXPLAN A2/A4）
# 在 office-suite-api 之前运行（root）：纠 office.key 属主、预建 vault 目录。
# 禁止轮转已有 office.key（会丢密文 vault）。
set -euo pipefail

KEY="${AGENTOS_OFFICE_KEY_PATH:-/etc/agentx/office.key}"
ENC_DIR="${AGENTOS_OFFICE_ENC_DIR:-/var/lib/agentx/office-enc}"
AGENTX_HOME="${AGENTX_HOME:-/opt/agentx}"

mkdir -p /etc/agentx /var/lib/agentx "$ENC_DIR" "$AGENTX_HOME" \
  /etc/agentx/office /opt/agentx/office \
  /run/agentx/office-mount /run/agentx/office-pg 2>/dev/null || true

# 属主：尽量 agentx（用户尚未创建时跳过 chown）
if getent passwd agentx >/dev/null 2>&1; then
  chown agentx:agentx /etc/agentx /var/lib/agentx "$ENC_DIR" "$AGENTX_HOME" 2>/dev/null || true
  chown -R agentx:agentx /etc/agentx/office /opt/agentx/office /run/agentx 2>/dev/null || true
  if [ -f "$KEY" ]; then
    chown agentx:agentx "$KEY" 2>/dev/null || true
    chmod 0600 "$KEY" 2>/dev/null || true
  fi
else
  # 仅纠 mode
  if [ -f "$KEY" ]; then
    chmod 0600 "$KEY" 2>/dev/null || true
  fi
fi

# 不在此生成 key：由 office-suite-api(agentx) 或 load_or_generate 生成，避免 root 再写死属主。
# 若 key 已是 root:root，上面 chown 已纠。

if ! command -v gocryptfs >/dev/null 2>&1; then
  echo "WARN: gocryptfs not in PATH — Office vault will fail until package installed" >&2
fi

exit 0
