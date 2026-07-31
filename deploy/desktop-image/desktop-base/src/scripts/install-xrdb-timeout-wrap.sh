#!/usr/bin/env bash
# AgentOS Desktop — never hang Xsession on xrdb.
#
# Symptom: after language soft-logout / GDM autologin, session stuck forever at
#   xrdb -nocpp -merge /etc/X11/Xresources/x11-common
# so gnome-shell never starts (black/stuck desktop). Top bar cannot follow
# language switch if re-login never completes.
#
# Fix: dpkg-divert stock /usr/bin/xrdb → .distrib, install timeout 3s wrapper.
# Xresources merge is best-effort; blocking session start is product failure.
set -euo pipefail

ROOTFS="${ROOTFS:-}"
R() { if [ -n "$ROOTFS" ]; then echo "$ROOTFS$1"; else echo "$1"; fi; }

if [ -z "$ROOTFS" ] && [ "$(id -u)" -ne 0 ]; then
  echo "install-xrdb-timeout-wrap: need root or ROOTFS=" >&2
  exit 1
fi

# Ensure stock binary is diverted to .distrib once
if [ -n "$ROOTFS" ]; then
  if chroot "$ROOTFS" test -x /usr/bin/xrdb 2>/dev/null; then
    if ! chroot "$ROOTFS" test -x /usr/bin/xrdb.distrib 2>/dev/null; then
      chroot "$ROOTFS" dpkg-divert --local --rename --add /usr/bin/xrdb 2>/dev/null || true
    fi
  fi
else
  if [ -x /usr/bin/xrdb ] && [ ! -x /usr/bin/xrdb.distrib ]; then
    if file /usr/bin/xrdb 2>/dev/null | grep -q ELF; then
      dpkg-divert --local --rename --add /usr/bin/xrdb 2>/dev/null || true
    fi
  fi
fi

if [ ! -f "$(R /usr/bin/xrdb.distrib)" ] && [ -f "$(R /usr/bin/xrdb)" ]; then
  if file "$(R /usr/bin/xrdb)" 2>/dev/null | grep -q ELF; then
    cp -a "$(R /usr/bin/xrdb)" "$(R /usr/bin/xrdb.distrib)"
  fi
fi

if [ ! -f "$(R /usr/bin/xrdb.distrib)" ]; then
  echo "  WARN install-xrdb-timeout-wrap: no xrdb.distrib (package missing?)" >&2
  exit 0
fi

cat > "$(R /usr/bin/xrdb)" <<'WRAP'
#!/bin/sh
# AgentOS: Xsession must not hang if X is slow (language re-login path).
exec timeout 3 /usr/bin/xrdb.distrib "$@"
WRAP
chmod 755 "$(R /usr/bin/xrdb)"

mkdir -p "$(R /etc/X11/Xsession.d)"
cat > "$(R /etc/X11/Xsession.d/95agentos-xrdb-timeout)" <<'X'
# AgentOS: session must not block on xrdb (see install-xrdb-timeout-wrap.sh).
# Stock /etc/gdm3/Xsession calls xrdb without timeout; product wraps /usr/bin/xrdb.
:
X
chmod 644 "$(R /etc/X11/Xsession.d/95agentos-xrdb-timeout)"

echo "  OK xrdb timeout wrap → /usr/bin/xrdb (real=/usr/bin/xrdb.distrib, timeout 3s)"
