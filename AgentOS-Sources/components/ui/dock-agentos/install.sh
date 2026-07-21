#!/bin/sh
# dock-agentos 0.4.0 — favorites + dconf defaults/locks (AgentOS Dock (dash-to-dock) adaptation)
set -e
HERE="$(cd "$(dirname "$0")" && pwd)"
DEST="${AGENTOS_UI_DOCK_DIR:-/usr/share/agentos-x/ui/dock-agentos}"
echo "dock-agentos 0.5.0 (llm-config on dock · native IM)"

# Optional extension packages — do not fail product install if apt missing
if [ "$(id -u)" -eq 0 ] && command -v apt-get >/dev/null 2>&1; then
  if [ "${AGENTOS_INSTALL_DOCK_PKGS:-1}" = "1" ]; then
    DEBIAN_FRONTEND=noninteractive apt-get install -y \
      gnome-shell-extension-ubuntu-dock gnome-shell-extension-appindicator 2>/dev/null || true
  fi
fi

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
  if [ -f "$HERE/../../scripts/apply-gsettings-ini.sh" ]; then
    install -m 755 "$HERE/../../scripts/apply-gsettings-ini.sh" "$DEST/apply-gsettings-ini.sh" 2>/dev/null || true
  fi

  # System dconf: pin product favorites (incl. Applications + Software).
  # Without this, user dconf / old locks leave Dock short and hide App Store / Applications.
  if command -v python3 >/dev/null 2>&1 && [ -f "$HERE/defaults/favorites.json" ]; then
    FAV_LINE=$(python3 - "$HERE/defaults/favorites.json" <<'PY'
import json, sys
from pathlib import Path
apps = json.loads(Path(sys.argv[1]).read_text()).get("favorite_apps") or []
print("[" + ", ".join(f"'{a}'" for a in apps) + "]")
PY
)
    mkdir -p /etc/dconf/db/local.d /etc/dconf/db/local.d/locks
    cat >/etc/dconf/db/local.d/00-agentos-dock <<EOF
[org/gnome/shell]
favorite-apps=${FAV_LINE}

[org/gnome/shell/extensions/dash-to-dock]
dock-position='BOTTOM'
show-favorites=true
EOF
    # keep lock so random session cannot wipe product Dock IA
    echo '/org/gnome/shell/favorite-apps' >/etc/dconf/db/local.d/locks/00-agentos-dock
    if command -v dconf >/dev/null 2>&1; then
      dconf update 2>/dev/null || true
    fi
    echo "dconf favorites → ${FAV_LINE}"
  fi

  # OTA/back-compat path alias (old name dock-agentos)
  if [ ! -e /usr/share/agentos-x/ui/dock-agentos ]; then
    ln -sfn dock-agentos /usr/share/agentos-x/ui/dock-agentos 2>/dev/null || true
  fi
  echo "installed → $DEST"
else
  echo "non-root: skipped system copy"
fi

if [ "${AGENTOS_APPLY_NOW:-0}" = "1" ]; then
  sh "$DEST/apply.sh" 2>/dev/null || sh "$HERE/apply.sh" || true
fi
echo "dock-agentos: as desktop user run: $DEST/apply.sh (or AGENTOS_APPLY_NOW=1)"
