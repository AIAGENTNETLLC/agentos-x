#!/bin/sh
# Apply shell chrome gsettings for current user session.
set -e
HERE="$(cd "$(dirname "$0")" && pwd)"
if [ -f /usr/share/agentos-x/ui/shell-chrome-gnome/defaults/gsettings.ini ]; then
  INI=/usr/share/agentos-x/ui/shell-chrome-gnome/defaults/gsettings.ini
elif [ -f /usr/local/lib/agentos/ui/shell-chrome-gnome/defaults/gsettings.ini ]; then
  INI=/usr/local/lib/agentos/ui/shell-chrome-gnome/defaults/gsettings.ini
else
  INI="$HERE/defaults/gsettings.ini"
fi
if ! command -v gsettings >/dev/null 2>&1; then
  echo "NOTE: gsettings missing — shell-chrome apply skipped"
  exit 0
fi
if [ -f "$INI" ]; then
  schema=""
  while IFS= read -r line || [ -n "$line" ]; do
    case "$line" in ""|\#*) continue ;; \[*\]) schema=$(printf '%s' "$line" | sed 's/^\[//;s/\]$//'); continue ;; esac
    key=$(printf '%s' "$line" | cut -d= -f1)
    val=$(printf '%s' "$line" | cut -d= -f2-)
    [ -n "$schema" ] && [ -n "$key" ] || continue
    gsettings set "$schema" "$key" "$val" 2>/dev/null && echo "OK $schema $key" || echo "SKIP $schema $key"
  done < "$INI"
fi
# suppress Ubuntu update-notifier in user session
gsettings set com.ubuntu.update-notifier no-show-notifications true 2>/dev/null || true
gsettings set com.ubuntu.update-notifier show-apport-crashes false 2>/dev/null || true

# 系统层 IME ensure（fcitx5 daemon + Super/Ctrl+Space + 基础快捷键）
IME_SH=""
for c in \
  /usr/local/bin/agentos-ensure-ime \
  /usr/share/agentos-x/ui/shell-chrome-gnome/bin/agentos-ensure-ime.sh \
  /usr/local/lib/agentos/ui/shell-chrome-gnome/bin/agentos-ensure-ime.sh \
  "$HERE/bin/agentos-ensure-ime.sh"
do
  if [ -x "$c" ]; then IME_SH="$c"; break; fi
done
if [ -n "$IME_SH" ]; then
  sh "$IME_SH" || echo "WARN ensure-ime failed"
else
  echo "SKIP ensure-ime (script missing)"
fi

# 系统层全局热键：唤起 IM Talk（元库 shell-chrome，非 IM 应用私有）
HOTKEY_SH=""
for c in \
  /usr/share/agentos-x/ui/shell-chrome-gnome/bin/agentos-bind-im-talk-hotkey.sh \
  /usr/local/lib/agentos/ui/shell-chrome-gnome/bin/agentos-bind-im-talk-hotkey.sh \
  "$HERE/bin/agentos-bind-im-talk-hotkey.sh"
do
  if [ -x "$c" ]; then HOTKEY_SH="$c"; break; fi
done
if [ -n "$HOTKEY_SH" ]; then
  sh "$HOTKEY_SH" || echo "WARN im-talk hotkey bind failed"
else
  echo "SKIP im-talk hotkey (script missing)"
fi

echo "shell-chrome-gnome apply done"
