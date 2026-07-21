#!/bin/sh
# Apply all desktop UI meta-lib gsettings packs (user session).
# Order: theme → wallpaper → window → shell → dock → files → terminal
set -eu
ROOT="${AGENTOS_UI_ROOT:-/usr/share/agentos-x/ui}"
echo "apply-system-ui-desktop (ROOT=$ROOT)"
for c in theme-yaru-agentos wallpaper-agentos window-chrome-gtk shell-chrome-gnome \
         dock-agentos files-nautilus terminal-gnome; do
  if [ -x "$ROOT/$c/apply.sh" ]; then
    echo "=== $c ==="
    sh "$ROOT/$c/apply.sh" || echo "WARN $c apply failed"
  else
    echo "SKIP $c (no apply.sh)"
  fi
done
echo "apply-system-ui-desktop done"
