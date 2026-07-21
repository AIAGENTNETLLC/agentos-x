#!/usr/bin/env bash
# AgentOS Server Base manufacture — explicit package list, no desktop meta
# A+C: 共用数据盘 apt 池（与 Desktop 同一 archives/offline-pool）· 国内源 + 直连
set -euo pipefail

SELF="$(cd "$(dirname "$0")" && pwd)"
ROOTFS="${ROOTFS:?ROOTFS required}"
PKG_LIST="${AGENTOS_SERVER_BASE_PKG_LIST:-$SELF/package-set.list}"
EXTRA_LIST="${AGENTOS_SERVER_BAKE_EXTRA_LIST:-$SELF/bake-extra-packages.list}"

# shellcheck source=/dev/null
. "$(cd "$SELF/../../common" && pwd)/apt-cache-env.sh"

[ -d "$ROOTFS" ] || { echo "ERR: ROOTFS not dir" >&2; exit 1; }
[ -f "$PKG_LIST" ] || { echo "ERR: missing $PKG_LIST" >&2; exit 1; }

if grep -Eiq '^\s*(ubuntu-desktop-minimal|ubuntu-desktop|gdm3|gnome-shell|mutter)\s*$' "$PKG_LIST"; then
  echo "ERR: server package-set contains desktop packages" >&2
  exit 1
fi

echo "=== [server-base] install explicit package set (A+C shared pool) ==="
echo "  ROOTFS=$ROOTFS PKG_LIST=$PKG_LIST"
echo "  APT_ARCHIVES=${AGENTOS_APT_ARCHIVES:-"(unset)"}"
echo "  APT_OFFLINE_POOL=${AGENTOS_APT_OFFLINE_POOL:-"(unset)"}"
echo "  APT_OFFLINE=${AGENTOS_APT_OFFLINE:-0} CLEAN_ARCHIVES=${AGENTOS_APT_CLEAN_ARCHIVES:-0}"
echo "  APT_MIRROR=${AGENTOS_APT_MIRROR:-"(default tuna)"} DIRECT=${AGENTOS_APT_DIRECT:-1}"
agentos_apt_force_direct_env 2>/dev/null || true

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

# A+C bind (trap unbind — never leave host archives mounted into work rootfs)
trap 'agentos_apt_unbind_archives "$ROOTFS"' EXIT
if [ -n "${AGENTOS_APT_ARCHIVES:-}" ]; then
  agentos_apt_bind_archives "$ROOTFS"
else
  echo "  [apt A+C] WARN: AGENTOS_APT_ARCHIVES unset — no persistent cache" >&2
fi

PKGS=()
_load_list() {
  local f="$1"
  [ -f "$f" ] || return 0
  while IFS= read -r line || [ -n "$line" ]; do
    line="${line%%#*}"
    line="$(echo "$line" | tr -d '\r' | sed 's/^[[:space:]]*//;s/[[:space:]]*$//')"
    [ -z "$line" ] && continue
    PKGS+=("$line")
  done <"$f"
}
_load_list "$PKG_LIST"
# bake extras only when explicitly requested (build-server-iso sets AGENTOS_SERVER_INSTALL_EXTRAS=1)
if [ "${AGENTOS_SERVER_INSTALL_EXTRAS:-0}" = "1" ]; then
  _load_list "$EXTRA_LIST"
fi
# unique
mapfile -t PKGS < <(printf '%s\n' "${PKGS[@]}" | sort -u)
[ "${#PKGS[@]}" -gt 0 ] || { echo "ERR: empty package set" >&2; exit 1; }

_APT_OFFLINE="${AGENTOS_APT_OFFLINE:-0}"
_APT_CLEAN="${AGENTOS_APT_CLEAN_ARCHIVES:-0}"
_APT_DIRECT="${AGENTOS_APT_DIRECT:-1}"

chroot "$ROOTFS" /bin/bash -eux -c '
  export DEBIAN_FRONTEND=noninteractive
  unset TMPDIR TEMP TMP || true
  export TMPDIR=/tmp TEMP=/tmp TMP=/tmp
  mkdir -p /tmp
  APT_OFFLINE="'"$_APT_OFFLINE"'"
  APT_CLEAN="'"$_APT_CLEAN"'"
  APT_DIRECT="'"$_APT_DIRECT"'"
  unset http_proxy https_proxy HTTP_PROXY HTTPS_PROXY ALL_PROXY all_proxy ftp_proxy FTP_PROXY || true
  export http_proxy= https_proxy= HTTP_PROXY= HTTPS_PROXY= ALL_PROXY= all_proxy=
  printf "Acquire::Retries \"6\";\nAPT::Keep-Downloaded-Packages \"true\";\n" >/etc/apt/apt.conf.d/80-agentos-apt-cache
  if [ "$APT_OFFLINE" = "1" ]; then
    printf "Acquire::http::AllowRedirect \"false\";\nAcquire::https::AllowRedirect \"false\";\n" >/etc/apt/apt.conf.d/81-agentos-offline
    printf "Acquire::http::Proxy \"http://127.0.0.1:9\";\nAcquire::https::Proxy \"http://127.0.0.1:9\";\n" >>/etc/apt/apt.conf.d/81-agentos-offline
    rm -f /etc/apt/apt.conf.d/82-agentos-direct
    echo "[server-base] APT_OFFLINE=1 — using archives only"
  elif [ "$APT_DIRECT" = "1" ]; then
    printf "Acquire::http::Proxy \"DIRECT\";\nAcquire::https::Proxy \"DIRECT\";\nAcquire::ftp::Proxy \"DIRECT\";\n" >/etc/apt/apt.conf.d/82-agentos-direct
    echo "[server-base] APT_DIRECT=1 — CN mirror direct"
  fi
  apt-get update || {
    if [ "$APT_OFFLINE" = "1" ]; then
      echo "[server-base][WARN] apt-get update failed offline — continue with cache" >&2
    else
      echo "[server-base][ERR] apt-get update failed" >&2
      exit 1
    fi
  }
  APT_OFFLINE_OPTS=""
  if [ "$APT_OFFLINE" = "1" ]; then
    APT_OFFLINE_OPTS="--no-download"
  fi
  # shellcheck disable=SC2086
  apt-get install -y --no-install-recommends $APT_OFFLINE_OPTS '"${PKGS[*]}"' || {
    echo "[server-base][ERR] package install failed — seed Server lists into A+C pool then retry" >&2
    echo "[server-base] hint: sudo bash deploy/server-image/server-base/seed-server-apt-pool.sh" >&2
    exit 1
  }
  sed -i "s/^# *en_US.UTF-8 UTF-8/en_US.UTF-8 UTF-8/" /etc/locale.gen || true
  locale-gen en_US.UTF-8 || locale-gen
  if [ "$APT_CLEAN" = "1" ]; then
    apt-get clean
  fi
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
# unbind via trap
echo "=== [server-base] manufacture OK ==="
