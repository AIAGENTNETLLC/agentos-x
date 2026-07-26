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

NOTE: ota-apply is REMOVED (legacy tar channel retired, see DESIGN-reinstall-upgrade-v2).
Use the agentos-updated D-Bus channel via:
  - Desktop UI: 「系统更新」panel → cloud.aiagentnet.UpdateManager
  - CLI:        agentx upgrade check|download|install|reboot (D-Bus backed)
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
  ota-apply|ota-reset-progress)
    # Legacy tar OTA channel retired (DESIGN-reinstall-upgrade-v2 §1).
    # Refuse fail-closed: the only supported path is the agentos-updated D-Bus
    # state machine (single-slot + btrfs snapshot + recovery). Forcing this
    # legacy verb to fail prevents the historical "verification failed but
    # stamp Completed anyway" foot-gun.
    echo "privileged-settings: ota-apply / ota-reset-progress REMOVED." >&2
    echo "Use the D-Bus channel instead:" >&2
    echo "  - Desktop UI: 「系统更新」panel → cloud.aiagentnet.UpdateManager" >&2
    echo "  - CLI:        agentx upgrade check|download|install|reboot" >&2
    exit 1
    ;;
  *)
    usage
    ;;
esac
