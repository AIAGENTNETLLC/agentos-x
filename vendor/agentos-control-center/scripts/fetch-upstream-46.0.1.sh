#!/usr/bin/env bash
# Fetch Ubuntu/GNOME control-center 46.0.1 tree into build/upstream (local repo only).
# Does NOT hot-patch 宇. Build on 宇 only AFTER this tree is committed + rsynced from git.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
VER="${GCC_VERSION:-46.0.1}"
DEST="${1:-$ROOT/build/upstream/agentos-control-center-$VER}"
mkdir -p "$(dirname "$DEST")"

if [ -d "$DEST/.git" ] || [ -f "$DEST/meson.build" ]; then
  echo "upstream already present: $DEST"
  exit 0
fi

TMP=$(mktemp -d)
cleanup() { rm -rf "$TMP"; }
trap cleanup EXIT

# Prefer GNOME tag; fallback Ubuntu packaging tarball mirrors as needed.
URLS=(
  "https://download.gnome.org/sources/gnome-control-center/46/gnome-control-center-${VER}.tar.xz"
  "https://gitlab.gnome.org/GNOME/gnome-control-center/-/archive/${VER}/gnome-control-center-${VER}.tar.gz"
)

ok=0
for u in "${URLS[@]}"; do
  echo "try $u"
  if curl -fsSL --connect-timeout 20 -o "$TMP/src.tgz" "$u"; then
    ok=1
    break
  fi
done
if [ "$ok" != 1 ]; then
  echo "ERR: download failed. On Ubuntu host you can: apt-get source gnome-control-center" >&2
  exit 1
fi

mkdir -p "$TMP/extract"
tar -xf "$TMP/src.tgz" -C "$TMP/extract"
src=$(find "$TMP/extract" -maxdepth 1 -type d -name 'gnome-control-center*' | head -1)
[ -n "$src" ] || { echo "ERR: unpack"; exit 1; }
rm -rf "$DEST"
mkdir -p "$DEST"
rsync -a "$src"/ "$DEST"/
echo "OK upstream -> $DEST"
echo "Next: $ROOT/scripts/apply-agentos-overlay.sh $DEST"
