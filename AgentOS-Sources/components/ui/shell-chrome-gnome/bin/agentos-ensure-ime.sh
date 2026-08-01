#!/bin/sh
# AgentOS X · 系统层 · 会话输入法收口
# 归属：shell-chrome-gnome。登录 / productize 调用。
#
# 产品决策（2026-08-01 · kent：出厂只认 fcitx · ibus 仅紧急回落）：
#   候选框/引擎用发行版成熟方案，禁止手搓 theme/CSS。
#   出厂主路径：fcitx5 + chinese-addons 拼音 + material-color（+ 可选 rime）。
#   紧急回落：仅当无 fcitx5 二进制，或显式 AGENTOS_IME=ibus → ibus + libpinyin。
#   铁律：禁止双 IM（fcitx UI + ibus IC = 候选有、选不进）。
#   覆盖：AGENTOS_IME=fcitx|ibus（默认不设 = fcitx 优先）
#
# 切换中文：Super+Space | Ctrl+Space
# IM Talk：Super+Shift+I
set -eu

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
have_material=0
[ -d /usr/share/fcitx5/themes/Material-Color-blue ] && have_material=1
have_rime=0
if [ -f /usr/share/fcitx5/inputmethod/rime.conf ] \
  || [ -e /usr/lib/x86_64-linux-gnu/fcitx5/librime.so ] \
  || ls /usr/lib/*/fcitx5/librime.so >/dev/null 2>&1; then
  have_rime=1
fi

session_im=""
_gs=$(pgrep -n -u "$(id -u)" gnome-shell 2>/dev/null || true)
if [ -n "$_gs" ] && [ -r "/proc/$_gs/environ" ]; then
  session_im=$(tr '\0' '\n' <"/proc/$_gs/environ" 2>/dev/null | sed -n 's/^GTK_IM_MODULE=//p' | head -1)
fi

# Factory = fcitx when present; ibus only emergency (no fcitx) or AGENTOS_IME=ibus
backend=none
case "${AGENTOS_IME:-}" in
  fcitx|fcitx5)
    if [ "$have_fcitx" = "1" ]; then backend=fcitx; elif [ "$have_ibus" = "1" ]; then backend=ibus; fi
    ;;
  ibus)
    # Explicit emergency / lab: force ibus even if fcitx is installed
    if [ "$have_ibus" = "1" ]; then backend=ibus; elif [ "$have_fcitx" = "1" ]; then backend=fcitx; fi
    ;;
  *)
    if [ "$have_fcitx" = "1" ]; then backend=fcitx
    elif [ "$have_ibus" = "1" ]; then backend=ibus
    fi
    ;;
esac

write_env() {
  b="$1"
  cat > "${HOME}/.config/environment.d/90-agentos-ime.conf" <<EOF
# AgentOS X IME — managed by agentos-ensure-ime
# Factory: fcitx · ibus only emergency fallback (no fcitx or AGENTOS_IME=ibus)
GTK_IM_MODULE=${b}
QT_IM_MODULE=${b}
SDL_IM_MODULE=${b}
XMODIFIERS=@im=${b}
AGENTOS_IME_BACKEND=${b}
EOF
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
  # fcitx TriggerKeys 在 GNOME 上不可靠 → gsd custom-keybinding 切输入法
  if [ -x /usr/local/bin/agentos-bind-ime-hotkey ]; then
    /usr/local/bin/agentos-bind-ime-hotkey 2>/dev/null || true
  elif [ -x /usr/share/agentos-x/ui/shell-chrome-gnome/bin/agentos-bind-ime-hotkey.sh ]; then
    sh /usr/share/agentos-x/ui/shell-chrome-gnome/bin/agentos-bind-ime-hotkey.sh 2>/dev/null || true
  fi
}

# ── ibus emergency fallback only (no fcitx5, or AGENTOS_IME=ibus) ──
apply_ibus() {
  write_env ibus
  export GTK_IM_MODULE=ibus QT_IM_MODULE=ibus SDL_IM_MODULE=ibus XMODIFIERS=@im=ibus

  if pgrep -x fcitx5 >/dev/null 2>&1 || pgrep -x fcitx >/dev/null 2>&1; then
    pkill -x fcitx5 2>/dev/null || true
    pkill -x fcitx 2>/dev/null || true
    sleep 0.3
  fi
  mkdir -p "${HOME}/.config/autostart"
  # Emergency path: hide fcitx autostart so dual-IM cannot return
  cat > "${HOME}/.config/autostart/org.fcitx.Fcitx5.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Name=Fcitx 5
Hidden=true
X-GNOME-Autostart-enabled=false
EOF

  if ! pgrep -x ibus-daemon >/dev/null 2>&1; then
    ibus-daemon -drx >/dev/null 2>&1 || ibus-daemon -drx &
    sleep 0.6
  fi

  if command -v gsettings >/dev/null 2>&1; then
    gsettings set org.gnome.desktop.interface gtk-im-module 'ibus' 2>/dev/null || true
    if [ "$have_libpinyin" = "1" ]; then
      gsettings set org.gnome.desktop.input-sources sources \
        "[('xkb', 'us'), ('ibus', 'libpinyin')]" 2>/dev/null || true
    fi
    gsettings set org.gnome.desktop.wm.keybindings switch-input-source \
      "['<Super>space', 'XF86Keyboard']" 2>/dev/null || true
    gsettings set org.gnome.desktop.wm.keybindings switch-input-source-backward \
      "['<Shift><Super>space', '<Shift>XF86Keyboard']" 2>/dev/null || true
    # Stock gsettings only — no hand CSS theme
    gsettings set org.freedesktop.ibus.panel use-custom-font true 2>/dev/null || true
    gsettings set org.freedesktop.ibus.panel custom-font 'Noto Sans CJK SC 15' 2>/dev/null || true
    gsettings set org.freedesktop.ibus.panel lookup-table-orientation 1 2>/dev/null || true
    if gsettings list-schemas 2>/dev/null | grep -qx 'com.github.libpinyin.ibus-libpinyin.libpinyin'; then
      _lp='com.github.libpinyin.ibus-libpinyin.libpinyin'
      gsettings set "$_lp" lookup-table-orientation 1 2>/dev/null || true
      gsettings set "$_lp" lookup-table-page-size 5 2>/dev/null || true
    fi
  fi
  if command -v ibus >/dev/null 2>&1 && [ "$have_libpinyin" = "1" ]; then
    ibus engine libpinyin 2>/dev/null || true
  fi
  echo "IME_BACKEND=ibus EMERGENCY_FALLBACK SWITCH=Super+Space (factory path is fcitx5)"
}

# ── fcitx5 product path: chinese-addons pinyin + Material Color theme (+ optional rime) ──
apply_fcitx() {
  write_env fcitx
  export GTK_IM_MODULE=fcitx QT_IM_MODULE=fcitx SDL_IM_MODULE=fcitx XMODIFIERS=@im=fcitx

  mkdir -p "${HOME}/.config/fcitx5/conf" "${HOME}/.config/autostart" 2>/dev/null || true

  # Input group: keyboard + pinyin (+ rime if package present)
  if [ ! -f "${HOME}/.config/fcitx5/profile" ] || [ "$FORCE" = "1" ] || [ ! -f "$IME_STAMP" ]; then
    if [ "$have_rime" = "1" ]; then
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

[Groups/0/Items/2]
Name=rime
Layout=

[GroupOrder]
0=Default
EOF
    else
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
  fi

  if [ ! -f "${HOME}/.config/fcitx5/config" ] || [ "$FORCE" = "1" ] || [ ! -f "$IME_STAMP" ]; then
    cat > "${HOME}/.config/fcitx5/config" <<'EOF'
[Hotkey/TriggerKeys]
0=Super+space
1=Control+space

[Behavior]
ActiveByDefault=False
ShareInputState=All
PreeditInApplication=True
# 必须 True：否则用户 Super+Space 已切到拼音但零提示，以为「切不了中文」
ShowInputMethodInformation=True
ShowInputMethodInformationWhenFocusIn=True
ShowFirstInputMethodInformation=True
EOF
  fi
  # 已有 config 时也强制打开切换提示（不重写整文件）
  if [ -f "${HOME}/.config/fcitx5/config" ]; then
    if grep -q '^ShowInputMethodInformation=False' "${HOME}/.config/fcitx5/config" 2>/dev/null; then
      sed -i 's/^ShowInputMethodInformation=False/ShowInputMethodInformation=True/' \
        "${HOME}/.config/fcitx5/config" 2>/dev/null || true
    fi
  fi

  # classicui: ONLY point at distro Material Color theme — zero hand-drawn assets
  theme=default
  dark=default-dark
  if [ "$have_material" = "1" ]; then
    theme=Material-Color-blue
    dark=Material-Color-deepPurple
  fi
  cat > "${HOME}/.config/fcitx5/conf/classicui.conf" <<EOF
# Distro theme (fcitx5-material-color) — not AgentOS hand-rolled
Vertical Candidate List=False
PerScreenDPI=True
Font="Noto Sans CJK SC 14"
MenuFont="Noto Sans CJK SC 12"
TrayFont="Noto Sans CJK SC Bold 11"
PreferTextIcon=False
ShowLayoutNameInIcon=True
UseInputMethodLanguageToDisplayText=True
Theme=${theme}
DarkTheme=${dark}
UseDarkTheme=True
UseAccentColor=True
EOF

  # fcitx5-pinyin engine knobs (package: fcitx5-chinese-addons) — keep stock defaults mostly
  if [ ! -f "${HOME}/.config/fcitx5/conf/pinyin.conf" ] || [ "$FORCE" = "1" ]; then
    cat > "${HOME}/.config/fcitx5/conf/pinyin.conf" <<'EOF'
# fcitx5-chinese-addons pinyin — stock engine, mild page size for panel
PageSize=7
EmojiEnabled=True
CloudPinyinEnabled=False
Prediction=False
PreeditMode="Composing pinyin"
FirstRun=False
EOF
  fi

  # Rime: use distro luna_pinyin_simp if present (no custom schema hand-write)
  if [ "$have_rime" = "1" ]; then
    mkdir -p "${HOME}/.local/share/fcitx5/rime"
    if [ ! -f "${HOME}/.local/share/fcitx5/rime/default.custom.yaml" ] || [ "$FORCE" = "1" ]; then
      cat > "${HOME}/.local/share/fcitx5/rime/default.custom.yaml" <<'EOF'
# Point Rime at distro schemas only (rime-data-luna-pinyin / pinyin-simp)
patch:
  schema_list:
    - schema: luna_pinyin_simp
    - schema: luna_pinyin
    - schema: pinyin_simp
EOF
    fi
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

  # Single backend: kill ibus
  if pgrep -x ibus-daemon >/dev/null 2>&1; then
    pkill -x ibus-daemon 2>/dev/null || true
    pkill -x ibus-ui-gtk3 2>/dev/null || true
    sleep 0.3
  fi
  cat > "${HOME}/.config/autostart/ibus-autostart.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Name=IBus
Hidden=true
X-GNOME-Autostart-enabled=false
EOF

  # 铁律（E-20260801-2 现场）：健康 fcitx5 运行中禁止 -r / pkill。
  # fcitx5-remote -r = SIGTERM 重启，与 gnome-shell 抢会话 → 黑屏/掉线。
  # 仅未启动时拉起；FORCE=1 才允许软重启。
  if ! pgrep -x fcitx5 >/dev/null 2>&1; then
    fcitx5 -d >/dev/null 2>&1 || true
    sleep 0.5
  elif [ "$FORCE" = "1" ] && command -v fcitx5-remote >/dev/null 2>&1; then
    fcitx5-remote -r 2>/dev/null || true
    sleep 0.4
  fi

  if command -v gsettings >/dev/null 2>&1; then
    gsettings set org.gnome.desktop.interface gtk-im-module 'fcitx' 2>/dev/null || true
    # 出厂：GNOME sources 只保留 xkb，中文走 fcitx 引擎（禁双 IM）。
    # 必须同步 current=0，避免 sources 缩短后 current 越界 → shell StDrawingArea -2147483648。
    if [ ! -f "$IME_STAMP" ] || [ "$FORCE" = "1" ]; then
      gsettings set org.gnome.desktop.input-sources sources "[('xkb', 'us')]" 2>/dev/null || true
      gsettings set org.gnome.desktop.input-sources current 0 2>/dev/null || true
    else
      # 已 stamp：若 current 越界，仍钳到 0（防历次 ibus→fcitx 残留）
      _cur=$(gsettings get org.gnome.desktop.input-sources current 2>/dev/null || echo "uint32 0")
      _n=$(gsettings get org.gnome.desktop.input-sources sources 2>/dev/null | tr -cd '(' | wc -c | tr -d ' ')
      case "$_cur" in
        *[!0-9]*) _ci=0 ;;
        *) _ci=$(echo "$_cur" | tr -cd '0-9'); [ -z "$_ci" ] && _ci=0 ;;
      esac
      if [ -n "$_n" ] && [ "$_n" -gt 0 ] 2>/dev/null && [ "$_ci" -ge "$_n" ] 2>/dev/null; then
        gsettings set org.gnome.desktop.input-sources current 0 2>/dev/null || true
      fi
    fi
    # Super+Space / Ctrl+Space 归 fcitx（见 profile/config）；GNOME 侧让出
    gsettings set org.gnome.desktop.wm.keybindings switch-input-source "['XF86Keyboard']" 2>/dev/null || true
    gsettings set org.gnome.desktop.wm.keybindings switch-input-source-backward "['<Shift>XF86Keyboard']" 2>/dev/null || true
  fi

  miss=""
  [ "$have_material" != "1" ] && miss="${miss}fcitx5-material-color "
  [ "$have_rime" != "1" ] && miss="${miss}fcitx5-rime "
  echo "IME_BACKEND=fcitx ENGINE=pinyin(+rime) THEME=${theme} SWITCH=Super+Space|Ctrl+Space"
  if [ -n "$miss" ]; then
    echo "IME_NEED_PKG=${miss}"
  fi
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
echo "IME_ENSURE_OK backend=$backend running=$running material=$have_material rime=$have_rime session_im=${session_im:-?} display=$DISPLAY"
