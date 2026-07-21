#!/bin/sh
# Apply all desktop UI meta-lib gsettings packs (user session).
# Default mode=ensure：主题/壁纸/dock 在用户已改过之后不再强写。
# force：AGENTOS_UI_APPLY_MODE=force 或首参 force
set -eu
ROOT="${AGENTOS_UI_ROOT:-/usr/share/agentos-x/ui}"
DEV_UI="$(CDPATH= cd -- "$(dirname "$0")/../components/ui" 2>/dev/null && pwd || true)"
MODE="${AGENTOS_UI_APPLY_MODE:-${1:-ensure}}"
echo "apply-system-ui-desktop (ROOT=$ROOT MODE=$MODE)"

apply_one() {
  c="$1"
  extra="${2:-}"
  if [ -x "$ROOT/$c/apply.sh" ]; then
    echo "=== $c ==="
    # shellcheck disable=SC2086
    sh "$ROOT/$c/apply.sh" $extra || echo "WARN $c apply failed"
  elif [ -n "$DEV_UI" ] && [ -x "$DEV_UI/$c/apply.sh" ]; then
    echo "=== $c (dev tree) ==="
    # shellcheck disable=SC2086
    sh "$DEV_UI/$c/apply.sh" $extra || true
  else
    echo "SKIP $c (no apply.sh)"
  fi
}

# theme/wallpaper/dock respect ensure; shell-chrome still applies policy keys (update-notifier etc.)
for c in theme-yaru-agentos wallpaper-agentos; do
  apply_one "$c" "$MODE"
done
for c in window-chrome-gtk shell-chrome-gnome; do
  apply_one "$c"
done
apply_one "dock-agentos" "$MODE"
for c in files-nautilus terminal-gnome; do
  apply_one "$c"
done
echo "apply-system-ui-desktop done"
echo "tip: 用户改壁纸/主题后重启应保留；强制出厂: AGENTOS_FORCE_APPEARANCE=1 或删 ~/.config/agentos-x/*-defaults.applied"
