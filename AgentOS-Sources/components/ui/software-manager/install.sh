#!/bin/sh
# software-manager 0.2.0 — AGPK 市场 GUI（装新软件 + 进度 + 主账号 home）
set -e
HERE="$(CDPATH= cd -- "$(dirname "$0")" && pwd)"
DEST="${AGENTOS_UI_SOFTWARE_DIR:-/usr/share/agentos-x/ui/software-manager}"
APPDIR="${AGENTOS_DESKTOP_APPLICATIONS:-/usr/share/applications}"
BINDIR="${AGENTOS_BIN_DIR:-/usr/local/bin}"
ICONDIR="${AGENTOS_ICON_DIR:-/usr/share/icons/hicolor}"
echo "software-manager 0.2.0"

if [ "$(id -u)" -ne 0 ]; then
  echo "non-root: skipped"
  exit 0
fi

mkdir -p "$DEST/bin" "$APPDIR" "$BINDIR"
install -m 755 "$HERE/bin/agentos-software" "$DEST/bin/agentos-software"
ln -sfn "$DEST/bin/agentos-software" "$BINDIR/agentos-software"
install -m 644 "$HERE/templates/agentos-software.desktop" \
  "$APPDIR/agentos-software.desktop"
install -m 644 "$HERE/AGPK_MANIFEST.json" "$DEST/AGPK_MANIFEST.json"

# Prefer icon-kit asset if present; else simple placeholder name
if [ -d "$HERE/icons" ]; then
  for size in 48 64 128 256 512; do
    mkdir -p "$ICONDIR/${size}x${size}/apps"
    if [ -f "$HERE/icons/agentos-software-${size}.png" ]; then
      install -m 644 "$HERE/icons/agentos-software-${size}.png" \
        "$ICONDIR/${size}x${size}/apps/agentos-software.png"
    elif [ -f "$HERE/icons/agentos-software.png" ]; then
      install -m 644 "$HERE/icons/agentos-software.png" \
        "$ICONDIR/${size}x${size}/apps/agentos-software.png"
    fi
  done
  command -v gtk-update-icon-cache >/dev/null && gtk-update-icon-cache -f "$ICONDIR" 2>/dev/null || true
fi

# Desktop product session lives under /opt/agentx (not ~/.agentx guest)
if [ -d /etc/profile.d ]; then
  cat >/etc/profile.d/agentos-software-home.sh <<'ENV'
# AgentOS software-manager / agpk install: use product AGENTX_HOME
export AGENTX_HOME="${AGENTX_HOME:-/opt/agentx}"
if [ -x /srv/agentnet-data/src/agentos-x/target/release/agentx ]; then
  export AGENTX_BIN="${AGENTX_BIN:-/srv/agentnet-data/src/agentos-x/target/release/agentx}"
elif [ -x /usr/local/bin/agentx ]; then
  export AGENTX_BIN="${AGENTX_BIN:-/usr/local/bin/agentx}"
fi
ENV
fi
if [ -d /home/agentx/.config/environment.d ]; then
  cat >/home/agentx/.config/environment.d/90-agentos-software.conf <<'ENV'
AGENTX_HOME=/opt/agentx
AGENTX_BIN=/srv/agentnet-data/src/agentos-x/target/release/agentx
ENV
  chown agentx:agentx /home/agentx/.config/environment.d/90-agentos-software.conf 2>/dev/null || true
fi

command -v update-desktop-database >/dev/null && update-desktop-database "$APPDIR" 2>/dev/null || true
echo "OK: agentos-software + 软件.desktop"
