#!/bin/sh
# wallpaper-agentos 0.5.0 — dual light/dark backgrounds for Appearance
set -e
ROOT="$(CDPATH= cd -- "$(dirname "$0")" && pwd)"
BG_DIR="${AGENTOS_WALLPAPER_DIR:-/usr/share/backgrounds/agentos}"
PROP_DIR="${AGENTOS_WALLPAPER_PROP_DIR:-/usr/share/gnome-background-properties}"
DEST="${AGENTOS_UI_WALLPAPER_DIR:-/usr/share/agentos-x/ui/wallpaper-agentos}"
echo "wallpaper-agentos 0.5.0 (dual light/dark + Appearance list)"

if [ "$(id -u)" -eq 0 ]; then
  mkdir -p "$BG_DIR" "$PROP_DIR" "$DEST/assets" "$DEST/defaults" "$DEST/properties"
  install -m 0644 "$ROOT/assets/agentos-default.svg" "$BG_DIR/agentos-default.svg"
  install -m 0644 "$ROOT/assets/agentos-light.svg" "$BG_DIR/agentos-light.svg"
  install -m 0644 "$ROOT/assets/agentos-default.svg" "$DEST/assets/agentos-default.svg"
  install -m 0644 "$ROOT/assets/agentos-light.svg" "$DEST/assets/agentos-light.svg"
  install -m 0644 "$ROOT/properties/agentos-wallpapers.xml" "$PROP_DIR/agentos-wallpapers.xml"
  install -m 0644 "$ROOT/properties/agentos-wallpapers.xml" "$DEST/properties/agentos-wallpapers.xml"
  install -m 0644 "$ROOT/defaults/gsettings.ini" "$DEST/defaults/gsettings.ini" 2>/dev/null || true
  install -m 0755 "$ROOT/apply.sh" "$DEST/apply.sh"
  install -m 0644 "$ROOT/AGPK_MANIFEST.json" "$DEST/" 2>/dev/null || true
  echo "OK files → $BG_DIR + $PROP_DIR + $DEST"

  # Apply for the user who invoked sudo (not root's dconf)
  if [ -n "${SUDO_USER:-}" ] && [ "$SUDO_USER" != root ]; then
    sudo -u "$SUDO_USER" -H sh "$DEST/apply.sh" force 2>/dev/null \
      || echo "NOTE: could not apply wallpaper for $SUDO_USER (run apply.sh as user)"
  fi
else
  echo "non-root: install assets skipped; applying for current user if assets exist"
  sh "$ROOT/apply.sh" ensure || true
fi

if [ "${AGENTOS_APPLY_NOW:-0}" = "1" ] && [ -n "${SUDO_USER:-}" ]; then
  sudo -u "$SUDO_USER" -H sh "$DEST/apply.sh" force 2>/dev/null || true
elif [ "${AGENTOS_APPLY_NOW:-0}" = "1" ] && [ "$(id -u)" -ne 0 ]; then
  sh "$ROOT/apply.sh" force || true
fi
echo "OK wallpaper-agentos 0.5.0"
