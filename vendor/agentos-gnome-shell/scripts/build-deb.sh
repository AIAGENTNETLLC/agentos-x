#!/usr/bin/env bash
# Build agentos-gnome-shell .deb — 宇 only for release.
set -euo pipefail
SELF="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$SELF/.." && pwd)"
OUT="${AGENTOS_GNOME_SHELL_DEB_OUT:-/srv/agentnet-data/dev/debs/agentos-shell-stack}"

if [ ! -f /etc/profile.d/agentnet-dev.sh ] && [ "${ALLOW_NON_YU_BUILD:-0}" != "1" ]; then
  echo "ERR: refuse build off 宇 unless ALLOW_NON_YU_BUILD=1" >&2
  exit 1
fi
if [ ! -d "$ROOT/upstream-src" ]; then
  echo "ERR: run bootstrap-from-upstream.sh first" >&2
  exit 1
fi
mkdir -p "$OUT"
SRC="$(find "$ROOT/upstream-src" -maxdepth 1 -type d -name 'gnome-shell-*' | head -1)"
[ -n "$SRC" ] || { echo "ERR: no gnome-shell-* tree"; exit 1; }
rsync -a "$ROOT/debian/" "$SRC/debian/"
rsync -a "$ROOT/patches/" "$SRC/debian/patches/" 2>/dev/null || true
(cd "$SRC" && dpkg-buildpackage -us -uc -b)
cp -a "$SRC"/../agentos-gnome-shell_*.deb "$OUT"/ 2>/dev/null || true
ls -la "$OUT"
