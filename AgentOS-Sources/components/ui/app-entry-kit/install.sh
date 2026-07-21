#!/bin/sh
# app-entry-kit 0.4.1 — desktop entries + distinctive dock icons
set -e
HERE="$(CDPATH= cd -- "$(dirname "$0")" && pwd)"
DEST="${AGENTOS_UI_APPENTRY_DIR:-/usr/share/agentos-x/ui/app-entry-kit}"
APPDIR="${AGENTOS_DESKTOP_APPLICATIONS:-/usr/share/applications}"
ICONDIR="${AGENTOS_ICON_DIR:-/usr/share/icons/hicolor}"
echo "app-entry-kit 0.4.1"
# Prefer sibling icon-kit if present (richer product icons)
if [ -x "$HERE/../icon-kit/install.sh" ] && [ "$(id -u)" -eq 0 ]; then
  sh "$HERE/../icon-kit/install.sh" || true
fi

if [ "$(id -u)" -eq 0 ]; then
  mkdir -p "$DEST/templates" "$DEST/icons" "$APPDIR"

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

  install -m 644 "$HERE/favorites.json" "$DEST/favorites.json" 2>/dev/null || true
  if [ -d "$HERE/icons" ]; then
    cp -a "$HERE/icons/." "$DEST/icons/" 2>/dev/null || true
    # Install all agentos-* product icons (multi-size). icon-kit runs first in install-all;
    # keep these in sync with icon-kit so order cannot leave stale Talk/IM.
    for master in "$HERE"/icons/agentos-*.png; do
      [ -f "$master" ] || continue
      base=$(basename "$master" .png)
      case "$base" in *-48|*-64|*-128|*-256|*-512) continue ;; esac
      for size in 48 64 128 256 512; do
        mkdir -p "$ICONDIR/${size}x${size}/apps"
        if [ -f "$HERE/icons/${base}-${size}.png" ]; then
          install -m 644 "$HERE/icons/${base}-${size}.png" "$ICONDIR/${size}x${size}/apps/${base}.png"
        else
          install -m 644 "$master" "$ICONDIR/${size}x${size}/apps/${base}.png"
        fi
      done
    done
    command -v gtk-update-icon-cache >/dev/null && gtk-update-icon-cache -f "$ICONDIR" 2>/dev/null || true
    echo "icons → $ICONDIR (multi-size product set)"
  fi
  if [ -d "$HERE/templates" ]; then
    cp -a "$HERE/templates/." "$DEST/templates/"
    for f in "$HERE"/templates/*.desktop; do
      [ -f "$f" ] || continue
      install -m 644 "$f" "$APPDIR/$(basename "$f")"
    done
    command -v update-desktop-database >/dev/null && update-desktop-database "$APPDIR" 2>/dev/null || true
    echo "desktop templates → $APPDIR"
  fi
  echo "installed → $DEST"
else
  echo "non-root: skipped"
fi
echo "app-entry-kit OK"
