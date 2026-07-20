#!/usr/bin/env bash
set -euo pipefail
ROOTFS="${ROOTFS:-}"
P() { if [ -n "$ROOTFS" ]; then echo "$ROOTFS$1"; else echo "$1"; fi; }
FAIL=0
fail() { echo "assert-server-base FAIL: $*" >&2; FAIL=1; }

[ -f "$(P /etc/agentx/server-base.manifest)" ] || fail "missing server-base.manifest"
[ -f "$(P /etc/agentx/server-base.version)" ] || fail "missing server-base.version"
[ -f "$(P /etc/agentos-release)" ] || fail "missing agentos-release"
grep -q 'manufactured=1' "$(P /etc/agentx/server-base.manifest)" 2>/dev/null || fail "not manufactured=1"
grep -q 'AGENTOS_EDITION=server' "$(P /etc/os-release)" 2>/dev/null \
  || grep -q 'AGENTOS_EDITION=server' "$(P /etc/agentos-release)" 2>/dev/null \
  || fail "missing AGENTOS_EDITION=server"

# no desktop meta narrative files required; ban desktop session files if present as product claim
if [ -f "$(P /usr/share/gnome-session/sessions/ubuntu.session)" ] && [ -f "$(P /etc/agentx/desktop-base.manifest)" ]; then
  fail "server base must not claim desktop-base manufacture"
fi

if [ "$FAIL" -ne 0 ]; then exit 1; fi
echo "assert-server-base: PASS"
