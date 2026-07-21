#!/bin/sh
# window-chrome-gtk 0.3.1
set -e
HERE="$(cd "$(dirname "$0")" && pwd)"
DEST="${AGENTOS_UI_WM_DIR:-/usr/share/agentos-x/ui/window-chrome-gtk}"
echo "window-chrome-gtk 0.3.1"
if [ "$(id -u)" -eq 0 ]; then
  mkdir -p "$DEST/defaults"

  # Always land package metadata (AGPK_MANIFEST) for OTA/audit — never omit
  if [ -f "$HERE/AGPK_MANIFEST.json" ] || [ -f "$HERE/AGPK_MANIFEST.json" ]; then
    _mf="$HERE/AGPK_MANIFEST.json"
    [ -f "$_mf" ] || _mf="$HERE/AGPK_MANIFEST.json"
    install -m 0644 "$_mf" "$DEST/AGPK_MANIFEST.json"
  fi
  for _doc in ADAPTATION.md README.md; do
    if [ -f "$HERE/$_doc" ]; then install -m 0644 "$HERE/$_doc" "$DEST/$_doc"; fi
    if [ -f "$HERE/$_doc" ]; then install -m 0644 "$HERE/$_doc" "$DEST/$_doc"; fi
  done 2>/dev/null || true

  cp -a "$HERE/defaults/." "$DEST/defaults/"
  install -m 755 "$HERE/apply.sh" "$DEST/apply.sh"
  echo "installed → $DEST"
fi
if [ "${AGENTOS_APPLY_NOW:-0}" = "1" ]; then
  sh "$DEST/apply.sh" 2>/dev/null || sh "$HERE/apply.sh" || true
fi
echo "window-chrome-gtk OK"
