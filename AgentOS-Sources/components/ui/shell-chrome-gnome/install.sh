#!/bin/sh
# shell-chrome-gnome 0.5.8 — ibus+libpinyin (GNOME) + ensure-ime + IM Talk hotkey + ban HTML
set -e
ROOT="$(CDPATH= cd -- "$(dirname "$0")" && pwd)"
DEST="${AGENTOS_UI_SHELL_DIR:-/usr/share/agentos-x/ui/shell-chrome-gnome}"
echo "shell-chrome-gnome 0.5.8 (ibus+libpinyin · system hotkeys · ban HTML)"

if [ "$(id -u)" -eq 0 ]; then
  mkdir -p "$DEST/defaults" "$DEST/policies" "$DEST/bin" "$DEST"
  install -m 0644 "$ROOT/defaults/gsettings.ini" "$DEST/defaults/gsettings.ini"
  if [ -f "$ROOT/defaults/agentos-desktop-ime.sh" ]; then
    install -m 0644 "$ROOT/defaults/agentos-desktop-ime.sh" "$DEST/defaults/agentos-desktop-ime.sh"
  fi
  install -m 0644 "$ROOT/policies/disable-ubuntu-update-surface.list" "$DEST/policies/disable-ubuntu-update-surface.list"
  install -m 0755 "$ROOT/apply.sh" "$DEST/apply.sh"
  install -m 0755 "$ROOT/mask-ubuntu-update-surfaces.sh" "$DEST/mask-ubuntu-update-surfaces.sh"
  install -m 0644 "$ROOT/AGPK_MANIFEST.json" "$DEST/AGPK_MANIFEST.json"
  install -m 0644 "$ROOT/ADAPTATION.md" "$DEST/ADAPTATION.md" 2>/dev/null || true
  install -m 0644 "$ROOT/README.md" "$DEST/README.md" 2>/dev/null || true

  # Ban HTML WebKit product shells (overwrite any residual ISO WebKit launcher)
  if [ -f "$ROOT/bin/agentos-agentx" ]; then
    install -m 0755 "$ROOT/bin/agentos-agentx" "$DEST/bin/agentos-agentx"
    install -m 0755 "$ROOT/bin/agentos-agentx" /usr/local/bin/agentos-agentx
    install -m 0755 "$ROOT/bin/agentos-agentx" /usr/bin/agentos-agentx
    echo "OK agentos-agentx → HTML shell forbidden stub"
  fi
  if [ -f "$ROOT/bin/agentos-im-launch" ]; then
    install -m 0755 "$ROOT/bin/agentos-im-launch" "$DEST/bin/agentos-im-launch"
    install -m 0755 "$ROOT/bin/agentos-im-launch" /usr/local/bin/agentos-im-launch
    install -m 0755 "$ROOT/bin/agentos-im-launch" /usr/bin/agentos-im-launch 2>/dev/null || true
    echo "OK agentos-im-launch (native only · IME-aligned)"
  fi
  if [ -f "$ROOT/bin/agentos-bind-im-talk-hotkey.sh" ]; then
    install -m 0755 "$ROOT/bin/agentos-bind-im-talk-hotkey.sh" "$DEST/bin/agentos-bind-im-talk-hotkey.sh"
    install -m 0755 "$ROOT/bin/agentos-bind-im-talk-hotkey.sh" /usr/local/bin/agentos-bind-im-talk-hotkey
    echo "OK agentos-bind-im-talk-hotkey (system global hotkey)"
  fi
  # IME：fcitx TriggerKeys 在 GNOME 无效 → gsd custom-keybinding → agentos-ime-toggle
  if [ -f "$ROOT/bin/agentos-ime-toggle" ]; then
    install -m 0755 "$ROOT/bin/agentos-ime-toggle" "$DEST/bin/agentos-ime-toggle"
    install -m 0755 "$ROOT/bin/agentos-ime-toggle" /usr/local/bin/agentos-ime-toggle
    echo "OK agentos-ime-toggle"
  fi
  if [ -f "$ROOT/bin/agentos-ime-set" ]; then
    install -m 0755 "$ROOT/bin/agentos-ime-set" "$DEST/bin/agentos-ime-set"
    install -m 0755 "$ROOT/bin/agentos-ime-set" /usr/local/bin/agentos-ime-set
    echo "OK agentos-ime-set"
  fi
  if [ -f "$ROOT/bin/agentos-bind-ime-hotkey.sh" ]; then
    install -m 0755 "$ROOT/bin/agentos-bind-ime-hotkey.sh" "$DEST/bin/agentos-bind-ime-hotkey.sh"
    install -m 0755 "$ROOT/bin/agentos-bind-ime-hotkey.sh" /usr/local/bin/agentos-bind-ime-hotkey
    echo "OK agentos-bind-ime-hotkey (Super/Ctrl+Space → toggle)"
  fi
  if [ -f "$ROOT/bin/agentos-ensure-ime.sh" ]; then
    install -m 0755 "$ROOT/bin/agentos-ensure-ime.sh" "$DEST/bin/agentos-ensure-ime.sh"
    install -m 0755 "$ROOT/bin/agentos-ensure-ime.sh" /usr/local/bin/agentos-ensure-ime
    echo "OK agentos-ensure-ime (fcitx factory · GNOME hotkey bind)"
  fi
  # Desktop session IME env — system layer (SPEC 桌面输入)
  if [ -f "$ROOT/defaults/agentos-desktop-ime.sh" ]; then
    install -m 0644 "$ROOT/defaults/agentos-desktop-ime.sh" \
      /etc/profile.d/agentos-desktop-ime.sh
    echo "OK /etc/profile.d/agentos-desktop-ime.sh"
  fi
  # Factory IME = fcitx5（kent 2026-08-01）；ibus 仅紧急回落（无 fcitx / AGENTOS_IME=ibus）
  # 铁律：单后端 — ensure-ime 会杀另一侧，禁止双 IM
  mkdir -p /etc/environment.d
  cat > /etc/environment.d/90-agentos-ime.conf <<'EOF'
# AgentOS X Desktop IME — factory fcitx5
# Emergency: AGENTOS_IME=ibus + re-login (only if fcitx broken / lab)
GTK_IM_MODULE=fcitx
QT_IM_MODULE=fcitx
SDL_IM_MODULE=fcitx
XMODIFIERS=@im=fcitx
EOF
  echo "OK /etc/environment.d/90-agentos-ime.conf (fcitx factory)"
  mkdir -p /etc/xdg/autostart
  # Factory: enable fcitx5 autostart when package present
  if [ -x /usr/bin/fcitx5 ] || [ -f /usr/share/applications/org.fcitx.Fcitx5.desktop ]; then
    cat > /etc/xdg/autostart/org.fcitx.Fcitx5.desktop <<'EOF'
[Desktop Entry]
Type=Application
Name=Fcitx 5
Exec=/usr/bin/fcitx5 -d
Icon=fcitx
Terminal=false
X-GNOME-Autostart-enabled=true
X-GNOME-AutoRestart=true
OnlyShowIn=GNOME;Unity;
NoDisplay=true
EOF
    echo "OK fcitx5 system autostart enabled (factory path)"
  fi
  # Hide stock ibus autostart at system level (emergency path re-enables via ensure-ime)
  cat > /etc/xdg/autostart/ibus-autostart.desktop <<'EOF'
[Desktop Entry]
Type=Application
Name=IBus
Hidden=true
X-GNOME-Autostart-enabled=false
EOF
  echo "OK ibus system autostart hidden (emergency fallback only)"
  # Session ensure on login (fcitx factory · Super/Ctrl+Space)
  cat > /etc/xdg/autostart/agentos-ensure-ime.desktop <<'EOF'
[Desktop Entry]
Type=Application
Name=AgentOS Ensure IME
Comment=Factory fcitx5 IME glue; ibus only if no fcitx or AGENTOS_IME=ibus
Exec=/usr/local/bin/agentos-ensure-ime
X-GNOME-Autostart-enabled=true
NoDisplay=true
OnlyShowIn=GNOME;Unity;
EOF
  echo "OK /etc/xdg/autostart/agentos-ensure-ime.desktop"

  # Remove product HTML surfaces from web root (do not leave agentx.html as Talk)
  for html in \
    /opt/agentx/web/agentx.html \
    /opt/agentx/web/talk.html \
    /usr/share/agentos-x/web/agentx.html \
    /usr/share/agentos-x/web/talk.html
  do
    if [ -f "$html" ]; then
      mv -f "$html" "${html}.forbidden-by-agentos" 2>/dev/null \
        || rm -f "$html" 2>/dev/null || true
      echo "OK disabled HTML product surface: $html"
    fi
  done
  # avatar-field.html is IM transitional only — hide as product open path
  if [ -f /usr/share/agentnet-im/avatar-field.html ]; then
    chmod a-x /usr/share/agentnet-im/avatar-field.html 2>/dev/null || true
  fi

  # Patch net.agentnet.AgentX.desktop if present
  for apps in /usr/share/applications /usr/local/share/applications \
    /opt/agentos-control-center/share/applications
  do
    if [ -f "$apps/net.agentnet.AgentX.desktop" ]; then
      sed -i \
        -e 's|^Exec=.*|Exec=agentos-agentx|' \
        -e 's|^Name=.*|Name=AgentX (HTML shell removed)|' \
        "$apps/net.agentnet.AgentX.desktop" 2>/dev/null || true
    fi
  done

  # meta apply helper
  META_SRC=""
  for c in \
    "$ROOT/bin/apply-system-ui-desktop.sh" \
    "$ROOT/../../../scripts/apply-system-ui-desktop.sh" \
    "$ROOT/../../scripts/apply-system-ui-desktop.sh"
  do
    if [ -f "$c" ]; then META_SRC="$c"; break; fi
  done
  if [ -n "$META_SRC" ]; then
    install -m 0755 "$META_SRC" /usr/local/bin/agentos-apply-system-ui
    echo "OK agentos-apply-system-ui → /usr/local/bin"
  fi

  mkdir -p /etc/xdg/autostart
  cat > /etc/xdg/autostart/agentos-apply-system-ui.desktop <<'EOF'
[Desktop Entry]
Type=Application
Name=AgentOS System UI Apply
Comment=Apply AgentOS UI meta-lib gsettings (theme/dock/window/shell)
Exec=/usr/local/bin/agentos-apply-system-ui
X-GNOME-Autostart-enabled=true
NoDisplay=true
OnlyShowIn=GNOME;Unity;
EOF

  if [ "${AGENTOS_MASK_UBUNTU_UPDATE:-1}" = "1" ]; then
    sh "$DEST/mask-ubuntu-update-surfaces.sh" 2>/dev/null || true
    if [ -x /usr/local/bin/agentos-disable-ubuntu-update-surface.sh ]; then
      /usr/local/bin/agentos-disable-ubuntu-update-surface.sh 2>/dev/null || true
    fi
  fi
  echo "OK shell-chrome-gnome → $DEST"
else
  echo "non-root: skipped system install"
fi

if [ "${AGENTOS_APPLY_NOW:-0}" = "1" ]; then
  sh "$DEST/apply.sh" 2>/dev/null || sh "$ROOT/apply.sh" || true
fi
