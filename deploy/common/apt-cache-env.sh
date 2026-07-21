#!/usr/bin/env bash
# AgentOS bake · apt A+C 路径约定 + 国内源 + 直连（shared Desktop+Server · kent 2026-07-20/21）
# 池在数据盘，不绑 Desktop；Server/Desktop 同一 archives + offline-pool。
# A = 持久 archives（bind → chroot /var/cache/apt/archives）
# C = 离线包池 offline-pool（预 download；烤盘前 hardlink 进 archives）
#
# 默认落在宇数据盘，系统盘重装不丢。
# 宇在国内：默认清华 tuna + 强制直连（不走 net-engine/代理）。

# shellcheck disable=SC2034
AGENTOS_APT_CACHE_ROOT="${AGENTOS_APT_CACHE_ROOT:-/srv/agentnet-data/dev/caches/apt}"
AGENTOS_APT_ARCHIVES="${AGENTOS_APT_ARCHIVES:-$AGENTOS_APT_CACHE_ROOT/archives}"
AGENTOS_APT_OFFLINE_POOL="${AGENTOS_APT_OFFLINE_POOL:-$AGENTOS_APT_CACHE_ROOT/offline-pool}"
# 0 = 允许缺包时上网补；1 = 只许用 pool/archives（无网烤）
AGENTOS_APT_OFFLINE="${AGENTOS_APT_OFFLINE:-0}"
# 装完是否 apt-get clean（默认 0=保留 archives，A 才有意义）
AGENTOS_APT_CLEAN_ARCHIVES="${AGENTOS_APT_CLEAN_ARCHIVES:-0}"

# 国内 apt 源（debootstrap/seed/chroot 同源；非产品系统更新）
AGENTOS_APT_MIRROR="${AGENTOS_APT_MIRROR:-https://mirrors.tuna.tsinghua.edu.cn/ubuntu}"
AGENTOS_APT_SUITE="${AGENTOS_APT_SUITE:-noble}"
# 1 = 强制直连：清空代理 env + apt Acquire Proxy DIRECT（国内源不该绕代理）
AGENTOS_APT_DIRECT="${AGENTOS_APT_DIRECT:-1}"

# 清空进程代理环境（host seed / bake / chroot 入口均可调）
agentos_apt_force_direct_env() {
  if [ "${AGENTOS_APT_DIRECT:-1}" != "1" ]; then
    return 0
  fi
  unset http_proxy https_proxy HTTP_PROXY HTTPS_PROXY ALL_PROXY all_proxy \
    ftp_proxy FTP_PROXY no_proxy NO_PROXY 2>/dev/null || true
  # 显式空串，防止父 shell export 空值以外的残留被 sudo -E 带进
  export http_proxy="" https_proxy="" HTTP_PROXY="" HTTPS_PROXY=""
  export ALL_PROXY="" all_proxy="" ftp_proxy="" FTP_PROXY=""
}

# 写 apt.conf 片段到目标路径（参数 = 完整 conf 文件路径）
# ONLINE 直连：DIRECT；OFFLINE 由调用方另写 81-offline
agentos_apt_write_direct_conf() {
  local conf_path="${1:?conf path required}"
  if [ "${AGENTOS_APT_DIRECT:-1}" != "1" ]; then
    return 0
  fi
  mkdir -p "$(dirname "$conf_path")"
  cat >"$conf_path" <<'EOF'
// AgentOS bake: force direct (no proxy) for CN mirrors
Acquire::http::Proxy "DIRECT";
Acquire::https::Proxy "DIRECT";
Acquire::ftp::Proxy "DIRECT";
EOF
}

# apt-get 公共 -o 参数（直连时附加；调用方 eval 或数组展开）
agentos_apt_direct_opts() {
  if [ "${AGENTOS_APT_DIRECT:-1}" = "1" ]; then
    printf '%s\n' \
      -o Acquire::http::Proxy=DIRECT \
      -o Acquire::https::Proxy=DIRECT \
      -o Acquire::ftp::Proxy=DIRECT
  fi
}


# ── A bind into rootfs (shared by Desktop/Server install + bake) ───────────
agentos_apt_bind_archives() {
  local rootfs="${1:?rootfs}"
  : "${AGENTOS_APT_ARCHIVES:?AGENTOS_APT_ARCHIVES required — source apt-cache-env.sh}"
  mkdir -p "$AGENTOS_APT_ARCHIVES/partial" \
    "${AGENTOS_APT_OFFLINE_POOL:-/srv/agentnet-data/dev/caches/apt/offline-pool}" \
    "$rootfs/var/cache/apt/archives/partial"
  # C → A hardlink
  if [ -d "${AGENTOS_APT_OFFLINE_POOL:-}" ]; then
    local n_seed=0 base dest deb
    shopt -s nullglob
    for deb in "$AGENTOS_APT_OFFLINE_POOL"/*.deb; do
      base="$(basename "$deb")"
      dest="$AGENTOS_APT_ARCHIVES/$base"
      if [ ! -e "$dest" ]; then
        if ln "$deb" "$dest" 2>/dev/null || cp -a "$deb" "$dest" 2>/dev/null; then
          n_seed=$((n_seed + 1))
        fi
      fi
    done
    shopt -u nullglob
    echo "  [apt A+C] seeded $n_seed debs from offline-pool → archives"
  fi
  if ! mountpoint -q "$rootfs/var/cache/apt/archives" 2>/dev/null; then
    mount --bind "$AGENTOS_APT_ARCHIVES" "$rootfs/var/cache/apt/archives"
    echo "  [apt A+C] bind $AGENTOS_APT_ARCHIVES → \$ROOTFS/var/cache/apt/archives"
  fi
  local arch_n
  arch_n=$(find "$AGENTOS_APT_ARCHIVES" -maxdepth 1 -name '*.deb' 2>/dev/null | wc -l | tr -d ' ')
  echo "  [apt A+C] archives ready: ${arch_n} .deb"
}

agentos_apt_unbind_archives() {
  local rootfs="${1:?rootfs}"
  if [ -n "${rootfs:-}" ] && mountpoint -q "$rootfs/var/cache/apt/archives" 2>/dev/null; then
    umount "$rootfs/var/cache/apt/archives" 2>/dev/null \
      || umount -l "$rootfs/var/cache/apt/archives" 2>/dev/null || true
    echo "  [apt A+C] unbound \$ROOTFS/var/cache/apt/archives"
  fi
}
