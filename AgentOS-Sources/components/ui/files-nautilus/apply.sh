#!/bin/sh
# User-session Nautilus defaults for AgentOS Files.
set -e
HERE="$(cd "$(dirname "$0")" && pwd)"
if [ -f /usr/share/agentos-x/ui/files-nautilus/defaults/gsettings.ini ]; then
  INI=/usr/share/agentos-x/ui/files-nautilus/defaults/gsettings.ini
else
  INI="$HERE/defaults/gsettings.ini"
fi
if ! command -v gsettings >/dev/null 2>&1; then
  echo "NOTE: gsettings missing — files apply skipped"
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
echo "files-nautilus apply done"
