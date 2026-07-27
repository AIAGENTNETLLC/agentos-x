#!/usr/bin/env bash
# Product session branding + time sync (first login / live vs installed)
# MUST always exit 0 for systemd oneshot — never fail multi-user / cascade gdm.
# Fixes: top-bar Live confusion; clock stuck 00:00 UTC; unit FAILED on RO root.
set +e
set +u

MODE_FILE=/etc/agentos-x/boot-mode
mkdir -p /etc/agentos-x 2>/dev/null || true

is_live=0
if [ -f /proc/cmdline ] && grep -Eq 'boot=live|boot=casper' /proc/cmdline 2>/dev/null; then
  is_live=1
fi
if [ -d /run/live/medium ] || [ -d /lib/live/mount/medium ] || [ -d /run/initramfs/live ]; then
  is_live=1
fi
if [ -f /etc/agentos-x/installed ] || [ -f /var/lib/agentos-x/installed ]; then
  is_live=0
fi
# Live is overlay; pure btrfs/ext4 root without live markers = installed
if [ "$is_live" = "1" ] && [ ! -d /run/live/medium ] && [ ! -d /lib/live/mount/medium ]; then
  _fs=$(findmnt -n -o FSTYPE / 2>/dev/null || true)
  case "$_fs" in
    ext4|btrfs|xfs) is_live=0 ;;
  esac
fi

if [ "$is_live" = "1" ]; then
  echo live >"$MODE_FILE" 2>/dev/null || true
  PRETTY="AgentOS X Live"
  STATIC_HOST="agentos-x-live"
else
  echo installed >"$MODE_FILE" 2>/dev/null || true
  PRETTY="AgentOS X"
  STATIC_HOST="agentos-x"
  touch /etc/agentos-x/installed 2>/dev/null || true
fi

if command -v hostnamectl >/dev/null 2>&1; then
  hostnamectl set-hostname "$STATIC_HOST" 2>/dev/null || true
  hostnamectl set-chassis desktop 2>/dev/null || true
  hostnamectl set-pretty "$PRETTY" 2>/dev/null || true
fi
echo "$STATIC_HOST" >/etc/hostname 2>/dev/null || true

if [ -f /etc/os-release ] && [ -w /etc/os-release ]; then
  if grep -q '^PRETTY_NAME=' /etc/os-release; then
    sed -i "s/^PRETTY_NAME=.*/PRETTY_NAME=\"${PRETTY}\"/" /etc/os-release 2>/dev/null || true
  fi
  if grep -q '^NAME=' /etc/os-release; then
    sed -i 's/^NAME=.*/NAME="AgentOS X"/' /etc/os-release 2>/dev/null || true
  fi
fi

if [ ! -f /etc/agentos-x/timezone.user ]; then
  command -v timedatectl >/dev/null 2>&1 && timedatectl set-timezone Asia/Shanghai 2>/dev/null || true
  ln -sfn /usr/share/zoneinfo/Asia/Shanghai /etc/localtime 2>/dev/null || true
  echo Asia/Shanghai >/etc/timezone 2>/dev/null || true
fi

command -v timedatectl >/dev/null 2>&1 && timedatectl set-ntp true 2>/dev/null || true
# Do NOT systemctl enable/restart here on every boot — unit is oneshot branding only.
# timesyncd is enabled at bake/install; restart can fail and used to mark this unit FAILED.

_year=$(date -u +%Y 2>/dev/null || echo 1970)
if [ "${_year:-0}" -lt 2024 ] 2>/dev/null; then
  if [ -f /etc/agentos-x/build-time ]; then
    _bt=$(cat /etc/agentos-x/build-time 2>/dev/null || true)
    [ -n "$_bt" ] && date -u -s "$_bt" 2>/dev/null || true
  fi
  _year2=$(date -u +%Y 2>/dev/null || echo 1970)
  if [ "${_year2:-0}" -lt 2024 ] 2>/dev/null; then
    date -u -s "2026-01-01 12:00:00" 2>/dev/null || true
  fi
  hwclock --systohc 2>/dev/null || true
fi

{
  echo "mode=$([ "$is_live" = 1 ] && echo live || echo installed)"
  echo "pretty=$PRETTY"
  echo "hostname=$STATIC_HOST"
} >/etc/agentos-x/session-banner.txt 2>/dev/null || true

exit 0
