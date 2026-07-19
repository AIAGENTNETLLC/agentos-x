#!/usr/bin/env bash
# Install agentos-control-center tree from OTA package (root).
# Layout under control-center/:
#   opt/agentos-control-center/   → /opt/agentos-control-center/
#   usr/local/bin/*               → /usr/local/bin/
#   META.json                     → /etc/agentx/control-center-ota.json
#
# Product entry iron (kent 2026-07-19 收口):
#   用户点「设置」必须进 AgentOS 壳，不得静默落回 Ubuntu stock gnome-control-center。
set -euo pipefail

if [ "$(id -u)" -ne 0 ]; then
  if command -v sudo >/dev/null 2>&1 && sudo -n true 2>/dev/null; then
    exec sudo -n bash "$0" "$@"
  fi
  echo "control-center-install: need root or sudo -n" >&2
  exit 1
fi

HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT=""
for cand in \
  "$HERE" \
  "$HERE/control-center" \
  "$(pwd)/control-center" \
  "$(pwd)/../control-center" \
  "$HERE/../control-center"
do
  if [ -x "$cand/opt/agentos-control-center/bin/agentos-control-center" ] \
    || [ -x "$cand/bin/agentos-control-center" ]; then
    ROOT="$cand"
    break
  fi
done

if [ -z "$ROOT" ]; then
  echo "control-center-install: tree not found" >&2
  exit 1
fi

echo "control-center-install: ROOT=$ROOT"

if [ -d "$ROOT/opt/agentos-control-center" ]; then
  mkdir -p /opt
  rsync -a --delete "$ROOT/opt/agentos-control-center/" /opt/agentos-control-center/
elif [ -x "$ROOT/bin/agentos-control-center" ]; then
  mkdir -p /opt/agentos-control-center/bin
  install -m 755 "$ROOT/bin/agentos-control-center" /opt/agentos-control-center/bin/agentos-control-center
fi

if [ -d "$ROOT/usr/local/bin" ]; then
  mkdir -p /usr/local/bin
  for f in "$ROOT/usr/local/bin/"*; do
    [ -f "$f" ] || continue
    install -m 755 "$f" "/usr/local/bin/$(basename "$f")"
  done
fi

# ── wrappers + product entry ───────────────────────────────────────────
if [ -x /opt/agentos-control-center/bin/agentos-control-center ]; then
  cat >/usr/local/bin/agentos-control-center <<'W'
#!/bin/bash
export XDG_DATA_DIRS="/opt/agentos-control-center/share:${XDG_DATA_DIRS:-/usr/local/share:/usr/share}"
exec /opt/agentos-control-center/bin/agentos-control-center "$@"
W
  cat >/usr/local/bin/agentos-settings <<'W'
#!/bin/bash
export XDG_DATA_DIRS="/opt/agentos-control-center/share:${XDG_DATA_DIRS:-/usr/local/share:/usr/share}"
exec /opt/agentos-control-center/bin/agentos-control-center "$@"
W
  # Catch stock desktop Exec=gnome-control-center (no absolute path) via PATH.
  # Prefer /usr/local/bin before /usr/bin so 「设置」进 AgentOS 壳.
  cat >/usr/local/bin/gnome-control-center <<'W'
#!/bin/bash
# AgentOS product: never launch Ubuntu stock settings when fork exists.
export XDG_DATA_DIRS="/opt/agentos-control-center/share:${XDG_DATA_DIRS:-/usr/local/share:/usr/share}"
if [ -x /opt/agentos-control-center/bin/agentos-control-center ]; then
  exec /opt/agentos-control-center/bin/agentos-control-center "$@"
fi
if [ -x /usr/bin/gnome-control-center ]; then
  exec /usr/bin/gnome-control-center "$@"
fi
echo "gnome-control-center: AgentOS fork and stock binary both missing" >&2
exit 127
W
  chmod 755 /usr/local/bin/agentos-control-center /usr/local/bin/agentos-settings \
    /usr/local/bin/gnome-control-center
  ln -sfn /usr/local/bin/agentos-settings /usr/bin/agentos-settings 2>/dev/null || true

  # gschemas (DESTDIR builds may skip compile)
  if command -v glib-compile-schemas >/dev/null 2>&1 \
    && [ -d /opt/agentos-control-center/share/glib-2.0/schemas ]; then
    glib-compile-schemas /opt/agentos-control-center/share/glib-2.0/schemas 2>/dev/null || true
  fi

  # Primary desktop: org.gnome.Settings → agentos-settings (XDG: /usr/local 优先于 /usr/share)
  mkdir -p /usr/local/share/applications
  cat >/usr/local/share/applications/org.gnome.Settings.desktop <<'DESK'
[Desktop Entry]
Name=Settings
Name[zh_CN]=设置
Comment=AgentOS System Settings (signed OTA · not Ubuntu Software Updater)
Comment[zh_CN]=AgentOS 系统设置（签名 OTA · 不是 Ubuntu 软件更新）
Exec=agentos-settings
Icon=org.gnome.Settings
Terminal=false
Type=Application
StartupNotify=true
Categories=GNOME;GTK;Settings;
OnlyShowIn=GNOME;Unity;
# Visible product entry — do NOT NoDisplay/Hidden
Keywords=Preferences;Settings;设置;系统设置;
DESK
  # Product alias (dock favorites use this id)
  cat >/usr/local/share/applications/agentos-settings.desktop <<'DESK'
[Desktop Entry]
Type=Application
Name=Settings
Name[zh_CN]=系统设置
Comment=AgentOS System Settings
Comment[zh_CN]=AgentOS 系统设置
Exec=agentos-settings
Icon=org.gnome.Settings
Terminal=false
Categories=Settings;GNOME;GTK;
StartupNotify=true
Keywords=preferences;设置;系统设置;
DESK
  # Also rewrite stock copy under /usr/share when present (best-effort; dpkg may restore)
  if [ -f /usr/share/applications/org.gnome.Settings.desktop ]; then
    sed -i \
      -e 's|^Exec=.*|Exec=agentos-settings|' \
      -e 's|^TryExec=.*|TryExec=agentos-settings|' \
      /usr/share/applications/org.gnome.Settings.desktop 2>/dev/null || true
  fi
  # Panel desktop: never fold agentos into System hub
  for d in \
    /opt/agentos-control-center/share/applications \
    /usr/local/share/applications \
    /usr/share/applications
  do
    f="$d/gnome-agentos-panel.desktop"
    [ -f "$f" ] || continue
    sed -i \
      -e 's|^Exec=.*|Exec=agentos-control-center agentos|' \
      -e 's|X-GNOME-SystemSettings|X-GNOME-PersonalizationSettings|g' \
      -e 's|^Categories=.*|Categories=GNOME;GTK;Settings;DesktopSettings;X-GNOME-Settings-Panel;X-GNOME-PersonalizationSettings;|' \
      "$f" 2>/dev/null || true
  done
  command -v update-desktop-database >/dev/null \
    && update-desktop-database /usr/local/share/applications 2>/dev/null || true
  command -v update-desktop-database >/dev/null \
    && update-desktop-database /usr/share/applications 2>/dev/null || true
  echo "control-center-install: product entry → agentos-settings (+ gnome-control-center PATH wrapper)"
fi

mkdir -p /etc/agentx
if [ -f "$ROOT/META.json" ]; then
  install -m 644 "$ROOT/META.json" /etc/agentx/control-center-ota.json
fi
if [ -x /opt/agentos-control-center/bin/agentos-control-center ]; then
  sha256sum /opt/agentos-control-center/bin/agentos-control-center \
    | awk '{print $1}' >/etc/agentx/control-center.sha256
  echo "control-center-install: binary sha256=$(cat /etc/agentx/control-center.sha256)"
fi
echo "control-center-install: done"
