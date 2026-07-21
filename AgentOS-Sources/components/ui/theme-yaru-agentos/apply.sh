#!/bin/sh
# Apply AgentOS Yaru theme pack for current user session.
# Usage:
#   apply.sh                 # default dark (AGENTOS_COLOR_SCHEME or prefer-dark)
#   apply.sh dark|light      # explicit
#   AGENTOS_COLOR_SCHEME=prefer-light apply.sh
set -e
HERE="$(CDPATH= cd -- "$(dirname "$0")" && pwd)"
DEST_DEFAULTS="/usr/share/agentos-x/ui/theme-yaru-agentos/defaults"
if [ -d "$DEST_DEFAULTS" ]; then
  BASE="$DEST_DEFAULTS"
else
  BASE="$HERE/defaults"
fi

mode="${1:-}"
if [ -z "$mode" ]; then
  case "${AGENTOS_COLOR_SCHEME:-prefer-dark}" in
    prefer-light|light|default|prefer-default) mode=light ;;
    *) mode=dark ;;
  esac
fi
case "$mode" in
  light|prefer-light|default) INI="$BASE/gsettings-light.ini"; label=light ;;
  dark|prefer-dark|*)         INI="$BASE/gsettings-dark.ini";  label=dark
    [ -f "$INI" ] || INI="$BASE/gsettings.ini"
    ;;
esac
[ -f "$INI" ] || INI="$BASE/gsettings.ini"

if ! command -v gsettings >/dev/null 2>&1; then
  echo "NOTE: gsettings missing — theme apply skipped"
  exit 0
fi

echo "theme-yaru-agentos apply ($label) from $INI"
schema=""
while IFS= read -r line || [ -n "$line" ]; do
  case "$line" in
    ""|\#*) continue ;;
    \[*\]) schema=$(printf '%s' "$line" | sed 's/^\[//;s/\]$//'); continue ;;
  esac
  key=$(printf '%s' "$line" | cut -d= -f1 | tr -d ' ')
  val=$(printf '%s' "$line" | cut -d= -f2-)
  [ -n "$schema" ] && [ -n "$key" ] || continue
  gsettings set "$schema" "$key" "$val" 2>/dev/null \
    && echo "OK $schema $key=$val" \
    || echo "SKIP $schema $key"
done < "$INI"

# Hard fallbacks if ini partially skipped
if [ "$label" = light ]; then
  gsettings set org.gnome.desktop.interface color-scheme 'prefer-light' 2>/dev/null || true
  gsettings set org.gnome.desktop.interface gtk-theme 'Yaru' 2>/dev/null || true
else
  gsettings set org.gnome.desktop.interface color-scheme 'prefer-dark' 2>/dev/null || true
  gsettings set org.gnome.desktop.interface gtk-theme 'Yaru-dark' 2>/dev/null || true
fi

# Optional: gnome-shell user-theme if extension present
if gsettings list-schemas 2>/dev/null | grep -q 'org.gnome.shell.extensions.user-theme'; then
  if [ "$label" = light ]; then
    gsettings set org.gnome.shell.extensions.user-theme name 'Yaru' 2>/dev/null || true
  else
    gsettings set org.gnome.shell.extensions.user-theme name 'Yaru-dark' 2>/dev/null || true
  fi
fi

echo "theme-yaru-agentos apply done ($label)"
