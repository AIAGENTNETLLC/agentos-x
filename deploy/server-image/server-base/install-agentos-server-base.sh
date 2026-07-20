#!/usr/bin/env bash
# AgentOS Server Base manufacture — explicit package list, no desktop meta
set -euo pipefail

SELF="$(cd "$(dirname "$0")" && pwd)"
ROOTFS="${ROOTFS:?ROOTFS required}"
PKG_LIST="${AGENTOS_SERVER_BASE_PKG_LIST:-$SELF/package-set.list}"

[ -d "$ROOTFS" ] || { echo "ERR: ROOTFS not dir" >&2; exit 1; }
[ -f "$PKG_LIST" ] || { echo "ERR: missing $PKG_LIST" >&2; exit 1; }

if grep -Eiq '^\s*(ubuntu-desktop-minimal|ubuntu-desktop|gdm3|gnome-shell|mutter)\s*$' "$PKG_LIST"; then
  echo "ERR: server package-set contains desktop packages" >&2
  exit 1
fi

echo "=== [server-base] install explicit package set ==="
echo "  ROOTFS=$ROOTFS PKG_LIST=$PKG_LIST"

if [ ! -x "$ROOTFS/usr/sbin/policy-rc.d" ]; then
  cat >"$ROOTFS/usr/sbin/policy-rc.d" <<'P'
#!/bin/sh
exit 101
P
  chmod 755 "$ROOTFS/usr/sbin/policy-rc.d"
fi

for m in proc sys dev dev/pts; do
  mkdir -p "$ROOTFS/$m"
  mountpoint -q "$ROOTFS/$m" 2>/dev/null || mount --bind "/$m" "$ROOTFS/$m" 2>/dev/null || true
done

PKGS=()
while IFS= read -r line || [ -n "$line" ]; do
  line="${line%%#*}"
  line="$(echo "$line" | tr -d '\r' | sed 's/^[[:space:]]*//;s/[[:space:]]*$//')"
  [ -z "$line" ] && continue
  PKGS+=("$line")
done <"$PKG_LIST"
[ "${#PKGS[@]}" -gt 0 ] || { echo "ERR: empty package set" >&2; exit 1; }

chroot "$ROOTFS" /bin/bash -eux -c '
  export DEBIAN_FRONTEND=noninteractive
  apt-get update
  apt-get install -y --no-install-recommends '"${PKGS[*]}"'
  sed -i "s/^# *en_US.UTF-8 UTF-8/en_US.UTF-8 UTF-8/" /etc/locale.gen || true
  locale-gen en_US.UTF-8 || locale-gen
  apt-get clean
  rm -rf /var/lib/apt/lists/*
'

# ban desktop meta
if chroot "$ROOTFS" dpkg -l ubuntu-desktop-minimal 2>/dev/null | grep -q '^ii'; then
  echo "ERR: ubuntu-desktop-minimal on server base" >&2
  exit 1
fi
if chroot "$ROOTFS" dpkg -l gdm3 2>/dev/null | grep -q '^ii'; then
  echo "ERR: gdm3 on server base" >&2
  exit 1
fi

export ROOTFS
bash "$SELF/adapt-agentos-server-base.sh"
bash "$SELF/assert-server-base.sh"
echo "=== [server-base] manufacture OK ==="
