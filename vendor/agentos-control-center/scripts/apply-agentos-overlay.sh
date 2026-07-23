#!/usr/bin/env bash
# Copy AgentOS overlay into a fetched gnome-control-center tree (local only).
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
UPSTREAM="${1:-}"
if [ -z "$UPSTREAM" ] || [ ! -f "$UPSTREAM/meson.build" ]; then
  echo "usage: $0 /path/to/gnome-control-center-46.0.1" >&2
  exit 2
fi
OVER="$ROOT/overlay"

mkdir -p "$UPSTREAM/panels/agentos"
rsync -a "$OVER/panels/agentos/" "$UPSTREAM/panels/agentos/"

# DO NOT overwrite cc-system-panel.ui — the overlay .ui was designed for the
# custom cc-system-panel.c (CcListRow + on_page_activated + OTA stubs), which
# is now DISABLED. Mixing overlay .ui with upstream .c causes template bind
# failures (widget type mismatch → NULL → buttons silent no-response).
# OTA UI lives entirely in cc-agentos-panel.{c,ui} (D-Bus, no shell spawn).
# Keep both cc-system-panel.c AND cc-system-panel.ui as upstream GNOME 46.
echo "==> keep panels/system/cc-system-panel.ui as upstream (OTA = cc-agentos-panel only)"
if false; then :
# if [ -f "$OVER/panels/system/cc-system-panel.ui" ]; then
#   install -m 644 "$OVER/panels/system/cc-system-panel.ui" \
#     "$UPSTREAM/panels/system/cc-system-panel.ui"
# fi
fi

# Ensure panels meson lists agentos — best-effort append if missing
if [ -f "$UPSTREAM/panels/meson.build" ]; then
  if ! grep -q "agentos" "$UPSTREAM/panels/meson.build"; then
    # common pattern: panels = [ 'applications', ... ]
    if grep -q "subdir('multitasking')" "$UPSTREAM/panels/meson.build"; then
      sed -i.bak "s/subdir('multitasking')/subdir('multitasking')\nsubdir('agentos')/" \
        "$UPSTREAM/panels/meson.build" || true
    else
      echo "WARN: add subdir('agentos') to panels/meson.build manually" >&2
    fi
  fi
fi

echo "OK overlay applied -> $UPSTREAM"
echo " OTA = cc-agentos-panel (D-Bus, native GTK4, no web shell)"
echo " system panel = upstream GNOME 46 (.c + .ui untouched)"
