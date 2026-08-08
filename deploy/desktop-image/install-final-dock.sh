#!/bin/bash
# Install FINAL-style monochrome dock launchers + Chinese names.
set -euo pipefail

# Prefer icon-kit (full product set) → icons-final → explicit arg
ICON_SRC="${1:-}"
if [ -z "$ICON_SRC" ] || [ ! -d "$ICON_SRC" ]; then
  if [ -d /usr/share/agentos-x/ui/icon-kit/icons ]; then
    ICON_SRC=/usr/share/agentos-x/ui/icon-kit/icons
  elif [ -d /usr/share/agentos-x/ui/app-entry-kit/icons ]; then
    ICON_SRC=/usr/share/agentos-x/ui/app-entry-kit/icons
  elif [ -d /usr/share/agentos-x/icons-final ]; then
    ICON_SRC=/usr/share/agentos-x/icons-final
  else
    ICON_SRC=/usr/share/agentos-x/icons-final
  fi
fi
APP_DIR="/usr/share/applications"
ICON_BASE="/usr/share/icons/hicolor"
BIN_DIR="/usr/local/bin"
DOCK_ICON_FAIL=0

install_icon() {
  local name="$1"
  local required="${2:-0}"
  local src=""
  for cand in \
    "$ICON_SRC/${name}.png" \
    "$ICON_SRC/${name}-128.png" \
    "$ICON_SRC/${name}-48.png" \
    "/usr/share/agentos-x/ui/icon-kit/icons/${name}.png" \
    "/usr/share/agentos-x/ui/app-entry-kit/icons/${name}.png"
  do
    if [ -f "$cand" ]; then
      src="$cand"
      break
    fi
  done
  if [ -z "$src" ] || [ ! -f "$src" ]; then
    if [ "$required" = "1" ]; then
      echo "ERR: missing dock icon source for $name (ICON_SRC=$ICON_SRC)" >&2
      DOCK_ICON_FAIL=1
    fi
    return 0
  fi
  # Dock / shell need 48 (and 64); also plant into Yaru so icon-theme=Yaru never blanks
  for sz in 48 64 128 256 512; do
    local s="$ICON_SRC/${name}-${sz}.png"
    [ -f "$s" ] || s="$src"
    install -D -m 644 "$s" "$ICON_BASE/${sz}x${sz}/apps/${name}.png"
    for yaru in /usr/share/icons/Yaru /usr/share/icons/Yaru-dark; do
      [ -d "$yaru" ] || continue
      install -D -m 644 "$s" "$yaru/${sz}x${sz}/apps/${name}.png"
    done
  done
  install -D -m 644 "$src" "/usr/share/pixmaps/${name}.png"
}

# Browser launcher wrapper (robust)
if [ -f /usr/local/lib/agentos-x/agentos-browser-launch.sh ]; then
  install -D -m 755 /usr/local/lib/agentos-x/agentos-browser-launch.sh "$BIN_DIR/agentos-browser"
elif [ -f "$(dirname "$0")/agentos-browser-launch.sh" ]; then
  install -D -m 755 "$(dirname "$0")/agentos-browser-launch.sh" "$BIN_DIR/agentos-browser"
else
  cat > /tmp/agentos-browser <<'EOF'
#!/bin/bash
exec xdg-open "${1:-https://www.aiagentnet.cloud/}"
EOF
  install -D -m 755 /tmp/agentos-browser "$BIN_DIR/agentos-browser"
fi

cat > /tmp/agentos-files.desktop <<'EOF'
[Desktop Entry]
Type=Application
Name=Files
Name[zh_CN]=文件
Comment=Files
Comment[zh_CN]=文件
Exec=nautilus --new-window %U
Icon=agentos-files
Terminal=false
Categories=Utility;Core;FileManager;
StartupNotify=true
EOF

cat > /tmp/agentos-term.desktop <<'EOF'
[Desktop Entry]
Type=Application
Name=Terminal
Name[zh_CN]=终端
Comment=Terminal
Comment[zh_CN]=终端
Exec=gnome-terminal
Icon=agentos-term
Terminal=false
Categories=System;TerminalEmulator;
StartupNotify=true
EOF

cat > /tmp/agentos-settings.desktop <<'EOF'
[Desktop Entry]
Type=Application
Name=Settings
Name[zh_CN]=设置
Comment=AgentOS System Settings
Comment[zh_CN]=AgentOS 系统设置
Exec=agentos-settings
Icon=agentos-settings
Terminal=false
Categories=Settings;GNOME;GTK;
StartupNotify=true
EOF

cat > /tmp/agentos-browser.desktop <<'EOF'
[Desktop Entry]
Type=Application
Name=Browser
Name[zh_CN]=浏览器
Comment=Web Browser
Comment[zh_CN]=浏览器
Exec=agentos-browser %U
Icon=agentos-browser
Terminal=false
Categories=Network;WebBrowser;
StartupNotify=true
StartupWMClass=Firefox
MimeType=text/html;x-scheme-handler/http;x-scheme-handler/https;
EOF

# 唯一可见入口 agentos-talk；agentos-im / agentnet-im 隐藏兼容
cat > /tmp/agentos-talk.desktop <<'EOF'
[Desktop Entry]
Type=Application
Name=IM Talk
Name[zh_CN]=IM Talk
Comment=IM Talk · native client
Exec=agentos-im-launch %u
TryExec=agentnet-im-app
Icon=agentos-talk
Terminal=false
Categories=Network;InstantMessaging;
StartupNotify=true
StartupWMClass=agentnet.im
Keywords=im;talk;chat;
NoDisplay=false
EOF

cat > /tmp/agentos-im.desktop <<'EOF'
[Desktop Entry]
Type=Application
Name=IM Talk
Exec=agentos-im-launch %u
TryExec=agentnet-im-app
Icon=agentos-talk
Terminal=false
Categories=Network;InstantMessaging;
StartupNotify=true
StartupWMClass=agentnet.im
MimeType=x-scheme-handler/agentnet-im;
NoDisplay=true
Hidden=true
EOF

install -D -m 644 /tmp/agentos-files.desktop "$APP_DIR/agentos-files.desktop"
install -D -m 644 /tmp/agentos-term.desktop "$APP_DIR/agentos-term.desktop"
install -D -m 644 /tmp/agentos-settings.desktop "$APP_DIR/agentos-settings.desktop"
install -D -m 644 /tmp/agentos-browser.desktop "$APP_DIR/agentos-browser.desktop"
install -D -m 644 /tmp/agentos-talk.desktop "$APP_DIR/agentos-talk.desktop"
install -D -m 644 /tmp/agentos-im.desktop "$APP_DIR/agentos-im.desktop"
install -D -m 644 /tmp/agentos-im.desktop "$APP_DIR/agentnet-im.desktop" 2>/dev/null || true

# Prefer icon-kit product set when present (richer than icons-final alone)
if [ -d /usr/share/agentos-x/ui/icon-kit/icons ]; then
  ICON_SRC=/usr/share/agentos-x/ui/icon-kit/icons
elif [ -d /usr/share/agentos-x/ui/app-entry-kit/icons ]; then
  ICON_SRC=/usr/share/agentos-x/ui/app-entry-kit/icons
fi
echo "install-final-dock ICON_SRC=$ICON_SRC"

# required=1 → bake/self-check must not ship blank dock docs
for n in agentos-files agentos-term agentos-settings agentos-browser agentos-talk; do
  install_icon "$n" 1
done
for n in agentos-applications agentos-software agentos-llm-config agentos-install \
  agentos-system-update agentos-im agentos-control-center; do
  install_icon "$n" 0
done

# Force product desktops to Icon=agentos-* (avoid broken org.gnome.* / missing theme names)
for desk in \
  agentos-files.desktop agentos-term.desktop agentos-settings.desktop \
  agentos-browser.desktop agentos-talk.desktop agentos-applications.desktop \
  agentos-software.desktop agentos-llm-config.desktop agentos-install-to-disk.desktop
do
  f="$APP_DIR/$desk"
  [ -f "$f" ] || continue
  base="${desk%.desktop}"
  case "$base" in
    agentos-install-to-disk) base=agentos-install ;;
  esac
  if [ -f "$ICON_BASE/48x48/apps/${base}.png" ] || [ -f "$ICON_BASE/128x128/apps/${base}.png" ] \
    || [ -f "/usr/share/pixmaps/${base}.png" ]; then
    sed -i "s|^Icon=.*|Icon=${base}|" "$f" 2>/dev/null || true
  else
    echo "WARN: desktop $desk has no resolved icon file for $base" >&2
  fi
done

# Product theme must resolve hicolor + Yaru agentos-* (cache must be fresh)
gtk-update-icon-cache -f "$ICON_BASE" 2>/dev/null || true
for yaru in /usr/share/icons/Yaru /usr/share/icons/Yaru-dark; do
  [ -d "$yaru" ] || continue
  gtk-update-icon-cache -f "$yaru" 2>/dev/null || true
done
command -v update-icon-caches >/dev/null 2>&1 && update-icon-caches "$ICON_BASE" 2>/dev/null || true
update-desktop-database "$APP_DIR" 2>/dev/null || true

# Hard assert: dock favorites must have 48px icons (blank doc = FAIL)
for n in agentos-files agentos-settings agentos-browser agentos-talk agentos-term \
  agentos-applications agentos-software agentos-llm-config; do
  if [ ! -f "$ICON_BASE/48x48/apps/${n}.png" ] && [ ! -f "$ICON_BASE/128x128/apps/${n}.png" ]; then
    echo "ERR: dock icon still missing after install: $n" >&2
    DOCK_ICON_FAIL=1
  fi
done

if [ "$DOCK_ICON_FAIL" = "1" ]; then
  echo "DOCK_ICONS_FAILED" >&2
  exit 1
fi
echo "DOCK_ICONS_INSTALLED"
