#!/bin/sh
# AgentOS X · 系统层 · 全局切换输入法快捷键
# 归属：shell-chrome-gnome。ensure-ime / apply 调用。
#
# 宇 2026-08-01：fcitx TriggerKeys 在 GNOME 上无效；必须 gsd custom-keybinding
# → agentos-ime-toggle（fcitx5-remote -t / dbus Toggle）。
set -eu

NAME="切换输入法"
BINDING_PRIMARY="<Super>space"
BINDING_ALT="<Primary>space"
CMD="/usr/local/bin/agentos-ime-toggle"
if [ ! -x "$CMD" ]; then
  if [ -x /usr/share/agentos-x/ui/shell-chrome-gnome/bin/agentos-ime-toggle ]; then
    CMD=/usr/share/agentos-x/ui/shell-chrome-gnome/bin/agentos-ime-toggle
  fi
fi

if ! command -v gsettings >/dev/null 2>&1; then
  echo "SKIP agentos-bind-ime-hotkey: no gsettings"
  exit 0
fi

SCHEMA_LIST=org.gnome.settings-daemon.plugins.media-keys
SCHEMA_CUSTOM=org.gnome.settings-daemon.plugins.media-keys.custom-keybinding
PATH_PREFIX=/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/custom

gset_custom() {
  gsettings set "${SCHEMA_CUSTOM}:$1" "$2" "$3"
}
gget_custom() {
  gsettings get "${SCHEMA_CUSTOM}:$1" "$2" 2>/dev/null || true
}

ensure_slot() {
  # $1=name fragment $2=binding $3=command → prints path
  want_name="$1"
  want_bind="$2"
  want_cmd="$3"
  slot=""
  i=0
  while [ "$i" -lt 32 ]; do
    p="${PATH_PREFIX}${i}/"
    n=$(gget_custom "$p" name)
    n=$(printf '%s' "$n" | tr -d "'\"")
    c=$(gget_custom "$p" command)
    if [ "$n" = "$want_name" ] || printf '%s' "$c" | grep -q "agentos-ime-toggle"; then
      # reuse if same name or already toggle; prefer matching binding slot later
      b=$(gget_custom "$p" binding | tr -d "'\"")
      if [ "$b" = "$want_bind" ] || [ -z "$slot" ]; then
        slot="$p"
        if [ "$b" = "$want_bind" ]; then
          break
        fi
      fi
    fi
    i=$((i + 1))
  done
  if [ -z "$slot" ]; then
    i=0
    while [ "$i" -lt 32 ]; do
      p="${PATH_PREFIX}${i}/"
      n=$(gget_custom "$p" name)
      n=$(printf '%s' "$n" | tr -d "'\" ")
      if [ -z "$n" ]; then
        slot="$p"
        break
      fi
      i=$((i + 1))
    done
  fi
  if [ -z "$slot" ]; then
    echo "FAIL no free custom-keybinding slot for $want_name" >&2
    return 1
  fi
  gset_custom "$slot" name "$want_name"
  gset_custom "$slot" command "$want_cmd"
  gset_custom "$slot" binding "$want_bind"
  # ensure in list
  raw=$(gsettings get "$SCHEMA_LIST" custom-keybindings 2>/dev/null || echo "@as []")
  if ! printf '%s' "$raw" | grep -q "$slot"; then
    if printf '%s' "$raw" | grep -Eq '@as \[\]|^\[\]$'; then
      gsettings set "$SCHEMA_LIST" custom-keybindings "['$slot']"
    else
      list=$(printf '%s' "$raw" | sed 's/^@as //;s/^\[//;s/\]$//')
      if [ -z "$list" ]; then
        gsettings set "$SCHEMA_LIST" custom-keybindings "['$slot']"
      else
        gsettings set "$SCHEMA_LIST" custom-keybindings "[$list, '$slot']"
      fi
    fi
  fi
  echo "OK system hotkey: $want_bind → $want_cmd ($slot)"
}

ensure_slot "$NAME" "$BINDING_PRIMARY" "$CMD"
ensure_slot "${NAME}(Ctrl)" "$BINDING_ALT" "$CMD"

# 确保 GNOME 自身 switch-input-source 不抢 Super+Space（仅 XF86）
gsettings set org.gnome.desktop.wm.keybindings switch-input-source "['XF86Keyboard']" 2>/dev/null || true
gsettings set org.gnome.desktop.wm.keybindings switch-input-source-backward "['<Shift>XF86Keyboard']" 2>/dev/null || true
