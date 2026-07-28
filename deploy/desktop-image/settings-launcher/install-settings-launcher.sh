#!/bin/bash
# Install canonical AgentOS Settings launchers into a rootfs or live system.
# Usage: install-settings-launcher.sh [DESTDIR|/]
# Fail-closed: agentos-settings must exist after install.
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
DEST="${1:-/}"
DEST="${DEST%/}"
BIN="${DEST}/usr/local/bin"
mkdir -p "$BIN" "${DEST}/usr/bin" "${DEST}/usr/libexec/agentos" 2>/dev/null || true

install -m 755 "$HERE/agentos-settings" "$BIN/agentos-settings"
install -m 755 "$HERE/agentos-control-center" "$BIN/agentos-control-center"
install -m 755 "$HERE/gnome-control-center" "$BIN/gnome-control-center"

# Product paths
ln -sfn /usr/local/bin/agentos-settings "${DEST}/usr/bin/agentos-settings" 2>/dev/null || true
# Replace stock /usr/bin/gnome-control-center with wrapper (stock ELF must be preserved earlier)
if [ -e "${DEST}/usr/bin/gnome-control-center" ] || [ -L "${DEST}/usr/bin/gnome-control-center" ]; then
  rm -f "${DEST}/usr/bin/gnome-control-center"
fi
ln -sfn /usr/local/bin/gnome-control-center "${DEST}/usr/bin/gnome-control-center"

# Sanity: no set -e death path left in agentos-settings
if grep -qE '^set -e' "$BIN/agentos-settings"; then
  echo "ERR: agentos-settings must not use set -e (panel probe abort risk)" >&2
  exit 1
fi
if ! grep -q '_ensure_gnome_desktop' "$BIN/agentos-settings"; then
  echo "ERR: agentos-settings missing GNOME desktop force (stock refuse non-GNOME)" >&2
  exit 1
fi
if ! grep -q 'gnome-control-center-stock' "$BIN/agentos-settings"; then
  echo "ERR: agentos-settings missing stock fallback" >&2
  exit 1
fi
# 2026-07-28: stock path must strip fork share (global XDG poison → assert abort)
if ! grep -qE '_run_stock|_xdg_without_fork_share' "$BIN/agentos-settings"; then
  echo "ERR: agentos-settings missing stock-without-fork-share (XDG poison guard)" >&2
  exit 1
fi
# Fail if global (outside function) export injects fork share
if awk '
  /^[[:space:]]*#/ {next}
  /^[[:space:]]*$/ {next}
  /^_run_fork|^_run_stock|^_ensure|^_fork|^_xdg/ {in_fn=1}
  /^}/ {in_fn=0}
  !in_fn && /^export XDG_DATA_DIRS=.*agentos-control-center/ { bad=1 }
  END { exit bad ? 0 : 1 }
' "$BIN/agentos-settings"; then
  echo "ERR: agentos-settings must not globally export fork share into XDG_DATA_DIRS" >&2
  exit 1
fi
echo "settings-launcher: installed → $BIN (agentos-settings + aliases)"
