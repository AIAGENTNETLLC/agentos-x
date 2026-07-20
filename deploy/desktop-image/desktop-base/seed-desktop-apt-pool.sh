#!/usr/bin/env bash
# Seed C: offline apt pool (+ A archives) for Desktop base bake.
# 国内源（默认 tuna）+ 直连（默认 AGENTOS_APT_DIRECT=1，不走代理）。
#
# Usage:
#   bash deploy/desktop-image/desktop-base/seed-desktop-apt-pool.sh
#   AGENTOS_APT_CACHE_ROOT=/srv/agentnet-data/dev/caches/apt bash ...
#   AGENTOS_APT_MIRROR=https://mirrors.aliyun.com/ubuntu bash ...  # 可选换国内镜像
#
# Effect:
#   - apt-get download-only full dep tree of package-set.list + shell-runtime-deps.list
#   - writes .deb into offline-pool/ and hardlinks into archives/
set -euo pipefail

SELF="$(cd "$(dirname "$0")" && pwd)"
# shellcheck source=/dev/null
. "$SELF/apt-cache-env.sh"

PKG_LIST="${AGENTOS_DESKTOP_BASE_PKG_LIST:-$SELF/package-set.list}"
RUNTIME_LIST="${AGENTOS_SHELL_RUNTIME_DEPS_LIST:-$SELF/shell-runtime-deps.list}"
ARCH="${AGENTOS_APT_ARCH:-amd64}"
SUITE="${AGENTOS_APT_SUITE:-noble}"
MIRROR="${AGENTOS_APT_MIRROR:-https://mirrors.tuna.tsinghua.edu.cn/ubuntu}"

log() { echo "[apt-seed] $*"; }
die() { echo "[apt-seed][ERR] $*" >&2; exit 1; }

[ -f "$PKG_LIST" ] || die "missing $PKG_LIST"
command -v apt-get >/dev/null || die "apt-get required (run on Ubuntu/宇 host)"

# 国内源 + 直连（清代理）
agentos_apt_force_direct_env
log "mirror=$MIRROR suite=$SUITE arch=$ARCH direct=${AGENTOS_APT_DIRECT:-1}"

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
  collect_names "$PKG_LIST"
  collect_names "$RUNTIME_LIST"
} | sort -u)

[ "${#NAMES[@]}" -gt 0 ] || die "empty package name set"

log "packages to seed: ${#NAMES[@]}"
log "pool=$AGENTOS_APT_OFFLINE_POOL"
log "archives=$AGENTOS_APT_ARCHIVES"

# 独立 sourcelist：强制国内镜像，不依赖宿主 /etc/apt（避免 archive.ubuntu.com）
_SEED_WORKDIR="${TMPDIR:-/tmp}/agentos-apt-seed-$$"
mkdir -p "$_SEED_WORKDIR/etc/apt/apt.conf.d" "$_SEED_WORKDIR/etc/apt/sources.list.d" \
  "$_SEED_WORKDIR/var/lib/apt/lists/partial" \
  "$_SEED_WORKDIR/var/cache/apt/archives/partial" \
  "$_SEED_WORKDIR/var/lib/dpkg" \
  "$_SEED_WORKDIR/etc/apt/trusted.gpg.d"
# dpkg/apt lock stubs (isolated Dir= workdir)
: >"$_SEED_WORKDIR/var/lib/dpkg/status"
: >"$_SEED_WORKDIR/var/lib/dpkg/available"
: >"$_SEED_WORKDIR/var/lib/dpkg/lock"
: >"$_SEED_WORKDIR/var/lib/dpkg/lock-frontend"
: >"$_SEED_WORKDIR/var/lib/dpkg/lock-frontend.lock" 2>/dev/null || true
trap 'rm -rf "$_SEED_WORKDIR"' EXIT

cat >"$_SEED_WORKDIR/etc/apt/sources.list" <<EOF
deb [arch=${ARCH}] ${MIRROR} ${SUITE} main restricted universe multiverse
deb [arch=${ARCH}] ${MIRROR} ${SUITE}-updates main restricted universe multiverse
deb [arch=${ARCH}] ${MIRROR} ${SUITE}-security main restricted universe multiverse
EOF

agentos_apt_write_direct_conf "$_SEED_WORKDIR/etc/apt/apt.conf.d/82-agentos-direct"
printf 'APT::Get::AllowUnauthenticated "false";\nAcquire::Retries "6";\n' \
  >"$_SEED_WORKDIR/etc/apt/apt.conf.d/80-agentos-seed"

# 复用宿主 keyring（noble）— 隔离 Dir= 时必须显式指向宿主 trusted
if [ -d /etc/apt/trusted.gpg.d ]; then
  cp -a /etc/apt/trusted.gpg.d/. "$_SEED_WORKDIR/etc/apt/trusted.gpg.d/" 2>/dev/null || true
fi
if [ -f /etc/apt/trusted.gpg ]; then
  cp -a /etc/apt/trusted.gpg "$_SEED_WORKDIR/etc/apt/trusted.gpg" 2>/dev/null || true
fi
# keyring packages also install under /usr/share/keyrings
_TRUSTED_PARTS="$_SEED_WORKDIR/etc/apt/trusted.gpg.d"
[ -d /usr/share/keyrings ] && _TRUSTED_PARTS="$_TRUSTED_PARTS,/usr/share/keyrings"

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

# --download-only installs nothing; archives go to offline-pool
apt-get "${_APT_OPTS[@]}" install -y --download-only --no-install-recommends \
  "${NAMES[@]}" || {
  log "WARN: bulk download-only incomplete — retry per-package"
  mkdir -p "$AGENTOS_APT_OFFLINE_POOL/partial"
  for p in "${NAMES[@]}"; do
    apt-get "${_APT_OPTS[@]}" install -y --download-only --no-install-recommends \
      "$p" 2>/dev/null || log "skip/fail download: $p"
  done
}

# Move any .deb from partial
find "$AGENTOS_APT_OFFLINE_POOL/partial" -name '*.deb' -exec mv -f {} "$AGENTOS_APT_OFFLINE_POOL/" \; 2>/dev/null || true

# Hardlink pool → archives (A)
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

count_pool=$(find "$AGENTOS_APT_OFFLINE_POOL" -maxdepth 1 -name '*.deb' | wc -l | tr -d ' ')
count_arch=$(find "$AGENTOS_APT_ARCHIVES" -maxdepth 1 -name '*.deb' | wc -l | tr -d ' ')
size_pool=$(du -sh "$AGENTOS_APT_OFFLINE_POOL" 2>/dev/null | awk '{print $1}')
size_arch=$(du -sh "$AGENTOS_APT_ARCHIVES" 2>/dev/null | awk '{print $1}')

log "pool_debs=$count_pool ($size_pool) archives_debs=$count_arch ($size_arch) linked=$n_link copied=$n_copy"
log "SEED_OK mirror=$MIRROR direct=${AGENTOS_APT_DIRECT:-1}"
echo "Next bake will bind $AGENTOS_APT_ARCHIVES → rootfs/var/cache/apt/archives"
echo "Optional offline bake: AGENTOS_APT_OFFLINE=1"
