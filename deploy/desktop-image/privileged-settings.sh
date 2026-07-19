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
    # Session owner for progress file (panel runs as user; we often run as root)
    PROGRESS_OWNER="${AGENTOS_OTA_PROGRESS_OWNER:-${SUDO_USER:-}}"
    if [[ -z "$PROGRESS_OWNER" && -n "${PKEXEC_UID:-}" ]]; then
      PROGRESS_OWNER="$(getent passwd "$PKEXEC_UID" 2>/dev/null | cut -d: -f1 || true)"
    fi
    if [[ -z "$PROGRESS_OWNER" ]]; then
      PROGRESS_OWNER="agentx"
    fi
    progress_fix_owner() {
      # sticky /tmp: root-owned 0644 progress → user UI cannot replace → raw cp error in status
      chmod 666 "$PROGRESS" 2>/dev/null || true
      if [[ -n "${PROGRESS_OWNER:-}" ]] && id "$PROGRESS_OWNER" >/dev/null 2>&1; then
        chown "${PROGRESS_OWNER}:" "$PROGRESS" 2>/dev/null || true
        chmod 664 "$PROGRESS" 2>/dev/null || chmod 666 "$PROGRESS" 2>/dev/null || true
      fi
    }
    progress() {
      phase="$1"; msg="$2"; pct="${3:-0}"; ok="${4:-}"
      ts=$(date -u +%Y-%m-%dT%H:%M:%SZ 2>/dev/null || date)
      tmp="${PROGRESS}.tmp.$$"
      if [[ -n "$ok" ]]; then
        printf '{"phase":"%s","message":"%s","percent":%s,"updated_at":"%s","ok":%s}\n' \
          "$phase" "$msg" "$pct" "$ts" "$ok" >"$tmp"
      else
        printf '{"phase":"%s","message":"%s","percent":%s,"updated_at":"%s"}\n' \
          "$phase" "$msg" "$pct" "$ts" >"$tmp"
      fi
      rm -f "$PROGRESS" 2>/dev/null || true
      mv -f "$tmp" "$PROGRESS" 2>/dev/null || cat "$tmp" >"$PROGRESS"
      rm -f "$tmp" 2>/dev/null || true
      progress_fix_owner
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

    # ── 鸡生蛋：盘上 privileged-settings 可能是旧版（无 force 盖戳）────────
    # 从本发包抽出新 entry 并 re-exec 一次，保证走齐套+终态 version 逻辑
    if [[ "${AGENTOS_OTA_REEXEC:-0}" != "1" ]]; then
      BOOT_DIR="${WORKDIR}/ota-boot-${to_version}"
      rm -rf "$BOOT_DIR"
      mkdir -p "$BOOT_DIR"
      if tar -xzf "$package" -C "$BOOT_DIR" ./system-ui/lib/privileged-settings 2>/dev/null \
        && [[ -f "$BOOT_DIR/system-ui/lib/privileged-settings" ]]; then
        chmod 755 "$BOOT_DIR/system-ui/lib/privileged-settings"
        progress elevating "re-exec package privileged-settings (anti chicken-egg)" 50
        exec env AGENTOS_OTA_REEXEC=1 AGENTX_HOME="$AGENTX_HOME" \
          AGENTOS_OTA_PROGRESS="$PROGRESS" AGENTOS_OTA_WORKDIR="$WORKDIR" \
          "$BOOT_DIR/system-ui/lib/privileged-settings" ota-apply \
          --to-version "$to_version" \
          --package "$package" \
          --ota-manifest "$ota_manifest"
      fi
    fi

    progress applying "agentx upgrade $to_version" 60
    # 始终带 AGENTOS_OTA_VERSION：旧 agentx 不传 env 时，子进程 system-ui-install 仍可从继承拿到
    set +e
    env AGENTX_HOME="$AGENTX_HOME" AGENTOS_OTA_VERSION="$to_version" \
      "$AGENTX_BIN" upgrade \
      --to-version "$to_version" \
      --package "$package" \
      --ota-manifest "$ota_manifest"
    up_rc=$?
    set -e
    # ── 强制齐套（标准做法 §2.5：不依赖「新 binary 已在跑」）────────────────
    progress applying_ui "force control-center + system-ui + stamp $to_version" 75
    STAGE="${WORKDIR}/ota-extract-${to_version}"
    rm -rf "$STAGE"
    mkdir -p "$STAGE"
    tar -xzf "$package" -C "$STAGE"
    # 保证包根 META.version 与 to_version 一致（install 单源回读）
    if [[ -f "$STAGE/META.json" ]]; then
      python3 - "$STAGE/META.json" "$to_version" <<'PY' || true
import json,sys
p,ver=sys.argv[1],sys.argv[2]
d=json.load(open(p))
d["version"]=ver
open(p,"w").write(json.dumps(d,indent=2,ensure_ascii=False)+"\n")
PY
    fi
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
    # agentx-api: multi-profile LLM routes for agentos-llm-config (UI handoff da726eb)
    if [[ -x "$STAGE/bin/agentx-api" ]]; then
      install -m 755 "$STAGE/bin/agentx-api" /usr/local/bin/agentx-api 2>/dev/null || true
      install -m 755 "$STAGE/bin/agentx-api" "${AGENTX_HOME}/bin/agentx-api" 2>/dev/null || true
    fi
    # 最终盖戳（U2）：必须在所有 install 之后，覆盖任何脚本误写
    printf '%s\n' "$to_version" >"${AGENTX_HOME}/runtime.version"
    printf '%s\n' "$to_version" >"${AGENTX_HOME}/version"
    # 硬验收
    got=$(tr -d ' \n' <"${AGENTX_HOME}/version" 2>/dev/null || true)
    if [[ "$got" != "$to_version" ]]; then
      progress failed "version stamp mismatch got=$got want=$to_version" 0 false
      exit 1
    fi
    if [[ -d "$STAGE/control-center" ]] && [[ ! -x /opt/agentos-control-center/bin/agentos-control-center ]]; then
      progress failed "control-center in package but not installed" 0 false
      exit 1
    fi
    progress restarting "restart agentx-api / agentx-daemon" 90
    systemctl restart agentx-api 2>/dev/null || true
    systemctl restart agentx-daemon 2>/dev/null || true
    systemctl restart agentnet-agentx 2>/dev/null || true
    if [[ "$up_rc" -ne 0 ]]; then
      progress completed "OTA $to_version completed (force path; agentx upgrade rc=$up_rc)" 100 true
    else
      progress completed "OTA $to_version completed" 100 true
    fi
    progress_fix_owner
    # Final reclaim: never leave root sticky progress for next UI check/apply
    progress_fix_owner
    echo "{\"ok\":true,\"version\":\"$to_version\",\"path\":\"privileged-settings ota-apply\",\"ensure_ui_only\":$ensure_ui_only,\"agentx_upgrade_rc\":$up_rc,\"stamped\":\"$got\"}"
    ;;
  ota-reset-progress)
    # Clear sticky root-owned progress so Settings panel can write again
    PROGRESS="${AGENTOS_OTA_PROGRESS:-/tmp/agentos-ota-progress.json}"
    OWNER="${AGENTOS_OTA_PROGRESS_OWNER:-${SUDO_USER:-agentx}}"
    rm -f "$PROGRESS" "${PROGRESS}.tmp" "${PROGRESS}.tmp."* 2>/dev/null || true
    printf '%s\n' '{"phase":"idle","message":"ready","percent":0,"updated_at":"'"$(date -u +%Y-%m-%dT%H:%M:%SZ)"'"}' >"$PROGRESS"
    chmod 666 "$PROGRESS" 2>/dev/null || true
    if id "$OWNER" >/dev/null 2>&1; then
      chown "$OWNER:" "$PROGRESS" 2>/dev/null || true
    fi
    echo "{\"ok\":true,\"progress\":\"$PROGRESS\",\"owner\":\"$OWNER\"}"
    ;;
  *)
    usage
    ;;
esac
