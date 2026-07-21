#!/bin/sh
# applications-browser 0.2.0 — 已安装应用浏览器（非市场）
set -e
HERE="$(CDPATH= cd -- "$(dirname "$0")" && pwd)"
DEST="${AGENTOS_UI_APPS_DIR:-/usr/share/agentos-x/ui/applications-browser}"
APPDIR="${AGENTOS_DESKTOP_APPLICATIONS:-/usr/share/applications}"
BINDIR="${AGENTOS_BIN_DIR:-/usr/local/bin}"
echo "applications-browser 0.2.0"

if [ "$(id -u)" -eq 0 ]; then
  mkdir -p "$DEST/bin" "$DEST/templates" "$APPDIR" "$BINDIR"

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

  install -m 755 "$HERE/bin/agentos-applications" "$DEST/bin/agentos-applications"
  ln -sfn "$DEST/bin/agentos-applications" "$BINDIR/agentos-applications"
  install -m 644 "$HERE/templates/agentos-applications.desktop" \
    "$APPDIR/agentos-applications.desktop"
  install -m 644 "$HERE/AGPK_MANIFEST.json" "$DEST/AGPK_MANIFEST.json"
  # prefer system icon-kit map if present
  if [ -f /usr/share/agentos-x/ui/icon-kit/ICON_MAP.json ]; then
    ln -sfn /usr/share/agentos-x/ui/icon-kit/ICON_MAP.json "$DEST/ICON_MAP.json"
  fi
  command -v update-desktop-database >/dev/null && update-desktop-database "$APPDIR" 2>/dev/null || true
  echo "OK: agentos-applications + 应用程序.desktop"
else
  echo "non-root: skipped"
fi
