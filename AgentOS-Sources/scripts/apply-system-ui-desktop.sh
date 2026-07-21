#!/bin/sh
# Apply all desktop UI meta-lib gsettings packs (user session).
# Order: theme (dark/light) → wallpaper dual URI → window → shell → dock → apps
set -eu
ROOT="${AGENTOS_UI_ROOT:-/usr/share/agentos-x/ui}"
# Dev fallback: tree next to this script
DEV_UI="$(CDPATH= cd -- "$(dirname "$0")/../components/ui" 2>/dev/null && pwd || true)"
echo "apply-system-ui-desktop (ROOT=$ROOT)"

apply_one() {
  c="$1"
  if [ -x "$ROOT/$c/apply.sh" ]; then
    echo "=== $c ==="
    sh "$ROOT/$c/apply.sh" || echo "WARN $c apply failed"
  elif [ -n "$DEV_UI" ] && [ -x "$DEV_UI/$c/apply.sh" ]; then
    echo "=== $c (dev tree) ==="
    sh "$DEV_UI/$c/apply.sh" || true
  else
    echo "SKIP $c (no apply.sh)"
  fi
}

# Desktop basics first
for c in theme-yaru-agentos wallpaper-agentos window-chrome-gtk shell-chrome-gnome \
         dock-agentos files-nautilus terminal-gnome; do
  apply_one "$c"
done
echo "apply-system-ui-desktop done"
echo "tip: agentos-theme dark|light · 设置→外观 切换明暗时壁纸自动跟 picture-uri(-dark)"
