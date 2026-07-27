#!/usr/bin/env bash
# Product session branding + time sync (first login / live vs installed)
# Fixes: top-bar "Live Session" confusion when already installed; clock stuck Mon 00:00 UTC
set -euo pipefail

MODE_FILE=/etc/agentos-x/boot-mode
mkdir -p /etc/agentos-x /etc/hostname.d 2>/dev/null || true

is_live=0
if [ -f /proc/cmdline ] && grep -Eq 'boot=live|boot=casper' /proc/cmdline; then
  is_live=1
fi
if [ -d /run/live/medium ] || [ -d /lib/live/mount/medium ] || [ -d /run/initramfs/live ]; then
  is_live=1
fi
# Installed root with no live markers wins even if leftover dirs (post-install first boot)
if [ -f /etc/agentos-x/installed ] || [ -f /var/lib/agentos-x/installed ]; then
  is_live=0
fi
# real root on disk (not overlay) and no live medium → installed
if [ "$is_live" = "1" ] && [ ! -d /run/live/medium ] && [ ! -d /lib/live/mount/medium ]; then
  if findmnt -n -o FSTYPE / 2>/dev/null | grep -Eq 'ext4|btrfs|xfs'; then
    is_live=0
  fi
fi

if [ "$is_live" = "1" ]; then
  echo live >"$MODE_FILE"
  HOST_LABEL="agentos-x-live"
  PRETTY="AgentOS X Live"
  # Avoid bare "Live Session" confusion in UI surfaces that show pretty hostname
  STATIC_HOST="agentos-x-live"
else
  echo installed >"$MODE_FILE"
  HOST_LABEL="agentos-x"
  PRETTY="AgentOS X"
  STATIC_HOST="agentos-x"
  touch /etc/agentos-x/installed 2>/dev/null || true
fi

# hostname (best-effort) — never leave empty / generic Live Session
if command -v hostnamectl >/dev/null 2>&1; then
  hostnamectl set-hostname "$STATIC_HOST" 2>/dev/null || true
  hostnamectl set-chassis desktop 2>/dev/null || true
  hostnamectl set-deployment "$([ "$is_live" = 1 ] && echo development || echo production)" 2>/dev/null || true
  hostnamectl set-pretty "$PRETTY" 2>/dev/null || true
fi
echo "$STATIC_HOST" >/etc/hostname 2>/dev/null || true

# os-release pretty name for UI surfaces that read it
if [ -f /etc/os-release ]; then
  if grep -q '^PRETTY_NAME=' /etc/os-release; then
    sed -i "s/^PRETTY_NAME=.*/PRETTY_NAME=\"${PRETTY}\"/" /etc/os-release 2>/dev/null || true
  else
    echo "PRETTY_NAME=\"${PRETTY}\"" >>/etc/os-release
  fi
  if grep -q '^NAME=' /etc/os-release; then
    sed -i 's/^NAME=.*/NAME="AgentOS X"/' /etc/os-release 2>/dev/null || true
  fi
fi

# Timezone seed (user can change in Settings). File marker stops re-clobber after user pick.
if [ ! -f /etc/agentos-x/timezone.user ]; then
  if command -v timedatectl >/dev/null 2>&1; then
    timedatectl set-timezone Asia/Shanghai 2>/dev/null || true
  fi
  ln -sfn /usr/share/zoneinfo/Asia/Shanghai /etc/localtime 2>/dev/null || true
  echo Asia/Shanghai >/etc/timezone 2>/dev/null || true
fi

# NTP — critical for clock not stuck at 00:00 UTC / epoch
if command -v timedatectl >/dev/null 2>&1; then
  timedatectl set-ntp true 2>/dev/null || true
fi
systemctl enable systemd-timesyncd.service 2>/dev/null || true
systemctl start systemd-timesyncd.service 2>/dev/null || true
systemctl restart systemd-timesyncd.service 2>/dev/null || true

# If RTC is clearly unset (year before 2024), step clock once so desktop is usable offline
# (timesyncd will correct when network appears). Bake-time / firstboot only.
_year=$(date -u +%Y 2>/dev/null || echo 1970)
if [ "${_year:-0}" -lt 2024 ] 2>/dev/null; then
  # Prefer image build stamp if present
  if [ -f /etc/agentos-x/build-time ]; then
    _bt=$(cat /etc/agentos-x/build-time 2>/dev/null || true)
    if [ -n "$_bt" ]; then
      date -u -s "$_bt" 2>/dev/null || true
    fi
  fi
  _year2=$(date -u +%Y 2>/dev/null || echo 1970)
  if [ "${_year2:-0}" -lt 2024 ] 2>/dev/null; then
    # Fallback: 2026-01-01 00:00 UTC (product era) — NTP corrects later
    date -u -s "2026-01-01 12:00:00" 2>/dev/null || true
  fi
  hwclock --systohc 2>/dev/null || true
fi

# User-facing notice for panels / install wizard (not shown as top-bar "Live Session")
cat >/etc/agentos-x/session-banner.txt <<EOF
mode=$([ "$is_live" = 1 ] && echo live || echo installed)
pretty=$PRETTY
hostname=$STATIC_HOST
EOF

exit 0
