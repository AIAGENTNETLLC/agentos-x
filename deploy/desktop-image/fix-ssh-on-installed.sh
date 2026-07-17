#!/bin/bash
# 已装/旧 Desktop 或 Server 盘：本机 root 执行一次，固定 SSH 产品默认。
# 用法: bash fix-ssh-on-installed.sh   （须已是 root）
set -euo pipefail
if [ "$(id -u)" -ne 0 ]; then
  echo "ERR: run as root" >&2
  exit 1
fi
if id agentx >/dev/null 2>&1; then
  usermod -s /bin/bash agentx 2>/dev/null || true
  usermod -U agentx 2>/dev/null || true
  echo "agentx:agentx" | chpasswd
else
  echo "WARN: no user agentx" >&2
fi
echo "root:agentx" | chpasswd
usermod -U root 2>/dev/null || true
getent group sudo >/dev/null && usermod -aG sudo agentx 2>/dev/null || true
mkdir -p /etc/ssh/sshd_config.d
printf "%s\n" \
  "# AgentOS X · product remote access" \
  "PasswordAuthentication yes" \
  "KbdInteractiveAuthentication yes" \
  "PermitRootLogin yes" \
  "PubkeyAuthentication yes" \
  "UsePAM yes" \
  > /etc/ssh/sshd_config.d/99-agentos-x-ssh.conf
chmod 644 /etc/ssh/sshd_config.d/99-agentos-x-ssh.conf
# Desktop: mask deny-all；Server: 保留 firewall 但确保 22
if [ -f /usr/share/backgrounds/agentos-x/wallpaper.png ] || systemctl list-unit-files agentx-cosmic.service 2>/dev/null | grep -q agentx-cosmic; then
  systemctl stop agentx-firewall 2>/dev/null || true
  systemctl disable agentx-firewall 2>/dev/null || true
  systemctl mask agentx-firewall 2>/dev/null || true
  nft delete table inet agentx_fw 2>/dev/null || true
else
  systemctl enable agentx-firewall 2>/dev/null || true
  systemctl start agentx-firewall 2>/dev/null || true
  nft add rule inet agentx_fw input tcp dport 22 ct state new accept 2>/dev/null || true
fi
systemctl enable ssh 2>/dev/null || systemctl enable sshd 2>/dev/null || true
systemctl restart ssh 2>/dev/null || systemctl restart sshd 2>/dev/null || true
systemctl is-active ssh 2>/dev/null || systemctl is-active sshd
ss -lntp | grep ':22' || true
echo "OK: ssh agentx@... password agentx"
hostname -I || true
