#!/bin/bash
# Install FINAL-style monochrome dock launchers + Chinese names.
set -euo pipefail

ICON_SRC="${1:-/usr/share/agentos-x/icons-final}"
APP_DIR="/usr/share/applications"
ICON_BASE="/usr/share/icons/hicolor"
BIN_DIR="/usr/local/bin"

install_icon() {
  local name="$1"
  local src="$ICON_SRC/${name}.png"
  [ -f "$src" ] || src="$ICON_SRC/${name}-128.png"
  [ -f "$src" ] || return 0
  for sz in 128 256 512; do
    local s="$ICON_SRC/${name}-${sz}.png"
    [ -f "$s" ] || s="$src"
    install -D -m 644 "$s" "$ICON_BASE/${sz}x${sz}/apps/${name}.png"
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
Name=文件
Name[zh_CN]=文件
Comment=Files
Exec=nautilus --new-window %U
Icon=agentos-files
Terminal=false
Categories=Utility;Core;FileManager;
StartupNotify=true
EOF

cat > /tmp/agentos-term.desktop <<'EOF'
[Desktop Entry]
Type=Application
Name=终端
Name[zh_CN]=终端
Comment=Terminal
Exec=gnome-terminal
Icon=agentos-term
Terminal=false
Categories=System;TerminalEmulator;
StartupNotify=true
EOF

cat > /tmp/agentos-settings.desktop <<'EOF'
[Desktop Entry]
Type=Application
Name=设置
Name[zh_CN]=设置
Comment=AgentOS System Settings
Exec=agentos-settings
Icon=org.gnome.Settings
Terminal=false
Categories=Settings;GNOME;GTK;
StartupNotify=true
EOF

cat > /tmp/agentos-browser.desktop <<'EOF'
[Desktop Entry]
Type=Application
Name=浏览器
Name[zh_CN]=浏览器
Comment=Web Browser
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

for n in agentos-files agentos-term agentos-settings agentos-browser agentos-talk; do
  install_icon "$n"
done

gtk-update-icon-cache -f "$ICON_BASE" 2>/dev/null || true
update-desktop-database "$APP_DIR" 2>/dev/null || true

echo "DOCK_ICONS_INSTALLED"
