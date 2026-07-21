#!/usr/bin/env bash
# Install agentos-control-center tree from OTA package.
# Layout under control-center/:
#   opt/agentos-control-center/   → ${DESTDIR}/opt/agentos-control-center/
#   usr/local/bin/*               → ${DESTDIR}/usr/local/bin/
#   META.json                     → ${DESTDIR}/etc/agentx/control-center-ota.json
#
# DESTDIR=… dry/rootfs install without mutating live host (W4 smoke / bake).
# Live install still requires root when DESTDIR unset.
set -euo pipefail

DESTDIR="${DESTDIR:-}"
T() { if [ -n "$DESTDIR" ]; then echo "${DESTDIR}$1"; else echo "$1"; fi; }

if [ -z "$DESTDIR" ] && [ "$(id -u)" -ne 0 ]; then
  if command -v sudo >/dev/null 2>&1 && sudo -n true 2>/dev/null; then
    exec sudo -n bash "$0" "$@"
  fi
  echo "control-center-install: need root, sudo -n, or DESTDIR= for dry install" >&2
  exit 1
fi

HERE="$(cd "$(dirname "$0")" && pwd)"
# Optional: CONTROL_CENTER_ROOT overrides search
ROOT="${CONTROL_CENTER_ROOT:-}"
if [ -z "$ROOT" ]; then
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
fi

if [ -z "$ROOT" ]; then
  echo "control-center-install: tree not found" >&2
  exit 1
fi

echo "control-center-install: ROOT=$ROOT DESTDIR=${DESTDIR:-/}"

if [ -d "$ROOT/opt/agentos-control-center" ]; then
  mkdir -p "$(T /opt)"
  if command -v rsync >/dev/null 2>&1; then
    rsync -a --delete "$ROOT/opt/agentos-control-center/" "$(T /opt/agentos-control-center)/"
  else
    rm -rf "$(T /opt/agentos-control-center)"
    mkdir -p "$(T /opt/agentos-control-center)"
    cp -a "$ROOT/opt/agentos-control-center/." "$(T /opt/agentos-control-center)/"
  fi
elif [ -x "$ROOT/bin/agentos-control-center" ]; then
  mkdir -p "$(T /opt/agentos-control-center/bin)"
  install -m 755 "$ROOT/bin/agentos-control-center" "$(T /opt/agentos-control-center/bin/agentos-control-center)"
fi

if [ -d "$ROOT/usr/local/bin" ]; then
  mkdir -p "$(T /usr/local/bin)"
  for f in "$ROOT/usr/local/bin/"*; do
    [ -f "$f" ] || continue
    install -m 755 "$f" "$(T /usr/local/bin)/$(basename "$f")"
  done
fi

BIN="$(T /opt/agentos-control-center/bin/agentos-control-center)"
if [ -x "$BIN" ]; then
  mkdir -p "$(T /usr/local/bin)"
  cat >"$(T /usr/local/bin/agentos-control-center)" <<'W'
#!/bin/bash
export XDG_DATA_DIRS="/opt/agentos-control-center/share:${XDG_DATA_DIRS:-/usr/local/share:/usr/share}"
exec /opt/agentos-control-center/bin/agentos-control-center "$@"
W
  cat >"$(T /usr/local/bin/agentos-settings)" <<'W'
#!/bin/bash
export XDG_DATA_DIRS="/opt/agentos-control-center/share:${XDG_DATA_DIRS:-/usr/local/share:/usr/share}"
exec /opt/agentos-control-center/bin/agentos-control-center "$@"
W
  cat >"$(T /usr/local/bin/gnome-control-center)" <<'W'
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
  chmod 755 "$(T /usr/local/bin/agentos-control-center)" \
    "$(T /usr/local/bin/agentos-settings)" \
    "$(T /usr/local/bin/gnome-control-center)"

  if [ -z "$DESTDIR" ] && command -v glib-compile-schemas >/dev/null 2>&1 \
    && [ -d /opt/agentos-control-center/share/glib-2.0/schemas ]; then
    glib-compile-schemas /opt/agentos-control-center/share/glib-2.0/schemas 2>/dev/null || true
  fi

  mkdir -p "$(T /usr/local/share/applications)"
  cat >"$(T /usr/local/share/applications)/org.gnome.Settings.desktop" <<'DESK'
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
Keywords=Preferences;Settings;设置;系统设置;
DESK
  cat >"$(T /usr/local/share/applications)/agentos-settings.desktop" <<'DESK'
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
  echo "control-center-install: product entry → agentos-settings"
fi

# 系统更新入口：/opt 与 /usr/share 双写对齐（tip 纵向 B）
for dsrc in \
  "$ROOT/opt/agentos-control-center/share/applications/agentos-system-update.desktop" \
  "$ROOT/../tip-vertical/share/applications/agentos-system-update.desktop" \
  "$ROOT/share/applications/agentos-system-update.desktop"
do
  if [ -f "$dsrc" ]; then
    mkdir -p "$(T /usr/share/applications)" "$(T /usr/local/share/applications)" \
      "$(T /opt/agentos-control-center/share/applications)"
    install -m 644 "$dsrc" "$(T /usr/share/applications)/agentos-system-update.desktop"
    install -m 644 "$dsrc" "$(T /usr/local/share/applications)/agentos-system-update.desktop"
    install -m 644 "$dsrc" "$(T /opt/agentos-control-center/share/applications)/agentos-system-update.desktop"
    echo "control-center-install: system-update desktop → /opt + /usr/share"
    break
  fi
done
for bsrc in \
  "$ROOT/opt/agentos-control-center/bin/agentos-system-update" \
  "$ROOT/../tip-vertical/bin/agentos-system-update" \
  "$ROOT/bin/agentos-system-update"
do
  if [ -x "$bsrc" ]; then
    install -D -m 755 "$bsrc" "$(T /usr/local/bin)/agentos-system-update"
    mkdir -p "$(T /opt/agentos-control-center/bin)"
    install -D -m 755 "$bsrc" "$(T /opt/agentos-control-center/bin)/agentos-system-update"
    break
  fi
done

mkdir -p "$(T /etc/agentx)"
if [ -f "$ROOT/META.json" ]; then
  install -m 644 "$ROOT/META.json" "$(T /etc/agentx/control-center-ota.json)"
fi
if [ -x "$BIN" ]; then
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$BIN" | awk '{print $1}' >"$(T /etc/agentx/control-center.sha256)"
  elif command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$BIN" | awk '{print $1}' >"$(T /etc/agentx/control-center.sha256)"
  fi
  echo "control-center-install: binary at $BIN"
fi
echo "control-center-install: done"
