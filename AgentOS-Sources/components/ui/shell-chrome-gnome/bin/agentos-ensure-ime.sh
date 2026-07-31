#!/bin/sh
# AgentOS X · 系统层 · 会话输入法收口（SPEC 桌面输入 = fcitx5）
# 归属：shell-chrome-gnome。登录/productize 调用；禁止各应用私写 IME。
#
# 修什么：
#  1) env 指 fcitx 但 daemon 未起 → 中文输入全死
#  2) 缺 gtk/qt frontend 包时 GTK 应用挂不上 IM module
#  3) GNOME input-sources 配了 ibus/libpinyin 但未装引擎 → 假中文源
#  4) 切换键：fcitx Super+Space / Ctrl+Space；并避免与 GNOME 抢 Super+Space
set -eu

export DISPLAY="${DISPLAY:-:0}"
export XDG_RUNTIME_DIR="${XDG_RUNTIME_DIR:-/run/user/$(id -u)}"
export DBUS_SESSION_BUS_ADDRESS="${DBUS_SESSION_BUS_ADDRESS:-unix:path=${XDG_RUNTIME_DIR}/bus}"
export WAYLAND_DISPLAY="${WAYLAND_DISPLAY:-wayland-0}"

CONF_DIR="${HOME}/.config/agentos-x"
mkdir -p "$CONF_DIR" "${HOME}/.config/environment.d" "${HOME}/.config/fcitx5" \
  "${HOME}/.config/autostart" 2>/dev/null || true
IME_STAMP="${CONF_DIR}/ime-defaults.applied"
FORCE="${AGENTOS_FORCE_IME:-0}"

have_fcitx=0
if command -v fcitx5 >/dev/null 2>&1; then
  have_fcitx=1
elif command -v fcitx >/dev/null 2>&1; then
  have_fcitx=1
fi

have_ibus=0
if command -v ibus-daemon >/dev/null 2>&1; then
  have_ibus=1
fi

# ── 1) Session environment.d（GNOME 会话读这个，不只 profile.d）──
write_env() {
  backend="$1"
  cat > "${HOME}/.config/environment.d/90-agentos-ime.conf" <<EOF
# AgentOS X IME — managed by agentos-ensure-ime (do not hand-edit for product path)
GTK_IM_MODULE=${backend}
QT_IM_MODULE=${backend}
SDL_IM_MODULE=${backend}
XMODIFIERS=@im=${backend}
AGENTOS_IME_BACKEND=${backend}
EOF
}

# ── 2) fcitx5 product profile + hotkeys ──
write_fcitx_defaults() {
  # profile: Default group = keyboard-us + pinyin
  if [ ! -f "${HOME}/.config/fcitx5/profile" ] || [ "$FORCE" = "1" ] \
    || [ ! -f "$IME_STAMP" ]; then
    cat > "${HOME}/.config/fcitx5/profile" <<'EOF'
[Groups/0]
# Group Name
Name=Default
# Layout
Default Layout=us
# Default Input Method
DefaultIM=pinyin

[Groups/0/Items/0]
# Name
Name=keyboard-us
# Layout
Layout=

[Groups/0/Items/1]
# Name
Name=pinyin
# Layout
Layout=

[GroupOrder]
0=Default
EOF
  fi

  # config: Super+Space + Ctrl+Space as trigger (中/英)
  if [ ! -f "${HOME}/.config/fcitx5/config" ] || [ "$FORCE" = "1" ] \
    || [ ! -f "$IME_STAMP" ]; then
    cat > "${HOME}/.config/fcitx5/config" <<'EOF'
[Hotkey]
# Enumerate when press trigger key repeatedly
EnumerateWithTriggerKeys=True
# Temporally switch between first and current Input Method
AltTriggerKeys=
# Skip first input method while enumerating
EnumerateSkipFirst=False

[Hotkey/TriggerKeys]
0=Super+space
1=Control+space

[Hotkey/EnumerateForwardKeys]
0=

[Hotkey/EnumerateBackwardKeys]
0=

[Hotkey/EnumerateGroupForwardKeys]
0=Super+Change_Toggle

[Hotkey/EnumerateGroupBackwardKeys]
0=

[Behavior]
# Active By Default
ActiveByDefault=False
# Share Input State
ShareInputState=No
# Show preedit in application
PreeditInApplication=True
EOF
  fi
}

# ── 3) Autostart fcitx5 (system + user) ──
ensure_fcitx_autostart() {
  # User-level always (survives missing /etc/xdg)
  cat > "${HOME}/.config/autostart/org.fcitx.Fcitx5.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Name=Fcitx 5
Name[zh_CN]=Fcitx 5 输入法
Comment=AgentOS X system input method
Exec=/usr/bin/fcitx5 -d
Icon=fcitx
Terminal=false
Categories=System;Utility;
X-GNOME-Autostart-enabled=true
X-GNOME-AutoRestart=true
OnlyShowIn=GNOME;Unity;X-Cinnamon;MATE;
NoDisplay=true
EOF
}

start_fcitx() {
  if pgrep -x fcitx5 >/dev/null 2>&1 || pgrep -x fcitx >/dev/null 2>&1; then
    echo "IME: fcitx already running"
    return 0
  fi
  if command -v fcitx5 >/dev/null 2>&1; then
    # -d daemonize; ignore failure if display not ready (login race)
    fcitx5 -d >/dev/null 2>&1 || fcitx5 >/dev/null 2>&1 &
    sleep 0.4
    if pgrep -x fcitx5 >/dev/null 2>&1; then
      echo "IME: started fcitx5"
      return 0
    fi
  fi
  echo "IME: WARN fcitx5 start failed (packages/session?)"
  return 1
}

# ── 4) GNOME keys: do not steal Super+Space from fcitx ──
apply_gnome_for_fcitx() {
  if ! command -v gsettings >/dev/null 2>&1; then
    return 0
  fi
  # Single xkb source — Chinese goes through fcitx, not missing ibus engines
  if [ ! -f "$IME_STAMP" ] || [ "$FORCE" = "1" ]; then
    gsettings set org.gnome.desktop.input-sources sources "[('xkb', 'us')]" 2>/dev/null || true
  fi
  # Free Super+Space for fcitx TriggerKeys (GNOME default was Super+space)
  gsettings set org.gnome.desktop.wm.keybindings switch-input-source "['XF86Keyboard']" 2>/dev/null || true
  gsettings set org.gnome.desktop.wm.keybindings switch-input-source-backward "['<Shift>XF86Keyboard']" 2>/dev/null || true
  gsettings set org.gnome.desktop.interface gtk-im-module 'fcitx' 2>/dev/null || true
}

apply_gnome_for_ibus() {
  if ! command -v gsettings >/dev/null 2>&1; then
    return 0
  fi
  if [ ! -f "$IME_STAMP" ] || [ "$FORCE" = "1" ]; then
    if dpkg -l ibus-libpinyin 2>/dev/null | grep -q '^ii'; then
      gsettings set org.gnome.desktop.input-sources sources "[('xkb', 'us'), ('ibus', 'libpinyin')]" 2>/dev/null || true
    else
      gsettings set org.gnome.desktop.input-sources sources "[('xkb', 'us')]" 2>/dev/null || true
    fi
  fi
  gsettings set org.gnome.desktop.wm.keybindings switch-input-source \
    "['<Super>space', 'XF86Keyboard']" 2>/dev/null || true
  gsettings set org.gnome.desktop.wm.keybindings switch-input-source-backward \
    "['<Shift><Super>space', '<Shift>XF86Keyboard']" 2>/dev/null || true
  gsettings set org.gnome.desktop.interface gtk-im-module 'ibus' 2>/dev/null || true
}

# ── 5) Product system shortcuts (always soft-ensure, no wipe user customs) ──
apply_system_shortcuts() {
  if ! command -v gsettings >/dev/null 2>&1; then
    return 0
  fi
  # Overview: Super alone is mutter special-case; keep schema non-empty for tools
  cur=$(gsettings get org.gnome.shell.keybindings toggle-overview 2>/dev/null || echo "")
  case "$cur" in
    ''|'@as []'|'[]')
      gsettings set org.gnome.shell.keybindings toggle-overview "['<Super>s']" 2>/dev/null || true
      ;;
  esac
  # App grid · app switcher · window · run
  gsettings set org.gnome.shell.keybindings toggle-application-view "['<Super>a']" 2>/dev/null || true
  gsettings set org.gnome.desktop.wm.keybindings switch-applications \
    "['<Super>Tab', '<Alt>Tab']" 2>/dev/null || true
  gsettings set org.gnome.desktop.wm.keybindings close "['<Alt>F4']" 2>/dev/null || true
  gsettings set org.gnome.desktop.wm.keybindings minimize "['<Super>h']" 2>/dev/null || true
  gsettings set org.gnome.desktop.wm.keybindings panel-run-dialog "['<Alt>F2']" 2>/dev/null || true

  # IM Talk global hotkey (system layer)
  if [ -x /usr/local/bin/agentos-bind-im-talk-hotkey ]; then
    /usr/local/bin/agentos-bind-im-talk-hotkey 2>/dev/null || true
  elif [ -x /usr/share/agentos-x/ui/shell-chrome-gnome/bin/agentos-bind-im-talk-hotkey.sh ]; then
    sh /usr/share/agentos-x/ui/shell-chrome-gnome/bin/agentos-bind-im-talk-hotkey.sh 2>/dev/null || true
  fi
}

# ── main ──
backend=ibus
if [ "$have_fcitx" = "1" ]; then
  backend=fcitx
  write_env fcitx
  write_fcitx_defaults
  ensure_fcitx_autostart
  apply_gnome_for_fcitx
  start_fcitx || true
  # Export for this process / productize child
  export AGENTOS_IME_FORCE=1
  # shellcheck disable=SC1091
  if [ -f /etc/profile.d/agentos-desktop-ime.sh ]; then
    # shellcheck source=/dev/null
    . /etc/profile.d/agentos-desktop-ime.sh
  fi
  export GTK_IM_MODULE=fcitx QT_IM_MODULE=fcitx SDL_IM_MODULE=fcitx XMODIFIERS=@im=fcitx
  echo "IME_BACKEND=fcitx SWITCH=Super+Space|Ctrl+Space"
elif [ "$have_ibus" = "1" ]; then
  backend=ibus
  write_env ibus
  apply_gnome_for_ibus
  export GTK_IM_MODULE=ibus QT_IM_MODULE=ibus SDL_IM_MODULE=ibus XMODIFIERS=@im=ibus
  if ! pgrep -x ibus-daemon >/dev/null 2>&1; then
    ibus-daemon -drx >/dev/null 2>&1 || true
  fi
  echo "IME_BACKEND=ibus SWITCH=Super+Space (need ibus-libpinyin for Chinese)"
else
  write_env xim
  echo "IME_BACKEND=none WARN no fcitx5/ibus"
fi

apply_system_shortcuts

if [ ! -f "$IME_STAMP" ] || [ "$FORCE" = "1" ]; then
  date -Iseconds >"$IME_STAMP" 2>/dev/null || touch "$IME_STAMP"
  echo "IME: defaults stamped $IME_STAMP"
fi

# Status line for smoke
running=no
pgrep -x fcitx5 >/dev/null 2>&1 && running=fcitx5
pgrep -x ibus-daemon >/dev/null 2>&1 && running="${running}+ibus"
echo "IME_ENSURE_OK backend=$backend running=$running"
