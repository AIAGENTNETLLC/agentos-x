#!/bin/sh
# Pack one components/ui/<id> into dist/*.tar.gz + sha256 for AgentOS-Sources Release
set -e
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
ID="${1:?usage: pack-ui-component.sh <component-id>}"
SRC="$ROOT/components/ui/$ID"
[ -d "$SRC" ] || { echo "missing $SRC"; exit 2; }
VER=$(python3 -c "import json; print(json.load(open('$SRC/AGPK_MANIFEST.json'))['version'])")
PID=$(python3 -c "import json; print(json.load(open('$SRC/AGPK_MANIFEST.json'))['package_id'])")
OUT="$ROOT/dist"
mkdir -p "$OUT"
STAGE=$(mktemp -d)
NAME="${PID}-${VER}"
mkdir -p "$STAGE/$NAME"
cp -a "$SRC"/. "$STAGE/$NAME/"
tar -czf "$OUT/${NAME}.tar.gz" -C "$STAGE" "$NAME"
( cd "$OUT" && shasum -a 256 "${NAME}.tar.gz" | tee "${NAME}.tar.gz.sha256" )
rm -rf "$STAGE"
echo "packed $OUT/${NAME}.tar.gz"
