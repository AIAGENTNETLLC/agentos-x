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

# System panel UI (OTA embed) — overwrite with recovered AgentOS version
if [ -f "$OVER/panels/system/cc-system-panel.ui" ]; then
  install -m 644 "$OVER/panels/system/cc-system-panel.ui" \
    "$UPSTREAM/panels/system/cc-system-panel.ui"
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
echo "Manual still required:"
echo "  - shell/cc-window.c: do not remap agentos into system (patches/0001-…)"
echo "  - panels/system/cc-system-panel.c: wire OTA handlers (patches/0002-…)"
echo "  - binary name / prefix install to /opt/agentos-control-center"
echo "Build only from this git tree; never edit live /opt on 宇 as source of truth."
