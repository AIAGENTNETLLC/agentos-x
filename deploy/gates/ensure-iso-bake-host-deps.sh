#!/usr/bin/env bash
# =============================================================================
# 宇 / 烤盘宿主依赖一键补齐（Desktop + Server ISO bake）
# =============================================================================
# 事故 2026-07-20：preflight 过了 P8，[9] grub-mkrescue 因缺 mformat（mtools）炸，
# 白烧 ~2.5h squash。本脚本 = 宿主工具真源；preflight P8 验同一清单。
#
# 用法（root 或 sudo）:
#   bash deploy/gates/ensure-iso-bake-host-deps.sh
#   bash deploy/gates/ensure-iso-bake-host-deps.sh --check-only
#
# 禁止：未跑 ensure / P8 不全就 debootstrap。
# =============================================================================
set -euo pipefail

CHECK_ONLY=0
for a in "$@"; do
  case "$a" in
    --check-only) CHECK_ONLY=1 ;;
    -h|--help)
      sed -n '2,20p' "$0"
      exit 0
      ;;
  esac
done

# 包 → 关键命令（一个包可对应多命令）
# shellcheck disable=SC2034
REQUIRED_PKGS=(
  debootstrap
  squashfs-tools
  grub-common
  grub-pc-bin
  grub-efi-amd64-bin
  xorriso
  mtools
  rsync
  dpkg-dev
  ubuntu-keyring
  ca-certificates
  file
  python3
  cpio
  gzip
  xz-utils
  dosfstools
)

# 硬命令：缺任一 = 禁止烤盘
REQUIRED_CMDS=(
  debootstrap
  mksquashfs
  unsquashfs
  grub-mkrescue
  xorriso
  mformat
  mcopy
  mmd
  rsync
  dpkg-deb
  file
  python3
  cpio
  gzip
  xz
  mkfs.vfat
)

ok()  { echo "  [OK]   $*"; }
bad() { echo "  [FAIL] $*" >&2; FAIL=1; }
warn(){ echo "  [WARN] $*"; }

FAIL=0

echo "=============================================="
echo " ISO bake host deps (ensure / check)"
echo "=============================================="
echo "  host=$(hostname -f 2>/dev/null || hostname)"
echo "  time=$(date -u +%Y-%m-%dT%H:%M:%SZ)"
echo "  mode=$([ "$CHECK_ONLY" = 1 ] && echo check-only || echo install+check)"
echo ""

need_install=()
for p in "${REQUIRED_PKGS[@]}"; do
  if dpkg-query -W -f='${Status}' "$p" 2>/dev/null | grep -q 'install ok installed'; then
    ok "pkg $p"
  else
    bad "pkg missing: $p"
    need_install+=("$p")
  fi
done

if [ "${#need_install[@]}" -gt 0 ]; then
  if [ "$CHECK_ONLY" = 1 ]; then
    echo ""
    echo "ERR: missing packages (check-only): ${need_install[*]}" >&2
    echo "  fix: sudo bash deploy/gates/ensure-iso-bake-host-deps.sh" >&2
    exit 1
  fi
  if [ "$(id -u)" -ne 0 ]; then
    echo "ERR: need root to apt install: ${need_install[*]}" >&2
    exit 1
  fi
  echo ""
  echo "=== apt install missing packages ==="
  export DEBIAN_FRONTEND=noninteractive
  apt-get update -qq
  apt-get install -y "${need_install[@]}"
  echo ""
  # re-check packages
  FAIL=0
  for p in "${REQUIRED_PKGS[@]}"; do
    if dpkg-query -W -f='${Status}' "$p" 2>/dev/null | grep -q 'install ok installed'; then
      ok "pkg $p"
    else
      bad "pkg still missing after install: $p"
    fi
  done
fi

echo ""
echo "--- commands ---"
for c in "${REQUIRED_CMDS[@]}"; do
  if command -v "$c" >/dev/null 2>&1; then
    ok "cmd $c → $(command -v "$c")"
  else
    bad "cmd missing: $c"
  fi
done

# grub-mkrescue 常隐式调 mformat；再做一次无害冒烟（不写盘）
if command -v mformat >/dev/null 2>&1 && command -v grub-mkrescue >/dev/null 2>&1; then
  ok "grub-mkrescue + mformat co-present (hybrid EFI path)"
else
  bad "grub-mkrescue/mformat incomplete — [9] will fail after hours of squash"
fi

if command -v xorriso >/dev/null 2>&1; then
  ok "xorriso present (post-ISO [9b] gate)"
else
  bad "xorriso missing — cannot verify ISO kernel path after bake"
fi

echo ""
if [ "$FAIL" = 1 ]; then
  echo "HOST_DEPS_FAIL — 禁止开烤，先修上述 FAIL"
  exit 1
fi

# --- PG embed host sources (Server/Desktop assemble_embedded_pg · 2026-07-21) ---
# Persist: apt install + apt-mark manual; also delivery/scripts/install-bake-host-deps.sh
if [ "${AGENTOS_SKIP_PG_HOST:-0}" != "1" ]; then
  if [ ! -x /usr/lib/postgresql/16/bin/initdb ] || [ ! -f /usr/lib/postgresql/16/lib/vector.so ]; then
    echo "[ensure] installing postgresql-16 + postgresql-16-pgvector (bake host, persists)"
    export DEBIAN_FRONTEND=noninteractive
    apt-get update -qq
    apt-get install -y postgresql-16 postgresql-16-pgvector
    apt-mark manual postgresql-16 postgresql-16-pgvector || true
  fi
  if [ -x /usr/lib/postgresql/16/bin/initdb ] && [ -f /usr/lib/postgresql/16/lib/vector.so ]; then
    ok "postgresql-16 + pgvector (vector.so) for assemble_embedded_pg"
  else
    bad "postgresql-16/pgvector missing — Server bake dies at [4/8]; run install-bake-host-deps"
  fi
fi

echo "HOST_DEPS_PASS — host ready for ISO bake"
exit 0
