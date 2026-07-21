#!/usr/bin/env bash
# Seed C offline apt pool (+ A archives) — shared Desktop+Server.
# 池 = 通用 .deb 缓存，不绑 Desktop。多清单可写入同一 offline-pool/archives。
#
# Usage:
#   bash deploy/common/seed-apt-pool.sh path/to/list1.list [list2.list ...]
#   AGENTOS_APT_SEED_LISTS="a.list b.list" bash deploy/common/seed-apt-pool.sh
#   AGENTOS_APT_MIRROR=https://mirrors.aliyun.com/ubuntu bash ...
#
# Wrappers:
#   deploy/desktop-image/desktop-base/seed-desktop-apt-pool.sh
#   deploy/server-image/server-base/seed-server-apt-pool.sh
set -euo pipefail

SELF="$(cd "$(dirname "$0")" && pwd)"
# shellcheck source=/dev/null
. "$SELF/apt-cache-env.sh"

ARCH="${AGENTOS_APT_ARCH:-amd64}"
SUITE="${AGENTOS_APT_SUITE:-noble}"
MIRROR="${AGENTOS_APT_MIRROR:-https://mirrors.tuna.tsinghua.edu.cn/ubuntu}"

log() { echo "[apt-seed] $*"; }
die() { echo "[apt-seed][ERR] $*" >&2; exit 1; }

command -v apt-get >/dev/null || die "apt-get required (run on Ubuntu/宇 host)"

# Collect list paths
LISTS=()
if [ "$#" -gt 0 ]; then
  LISTS=("$@")
elif [ -n "${AGENTOS_APT_SEED_LISTS:-}" ]; then
  # shellcheck disable=SC2206
  LISTS=($AGENTOS_APT_SEED_LISTS)
else
  die "usage: seed-apt-pool.sh list1.list [list2...]  or set AGENTOS_APT_SEED_LISTS"
fi

for f in "${LISTS[@]}"; do
  [ -f "$f" ] || die "missing package list: $f"
done

agentos_apt_force_direct_env
log "mirror=$MIRROR suite=$SUITE arch=$ARCH direct=${AGENTOS_APT_DIRECT:-1}"
log "lists: ${LISTS[*]}"
log "pool=$AGENTOS_APT_OFFLINE_POOL archives=$AGENTOS_APT_ARCHIVES"

mkdir -p "$AGENTOS_APT_ARCHIVES/partial" "$AGENTOS_APT_OFFLINE_POOL/partial"
chmod 755 "$AGENTOS_APT_CACHE_ROOT" "$AGENTOS_APT_ARCHIVES" "$AGENTOS_APT_OFFLINE_POOL" 2>/dev/null || true

collect_names() {
  local f="$1"
  [ -f "$f" ] || return 0
  while IFS= read -r line || [ -n "$line" ]; do
    line="${line%%#*}"
    line="$(echo "$line" | tr -d '\r' | sed 's/^[[:space:]]*//;s/[[:space:]]*$//')"
    [ -z "$line" ] && continue
    case "$line" in
      agentos-mutter|agentos-gnome-shell|agentos-desktop-identity) continue ;; # local debs
      *) echo "$line" ;;
    esac
  done <"$f"
}

mapfile -t NAMES < <({
  for f in "${LISTS[@]}"; do collect_names "$f"; done
} | sort -u)

[ "${#NAMES[@]}" -gt 0 ] || die "empty package name set"
log "packages to seed: ${#NAMES[@]}"

_SEED_WORKDIR="${TMPDIR:-/tmp}/agentos-apt-seed-$$"
mkdir -p "$_SEED_WORKDIR/etc/apt/apt.conf.d" "$_SEED_WORKDIR/etc/apt/sources.list.d" \
  "$_SEED_WORKDIR/var/lib/apt/lists/partial" \
  "$_SEED_WORKDIR/var/cache/apt/archives/partial" \
  "$_SEED_WORKDIR/var/lib/dpkg" \
  "$_SEED_WORKDIR/etc/apt/trusted.gpg.d"
: >"$_SEED_WORKDIR/var/lib/dpkg/status"
: >"$_SEED_WORKDIR/var/lib/dpkg/available"
: >"$_SEED_WORKDIR/var/lib/dpkg/lock"
: >"$_SEED_WORKDIR/var/lib/dpkg/lock-frontend"
trap 'rm -rf "$_SEED_WORKDIR"' EXIT

cat >"$_SEED_WORKDIR/etc/apt/sources.list" <<EOF
deb [arch=${ARCH}] ${MIRROR} ${SUITE} main restricted universe multiverse
deb [arch=${ARCH}] ${MIRROR} ${SUITE}-updates main restricted universe multiverse
deb [arch=${ARCH}] ${MIRROR} ${SUITE}-security main restricted universe multiverse
EOF

agentos_apt_write_direct_conf "$_SEED_WORKDIR/etc/apt/apt.conf.d/82-agentos-direct"
printf 'APT::Get::AllowUnauthenticated "false";\nAcquire::Retries "6";\n' \
  >"$_SEED_WORKDIR/etc/apt/apt.conf.d/80-agentos-seed"

if [ -d /etc/apt/trusted.gpg.d ]; then
  cp -a /etc/apt/trusted.gpg.d/. "$_SEED_WORKDIR/etc/apt/trusted.gpg.d/" 2>/dev/null || true
fi
if [ -f /etc/apt/trusted.gpg ]; then
  cp -a /etc/apt/trusted.gpg "$_SEED_WORKDIR/etc/apt/trusted.gpg" 2>/dev/null || true
fi

_APT_OPTS=(
  -o "Dir=$_SEED_WORKDIR"
  -o "Dir::State=$_SEED_WORKDIR/var/lib/apt"
  -o "Dir::State::status=$_SEED_WORKDIR/var/lib/dpkg/status"
  -o "Dir::Cache=$_SEED_WORKDIR/var/cache/apt"
  -o "Dir::Etc=$_SEED_WORKDIR/etc/apt"
  -o "Dir::Etc::sourcelist=$_SEED_WORKDIR/etc/apt/sources.list"
  -o "Dir::Etc::sourceparts=-"
  -o "Dir::Etc::parts=$_SEED_WORKDIR/etc/apt/apt.conf.d"
  -o "Dir::Etc::trustedparts=/etc/apt/trusted.gpg.d"
  -o "Dir::Etc::trusted=/etc/apt/trusted.gpg"
  -o "Dir::Cache::Archives=$AGENTOS_APT_OFFLINE_POOL"
  -o "Dir::Cache::archives::partial=$AGENTOS_APT_OFFLINE_POOL/partial"
  -o "APT::Keep-Downloaded-Packages=true"
  -o "Acquire::Languages=none"
)
if [ "${AGENTOS_APT_DIRECT:-1}" = "1" ]; then
  _APT_OPTS+=(
    -o "Acquire::http::Proxy=DIRECT"
    -o "Acquire::https::Proxy=DIRECT"
    -o "Acquire::ftp::Proxy=DIRECT"
  )
fi

export DEBIAN_FRONTEND=noninteractive
log "apt-get update (CN mirror, direct)…"
apt-get "${_APT_OPTS[@]}" update -qq || log "WARN: apt-get update had issues — continuing if indexes exist"

apt-get "${_APT_OPTS[@]}" install -y --download-only --no-install-recommends \
  "${NAMES[@]}" || {
  log "WARN: bulk download-only incomplete — retry per-package"
  mkdir -p "$AGENTOS_APT_OFFLINE_POOL/partial"
  for p in "${NAMES[@]}"; do
    apt-get "${_APT_OPTS[@]}" install -y --download-only --no-install-recommends \
      "$p" 2>/dev/null || log "skip/fail download: $p"
  done
}

find "$AGENTOS_APT_OFFLINE_POOL/partial" -name '*.deb' -exec mv -f {} "$AGENTOS_APT_OFFLINE_POOL/" \; 2>/dev/null || true

n_link=0
n_copy=0
shopt -s nullglob
for deb in "$AGENTOS_APT_OFFLINE_POOL"/*.deb; do
  base="$(basename "$deb")"
  dest="$AGENTOS_APT_ARCHIVES/$base"
  if [ -e "$dest" ]; then
    continue
  fi
  if ln "$deb" "$dest" 2>/dev/null; then
    n_link=$((n_link + 1))
  else
    cp -a "$deb" "$dest"
    n_copy=$((n_copy + 1))
  fi
done
shopt -u nullglob

count_pool=$(find "$AGENTOS_APT_OFFLINE_POOL" -maxdepth 1 -name '*.deb' | wc -l | tr -d ' ')
count_arch=$(find "$AGENTOS_APT_ARCHIVES" -maxdepth 1 -name '*.deb' | wc -l | tr -d ' ')
size_pool=$(du -sh "$AGENTOS_APT_OFFLINE_POOL" 2>/dev/null | awk '{print $1}')
size_arch=$(du -sh "$AGENTOS_APT_ARCHIVES" 2>/dev/null | awk '{print $1}')

log "pool_debs=$count_pool ($size_pool) archives_debs=$count_arch ($size_arch) linked=$n_link copied=$n_copy"
log "SEED_OK mirror=$MIRROR direct=${AGENTOS_APT_DIRECT:-1} lists=${#LISTS[@]}"
echo "Next bake binds $AGENTOS_APT_ARCHIVES → rootfs/var/cache/apt/archives (Desktop or Server)"
echo "Optional offline bake: AGENTOS_APT_OFFLINE=1"
