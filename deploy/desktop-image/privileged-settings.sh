#!/bin/bash
# AgentOS X privileged settings helper (root only).
# Invoked via: sudo -n /usr/local/lib/agentos-x/privileged-settings <verb> [args…]
# Polkit/sudoers: agentx NOPASSWD for this path only.
set -euo pipefail

if [[ "$(id -u)" -ne 0 ]]; then
  echo "privileged-settings: must run as root" >&2
  exit 1
fi

export AGENTX_SETTINGS_DIRECT=1
export AGENTX_HOME="${AGENTX_HOME:-/opt/agentx}"
# Desktop default network backend = NetworkManager (matches bake)
export AGENTX_NETWORK_BACKEND="${AGENTX_NETWORK_BACKEND:-network_manager}"

AGENTX_BIN="${AGENTX_BIN:-/usr/local/bin/agentx}"
if [[ ! -x "$AGENTX_BIN" ]]; then
  AGENTX_BIN="$(command -v agentx || true)"
fi
if [[ -z "${AGENTX_BIN}" || ! -x "$AGENTX_BIN" ]]; then
  echo "privileged-settings: agentx binary not found" >&2
  exit 1
fi

usage() {
  cat >&2 <<'EOF'
usage: privileged-settings <verb> [args]
  apply-network-dhcp
  apply-network-static --ip IP --prefix-len N --gateway GW [--dns DNS ...]
  ssh-enable
  ssh-restart
  ssh-disable
  set-hostname --name NAME
  set-timezone --tz TZ
  firewall-apply
  set-language --language zh-CN|en
  ota-apply [--to-version V --package PATH --ota-manifest PATH]
             (root path for system OTA + UI; same as CLI agentx upgrade)
EOF
  exit 2
}

[[ $# -ge 1 ]] || usage
verb="$1"
shift

case "$verb" in
  apply-network-dhcp)
    exec "$AGENTX_BIN" settings apply-network --mode dhcp
    ;;
  apply-network-static)
    # pass remaining: --ip --prefix-len --gateway --dns*
    exec "$AGENTX_BIN" settings apply-network --mode static "$@"
    ;;
  ssh-enable)
    exec "$AGENTX_BIN" settings ssh-enable
    ;;
  ssh-restart)
    # prefer dedicated CLI; fallback systemctl
    if "$AGENTX_BIN" settings ssh-restart 2>/dev/null; then
      exit 0
    fi
    unit=ssh
    systemctl cat sshd.service >/dev/null 2>&1 && unit=sshd
    # ensure product drop-in
    mkdir -p /etc/ssh/sshd_config.d
    cat >/etc/ssh/sshd_config.d/99-agentos-x-ssh.conf <<'CONF'
# AgentOS X product defaults
PasswordAuthentication yes
KbdInteractiveAuthentication yes
PermitRootLogin yes
PubkeyAuthentication yes
UsePAM yes
CONF
    chmod 644 /etc/ssh/sshd_config.d/99-agentos-x-ssh.conf
    systemctl restart "$unit"
    systemctl is-active --quiet "$unit"
    ;;
  ssh-disable)
    exec "$AGENTX_BIN" settings ssh-disable
    ;;
  set-hostname)
    exec "$AGENTX_BIN" settings set-hostname "$@"
    ;;
  set-timezone)
    exec "$AGENTX_BIN" settings set-timezone "$@"
    ;;
  firewall-apply)
    exec "$AGENTX_BIN" settings firewall-apply
    ;;
  set-language)
    exec "$AGENTX_BIN" settings set-language "$@"
    ;;
  ota-apply)
    # Unified system OTA (runtime package + system-ui install inside tar apply).
    # Called via: sudo -n privileged-settings ota-apply [...]
    # Does NOT pkill control-center. Writes progress if AGENTOS_OTA_PROGRESS set.
    PROGRESS="${AGENTOS_OTA_PROGRESS:-/tmp/agentos-ota-progress.json}"
    WORKDIR="${AGENTOS_OTA_WORKDIR:-/tmp/agentos-ota}"
    BASE="${AGENTOS_OTA_BASE_URL:-https://downloads.aiagentnet.cloud/ota}"
    PRODUCT="${AGENTOS_OTA_PRODUCT:-agentx-runtime}"
    CHANNEL="${AGENTOS_OTA_CHANNEL:-stable}"
    INDEX_URL="${BASE}/${PRODUCT}/${CHANNEL}/latest.json"
    progress() {
      phase="$1"; msg="$2"; pct="${3:-0}"; ok="${4:-}"
      ts=$(date -u +%Y-%m-%dT%H:%M:%SZ 2>/dev/null || date)
      if [[ -n "$ok" ]]; then
        printf '{"phase":"%s","message":"%s","percent":%s,"updated_at":"%s","ok":%s}\n' \
          "$phase" "$msg" "$pct" "$ts" "$ok" >"$PROGRESS"
      else
        printf '{"phase":"%s","message":"%s","percent":%s,"updated_at":"%s"}\n' \
          "$phase" "$msg" "$pct" "$ts" >"$PROGRESS"
      fi
      echo "privileged-settings ota-apply: $phase — $msg" >&2
    }
    to_version=""
    package=""
    ota_manifest=""
    ensure_ui_only=0
    while [[ $# -gt 0 ]]; do
      case "$1" in
        --to-version) to_version="${2:-}"; shift 2 ;;
        --package) package="${2:-}"; shift 2 ;;
        --ota-manifest) ota_manifest="${2:-}"; shift 2 ;;
        --ensure-ui-only) ensure_ui_only=1; shift ;;
        *) echo "privileged-settings ota-apply: unknown arg $1" >&2; shift ;;
      esac
    done
    mkdir -p "$WORKDIR"
    if [[ -z "$package" || -z "$ota_manifest" ]]; then
      progress downloading "fetch CDN latest.json" 25
      curl -fsSL --max-time 60 -o "$WORKDIR/latest.json" "$INDEX_URL"
      ota_manifest="$WORKDIR/latest.json"
      to_version=$(python3 -c 'import json;print(json.load(open("'"$WORKDIR"'/latest.json"))["version"])')
      url=$(python3 -c 'import json;print(json.load(open("'"$WORKDIR"'/latest.json"))["download_url"])')
      package="$WORKDIR/agentx-${to_version}.tar.gz"
      progress downloading "fetch artifact $to_version" 40
      curl -fsSL --max-time 900 -o "$package" "$url"
    fi
    [[ -n "$to_version" ]] || to_version=$(python3 -c 'import json;print(json.load(open("'"$ota_manifest"'"))["version"])')
    progress applying "agentx upgrade $to_version" 60
    # Root: agentx upgrade 应齐套 apply；旧 binary 可能漏 control-center/system-ui → 下方强制补齐
    set +e
    env AGENTX_HOME="$AGENTX_HOME" AGENTOS_OTA_VERSION="$to_version" \
      "$AGENTX_BIN" upgrade \
      --to-version "$to_version" \
      --package "$package" \
      --ota-manifest "$ota_manifest"
    up_rc=$?
    set -e
    # ── 强制齐套落盘（UI 交接 §〇；幂等；不依赖旧 UpgradeExecutor）──────────────
    progress applying_ui "force control-center + system-ui from package" 75
    STAGE="${WORKDIR}/ota-extract-${to_version}"
    rm -rf "$STAGE"
    mkdir -p "$STAGE"
    tar -xzf "$package" -C "$STAGE"
    if [[ -x "$STAGE/control-center/install.sh" ]]; then
      env AGENTOS_OTA_VERSION="$to_version" bash "$STAGE/control-center/install.sh" \
        || { progress failed "control-center install failed" 0 false; exit 1; }
    elif [[ -x "$STAGE/control-center/opt/agentos-control-center/bin/agentos-control-center" ]]; then
      mkdir -p /opt
      rsync -a --delete "$STAGE/control-center/opt/agentos-control-center/" /opt/agentos-control-center/
    fi
    if [[ -x "$STAGE/system-ui/install.sh" ]]; then
      env AGENTOS_OTA_VERSION="$to_version" bash "$STAGE/system-ui/install.sh" \
        || { progress failed "system-ui install failed" 0 false; exit 1; }
    fi
    if [[ -x "$STAGE/bin/agentx" ]]; then
      install -m 755 "$STAGE/bin/agentx" "${AGENTX_HOME}/bin/agentx"
      install -m 755 "$STAGE/bin/agentx" /usr/local/bin/agentx 2>/dev/null || true
    fi
    printf '%s\n' "$to_version" >"${AGENTX_HOME}/runtime.version"
    printf '%s\n' "$to_version" >"${AGENTX_HOME}/version"
    # 验收：包内有 CC 则 live 必须在
    if [[ -d "$STAGE/control-center" ]] && [[ ! -x /opt/agentos-control-center/bin/agentos-control-center ]]; then
      progress failed "control-center in package but not installed" 0 false
      exit 1
    fi
    # Soft restart API/daemon so web/html and services pick up (do not kill control-center)
    progress restarting "restart agentx-api / agentx-daemon" 90
    systemctl restart agentx-api 2>/dev/null || true
    systemctl restart agentx-daemon 2>/dev/null || true
    systemctl restart agentnet-agentx 2>/dev/null || true
    if [[ "$up_rc" -ne 0 ]]; then
      # agentx upgrade 失败但强制齐套成功 → 仍算 apply 成功（旧 executor 半包）
      progress completed "OTA $to_version completed (force-ui path; agentx upgrade rc=$up_rc)" 100 true
    else
      progress completed "OTA $to_version completed" 100 true
    fi
    echo "{\"ok\":true,\"version\":\"$to_version\",\"path\":\"privileged-settings ota-apply\",\"ensure_ui_only\":$ensure_ui_only,\"agentx_upgrade_rc\":$up_rc}"
    ;;
  *)
    usage
    ;;
esac
