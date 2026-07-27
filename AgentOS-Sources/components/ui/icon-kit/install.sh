#!/bin/sh
# icon-kit 0.2.0 — full product hicolor set + ICON_MAP (Dock / Applications foundation)
set -e
HERE="$(CDPATH= cd -- "$(dirname "$0")" && pwd)"
DEST="${AGENTOS_UI_ICONKIT_DIR:-/usr/share/agentos-x/ui/icon-kit}"
ICONDIR="${AGENTOS_ICON_DIR:-/usr/share/icons/hicolor}"
echo "icon-kit 0.2.0 (rich product foundation)"

if [ "$(id -u)" -ne 0 ]; then
  echo "non-root: skipped"
  exit 0
fi

mkdir -p "$DEST/icons" "$ICONDIR"
install -m 644 "$HERE/AGPK_MANIFEST.json" "$DEST/AGPK_MANIFEST.json"
install -m 644 "$HERE/ICON_MAP.json" "$DEST/ICON_MAP.json"
install -m 644 "$HERE/ADAPTATION.md" "$DEST/ADAPTATION.md" 2>/dev/null || true
if [ -d "$HERE/icons" ]; then
  cp -a "$HERE/icons/." "$DEST/icons/"
fi

# Install multi-size + master into hicolor apps/
n=0
for master in "$HERE"/icons/*.png; do
  [ -f "$master" ] || continue
  base=$(basename "$master" .png)
  case "$base" in
    *-48|*-64|*-128|*-256|*-512) continue ;;
  esac
  for size in 48 64 128 256 512; do
    mkdir -p "$ICONDIR/${size}x${size}/apps"
    if [ -f "$HERE/icons/${base}-${size}.png" ]; then
      install -m 644 "$HERE/icons/${base}-${size}.png" "$ICONDIR/${size}x${size}/apps/${base}.png"
    else
      install -m 644 "$master" "$ICONDIR/${size}x${size}/apps/${base}.png"
    fi
  done
  n=$((n + 1))
done

# Also plant into Yaru (product default icon-theme=Yaru) so Dock never shows blank docs
for yaru in /usr/share/icons/Yaru /usr/share/icons/Yaru-dark; do
  [ -d "$yaru" ] || continue
  for master in "$HERE"/icons/*.png; do
    [ -f "$master" ] || continue
    base=$(basename "$master" .png)
    case "$base" in
      *-48|*-64|*-128|*-256|*-512) continue ;;
    esac
    for size in 48 64 128 256 512; do
      mkdir -p "$yaru/${size}x${size}/apps"
      if [ -f "$HERE/icons/${base}-${size}.png" ]; then
        install -m 644 "$HERE/icons/${base}-${size}.png" "$yaru/${size}x${size}/apps/${base}.png"
      else
        install -m 644 "$master" "$yaru/${size}x${size}/apps/${base}.png"
      fi
    done
  done
  if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -f "$yaru" 2>/dev/null || true
  fi
done

if command -v gtk-update-icon-cache >/dev/null 2>&1; then
  gtk-update-icon-cache -f "$ICONDIR" 2>/dev/null || true
fi
# also update-icon-caches if present (Debian)
command -v update-icon-caches >/dev/null 2>/dev/null && update-icon-caches "$ICONDIR" 2>/dev/null || true

echo "icon-kit OK → $n names × 5 sizes → $ICONDIR (+ Yaru mirror) (+ map $DEST)"
