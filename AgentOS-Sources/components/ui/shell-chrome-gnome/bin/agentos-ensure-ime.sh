#!/bin/sh
# AgentOS X · 系统层 · 会话输入法收口
# 归属：shell-chrome-gnome。登录 / productize 调用。
#
# 产品决策（2026-08-01 事故钉死）：
#   GNOME 会话默认注入 GTK_IM_MODULE=ibus。若再强推 fcitx5 而不重登，
#   会出现「候选列表有、选不进输入框」（daemon/env/IC 分叉）。
#   → Desktop/GNOME **默认 ibus + libpinyin**（与会话同轨，可提交）。
#   → 仅当 AGENTOS_IME=fcitx 或会话已是 fcitx 时走 fcitx5。
#
# 切换中文：Super+Space（GNOME input-sources）
# IM Talk：Super+Shift+I
set -eu

# Prefer live gnome-shell DISPLAY (often :1 after gdm, not :0)
if [ -z "${DISPLAY:-}" ] || [ "${DISPLAY}" = ":0" ]; then
  _gs=$(pgrep -n -u "$(id -u)" gnome-shell 2>/dev/null || true)
  if [ -n "$_gs" ] && [ -r "/proc/$_gs/environ" ]; then
    _d=$(tr '\0' '\n' <"/proc/$_gs/environ" 2>/dev/null | sed -n 's/^DISPLAY=//p' | head -1)
    [ -n "$_d" ] && DISPLAY="$_d"
  fi
fi
export DISPLAY="${DISPLAY:-:0}"
export XDG_RUNTIME_DIR="${XDG_RUNTIME_DIR:-/run/user/$(id -u)}"
export DBUS_SESSION_BUS_ADDRESS="${DBUS_SESSION_BUS_ADDRESS:-unix:path=${XDG_RUNTIME_DIR}/bus}"
if [ -z "${XAUTHORITY:-}" ] && [ -f "${XDG_RUNTIME_DIR}/gdm/Xauthority" ]; then
  export XAUTHORITY="${XDG_RUNTIME_DIR}/gdm/Xauthority"
fi

CONF_DIR="${HOME}/.config/agentos-x"
mkdir -p "$CONF_DIR" "${HOME}/.config/environment.d" "${HOME}/.config/autostart" 2>/dev/null || true
IME_STAMP="${CONF_DIR}/ime-defaults.applied"
FORCE="${AGENTOS_FORCE_IME:-0}"

have_fcitx=0
command -v fcitx5 >/dev/null 2>&1 && have_fcitx=1
command -v fcitx >/dev/null 2>&1 && have_fcitx=1
have_ibus=0
command -v ibus-daemon >/dev/null 2>&1 && have_ibus=1
have_libpinyin=0
if dpkg -l ibus-libpinyin 2>/dev/null | grep -q '^ii'; then
  have_libpinyin=1
elif [ -e /usr/share/ibus/component/libpinyin.xml ] || [ -e /usr/lib/ibus-libpinyin ]; then
  have_libpinyin=1
fi

# Session already running IM module (from gnome-shell)
session_im=""
_gs=$(pgrep -n -u "$(id -u)" gnome-shell 2>/dev/null || true)
if [ -n "$_gs" ] && [ -r "/proc/$_gs/environ" ]; then
  session_im=$(tr '\0' '\n' <"/proc/$_gs/environ" 2>/dev/null | sed -n 's/^GTK_IM_MODULE=//p' | head -1)
fi

# Policy: GNOME/ibus session → ibus product path (commit works).
# Force fcitx only via AGENTOS_IME=fcitx after full re-login with fcitx env.
backend=ibus
case "${AGENTOS_IME:-}" in
  fcitx|fcitx5)
    if [ "$have_fcitx" = "1" ]; then backend=fcitx; fi
    ;;
  ibus)
    backend=ibus
    ;;
  *)
    case "$session_im" in
      fcitx|fcitx5) backend=fcitx ;;
      ibus|*) backend=ibus ;;
    esac
    # Prefer ibus when available — GNOME native
    if [ "$have_ibus" = "1" ]; then
      backend=ibus
    elif [ "$have_fcitx" = "1" ]; then
      backend=fcitx
    fi
    ;;
esac

write_env() {
  b="$1"
  cat > "${HOME}/.config/environment.d/90-agentos-ime.conf" <<EOF
# AgentOS X IME — managed by agentos-ensure-ime
GTK_IM_MODULE=${b}
QT_IM_MODULE=${b}
SDL_IM_MODULE=${b}
XMODIFIERS=@im=${b}
AGENTOS_IME_BACKEND=${b}
EOF
  # Push into current session activation environment (no re-login for new apps)
  if command -v dbus-update-activation-environment >/dev/null 2>&1; then
    dbus-update-activation-environment --systemd \
      "GTK_IM_MODULE=${b}" "QT_IM_MODULE=${b}" "SDL_IM_MODULE=${b}" "XMODIFIERS=@im=${b}" \
      2>/dev/null || true
  fi
}

apply_system_shortcuts() {
  command -v gsettings >/dev/null 2>&1 || return 0
  cur=$(gsettings get org.gnome.shell.keybindings toggle-overview 2>/dev/null || echo "")
  case "$cur" in
    ''|'@as []'|'[]')
      gsettings set org.gnome.shell.keybindings toggle-overview "['<Super>s']" 2>/dev/null || true
      ;;
  esac
  gsettings set org.gnome.shell.keybindings toggle-application-view "['<Super>a']" 2>/dev/null || true
  gsettings set org.gnome.desktop.wm.keybindings switch-applications \
    "['<Super>Tab', '<Alt>Tab']" 2>/dev/null || true
  gsettings set org.gnome.desktop.wm.keybindings close "['<Alt>F4']" 2>/dev/null || true
  gsettings set org.gnome.desktop.wm.keybindings minimize "['<Super>h']" 2>/dev/null || true
  gsettings set org.gnome.desktop.wm.keybindings panel-run-dialog "['<Alt>F2']" 2>/dev/null || true
  if [ -x /usr/local/bin/agentos-bind-im-talk-hotkey ]; then
    /usr/local/bin/agentos-bind-im-talk-hotkey 2>/dev/null || true
  elif [ -x /usr/share/agentos-x/ui/shell-chrome-gnome/bin/agentos-bind-im-talk-hotkey.sh ]; then
    sh /usr/share/agentos-x/ui/shell-chrome-gnome/bin/agentos-bind-im-talk-hotkey.sh 2>/dev/null || true
  fi
}

# ── ibus + libpinyin (GNOME default product path) ──
apply_ibus() {
  write_env ibus
  export GTK_IM_MODULE=ibus QT_IM_MODULE=ibus SDL_IM_MODULE=ibus XMODIFIERS=@im=ibus

  # Stop fcitx so classicui cannot steal keys without IC commit
  if pgrep -x fcitx5 >/dev/null 2>&1 || pgrep -x fcitx >/dev/null 2>&1; then
    pkill -x fcitx5 2>/dev/null || true
    pkill -x fcitx 2>/dev/null || true
    sleep 0.3
    echo "IME: stopped fcitx (avoid dual-IM no-commit)"
  fi
  # Disable fcitx autostart for this user when on ibus path
  mkdir -p "${HOME}/.config/autostart"
  if [ -f /etc/xdg/autostart/org.fcitx.Fcitx5.desktop ] || [ -f /usr/share/applications/org.fcitx.Fcitx5.desktop ]; then
    cat > "${HOME}/.config/autostart/org.fcitx.Fcitx5.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Name=Fcitx 5
Hidden=true
X-GNOME-Autostart-enabled=false
EOF
  fi

  if ! pgrep -x ibus-daemon >/dev/null 2>&1; then
    ibus-daemon -drx >/dev/null 2>&1 || ibus-daemon -drx &
    sleep 0.6
  fi

  if command -v gsettings >/dev/null 2>&1; then
    gsettings set org.gnome.desktop.interface gtk-im-module 'ibus' 2>/dev/null || true
    if [ "$have_libpinyin" = "1" ]; then
      if [ ! -f "$IME_STAMP" ] || [ "$FORCE" = "1" ]; then
        gsettings set org.gnome.desktop.input-sources sources \
          "[('xkb', 'us'), ('ibus', 'libpinyin')]" 2>/dev/null || true
      fi
      # Ensure list contains libpinyin even after stamp
      src=$(gsettings get org.gnome.desktop.input-sources sources 2>/dev/null || echo "")
      case "$src" in
        *libpinyin*) ;;
        *)
          gsettings set org.gnome.desktop.input-sources sources \
            "[('xkb', 'us'), ('ibus', 'libpinyin')]" 2>/dev/null || true
          ;;
      esac
    else
      echo "IME: WARN ibus-libpinyin not installed — Chinese engine missing"
      if [ ! -f "$IME_STAMP" ] || [ "$FORCE" = "1" ]; then
        gsettings set org.gnome.desktop.input-sources sources "[('xkb', 'us')]" 2>/dev/null || true
      fi
    fi
    # Super+Space = GNOME switch input source (us <-> libpinyin)
    gsettings set org.gnome.desktop.wm.keybindings switch-input-source \
      "['<Super>space', 'XF86Keyboard']" 2>/dev/null || true
    gsettings set org.gnome.desktop.wm.keybindings switch-input-source-backward \
      "['<Shift><Super>space', '<Shift>XF86Keyboard']" 2>/dev/null || true
  fi

  # Soft-set engine if possible
  if command -v ibus >/dev/null 2>&1 && [ "$have_libpinyin" = "1" ]; then
    ibus engine libpinyin 2>/dev/null || ibus engine "libpinyin" 2>/dev/null || true
  fi

  # IME panel visual polish (AgentNet mint / readable CJK)
  # show: 1 = auto when composing (not always-on clutter)
  # lookup-table-orientation: 0 = horizontal candidate row (cleaner on desktop)
  if command -v gsettings >/dev/null 2>&1; then
    gsettings set org.freedesktop.ibus.panel use-custom-font true 2>/dev/null || true
    gsettings set org.freedesktop.ibus.panel custom-font 'Noto Sans CJK SC 13' 2>/dev/null \
      || gsettings set org.freedesktop.ibus.panel custom-font 'Sans 13' 2>/dev/null || true
    gsettings set org.freedesktop.ibus.panel lookup-table-orientation 0 2>/dev/null || true
    gsettings set org.freedesktop.ibus.panel show 1 2>/dev/null || true
    gsettings set org.freedesktop.ibus.panel show-im-name true 2>/dev/null || true
    gsettings set org.freedesktop.ibus.panel xkb-icon-rgba '#3DF59A' 2>/dev/null || true
    gsettings set org.freedesktop.ibus.panel follow-input-cursor-when-always-shown true 2>/dev/null || true
    # libpinyin: larger candidates when schema present
    if gsettings list-schemas 2>/dev/null | grep -q 'com.github.libpinyin.ibus-libpinyin'; then
      gsettings set com.github.libpinyin.ibus-libpinyin.init-chinese true 2>/dev/null || true
      gsettings set com.github.libpinyin.ibus-libpinyin.orientation 0 2>/dev/null || true
    fi
  fi

  echo "IME_BACKEND=ibus SWITCH=Super+Space (us↔libpinyin)"
  if [ "$have_libpinyin" != "1" ]; then
    echo "IME_NEED_PKG=ibus-libpinyin"
  fi
}

# ── fcitx5 (opt-in / non-GNOME) ──
apply_fcitx() {
  write_env fcitx
  export GTK_IM_MODULE=fcitx QT_IM_MODULE=fcitx SDL_IM_MODULE=fcitx XMODIFIERS=@im=fcitx

  mkdir -p "${HOME}/.config/fcitx5" "${HOME}/.config/autostart"
  if [ ! -f "${HOME}/.config/fcitx5/profile" ] || [ "$FORCE" = "1" ] || [ ! -f "$IME_STAMP" ]; then
    cat > "${HOME}/.config/fcitx5/profile" <<'EOF'
[Groups/0]
Name=Default
Default Layout=us
DefaultIM=pinyin

[Groups/0/Items/0]
Name=keyboard-us
Layout=

[Groups/0/Items/1]
Name=pinyin
Layout=

[GroupOrder]
0=Default
EOF
  fi
  if [ ! -f "${HOME}/.config/fcitx5/config" ] || [ "$FORCE" = "1" ] || [ ! -f "$IME_STAMP" ]; then
    cat > "${HOME}/.config/fcitx5/config" <<'EOF'
[Hotkey/TriggerKeys]
0=Super+space
1=Control+space

[Behavior]
ActiveByDefault=False
ShareInputState=No
# Embed preedit; false helps some X11 toolkits commit via classicui only
PreeditInApplication=True
EOF
  fi

  cat > "${HOME}/.config/autostart/org.fcitx.Fcitx5.desktop" <<'EOF'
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

  # Stop ibus to avoid dual IC
  pkill -x ibus-daemon 2>/dev/null || true

  if ! pgrep -x fcitx5 >/dev/null 2>&1 && ! pgrep -x fcitx >/dev/null 2>&1; then
    if command -v fcitx5 >/dev/null 2>&1; then
      fcitx5 -d >/dev/null 2>&1 || true
      sleep 0.4
    fi
  fi

  if command -v gsettings >/dev/null 2>&1; then
    gsettings set org.gnome.desktop.interface gtk-im-module 'fcitx' 2>/dev/null || true
    if [ ! -f "$IME_STAMP" ] || [ "$FORCE" = "1" ]; then
      gsettings set org.gnome.desktop.input-sources sources "[('xkb', 'us')]" 2>/dev/null || true
    fi
    # Free Super+Space for fcitx
    gsettings set org.gnome.desktop.wm.keybindings switch-input-source "['XF86Keyboard']" 2>/dev/null || true
  fi
  echo "IME_BACKEND=fcitx SWITCH=Super+Space|Ctrl+Space"
}

# ── main ──
if [ "$backend" = "fcitx" ] && [ "$have_fcitx" = "1" ]; then
  apply_fcitx
elif [ "$have_ibus" = "1" ]; then
  apply_ibus
elif [ "$have_fcitx" = "1" ]; then
  apply_fcitx
else
  write_env xim
  echo "IME_BACKEND=none WARN"
fi

apply_system_shortcuts

if [ ! -f "$IME_STAMP" ] || [ "$FORCE" = "1" ]; then
  date -Iseconds >"$IME_STAMP" 2>/dev/null || touch "$IME_STAMP"
fi

running=none
pgrep -x ibus-daemon >/dev/null 2>&1 && running=ibus
pgrep -x fcitx5 >/dev/null 2>&1 && running=fcitx5
echo "IME_ENSURE_OK backend=$backend running=$running session_im=${session_im:-?} display=$DISPLAY"
