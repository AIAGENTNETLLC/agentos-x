#!/usr/bin/env bash
# AgentOS greeter: gnome-session-check-accelerated can hang forever on some
# GPU/driver paths → black login screen, no logo paint. Ship a hang-safe stub
# and keep the original as *.agentos-real for audit.
set -euo pipefail
ROOTFS="${ROOTFS:-}"
R() { if [ -n "$ROOTFS" ]; then echo "${ROOTFS}$1"; else echo "$1"; fi; }
stub_one() {
  local path="$1"
  local dest
  dest="$(R "$path")"
  [ -e "$dest" ] || return 0
  if [ ! -e "${dest}.agentos-real" ]; then
    cp -a "$dest" "${dest}.agentos-real" 2>/dev/null || true
  fi
  cat >"$dest" <<'STUB'
#!/bin/sh
# AgentOS: greeter must not hang on GPU accel probe (black login / missing logo).
exit 0
STUB
  chmod 755 "$dest"
  echo "  OK stub $path"
}
stub_one /usr/libexec/gnome-session-check-accelerated
stub_one /usr/libexec/gnome-session-check-accelerated-helper
