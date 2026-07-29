#!/bin/bash
# Install AgentOS Settings product entry (native agentos-settings only).
# Usage: install-settings-launcher.sh [DESTDIR|/]
# Decision: delivery/DECISION_AgentOS_X_原生设置面板_弃用UbuntuCC改造_2026-07-30.md
#
# Fail-closed: after install, /usr/local/bin/agentos-settings must be the native
# launcher (no Ubuntu CC / stock fallback as product path).
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
DEST="${1:-/}"
DEST="${DEST%/}"
BIN="${DEST}/usr/local/bin"
LIB="${DEST}/usr/local/lib/agentos-x"
mkdir -p "$BIN" "${DEST}/usr/bin" "$LIB" 2>/dev/null || true

# 1) Product launcher (native-only wrapper)
install -m 755 "$HERE/agentos-settings" "$BIN/agentos-settings"

# 2) Optional aliases still point at product settings (not Ubuntu brand path as default)
if [ -f "$HERE/agentos-control-center" ]; then
  install -m 755 "$HERE/agentos-control-center" "$BIN/agentos-control-center"
fi
if [ -f "$HERE/gnome-control-center" ]; then
  install -m 755 "$HERE/gnome-control-center" "$BIN/gnome-control-center"
fi

# 3) Native binary if provided (bake/OTA set AGENTOS_SETTINGS_BIN or place under HERE)
_NATIVE_SRC="${AGENTOS_SETTINGS_BIN:-}"
if [ -z "$_NATIVE_SRC" ] || [ ! -x "$_NATIVE_SRC" ]; then
  for cand in \
    "$HERE/agentos-settings-bin" \
    "${AGENTOS_SETTINGS_ELF:-}" \
    "$HERE/../../../target/release/agentos-settings" \
    "/srv/agentnet-data/dev/target/full/agentos-settings" \
    "${CARGO_TARGET_DIR:-}/release/agentos-settings"
  do
    [ -n "$cand" ] && [ -x "$cand" ] || continue
    _NATIVE_SRC="$cand"
    break
  done
fi
if [ -n "$_NATIVE_SRC" ] && [ -x "$_NATIVE_SRC" ]; then
  install -m 755 "$_NATIVE_SRC" "$LIB/agentos-settings"
  install -m 755 "$_NATIVE_SRC" "$BIN/agentos-settings-bin"
  echo "settings-launcher: native ELF → $LIB/agentos-settings"
else
  echo "settings-launcher: WARN native agentos-settings ELF not in tree (launcher installed; binary required for runtime)" >&2
fi

# Product /usr/bin link
ln -sfn /usr/local/bin/agentos-settings "${DEST}/usr/bin/agentos-settings" 2>/dev/null || true

# Sanity: launcher must be native-only product path
if grep -qE '^set -e' "$BIN/agentos-settings"; then
  echo "ERR: agentos-settings must not use set -e" >&2
  exit 1
fi
if grep -q 'gnome-control-center-stock' "$BIN/agentos-settings"; then
  echo "ERR: agentos-settings must not use stock GNOME CC product path" >&2
  exit 1
fi
if grep -qE '_run_stock|_run_fork|_FORK_BIN|_STOCK_BIN' "$BIN/agentos-settings"; then
  echo "ERR: agentos-settings still has fork/stock CC launch path" >&2
  exit 1
fi
if ! grep -q 'agentos-settings' "$BIN/agentos-settings"; then
  echo "ERR: agentos-settings launcher missing native binary references" >&2
  exit 1
fi
if ! grep -q 'not falling back to GNOME Control Center' "$BIN/agentos-settings"; then
  echo "ERR: agentos-settings missing honest no-CC-fallback message" >&2
  exit 1
fi
# Must not globally export fork share
if awk '
  /^[[:space:]]*#/ {next}
  /^[[:space:]]*$/ {next}
  /^[a-zA-Z_][a-zA-Z0-9_]*\(\)/ {in_fn=1}
  /^}/ {in_fn=0}
  !in_fn && /^export XDG_DATA_DIRS=.*agentos-control-center/ { bad=1 }
  END { exit bad ? 0 : 1 }
' "$BIN/agentos-settings"; then
  echo "ERR: agentos-settings must not globally export fork share into XDG_DATA_DIRS" >&2
  exit 1
fi

echo "settings-launcher: installed → $BIN (native product entry)"
