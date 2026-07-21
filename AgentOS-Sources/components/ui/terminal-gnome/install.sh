#!/bin/sh
# terminal-gnome 0.3.0 — GNOME Terminal entry + AgentOS Terminal desktop
set -e
HERE="$(cd "$(dirname "$0")" && pwd)"
DEST="${AGENTOS_UI_TERM_DIR:-/usr/share/agentos-x/ui/terminal-gnome}"
APPDIR="${AGENTOS_DESKTOP_APPLICATIONS:-/usr/share/applications}"
echo "terminal-gnome 0.3.0"

if [ "$(id -u)" -eq 0 ] && command -v apt-get >/dev/null 2>&1; then
  if [ "${AGENTOS_INSTALL_GNOME_TERMINAL:-1}" = "1" ] && ! command -v gnome-terminal >/dev/null 2>&1; then
    DEBIAN_FRONTEND=noninteractive apt-get install -y gnome-terminal 2>/dev/null || true
  fi
fi

if [ "$(id -u)" -eq 0 ]; then
  mkdir -p "$DEST/templates" "$APPDIR"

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

  if [ -d "$HERE/templates" ]; then
    cp -a "$HERE/templates/." "$DEST/templates/"
    for f in "$HERE"/templates/*.desktop; do
      [ -f "$f" ] || continue
      install -m 644 "$f" "$APPDIR/$(basename "$f")"
    done
  fi
  [ -f "$HERE/defaults/gsettings.ini" ] && {
    mkdir -p "$DEST/defaults"
    install -m 644 "$HERE/defaults/gsettings.ini" "$DEST/defaults/gsettings.ini"
  }
  [ -f "$HERE/apply.sh" ] && install -m 755 "$HERE/apply.sh" "$DEST/apply.sh"
  install -m 644 "$HERE/AGPK_MANIFEST.json" "$DEST/AGPK_MANIFEST.json" 2>/dev/null || true
  command -v update-desktop-database >/dev/null && update-desktop-database "$APPDIR" 2>/dev/null || true
  echo "installed → $DEST + $APPDIR/agentos-term.desktop"
fi

if [ "${AGENTOS_APPLY_NOW:-0}" = "1" ] && [ -x "$DEST/apply.sh" ]; then
  sh "$DEST/apply.sh" || true
fi

if command -v gnome-terminal >/dev/null 2>&1; then
  echo "OK: gnome-terminal present"
else
  echo "NOTE: gnome-terminal missing — desktop entry installed; install via image/OTA base"
fi
echo "terminal-gnome OK"
