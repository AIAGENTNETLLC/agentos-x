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
  if [ -f "$ROOT/bin/agentos-ensure-ime.sh" ]; then
    install -m 0755 "$ROOT/bin/agentos-ensure-ime.sh" "$DEST/bin/agentos-ensure-ime.sh"
    install -m 0755 "$ROOT/bin/agentos-ensure-ime.sh" /usr/local/bin/agentos-ensure-ime
    echo "OK agentos-ensure-ime (ibus+libpinyin GNOME path)"
  fi
  # Desktop session IME env — system layer (SPEC 桌面输入)
  if [ -f "$ROOT/defaults/agentos-desktop-ime.sh" ]; then
    install -m 0644 "$ROOT/defaults/agentos-desktop-ime.sh" \
      /etc/profile.d/agentos-desktop-ime.sh
    echo "OK /etc/profile.d/agentos-desktop-ime.sh"
  fi
  # GNOME product IME = ibus + libpinyin（与 gnome-session 同轨，可提交进输入框）
  # 事故：env=fcitx + 会话 ibus → 候选有、选不进。系统默认勿再强写 fcitx。
  mkdir -p /etc/environment.d
  cat > /etc/environment.d/90-agentos-ime.conf <<'EOF'
# AgentOS X Desktop IME — GNOME path: ibus + libpinyin
# Override with AGENTOS_IME=fcitx only after full session re-login.
GTK_IM_MODULE=ibus
QT_IM_MODULE=ibus
SDL_IM_MODULE=ibus
XMODIFIERS=@im=ibus
EOF
  echo "OK /etc/environment.d/90-agentos-ime.conf (ibus)"
  mkdir -p /etc/xdg/autostart
  # Do NOT autostart fcitx5 by default (dual-IM breaks commit). Hide if present.
  if [ -f /usr/share/applications/org.fcitx.Fcitx5.desktop ]; then
    cat > /etc/xdg/autostart/org.fcitx.Fcitx5.desktop <<'EOF'
[Desktop Entry]
Type=Application
Name=Fcitx 5
Hidden=true
X-GNOME-Autostart-enabled=false
EOF
    echo "OK fcitx5 autostart disabled (ibus product path)"
  fi
  # Session ensure on login (ibus-daemon + libpinyin sources + Super+Space)
  cat > /etc/xdg/autostart/agentos-ensure-ime.desktop <<'EOF'
[Desktop Entry]
Type=Application
Name=AgentOS Ensure IME
Comment=Align ibus/libpinyin env and Super+Space for Chinese input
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
