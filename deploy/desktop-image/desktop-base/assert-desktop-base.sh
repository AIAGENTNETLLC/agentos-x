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
_session_dropin="$(P /usr/lib/systemd/user/gnome-session@agentos-x.target.d/agentos.session.conf)"
if [ ! -f "$_session_dropin" ]; then
  fail "missing gnome-session@agentos-x.target.d/agentos.session.conf (Shell never pulled → blank desktop)"
elif ! grep -q 'Requires=org.gnome.Shell.target' "$_session_dropin"; then
  fail "agentos.session.conf missing Requires=org.gnome.Shell.target"
fi
# modes: fat agentos-gnome-shell replaces gnome-shell-common; without modes/*.json
# GNOME_SHELL_SESSION_MODE=agentos|ubuntu → black compositor stage (2026-07-21 fb capture)
_mode_agentos="$(P /usr/share/gnome-shell/modes/agentos.json)"
_mode_ubuntu="$(P /usr/share/gnome-shell/modes/ubuntu.json)"
[ -f "$_mode_agentos" ] || fail "missing /usr/share/gnome-shell/modes/agentos.json (shell mode → black UI)"
[ -f "$_mode_ubuntu" ] || fail "missing /usr/share/gnome-shell/modes/ubuntu.json (compat for ubuntu.desktop)"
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

# Product shell must resolve dynamic libs (2026-07-20: thin Depends → install boots but shell dead)
_gs="$(P /usr/bin/gnome-shell)"
if [ -x "$_gs" ]; then
  if command -v ldd >/dev/null 2>&1 || [ -x /usr/bin/ldd ]; then
    _miss=$(ldd "$_gs" 2>/dev/null | grep 'not found' || true)
    if [ -n "$_miss" ]; then
      fail "gnome-shell ldd missing libs (agentos-gnome-shell Depends/package-set incomplete):"
      echo "$_miss" >&2
    fi
  fi
else
  fail "missing /usr/bin/gnome-shell (agentos-gnome-shell not installed in rootfs)"
fi

if [ "$FAIL" -ne 0 ]; then
  exit 1
fi
echo "assert-desktop-base: PASS"
