#!/usr/bin/env bash
# Fail if desktop base is stock Ubuntu meta path without AgentOS manufacture evidence.
set -euo pipefail

ROOTFS="${ROOTFS:-}"
P() {
  if [ -n "$ROOTFS" ]; then
    echo "$ROOTFS$1"
  else
    echo "$1"
  fi
}

FAIL=0
fail() { echo "assert-desktop-base FAIL: $*" >&2; FAIL=1; }

# Must have manufacture evidence
[ -f "$(P /etc/agentx/desktop-base.manifest)" ] || fail "missing /etc/agentx/desktop-base.manifest"
[ -f "$(P /etc/agentx/desktop-base.version)" ] || fail "missing /etc/agentx/desktop-base.version"
[ -f "$(P /etc/agentos-release)" ] || fail "missing /etc/agentos-release"
[ -f "$(P /etc/agentx/desktop-base.source.manifest)" ] || fail "missing desktop-base.source.manifest (source overlays)"
[ -f "$(P /usr/share/gnome-session/sessions/agentos-x.session)" ] || fail "missing agentos-x.session source install"
[ -f "$(P /usr/share/gnome-shell/theme/AgentOS/gnome-shell.css)" ] || fail "missing AgentOS gnome-shell.css source"
[ -f "$(P /usr/share/glib-2.0/schemas/90_agentos-desktop.gschema.override)" ] || fail "missing gschema override source"
if [ -f "$(P /etc/agentx/desktop-base.manifest)" ]; then
  grep -q 'manufactured=1' "$(P /etc/agentx/desktop-base.manifest)" \
    || fail "manifest not manufactured=1"
  grep -q 'source_overlays=1' "$(P /etc/agentx/desktop-base.manifest)" \
    || fail "manifest missing source_overlays=1"
fi

# os-release product keys
if [ -f "$(P /etc/os-release)" ]; then
  grep -q 'AGENTOS_EDITION=' "$(P /etc/os-release)" \
    || fail "os-release missing AGENTOS_EDITION"
fi

# Update surface should be masked (desktop file override or list)
if [ -d "$(P /usr/local/share/applications)" ] || [ -f "$(P /etc/xdg/autostart/update-notifier.desktop)" ]; then
  :
else
  echo "assert-desktop-base WARN: update surface paths not found (may be pre-adapt)" >&2
fi

if [ "$FAIL" -ne 0 ]; then
  exit 1
fi
echo "assert-desktop-base: PASS"
