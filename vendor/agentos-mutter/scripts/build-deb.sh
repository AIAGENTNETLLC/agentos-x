#!/usr/bin/env bash
# Build agentos-mutter .deb — MUST run on 宇 data disk toolchain.
set -euo pipefail
SELF="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$SELF/.." && pwd)"
OUT="${AGENTOS_MUTTER_DEB_OUT:-/srv/agentnet-data/dev/debs/agentos-shell-stack}"

if [ ! -d "$ROOT/upstream-src" ] && [ ! -f "$ROOT/meson.build" ] && [ ! -d "$ROOT/src" ]; then
  echo "ERR: no mutter source tree. Run bootstrap-from-upstream.sh on 宇 first." >&2
  exit 1
fi

if [ ! -f /etc/profile.d/agentnet-dev.sh ] && [ "${ALLOW_NON_YU_BUILD:-0}" != "1" ]; then
  echo "ERR: refuse build off 宇 unless ALLOW_NON_YU_BUILD=1 (not for release)." >&2
  exit 1
fi

echo "build-deb agentos-mutter → $OUT"
mkdir -p "$OUT"
# Placeholder until source tree is present with debian/ linked
if [ -f "$ROOT/debian/control" ] && [ -d "$ROOT/upstream-src" ]; then
  SRC="$(find "$ROOT/upstream-src" -maxdepth 1 -type d -name 'mutter-*' | head -1)"
  if [ -z "$SRC" ]; then
    echo "ERR: no mutter-* dir under upstream-src" >&2
    exit 1
  fi
  rsync -a "$ROOT/debian/" "$SRC/debian/"
  rsync -a "$ROOT/patches/" "$SRC/debian/patches/" 2>/dev/null || true
  (cd "$SRC" && dpkg-buildpackage -us -uc -b)
  cp -a "$ROOT/upstream-src"/../agentos-mutter_*.deb "$OUT"/ 2>/dev/null \
    || cp -a "$SRC"/../agentos-mutter_*.deb "$OUT"/ 2>/dev/null \
    || true
  ls -la "$OUT"
else
  echo "ERR: packaging not ready — need upstream-src + debian after bootstrap" >&2
  exit 1
fi
