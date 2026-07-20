#!/bin/bash
# AgentOS independent update path: hide Ubuntu apt update UX (product policy).
# kent 2026-07-19: NO Ubuntu apt base-update UX; AgentOS sources only if apt remains.
# DECISION_禁止Ubuntu_apt用户面更新_仅AgentOS源_2026-07-19.md
# Does NOT remove apt packages (base tooling); removes user-facing "system update via apt".
set -euo pipefail

# 1) Hide Software Updater / related desktops
for f in \
  /usr/share/applications/update-manager.desktop \
  /usr/share/applications/org.gnome.Software.desktop \
  /usr/share/applications/software-properties-gtk.desktop \
  /usr/share/applications/software-properties-livepatch.desktop \
  /usr/share/applications/software-properties-drivers.desktop
do
  if [ -f "$f" ]; then
    # dpkg-divert style override via agentos drop-in
    base=$(basename "$f")
    mkdir -p /usr/local/share/applications
    cat > "/usr/local/share/applications/$base" <<DESK
[Desktop Entry]
Type=Application
Name=Hidden by AgentOS
NoDisplay=true
Hidden=true
Exec=true
DESK
  fi
done

# 2) Kill update-notifier autostart (product session)
mkdir -p /etc/xdg/autostart
cat > /etc/xdg/autostart/update-notifier.desktop << 'DESK'
[Desktop Entry]
Type=Application
Name=Update Notifier
Comment=Disabled by AgentOS independent OTA policy
NoDisplay=true
Hidden=true
X-GNOME-Autostart-enabled=false
Exec=true
DESK

# 3) Disable apt daily auto-upgrade timers (user-facing independence)
systemctl disable --now apt-daily.timer apt-daily-upgrade.timer 2>/dev/null || true
systemctl mask apt-daily.timer apt-daily-upgrade.timer 2>/dev/null || true

# 4) Prefer AgentOS settings for "settings" search of updates
update-desktop-database /usr/local/share/applications /usr/share/applications 2>/dev/null || true
echo "agentos-disable-ubuntu-update-surface: done"
