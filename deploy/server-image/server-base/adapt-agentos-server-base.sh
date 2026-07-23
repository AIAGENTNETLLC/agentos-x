#!/usr/bin/env bash
# Server base product identity + stamps (no desktop session)
set -euo pipefail
ROOTFS="${ROOTFS:-}"
P() { if [ -n "$ROOTFS" ]; then echo "$ROOTFS$1"; else echo "$1"; fi; }

if [ "$(id -u)" -ne 0 ] && [ -z "${ROOTFS:-}" ]; then
  echo "adapt-server-base: need root or ROOTFS" >&2
  exit 1
fi

mkdir -p "$(P /etc/agentx)" "$(P /usr/share/agentos-x/server-base)"
cat >"$(P /etc/agentos-release)" <<'EOF'
NAME="AgentOS X"
PRETTY_NAME="AgentOS X Server"
ID=agentos
ID_LIKE=ubuntu debian
HOME_URL="https://www.aiagentnet.cloud"
AGENTOS_EDITION=server
AGENTOS_BASE_MANUFACTURE=agentos-server-base
EOF

if [ -f "$(P /etc/os-release)" ] && ! grep -q 'AGENTOS_EDITION=' "$(P /etc/os-release)" 2>/dev/null; then
  {
    echo ""
    echo "# AgentOS product identity (server-base adapt)"
    echo "AGENTOS_EDITION=server"
    echo "AGENTOS_BASE_MANUFACTURE=agentos-server-base"
    echo "VARIANT=\"AgentOS X Server\""
    echo "VARIANT_ID=agentos-server"
  } >>"$(P /etc/os-release)"
fi

cat >"$(P /etc/agentx/server-base.manifest)" <<EOF
# AgentOS server-base manufacture
manufactured=1
edition=server
meta_package_forbidden=ubuntu-desktop-minimal,ubuntu-desktop,gdm3,gnome-shell
adapted_at=$(date -u +%Y-%m-%dT%H:%M:%SZ)
EOF
echo "server-base-1" >"$(P /etc/agentx/server-base.version)"

# Edition + system version stamps (read by agentos-updated + boot-commit)
# /etc/agentx/edition — agentos-updated DeviceProfile.edition 真源（替代硬编码）
# /etc/agentos-version — rootfs 健康门禁 version stamp（health_gates/rootfs.rs 读取）
echo "server" >"$(P /etc/agentx/edition)"
if [ -n "${AGENTOS_RUNTIME_VERSION:-}" ]; then
  echo "$AGENTOS_RUNTIME_VERSION" >"$(P /etc/agentos-version)"
fi

SELF="$(cd "$(dirname "$0")" && pwd)"
[ -f "$SELF/package-set.list" ] && cp -a "$SELF/package-set.list" "$(P /usr/share/agentos-x/server-base/package-set.list)"

# Headless server must never auto-suspend (no GUI idle path; still mask ACPI sleep)
# Masked units: idle/ACPI cannot enter sleep/suspend/hibernate
mkdir -p "$(P /etc/systemd/system)" "$(P /etc/systemd/logind.conf.d)"
for unit in sleep.target suspend.target hibernate.target hybrid-sleep.target; do
  ln -sfn /dev/null "$(P /etc/systemd/system/$unit)"
done
cat >"$(P /etc/systemd/logind.conf.d/10-agentos-server-no-sleep.conf)" <<'EOF'
# AgentOS Server: never idle-suspend; no lid (headless)
[Login]
IdleAction=ignore
HandleLidSwitch=ignore
HandleLidSwitchExternalPower=ignore
HandleSuspendKey=ignore
HandleHibernateKey=ignore
EOF
echo "adapt-agentos-server-base: sleep targets masked + logind no-idle"

echo "adapt-agentos-server-base: done"
