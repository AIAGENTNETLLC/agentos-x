#!/bin/sh
# Apply AgentOS Yaru theme pack for current user session.
# Usage:
#   apply.sh | apply.sh ensure   — 已有 appearance stamp 则跳过（保留用户设置）
#   apply.sh force|dark|light    — 强制写出厂/指定主题
#   AGENTOS_FORCE_APPEARANCE=1 apply.sh
set -e
HERE="$(CDPATH= cd -- "$(dirname "$0")" && pwd)"
DEST_DEFAULTS="/usr/share/agentos-x/ui/theme-yaru-agentos/defaults"
if [ -d "$DEST_DEFAULTS" ]; then
  BASE="$DEST_DEFAULTS"
else
  BASE="$HERE/defaults"
fi

STAMP="${HOME}/.config/agentos-x/appearance-defaults.applied"
arg="${1:-ensure}"

if [ "$arg" = "ensure" ] || [ -z "$arg" ]; then
  if [ -f "$STAMP" ] && [ "${AGENTOS_FORCE_APPEARANCE:-0}" != "1" ]; then
    echo "theme-yaru-agentos: skip (user appearance stamp present)"
    exit 0
  fi
  case "${AGENTOS_COLOR_SCHEME:-prefer-dark}" in
    prefer-light|light|default|prefer-default) label=light ;;
    *) label=dark ;;
  esac
else
  case "$arg" in
    force) label=dark ;;
    light|prefer-light|default) label=light ;;
    dark|prefer-dark|*) label=dark ;;
  esac
fi

if [ "$label" = light ]; then
  INI="$BASE/gsettings-light.ini"
else
  INI="$BASE/gsettings-dark.ini"
  [ -f "$INI" ] || INI="$BASE/gsettings.ini"
fi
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

if [ "$label" = light ]; then
  gsettings set org.gnome.desktop.interface color-scheme 'prefer-light' 2>/dev/null || true
  gsettings set org.gnome.desktop.interface gtk-theme 'Yaru' 2>/dev/null || true
else
  gsettings set org.gnome.desktop.interface color-scheme 'prefer-dark' 2>/dev/null || true
  gsettings set org.gnome.desktop.interface gtk-theme 'Yaru-dark' 2>/dev/null || true
fi

if gsettings list-schemas 2>/dev/null | grep -q 'org.gnome.shell.extensions.user-theme'; then
  if [ "$label" = light ]; then
    gsettings set org.gnome.shell.extensions.user-theme name 'Yaru' 2>/dev/null || true
  else
    gsettings set org.gnome.shell.extensions.user-theme name 'Yaru-dark' 2>/dev/null || true
  fi
fi

mkdir -p "${HOME}/.config/agentos-x"
if [ ! -f "$STAMP" ]; then
  date -Iseconds >"$STAMP" 2>/dev/null || touch "$STAMP"
fi

echo "theme-yaru-agentos apply done ($label)"
