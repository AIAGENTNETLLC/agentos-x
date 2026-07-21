#!/bin/sh
# theme-yaru-agentos 0.4.0 — Yaru + AgentOS dark/light desktop
set -e
HERE="$(CDPATH= cd -- "$(dirname "$0")" && pwd)"
DEST="${AGENTOS_UI_THEME_DIR:-/usr/share/agentos-x/ui/theme-yaru-agentos}"
echo "theme-yaru-agentos 0.4.0 (dark/light + agentos-theme)"

if [ "$(id -u)" -eq 0 ] && command -v apt-get >/dev/null 2>&1; then
  if [ "${AGENTOS_INSTALL_YARU_THEME:-1}" = "1" ]; then
    DEBIAN_FRONTEND=noninteractive apt-get install -y \
      yaru-theme-gtk yaru-theme-icon yaru-theme-gnome-shell \
      adwaita-icon-theme fonts-noto-cjk fonts-noto-cjk-extra 2>/dev/null || true
  fi
fi

if [ "$(id -u)" -eq 0 ]; then
  mkdir -p "$DEST/defaults" "$DEST/bin"
  install -m 0644 "$HERE/defaults/gsettings.ini" "$DEST/defaults/gsettings.ini"
  install -m 0644 "$HERE/defaults/gsettings-dark.ini" "$DEST/defaults/gsettings-dark.ini"
  install -m 0644 "$HERE/defaults/gsettings-light.ini" "$DEST/defaults/gsettings-light.ini"
  install -m 0755 "$HERE/apply.sh" "$DEST/apply.sh"
  if [ -f "$HERE/bin/agentos-theme" ]; then
    install -m 0755 "$HERE/bin/agentos-theme" "$DEST/bin/agentos-theme"
    ln -sfn "$DEST/bin/agentos-theme" /usr/local/bin/agentos-theme
  fi
  install -m 0644 "$HERE/AGPK_MANIFEST.json" "$DEST/" 2>/dev/null || true
  echo "installed → $DEST"
  # Apply for login user if elevated via sudo
  if [ -n "${SUDO_USER:-}" ] && [ "$SUDO_USER" != root ]; then
    if command -v sudo >/dev/null 2>&1; then
      sudo -u "$SUDO_USER" -H env AGENTOS_COLOR_SCHEME="${AGENTOS_COLOR_SCHEME:-prefer-dark}" \
        sh "$DEST/apply.sh" 2>/dev/null || true
    fi
  fi
fi

if [ "${AGENTOS_APPLY_NOW:-0}" = "1" ]; then
  sh "$DEST/apply.sh" 2>/dev/null || sh "$HERE/apply.sh" || true
fi
echo "theme-yaru-agentos OK"
