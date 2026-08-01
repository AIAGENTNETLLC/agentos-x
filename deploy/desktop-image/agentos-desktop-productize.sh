#!/bin/bash
# AgentOS X Desktop productization vs FINAL 01/13
# Run as user agentx with session bus (login session), or from bake into dconf system db.
#
# 🔴 用户外观持久化（kent 2026-07-21）：
#   壁纸 / 明暗 / gtk-theme / 字体 等 **只在首次** 写入出厂默认。
#   之后设置里改的必须保留；禁止每次登录 productize 强写盖掉。
#   强制重置：rm ~/.config/agentos-x/appearance-defaults.applied 后重登，或 AGENTOS_FORCE_APPEARANCE=1
set -euo pipefail

export XDG_RUNTIME_DIR="${XDG_RUNTIME_DIR:-/run/user/$(id -u)}"
export DBUS_SESSION_BUS_ADDRESS="${DBUS_SESSION_BUS_ADDRESS:-unix:path=${XDG_RUNTIME_DIR}/bus}"
export DISPLAY="${DISPLAY:-:0}"
export WAYLAND_DISPLAY="${WAYLAND_DISPLAY:-wayland-0}"

CONF_DIR="${HOME}/.config/agentos-x"
mkdir -p "$CONF_DIR"
APPEARANCE_STAMP="${CONF_DIR}/appearance-defaults.applied"
DOCK_STAMP="${CONF_DIR}/dock-defaults.applied"
FORCE_APPEARANCE=0
if [ "${AGENTOS_FORCE_APPEARANCE:-0}" = "1" ]; then
  FORCE_APPEARANCE=1
fi

# ── Dock / favorites：仅首次（或 force）──
pick_browser_desktop() {
  for d in \
    firefox_firefox.desktop \
    firefox.desktop \
    org.gnome.Epiphany.desktop \
    chromium_chromium.desktop \
    chromium-browser.desktop \
    google-chrome.desktop
  do
    if [ -f "/usr/share/applications/$d" ] || [ -f "$HOME/.local/share/applications/$d" ]; then
      echo "$d"
      return 0
    fi
  done
  echo "org.gnome.Epiphany.desktop"
}

BROWSER_DESKTOP="$(pick_browser_desktop)"
if [ -f /usr/share/applications/agentos-files.desktop ]; then
  FAVS="['agentos-files.desktop', 'agentos-term.desktop', 'agentos-settings.desktop', 'agentos-browser.desktop', 'agentos-talk.desktop']"
else
  FAVS="['org.gnome.Nautilus.desktop', 'org.gnome.Terminal.desktop', 'org.gnome.Settings.desktop', '${BROWSER_DESKTOP}', 'agentnet-im.desktop']"
fi

if [ ! -f "$DOCK_STAMP" ] || [ "$FORCE_APPEARANCE" = "1" ]; then
  gsettings set org.gnome.shell favorite-apps "$FAVS" || true

  if command -v gnome-extensions >/dev/null 2>&1; then
    gnome-extensions enable ubuntu-dock@ubuntu.com 2>/dev/null || true
    gnome-extensions enable dash-to-dock@micxgx.gmail.com 2>/dev/null || true
  fi

  if gsettings list-schemas 2>/dev/null | grep -q dash-to-dock; then
    SCHEMA=org.gnome.shell.extensions.dash-to-dock
    gsettings set "$SCHEMA" dock-position 'BOTTOM' || true
    gsettings set "$SCHEMA" extend-height false || true
    gsettings set "$SCHEMA" dock-fixed true || true
    gsettings set "$SCHEMA" transparency-mode 'FIXED' || true
    gsettings set "$SCHEMA" background-opacity 0.72 || true
    gsettings set "$SCHEMA" dash-max-icon-size 48 || true
    gsettings set "$SCHEMA" show-trash false || true
    gsettings set "$SCHEMA" show-mounts false || true
    gsettings set "$SCHEMA" show-show-apps-button false || true
    gsettings set "$SCHEMA" show-running false || true
    gsettings set "$SCHEMA" show-favorites true || true
    gsettings set "$SCHEMA" always-center-icons true || true
    gsettings set "$SCHEMA" multi-monitor true || true
    gsettings set "$SCHEMA" autohide false || true
    gsettings set "$SCHEMA" require-pressure-to-show false || true
    gsettings set "$SCHEMA" intellihide false || true
    gsettings set "$SCHEMA" isolate-workspaces false || true
    gsettings set "$SCHEMA" apply-custom-theme true || true
    gsettings set "$SCHEMA" custom-theme-shrink true || true
    gsettings set "$SCHEMA" disable-overview-on-startup true || true
    dconf write /org/gnome/shell/extensions/dash-to-dock/dock-position "'BOTTOM'" 2>/dev/null || true
    dconf write /org/gnome/shell/extensions/dash-to-dock/extend-height false 2>/dev/null || true
    dconf write /org/gnome/shell/extensions/dash-to-dock/show-trash false 2>/dev/null || true
  fi
  date -Iseconds >"$DOCK_STAMP" 2>/dev/null || touch "$DOCK_STAMP"
  echo "PRODUCTIZE: dock defaults applied (first login)"
else
  echo "PRODUCTIZE: dock defaults skipped (user stamp $DOCK_STAMP)"
fi

# ── 外观（主题/壁纸/颜色）：仅首次 ──
if [ ! -f "$APPEARANCE_STAMP" ] || [ "$FORCE_APPEARANCE" = "1" ]; then
  gsettings set org.gnome.desktop.interface color-scheme 'prefer-dark' || true
  # Latin-first UI fonts (CJK primary widens panel clock "07 : 09")
  gsettings set org.gnome.desktop.interface font-name 'Cantarell 11' || true
  gsettings set org.gnome.desktop.interface document-font-name 'Noto Sans CJK SC 11' || true
  gsettings set org.gnome.desktop.interface monospace-font-name 'DejaVu Sans Mono 11' || true
  gsettings set org.gnome.desktop.interface gtk-theme 'Yaru-dark' || true
  gsettings set org.gnome.desktop.interface icon-theme 'Yaru' || true
  gsettings set org.gnome.desktop.interface clock-show-seconds false || true
  gsettings set org.gnome.desktop.wm.preferences button-layout 'close,minimize,maximize:' || true
  # E-20260801-3: factory wallpapers (do NOT default to picture-options=none solid)
  gsettings set org.gnome.desktop.background primary-color '#1D1D1F' || true
  gsettings set org.gnome.desktop.background secondary-color '#1D1D1F' || true
  gsettings set org.gnome.desktop.background color-shading-type 'solid' || true
  _wp_dark=""
  _wp_light=""
  if [ -f /usr/share/backgrounds/agentos/agentos-default.svg ]; then
    _wp_dark=/usr/share/backgrounds/agentos/agentos-default.svg
  elif [ -f /usr/share/backgrounds/agentos-x/wallpaper.png ]; then
    _wp_dark=/usr/share/backgrounds/agentos-x/wallpaper.png
  fi
  if [ -f /usr/share/backgrounds/agentos/agentos-light.svg ]; then
    _wp_light=/usr/share/backgrounds/agentos/agentos-light.svg
  else
    _wp_light="$_wp_dark"
  fi
  if [ -n "$_wp_dark" ]; then
    gsettings set org.gnome.desktop.background picture-uri "file://${_wp_dark}" || true
    gsettings set org.gnome.desktop.background picture-uri-dark "file://${_wp_dark}" || true
    if [ -n "$_wp_light" ]; then
      gsettings set org.gnome.desktop.background picture-uri "file://${_wp_light}" || true
      # dark stays agentos-default when dual assets exist
      [ -f /usr/share/backgrounds/agentos/agentos-default.svg ] && \
        gsettings set org.gnome.desktop.background picture-uri-dark \
          'file:///usr/share/backgrounds/agentos/agentos-default.svg' || true
    fi
    gsettings set org.gnome.desktop.background picture-options 'zoom' || true
    echo "PRODUCTIZE: wallpaper set → $_wp_dark"
  else
    # last resort solid only if no product assets (should not happen on full tip bake)
    gsettings set org.gnome.desktop.background picture-options 'none' || true
    echo "PRODUCTIZE: WARN no agentos wallpaper assets — solid fallback"
  fi
  date -Iseconds >"$APPEARANCE_STAMP" 2>/dev/null || touch "$APPEARANCE_STAMP"
  echo "PRODUCTIZE: appearance defaults applied (first login)"
else
  echo "PRODUCTIZE: appearance defaults skipped (user stamp $APPEARANCE_STAMP)"
fi

# Always: product policy (not user appearance)
gsettings set com.ubuntu.update-notifier no-show-notifications true 2>/dev/null || true
gsettings set com.ubuntu.update-notifier show-apport-crashes false 2>/dev/null || true
# Quiet toasts: banners off. Center clock must NOT show permanent mute glyph —
# that is CSS-hidden in session gnome-shell.css (DND icon ≠ product clock type).
gsettings set org.gnome.desktop.notifications show-banners false 2>/dev/null || true || true

# Always: top-bar type-first clock (weekday + time; long date only in calendar popover)
# Product chrome — not optional wallpaper/theme preference.
gsettings set org.gnome.desktop.interface clock-show-date false 2>/dev/null || true
gsettings set org.gnome.desktop.interface clock-show-weekday true 2>/dev/null || true
gsettings set org.gnome.desktop.interface clock-show-seconds false 2>/dev/null || true
gsettings set org.gnome.desktop.interface clock-format '24h' 2>/dev/null || true

# Always: top-bar leading control extension (readable 活动 / Activities)
if command -v gnome-extensions >/dev/null 2>&1; then
  gnome-extensions enable agentos-panel-leading@agentnet.ink 2>/dev/null || true
fi

# Always: IME + system hotkeys (SPEC fcitx5 · Super/Ctrl+Space · IM Talk Super+Shift+I)
# Fix dead Chinese: env=fcitx while daemon not running / missing frontend / fake ibus source.
if [ -x /usr/local/bin/agentos-ensure-ime ]; then
  /usr/local/bin/agentos-ensure-ime 2>/dev/null || true
elif [ -x /usr/share/agentos-x/ui/shell-chrome-gnome/bin/agentos-ensure-ime.sh ]; then
  sh /usr/share/agentos-x/ui/shell-chrome-gnome/bin/agentos-ensure-ime.sh 2>/dev/null || true
fi

# Always: project local agent status for IM Talk (reproducible; no secrets)
# IM probes /opt/agentx/agent-status.json — must not require hand-edit on each machine.
export AGENTX_HOME="${AGENTX_HOME:-/opt/agentx}"
if [ -x /usr/local/bin/project-im-agent-status ]; then
  /usr/local/bin/project-im-agent-status 2>/dev/null || true
elif [ -x "${AGENTX_HOME}/../share/agentos-x/scripts/project-im-agent-status.sh" ]; then
  bash "${AGENTX_HOME}/../share/agentos-x/scripts/project-im-agent-status.sh" 2>/dev/null || true
elif command -v agentx >/dev/null 2>&1; then
  agentx --home "$AGENTX_HOME" im-status-project 2>/dev/null || true
fi

mkdir -p "$HOME/.config/autostart"
for junk in \
  ubuntu-report-on-upgrade.desktop \
  gnome-initial-setup-first-login.desktop \
  gnome-welcome-tour.desktop \
  org.gnome.Software.desktop \
  update-notifier.desktop \
  software-properties-gtk.desktop \
  snap-userd-autostart.desktop
do
  printf '%s\n' '[Desktop Entry]' 'Hidden=true' 'X-GNOME-Autostart-enabled=false' \
    > "$HOME/.config/autostart/$junk"
done

cat > "$HOME/.config/autostart/agentos-agentx.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Name=AgentX
Exec=env GDK_BACKEND=wayland agentos-agentx
Icon=net.agentnet.AgentX
X-GNOME-Autostart-enabled=true
OnlyShowIn=GNOME;Unity;
EOF

if [ ! -f "$HOME/.config/agentos-x/firstboot.done" ]; then
  cat > "$HOME/.config/autostart/agentos-x-firstboot.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Name=AgentOS X Firstboot
Exec=env GDK_BACKEND=wayland agentos-x-firstboot
Icon=net.agentnet.AgentX
X-GNOME-Autostart-enabled=true
OnlyShowIn=GNOME;Unity;
EOF
else
  printf '%s\n' '[Desktop Entry]' 'Hidden=true' > "$HOME/.config/autostart/agentos-x-firstboot.desktop"
fi


# 🔴 语言随系统：禁止每次登录强写 zh_CN（否则设置→英文后 UI/时间仍中文）
# 仅当用户尚未有 locale 环境文件时写入出厂默认；已有文件一律不碰。
# GNOME「区域和语言」会写 accountsservice / environment.d；productize 不得覆盖。
mkdir -p "$HOME/.config/environment.d"
LOCALE_CONF="$HOME/.config/environment.d/00-agentos-locale.conf"
if [ ! -f "$LOCALE_CONF" ] && [ "${AGENTOS_FORCE_LOCALE:-0}" != "1" ]; then
  # First login only — default zh_CN for new appliance accounts
  cat > "$LOCALE_CONF" <<'EOF'
LANG=zh_CN.UTF-8
LANGUAGE=zh_CN:zh:en
LC_MESSAGES=zh_CN.UTF-8
LC_CTYPE=zh_CN.UTF-8
EOF
  echo "PRODUCTIZE: wrote first-login locale default $LOCALE_CONF"
elif [ "${AGENTOS_FORCE_LOCALE:-0}" = "1" ]; then
  cat > "$LOCALE_CONF" <<'EOF'
LANG=zh_CN.UTF-8
LANGUAGE=zh_CN:zh:en
LC_MESSAGES=zh_CN.UTF-8
LC_CTYPE=zh_CN.UTF-8
EOF
  echo "PRODUCTIZE: FORCE locale conf rewritten"
else
  echo "PRODUCTIZE: locale conf kept (follow user/system language): $LOCALE_CONF"
fi
# Sync locale conf from GNOME region / session (so English sticks across reboots)
if [ -x /usr/local/bin/agentos-sync-user-locale ]; then
  /usr/local/bin/agentos-sync-user-locale || true
elif [ -x /usr/share/agentos-x/desktop-base/src/scripts/agentos-sync-user-locale.sh ]; then
  sh /usr/share/agentos-x/desktop-base/src/scripts/agentos-sync-user-locale.sh || true
fi

# AgentOS UI meta-lib apply — **ensure only** after first appearance stamp
# (theme/wallpaper must not force defaults every login)
if [ -x /usr/local/bin/agentos-apply-system-ui ]; then
  AGENTOS_UI_APPLY_MODE=ensure /usr/local/bin/agentos-apply-system-ui || true
elif [ -x /usr/share/agentos-x/ui/shell-chrome-gnome/apply.sh ]; then
  for _a in theme-yaru-agentos window-chrome-gtk shell-chrome-gnome dock-agentos; do
    if [ -x "/usr/share/agentos-x/ui/$_a/apply.sh" ]; then
      sh "/usr/share/agentos-x/ui/$_a/apply.sh" ensure 2>/dev/null \
        || sh "/usr/share/agentos-x/ui/$_a/apply.sh" || true
    fi
  done
fi

echo "PRODUCTIZE_OK favs=$(gsettings get org.gnome.shell favorite-apps 2>/dev/null)"
echo "dock=$(gsettings get org.gnome.shell.extensions.dash-to-dock dock-position 2>/dev/null || echo n/a)"
echo "browser_desktop=$BROWSER_DESKTOP"
echo "appearance_stamp=$APPEARANCE_STAMP dock_stamp=$DOCK_STAMP"
