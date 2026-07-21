#!/bin/sh
# AgentOS X · 系统层 · 全局唤起 IM Talk
# 归属：shell-chrome-gnome（桌面元库 / 系统 UI），禁止由 IM 应用私有 gsettings 冒充系统。
# 键位：Super+Shift+I → agentos-im-launch（可改本脚本常量后 apply）
set -eu

NAME="IM Talk"
BINDING="<Super><Shift>i"
CMD="/usr/local/bin/agentos-im-launch"
if [ ! -x "$CMD" ]; then
  if [ -x /usr/bin/agentos-im-launch ]; then
    CMD=/usr/bin/agentos-im-launch
  elif [ -x /usr/bin/agentnet-im ]; then
    CMD=/usr/bin/agentnet-im
  else
    CMD=agentos-im-launch
  fi
fi

if ! command -v gsettings >/dev/null 2>&1; then
  echo "SKIP agentos-bind-im-talk-hotkey: no gsettings"
  exit 0
fi

SCHEMA_LIST=org.gnome.settings-daemon.plugins.media-keys
SCHEMA_CUSTOM=org.gnome.settings-daemon.plugins.media-keys.custom-keybinding
PATH_PREFIX=/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/custom

# relocatable: gsettings set SCHEMA:PATH KEY VALUE
gset_custom() {
  # $1=path $2=key $3=value
  gsettings set "${SCHEMA_CUSTOM}:$1" "$2" "$3"
}
gget_custom() {
  gsettings get "${SCHEMA_CUSTOM}:$1" "$2" 2>/dev/null || true
}

raw=$(gsettings get "$SCHEMA_LIST" custom-keybindings 2>/dev/null || echo "@as []")
# find existing IM Talk slot
slot=""
i=0
while [ "$i" -lt 32 ]; do
  p="${PATH_PREFIX}${i}/"
  n=$(gget_custom "$p" name)
  n=$(printf '%s' "$n" | tr -d "'\"")
  if [ "$n" = "$NAME" ] || printf '%s' "$n" | grep -q "IM Talk"; then
    slot="$p"
    break
  fi
  c=$(gget_custom "$p" command)
  if printf '%s' "$c" | grep -q "agentos-im-launch\|agentnet-im"; then
    slot="$p"
    break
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
  echo "FAIL no free custom-keybinding slot"
  exit 1
fi

gset_custom "$slot" name "$NAME"
gset_custom "$slot" command "$CMD"
gset_custom "$slot" binding "$BINDING"

# ensure path is in list
if ! printf '%s' "$raw" | grep -q "$slot"; then
  if printf '%s' "$raw" | grep -Eq '@as \[\]|^@as \[\]$|^\[\]$'; then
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

echo "OK system hotkey: $BINDING → $CMD ($slot)"
