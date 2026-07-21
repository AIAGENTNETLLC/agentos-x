#!/bin/sh
# Hide ALL Ubuntu human update surfaces (root).
# Product (kent 2026-07-19): NO "外部包管理器 base update" UX.
# Sole human system update = Settings → 系统更新 (AgentOS OTA / future AgentOS apt sources).
# DECISION_禁止Ubuntu_apt用户面更新_仅AgentOS源_2026-07-19.md
set -eu
if [ "$(id -u)" -ne 0 ]; then
  echo "mask-ubuntu-update-surfaces: need root" >&2
  exit 1
fi

for unit in \
  apt-daily.timer \
  apt-daily-upgrade.timer \
  update-notifier-download.timer \
  update-notifier-motd.timer
do
  systemctl disable --now "$unit" 2>/dev/null || true
  systemctl mask "$unit" 2>/dev/null && echo "masked $unit" || echo "skip $unit"
done

# Hide competing desktops via /usr/local/share/applications overrides (dpkg-safe)
mkdir -p /usr/local/share/applications
for base in \
  update-manager.desktop \
  software-properties-gtk.desktop \
  software-properties-livepatch.desktop \
  software-properties-drivers.desktop \
  org.gnome.Software.desktop \
  update-notifier.desktop
do
  cat > "/usr/local/share/applications/$base" <<DESK
[Desktop Entry]
Type=Application
Name=Hidden by AgentOS
NoDisplay=true
Hidden=true
Exec=true
DESK
  echo "override $base"
done

# Autostart kill for update-notifier
mkdir -p /etc/xdg/autostart
cat > /etc/xdg/autostart/update-notifier.desktop <<'DESK'
[Desktop Entry]
Type=Application
Name=Update Notifier
Comment=Disabled by AgentOS independent OTA policy
NoDisplay=true
Hidden=true
X-GNOME-Autostart-enabled=false
Exec=true
DESK

command -v update-desktop-database >/dev/null && \
  update-desktop-database /usr/local/share/applications /usr/share/applications 2>/dev/null || true

# unattended-upgrades user-facing prompts (keep package for bake if needed; mask auto path)
systemctl disable --now unattended-upgrades.service 2>/dev/null || true
systemctl mask unattended-upgrades.service 2>/dev/null || true

echo "OK mask-ubuntu-update-surfaces (no 外部包管理器 update UX; system update = AgentOS only)"
