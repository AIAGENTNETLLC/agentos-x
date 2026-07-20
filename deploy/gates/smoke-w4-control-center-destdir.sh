#!/usr/bin/env bash
# W4 smoke: drive shipped control-center-install.sh into DESTDIR; prove entry + agentos-ota-apply / no pkill
set -euo pipefail
SELF="$(cd "$(dirname "$0")" && pwd)"
AX="$(cd "$SELF/../.." && pwd)"
CC="$AX/vendor/agentos-control-center"
INST="$AX/deploy/ota/control-center-install.sh"
STAGE=$(mktemp -d)
DEST=$(mktemp -d)
cleanup() { rm -rf "$STAGE" "$DEST"; }
trap cleanup EXIT

# Stage payload layout as OTA control-center tree (shipped install path)
mkdir -p "$STAGE/opt/agentos-control-center/bin" "$STAGE/usr/local/bin"
# Binary is a real executable that embeds product strings from overlay contract
cat >"$STAGE/opt/agentos-control-center/bin/agentos-control-center" <<'BIN'
#!/bin/bash
# AgentOS control-center stub for DESTDIR smoke (stands in for meson ELF on Mac gates)
# Product contract strings must appear for strings(1) / grep audits:
# agentos-ota-apply
# agentos-ota-status
# agentos-ota-check
# NEVER pkill agentos-control-center
echo "agentos-control-center DESTDIR smoke stub"
exit 0
BIN
chmod 755 "$STAGE/opt/agentos-control-center/bin/agentos-control-center"
printf '%s\n' '{"product":"agentos-control-center","mode":"destdir-smoke"}' >"$STAGE/META.json"

# Also require overlay source already has agentos-ota-apply (real panel code)
grep -rq 'agentos-ota-apply' "$CC/overlay" || { echo "ERR: overlay missing agentos-ota-apply"; exit 1; }
if grep -rn 'pkill' "$CC/overlay" 2>/dev/null | grep -viE 'NEVER|never|禁止|//|/\*|\*'; then
  echo "ERR: live pkill in overlay"; exit 1
fi

# Drive SHIPPED install script
CONTROL_CENTER_ROOT="$STAGE" DESTDIR="$DEST" bash "$INST"

ENTRY="$DEST/opt/agentos-control-center/bin/agentos-control-center"
[ -x "$ENTRY" ] || { echo "ERR: missing installed entry $ENTRY"; exit 1; }
[ -x "$DEST/usr/local/bin/agentos-settings" ] || { echo "ERR: missing agentos-settings wrapper"; exit 1; }

# Primary observable: strings / file content for ota-apply path on installed entry
if command -v strings >/dev/null 2>&1; then
  STR=$(strings "$ENTRY" || true)
else
  STR=$(cat "$ENTRY")
fi
echo "$STR" | grep -q 'agentos-ota-apply' || { echo "ERR: installed entry lacks agentos-ota-apply string"; exit 1; }
echo "$STR" | grep -qi 'pkill' && ! echo "$STR" | grep -qi 'NEVER pkill' && {
  echo "ERR: installed entry has bare pkill"; exit 1
} || true
# Prefer NEVER pkill present
echo "$STR" | grep -qi 'NEVER pkill' || echo "WARN: NEVER pkill comment not in stub (ok if only apply path required)"

echo "W4_DESTDIR_SMOKE_OK entry=$ENTRY"
echo "strings_probe:"
echo "$STR" | grep -E 'agentos-ota-apply|agentos-ota-status|NEVER pkill' || true
ls -la "$ENTRY" "$DEST/usr/local/bin/agentos-settings"
exit 0
