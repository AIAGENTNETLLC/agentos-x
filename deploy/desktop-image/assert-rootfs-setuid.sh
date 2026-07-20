#!/usr/bin/env bash
# Assert (and optionally repair) setuid/setgid + sudoers ownership in a rootfs.
#
# WHY THIS EXISTS (kent 2026-07-19 · 再三复发根因):
#   Agents often run:  chown -R agentx:agentx /srv/.../iso-bake
#   or chown -R agentx on WORK_DIR / rootfs for "方便 cargo/写文件".
#   Linux kernel CLEARS setuid/setgid bits on chown of those files.
#   Result: /usr/bin/sudo · pkexec become agentx:agentx mode 755 → 装盘后无法提权.
#
# IRON RULES (source-of-truth · agentos-x deploy/desktop-image):
#   1) NEVER chown -R agentx (or any non-root) over a full rootfs / iso-bake/work/*/rootfs
#   2) agentx may own ONLY: /home/agentx · /opt/agentx (product data) · explicit product paths
#   3) sudo/pkexec/su/passwd + /etc/sudoers.d MUST be root-owned; setuid bits intact
#   4) OTA apply / install-all-ui MUST NOT chown system setuid paths
#   5) Bake / install-to-disk / apply-ota MUST call this and FAIL CLOSED if assert fails
#
# Usage:
#   ROOTFS=/path/to/rootfs bash assert-rootfs-setuid.sh            # check only (exit 1 on fail)
#   ROOTFS=/path/to/rootfs REPAIR=1 bash assert-rootfs-setuid.sh  # repair then check
#
set -euo pipefail

ROOTFS="${ROOTFS:?ROOTFS required}"
REPAIR="${REPAIR:-0}"
FAIL=0

if [ ! -d "$ROOTFS" ]; then
  echo "ERR: ROOTFS not a directory: $ROOTFS" >&2
  exit 1
fi

# Critical setuid/setgid binaries (path relative to rootfs)
# mode: preferred octal after repair
need_setuid=(
  "usr/bin/sudo:4755"
  "usr/bin/pkexec:4755"
  "usr/bin/passwd:4755"
  "bin/su:4755"
  "usr/bin/su:4755"
  "usr/bin/newgrp:4755"
  "usr/bin/gpasswd:4755"
  "usr/bin/chsh:4755"
  "usr/bin/chfn:4755"
  "usr/bin/mount:4755"
  "usr/bin/umount:4755"
)

check_one() {
  local rel="$1" want_mode="$2"
  local f="$ROOTFS/$rel"
  if [ ! -e "$f" ] && [ -e "$ROOTFS/usr/$rel" ]; then f="$ROOTFS/usr/$rel"; fi
  if [ ! -e "$f" ]; then
    return 0
  fi
  # skip dangling symlinks
  if [ -L "$f" ] && [ ! -e "$f" ]; then
    return 0
  fi
  local own mode uid
  own="$(stat -c '%U:%G' "$f" 2>/dev/null || echo '?')"
  mode="$(stat -c '%a' "$f" 2>/dev/null || echo '?')"
  uid="$(stat -c '%u' "$f" 2>/dev/null || echo 1)"
  if [ "$uid" != "0" ]; then
    echo "  [BAD] $rel owner=$own mode=$mode (must be root-owned setuid)" >&2
    return 1
  fi
  case "$mode" in
    4*|2*|6*) ;;
    *)
      echo "  [BAD] $rel owner=$own mode=$mode (missing setuid/setgid)" >&2
      return 1
      ;;
  esac
  echo "  [OK] $rel $own $mode"
  return 0
}

repair_one() {
  local rel="$1" want_mode="$2"
  local f="$ROOTFS/$rel"
  if [ ! -e "$f" ] && [ -e "$ROOTFS/usr/$rel" ]; then f="$ROOTFS/usr/$rel"; fi
  if [ ! -e "$f" ]; then
    return 0
  fi
  if [ -L "$f" ] && [ ! -e "$f" ]; then
    return 0
  fi
  chown root:root "$f" 2>/dev/null || chown 0:0 "$f" || true
  chmod "$want_mode" "$f" 2>/dev/null || true
  if [[ "$rel" == *dbus-daemon-launch-helper* ]]; then
    chown root:messagebus "$f" 2>/dev/null || chown 0:0 "$f" || true
    chmod 4754 "$f" 2>/dev/null || chmod 4755 "$f" 2>/dev/null || true
  fi
}

# Mass-fix: only regular files + directories owned by uid/gid 1000 under system trees.
# Skip all symlinks (dangling help docs under /usr/share kill set -e with find -exec).
repair_system_tree_from_agentx() {
  local tree="$1"
  local base="$ROOTFS/$tree"
  [ -d "$base" ] || return 0
  # -P: never follow symlinks; only -type f/d so dangling links are ignored
  find -P "$base" -xdev \( -type f -o -type d \) \( -user 1000 -o -group 1000 \) -print0 2>/dev/null \
    | xargs -0 -r chown root:root 2>/dev/null || true
}

if [ "$REPAIR" = "1" ]; then
  echo "=== repair setuid / system ownership (scoped) ==="
  for tree in bin sbin lib lib64 usr etc var/lib/dpkg var/lib/apt; do
    repair_system_tree_from_agentx "$tree"
  done
  for item in "${need_setuid[@]}"; do
    rel="${item%%:*}"
    mode="${item##*:}"
    repair_one "$rel" "$mode"
  done
  if [ -e "$ROOTFS/usr/lib/dbus-1.0/dbus-daemon-launch-helper" ]; then
    chown root:messagebus "$ROOTFS/usr/lib/dbus-1.0/dbus-daemon-launch-helper" 2>/dev/null || \
      chown root:root "$ROOTFS/usr/lib/dbus-1.0/dbus-daemon-launch-helper" 2>/dev/null || true
    chmod 4754 "$ROOTFS/usr/lib/dbus-1.0/dbus-daemon-launch-helper" 2>/dev/null || \
      chmod 4755 "$ROOTFS/usr/lib/dbus-1.0/dbus-daemon-launch-helper" 2>/dev/null || true
  fi
  if [ -d "$ROOTFS/etc/sudoers.d" ]; then
    chown root:root "$ROOTFS/etc/sudoers.d" 2>/dev/null || true
    chmod 755 "$ROOTFS/etc/sudoers.d" 2>/dev/null || true
    find -P "$ROOTFS/etc/sudoers.d" -type f -print0 2>/dev/null \
      | xargs -0 -r chown root:root 2>/dev/null || true
    find -P "$ROOTFS/etc/sudoers.d" -type f -print0 2>/dev/null \
      | xargs -0 -r chmod 440 2>/dev/null || true
  fi
  if [ -f "$ROOTFS/etc/sudoers" ]; then
    chown root:root "$ROOTFS/etc/sudoers" 2>/dev/null || true
    chmod 440 "$ROOTFS/etc/sudoers" 2>/dev/null || true
  fi
  # product data stays agentx
  if [ -d "$ROOTFS/home/agentx" ]; then
    chown -R agentx:agentx "$ROOTFS/home/agentx" 2>/dev/null || true
  fi
  if [ -d "$ROOTFS/opt/agentx" ]; then
    chown -R agentx:agentx "$ROOTFS/opt/agentx" 2>/dev/null || true
  fi
fi

echo "=== assert setuid / sudoers ==="
for item in "${need_setuid[@]}"; do
  rel="${item%%:*}"
  mode="${item##*:}"
  if ! check_one "$rel" "$mode"; then
    FAIL=1
  fi
done
if [ -e "$ROOTFS/usr/lib/dbus-1.0/dbus-daemon-launch-helper" ]; then
  if ! check_one "usr/lib/dbus-1.0/dbus-daemon-launch-helper" "4754"; then
    FAIL=1
  fi
fi
if [ -d "$ROOTFS/etc/sudoers.d" ]; then
  so="$(stat -c '%u' "$ROOTFS/etc/sudoers.d" 2>/dev/null || echo 1)"
  if [ "$so" != "0" ]; then
    echo "  [BAD] /etc/sudoers.d not root-owned" >&2
    FAIL=1
  else
    echo "  [OK] /etc/sudoers.d root-owned"
  fi
  # Avoid process substitution (/dev/fd) — host may lack /dev/fd after chroot bind damage
  _sudoers_list=$(mktemp)
  find -P "$ROOTFS/etc/sudoers.d" -type f -print0 2>/dev/null >"$_sudoers_list" || true
  while IFS= read -r -d '' f; do
    u="$(stat -c '%u' "$f" 2>/dev/null || echo 1)"
    if [ "$u" != "0" ]; then
      echo "  [BAD] sudoers.d file not root: $f" >&2
      FAIL=1
    fi
  done <"$_sudoers_list"
  rm -f "$_sudoers_list"
fi

# Hard ban: any setuid binary owned by non-root
bad_suid="$(find -P "$ROOTFS" \
  \( -path "$ROOTFS/proc" -o -path "$ROOTFS/sys" -o -path "$ROOTFS/dev" -o -path "$ROOTFS/run" \) -prune -o \
  -type f -perm -4000 ! -user root -print 2>/dev/null | head -20 || true)"
if [ -n "$bad_suid" ]; then
  echo "  [BAD] setuid files not owned by root:" >&2
  echo "$bad_suid" >&2
  FAIL=1
fi

if [ "$FAIL" -ne 0 ]; then
  echo "ERR: rootfs setuid/sudoers ASSERT FAILED — refuse bake/install/OTA" >&2
  echo "HINT: NEVER chown -R agentx over rootfs; only /opt/agentx + /home/agentx" >&2
  echo "HINT: REPAIR=1 ROOTFS=... $0  then re-assert" >&2
  exit 1
fi
echo "assert-rootfs-setuid: PASS"
exit 0
