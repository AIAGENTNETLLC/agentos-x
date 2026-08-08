#!/usr/bin/env bash
# AgentOS X Desktop ISO — AgentOS 桌面底座自造（废 COSMIC）
#
# 决策：delivery/DECISION_AgentOS_X_桌面底座自造与OTA穿透底座_2026-07-20.md
# Desktop = noble 原材料根 + [2b] 显式包清单制造/改造 + 产品层 + OTA 穿透（禁原装 ubuntu-desktop meta）
#
# 用法：
#   BUILD_DIR=... bash build-desktop-iso.sh [/path/out.iso]
set -euo pipefail
# Host agents sometimes export TMPDIR under /srv/... — breaks chroot apt/dpkg (ispell etc.)
unset TMPDIR TEMP TMP 2>/dev/null || true
export TMPDIR=/tmp TEMP=/tmp TMP=/tmp
# Never leave host /dev nodes broken by failed chroot bind+rm -rf (null/urandom/fd)
# Cleanup trap: umount work rootfs binds on exit
_ax_umount_work() {
  local w="${WORK_DIR:-}"
  [ -n "$w" ] || return 0
  for m in rootfs/dev/pts rootfs/dev rootfs/sys rootfs/proc; do
    umount -lf "$w/$m" 2>/dev/null || true
  done
}
trap '_ax_umount_work' EXIT INT TERM

SELF_DIR="$(cd "$(dirname "$0")" && pwd)"
ISO_OUT="${1:-${ISO_OUT:-/srv/agentnet-data/iso-bake/out/agentos-x-desktop.iso}}"
# 中间产物：自检通过后才 atomic mv 到 ISO_OUT；失败删 partial + 收据（禁假绿）
ISO_PARTIAL="${ISO_OUT}.partial"
WORK_DIR="${WORK_DIR:-/srv/agentnet-data/iso-bake/work/desktop}"
# 并发锁：禁止两路 bake 写同一 ISO 路径
mkdir -p "$(dirname "$ISO_OUT")"
_BAKE_LOCK="${ISO_OUT}.bake.lock"
exec 9>"$_BAKE_LOCK"
if ! flock -n 9; then
  echo "ERR: another Desktop bake holds $_BAKE_LOCK — refuse concurrent bake" >&2
  exit 1
fi
echo "  bake lock: $_BAKE_LOCK (flock held)"
SUITE="${SUITE:-noble}"
DISTRO="${DISTRO:-ubuntu}"
# Build-time only Ubuntu pool (debootstrap/apt during bake). NOT product system-update source.
# Product sources after rootfs assemble: agentos-apply-product-sources.sh → /etc/agentx/sources.env
# 国内源默认清华 tuna（aliyun 大包偶发 flake）；下载网络默认直连（见 AGENTOS_APT_DIRECT）
MIRROR="${MIRROR:-${AGENTOS_APT_MIRROR:-https://mirrors.tuna.tsinghua.edu.cn/ubuntu}}"
AGENTOS_APT_MIRROR="${AGENTOS_APT_MIRROR:-$MIRROR}"
AGENTOS_APT_DIRECT="${AGENTOS_APT_DIRECT:-1}"
APT_CACHE_ENV="$SELF_DIR/../common/apt-cache-env.sh"
if [ ! -f "$APT_CACHE_ENV" ]; then
  echo "ERR: missing shared apt cache env $APT_CACHE_ENV" >&2
  exit 1
fi
# shellcheck source=/dev/null
. "$APT_CACHE_ENV"
KERNEL_PKG="${KERNEL_PKG:-linux-image-generic}"
# base-security 钉包真源（NEED 内核/tar/ntfs · 与 OTA agentos-base 同源）
# 方案 B：.env 已废弃（v2.2）；版本号由 sync-pins-from-archive.sh 生成
# pin sync 必须在 preflight 之后、且不得写回 tip 工作树（否则 P5 clean 自相矛盾）
BASE_SECURITY_DIR="${BASE_SECURITY_DIR:-$SELF_DIR/../base-security}"
if [ -f "$BASE_SECURITY_DIR/package-pins.env" ]; then
  echo "ERR: legacy package-pins.env still present (removed in v2.2 plan-B; delete it and run sync-pins-from-archive.sh)" >&2
  exit 1
fi

# agentos-x 仓根 = deploy/desktop-image 的 ../..
_AX_ROOT="$(cd "$SELF_DIR/../.." && pwd)"
BUILD_DIR="${BUILD_DIR:-$_AX_ROOT}"
# 宇常见 target 在数据盘；本机默认同仓 target/
if [ ! -x "${AGENTX_BINARY:-}" ]; then
  for _tb in \
    "$BUILD_DIR/target/release/agentx" \
    "/srv/agentnet-data/dev/target/agentos-x-ota-1321-full/release/agentx" \
    "/srv/agentnet-data/dev/target/agentos-x-ota-1311-clean/release/agentx" \
    "/home/agentx/ws/agentos-x/target/release/agentx"
  do
    if [ -x "$_tb" ]; then AGENTX_BINARY="$_tb"; break; fi
  done
fi
AGENTX_BINARY="${AGENTX_BINARY:-$BUILD_DIR/target/release/agentx}"
AGENTX_API_BINARY="${AGENTX_API_BINARY:-$BUILD_DIR/target/release/agentx-api}"
# office-suite-api：兼容误用 OFFICE_SUITE_API_BIN；默认扫 full/ 与常见 release 路径
if [ -z "${OFFICE_SUITE_API_BINARY:-}" ] && [ -n "${OFFICE_SUITE_API_BIN:-}" ]; then
  OFFICE_SUITE_API_BINARY="$OFFICE_SUITE_API_BIN"
fi
if [ -z "${OFFICE_SUITE_API_BINARY:-}" ] || [ ! -x "${OFFICE_SUITE_API_BINARY:-}" ]; then
  for _ob in \
    "$BUILD_DIR/target/release/office-suite-api" \
    "/srv/agentnet-data/dev/target/full/office-suite-api" \
    "/srv/agentnet-data/dev/target/agentos-x-ota-1321-full/release/office-suite-api" \
    "/srv/agentnet-data/dev/caches/cargo-target/release/office-suite-api"
  do
    if [ -x "$_ob" ]; then OFFICE_SUITE_API_BINARY="$_ob"; break; fi
  done
fi
OFFICE_SUITE_API_BINARY="${OFFICE_SUITE_API_BINARY:-$BUILD_DIR/target/release/office-suite-api}"
# IM full client: prefer monorepo tip release (Yu x86_64 data disk), then BUILD_DIR, then preinstall+SOURCE
# Provenance gate: deploy/gates/assert-im-desktop-binary.sh (ban stale preinstall 36a8a37c…)
IM_DESKTOP_APP_BINARY="${IM_DESKTOP_APP_BINARY:-}"
if [ -z "$IM_DESKTOP_APP_BINARY" ]; then
  for cand in \
    "/srv/agentnet-data/src/project/产品线/IM产品/代码/clients/linux-desktop/target/release/agentnet-im-app" \
    "${MONOREPO_IM_APP:-}" \
    "/srv/agentnet-data/ws/agent-build/im-linux-desktop-target/release/agentnet-im-app" \
    "$BUILD_DIR/target/release/agentnet-im-app" \
    "/home/agentnet/project/产品线/IM产品/代码/clients/linux-desktop/target/release/agentnet-im-app" \
    "/Users/kentlee/project/产品线/IM产品/代码/clients/linux-desktop/target/release/agentnet-im-app" \
    "$SELF_DIR/../desktop-preinstall/usr/bin/agentnet-im-app"
  do
    if [ -n "$cand" ] && [ -x "$cand" ]; then IM_DESKTOP_APP_BINARY="$cand"; break; fi
  done
fi
DESKTOP_PREINSTALL_DIR="${DESKTOP_PREINSTALL_DIR:-$SELF_DIR/../desktop-preinstall}"
PG_RUNTIME="${PG_RUNTIME:-}"
PG_MAJOR="${PG_MAJOR:-16}"

require_file() { [ -e "$1" ] || { echo "ERR: 缺少 $2 → $1" >&2; exit 1; }; }

echo "=== [0-preflight] 烤盘前硬门禁（点火前检查 · fail-closed）==="
# SpaceX 式：debootstrap / rm -rf WORK 之前必须全绿。禁止装完再查。
_PREFLIGHT="${PREFLIGHT_DESKTOP_ISO:-$SELF_DIR/../gates/preflight-desktop-iso-bake.sh}"
if [ ! -f "$_PREFLIGHT" ]; then
  echo "ERR: missing preflight script $_PREFLIGHT — refuse bake" >&2
  exit 1
fi
# shellcheck disable=SC1090
export BUILD_DIR WORK_DIR ISO_OUT AGENTX_BINARY AGENTX_API_BINARY AGENTOS_OTA_PACKAGE AGENTOS_RUNTIME_VERSION
export AGENTOS_SHELL_STACK_DEB_DIR AGENTOS_SOURCES IM_DESKTOP_APP_BINARY CONTROL_CENTER_PAYLOAD
export AGENTOS_CC_BIN TMPDIR AGENTOS_APT_CACHE_ROOT AGENTOS_APT_ARCHIVES AGENTOS_APT_OFFLINE_POOL
export AGENTOS_APT_OFFLINE AGENTOS_APT_CLEAN_ARCHIVES AGENTOS_APT_MIRROR AGENTOS_APT_DIRECT
# 半烤禁令：禁止跳过 preflight；禁止假 stamp
if [ "${ALLOW_SKIP_PREFLIGHT:-0}" = "1" ] || [ "${SKIP_PREFLIGHT:-0}" = "1" ]; then
  echo "ERR: SKIP/ALLOW_SKIP_PREFLIGHT 被拒绝 — 禁止半烤" >&2
  exit 1
fi
if ! bash "$_PREFLIGHT"; then
  echo "ERR: PRE-FLIGHT FAILED — 禁止开烤（不是装后验收，是点火前检查）" >&2
  rm -f "${BUILD_DIR:-/tmp}/.agentos-preflight.pass" 2>/dev/null || true
  exit 1
fi
# 可审计戳：后续步骤可核对「本进程确实过了 preflight」
_PREFLIGHT_STAMP="${BUILD_DIR:-$SELF_DIR}/.agentos-preflight.pass"
printf 'PREFLIGHT_PASS\nts=%s\nruntime=%s\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "${AGENTOS_RUNTIME_VERSION:-}" \
  >"$_PREFLIGHT_STAMP"
export AGENTOS_PREFLIGHT_STAMP="$_PREFLIGHT_STAMP"
echo "  PREFLIGHT_PASS → continue bake (stamp $_PREFLIGHT_STAMP)"

echo "=== [0] 前置校验（无 COSMIC 产品依赖）==="
require_file "$AGENTX_BINARY" "agentx daemon"
# 2026-08-05 复审修复（P3）：agentx-api / office-suite-api binary 也前置校验——
# 旧逻辑只在 chroot [5] 段（line 1875-1893）fail-closed（烤到一半才炸），
# 前置校验应尽早炸，省得浪费 debootstrap + install-base 的时间。
require_file "$AGENTX_API_BINARY" "agentx-api"
require_file "$OFFICE_SUITE_API_BINARY" "office-suite-api"
# 显式拒绝把 COSMIC 当产品真源
if [ "${ALLOW_COSMIC_PRODUCT:-0}" != "1" ]; then
  echo "  product path: Ubuntu desktop-minimal · NOT cosmic-comp/panel/applet"
fi
echo "  agentx     : $AGENTX_BINARY"
echo "  agentx-api : ${AGENTX_API_BINARY:-missing}"
echo "  ISO 输出   : $ISO_OUT"
mkdir -p "$(dirname "$ISO_OUT")"

echo "=== [1] 清理工作目录 ==="
for m in rootfs/dev/pts rootfs/dev rootfs/sys rootfs/proc; do
  sudo umount -lf "$WORK_DIR/$m" 2>/dev/null || true
done
sudo rm -rf "$WORK_DIR"
mkdir -p "$WORK_DIR"/iso/{boot/grub,live}

# [2b.0] pin sync → 仅写入 WORK_DIR（禁止改 tip 仓内 package-pins.json）
# AGENTOS_SKIP_PIN_SYNC=1：复制仓内已有 pins 到 work
_BAKE_PINS_JSON="$WORK_DIR/package-pins.json"
if [ "${AGENTOS_SKIP_PIN_SYNC:-0}" = "1" ]; then
  if [ -f "$BASE_SECURITY_DIR/package-pins.json" ]; then
    echo "=== [2b.0] SKIP pin sync — copy tip package-pins.json → work ==="
    cp -a "$BASE_SECURITY_DIR/package-pins.json" "$_BAKE_PINS_JSON"
  else
    echo "ERR: AGENTOS_SKIP_PIN_SYNC=1 but package-pins.json missing" >&2
    exit 1
  fi
elif [ -x "$BASE_SECURITY_DIR/sync-pins-from-archive.sh" ] || [ -f "$BASE_SECURITY_DIR/sync-pins-from-archive.sh" ]; then
  echo "=== [2b.0] sync base-security pins from noble tip → work (not tip tree) ==="
  bash "$BASE_SECURITY_DIR/sync-pins-from-archive.sh" --out "$_BAKE_PINS_JSON" \
    || {
      echo "WARN: pin sync failed — retry with AGENTOS_SKIP_PIN_SYNC=1 if tip pins are acceptable" >&2
      exit 1
    }
else
  echo "ERR: sync-pins-from-archive.sh missing at $BASE_SECURITY_DIR (plan-B requires dynamic sync)" >&2
  exit 1
fi
export BASE_SECURITY_PINS_JSON="$_BAKE_PINS_JSON"
test -f "$_BAKE_PINS_JSON" || { echo "ERR: bake pins missing: $_BAKE_PINS_JSON" >&2; exit 1; }
echo "  pins for this bake: $_BAKE_PINS_JSON"

echo "=== [2] debootstrap $SUITE ==="
echo "  MIRROR=$MIRROR APT_DIRECT=${AGENTOS_APT_DIRECT:-1}"
# 键环/PAM 等必须进 ISO 包清单（不靠装完再 apt）。
# live-boot* 仅 live 介质需要；装盘时 install-to-disk 会 purge。
# 国内源 + 直连：清代理再 debootstrap（避免 wget/curl 走 net-engine 代理）
if [ "${AGENTOS_APT_DIRECT:-1}" = "1" ]; then
  unset http_proxy https_proxy HTTP_PROXY HTTPS_PROXY ALL_PROXY all_proxy ftp_proxy FTP_PROXY 2>/dev/null || true
fi
_DEB_CACHE_ARGS=()
if [ -n "${AGENTOS_APT_ARCHIVES:-}" ]; then
  mkdir -p "$AGENTOS_APT_ARCHIVES/partial"
  _DEB_CACHE_ARGS=(--cache-dir="$AGENTOS_APT_ARCHIVES")
  echo "  debootstrap cache-dir=$AGENTOS_APT_ARCHIVES"
fi
sudo env -u http_proxy -u https_proxy -u HTTP_PROXY -u HTTPS_PROXY -u ALL_PROXY -u all_proxy \
  debootstrap \
  --variant=minbase \
  --components=main,universe \
  "${_DEB_CACHE_ARGS[@]}" \
  --include="$KERNEL_PKG",initramfs-tools,live-boot,live-boot-initramfs-tools,systemd-sysv,udev,busybox,dbus,systemd-resolved,systemd-timesyncd,nftables,util-linux,parted,gdisk,dosfstools,e2fsprogs,rsync,squashfs-tools,efibootmgr,grub2-common,grub-efi-amd64-bin,grub-pc-bin,ca-certificates,curl,jq,openssh-client,openssh-server,passwd,login,libpam-modules,libpam-modules-bin,libpam-runtime,libpam-systemd,ubuntu-keyring,gnupg,gpgv,apt-utils \
  "$SUITE" "$WORK_DIR/rootfs" \
  "$MIRROR"

echo "=== [2b0] product deb gate (shell + identity · 替换波次) ==="
# 烤盘前硬门禁：禁止无 deb 却宣称产品 shell/identity 已自有
SHELL_DEB_DIR="${AGENTOS_SHELL_STACK_DEB_DIR:-/srv/agentnet-data/dev/debs/agentos-shell-stack}"
_mut_deb=$(ls -1 "$SHELL_DEB_DIR"/agentos-mutter_*.deb 2>/dev/null | sort -V | tail -1 || true)
_gs_deb=$(ls -1 "$SHELL_DEB_DIR"/agentos-gnome-shell_*.deb 2>/dev/null | sort -V | tail -1 || true)
_id_deb=$(ls -1 "$SHELL_DEB_DIR"/agentos-desktop-identity_*.deb 2>/dev/null | sort -V | tail -1 || true)
if [ -z "${_mut_deb:-}" ] || [ -z "${_gs_deb:-}" ]; then
  echo "ERR: missing agentos-mutter/gnome-shell debs in $SHELL_DEB_DIR" >&2
  echo "  pack on Yu: vendor/agentos-shell-stack/scripts/pack-agentos-shell-stack.sh" >&2
  exit 1
fi
if [ -z "${_id_deb:-}" ]; then
  echo "ERR: missing agentos-desktop-identity deb in $SHELL_DEB_DIR" >&2
  echo "  build: desktop-base/scripts/build-agentos-desktop-identity-deb.sh" >&2
  exit 1
fi
export AGENTOS_SHELL_STACK_DEB_DIR="$SHELL_DEB_DIR"
echo "  OK debs: $(basename "$_mut_deb") $(basename "$_gs_deb") $(basename "$_id_deb")"

echo "=== [2b] AgentOS 桌面底座制造（显式包清单 + 改造 · 禁 ubuntu-desktop meta）==="
# DECISION 2026-07-20: 禁止原封不动 apt install ubuntu-desktop-minimal
DESKTOP_BASE_DIR="${DESKTOP_BASE_DIR:-$SELF_DIR/desktop-base}"
if [ ! -f "$DESKTOP_BASE_DIR/install-agentos-desktop-base.sh" ]; then
  echo "ERR: missing $DESKTOP_BASE_DIR/install-agentos-desktop-base.sh" >&2
  exit 1
fi
# A+C apt 持久缓存（数据盘）— 见 desktop-base/apt-cache-env.sh · seed-desktop-apt-pool.sh
# shellcheck source=/dev/null
[ -f "$DESKTOP_BASE_DIR/apt-cache-env.sh" ] && . "$DESKTOP_BASE_DIR/apt-cache-env.sh"
# 强制国内源/直连默认与 env 对齐（source 后可能覆盖空值）
AGENTOS_APT_MIRROR="${AGENTOS_APT_MIRROR:-$MIRROR}"
AGENTOS_APT_DIRECT="${AGENTOS_APT_DIRECT:-1}"
mkdir -p "${AGENTOS_APT_ARCHIVES:-/srv/agentnet-data/dev/caches/apt/archives}/partial" \
  "${AGENTOS_APT_OFFLINE_POOL:-/srv/agentnet-data/dev/caches/apt/offline-pool}"
echo "  apt A+C archives=${AGENTOS_APT_ARCHIVES:-} pool=${AGENTOS_APT_OFFLINE_POOL:-} offline=${AGENTOS_APT_OFFLINE:-0} mirror=${AGENTOS_APT_MIRROR:-} direct=${AGENTOS_APT_DIRECT:-1}"
# 清代理后进 install（国内 tuna 直连）
if [ "${AGENTOS_APT_DIRECT:-1}" = "1" ]; then
  unset http_proxy https_proxy HTTP_PROXY HTTPS_PROXY ALL_PROXY all_proxy 2>/dev/null || true
fi
sudo -E env ROOTFS="$WORK_DIR/rootfs" \
  AGENTOS_SHELL_STACK_DEB_DIR="$SHELL_DEB_DIR" \
  AGENTOS_APT_CACHE_ROOT="${AGENTOS_APT_CACHE_ROOT:-}" \
  AGENTOS_APT_ARCHIVES="${AGENTOS_APT_ARCHIVES:-}" \
  AGENTOS_APT_OFFLINE_POOL="${AGENTOS_APT_OFFLINE_POOL:-}" \
  AGENTOS_APT_OFFLINE="${AGENTOS_APT_OFFLINE:-0}" \
  AGENTOS_APT_CLEAN_ARCHIVES="${AGENTOS_APT_CLEAN_ARCHIVES:-0}" \
  AGENTOS_APT_MIRROR="${AGENTOS_APT_MIRROR:-$MIRROR}" \
  AGENTOS_APT_DIRECT="${AGENTOS_APT_DIRECT:-1}" \
  http_proxy= https_proxy= HTTP_PROXY= HTTPS_PROXY= ALL_PROXY= all_proxy= \
  bash "$DESKTOP_BASE_DIR/install-agentos-desktop-base.sh"
# identity deb (material rebrand) — product path
if [ -n "${_id_deb:-}" ] && [ -f "$_id_deb" ]; then
  sudo cp -a "$_id_deb" "$WORK_DIR/rootfs/var/cache/agentos-shell-stack/" 2>/dev/null \
    || { sudo mkdir -p "$WORK_DIR/rootfs/var/cache/agentos-shell-stack"; sudo cp -a "$_id_deb" "$WORK_DIR/rootfs/var/cache/agentos-shell-stack/"; }
  for m in proc sys dev dev/pts; do
    sudo mkdir -p "$WORK_DIR/rootfs/$m"
    sudo mountpoint -q "$WORK_DIR/rootfs/$m" 2>/dev/null || sudo mount --bind "/$m" "$WORK_DIR/rootfs/$m" 2>/dev/null || true
  done
  sudo chroot "$WORK_DIR/rootfs" dpkg -i /var/cache/agentos-shell-stack/agentos-desktop-identity_*.deb \
    || sudo chroot "$WORK_DIR/rootfs" bash -c 'dpkg -i /var/cache/agentos-shell-stack/agentos-desktop-identity_*.deb'
  echo "  agentos-desktop-identity installed into rootfs"
fi
echo "=== [2c] base-security 钉包（内核/tar/ntfs · OTA 穿透同源）==="
if [ -x "$BASE_SECURITY_DIR/install-pinned-in-chroot.sh" ] || [ -f "$BASE_SECURITY_DIR/install-pinned-in-chroot.sh" ]; then
  ROOTFS="$WORK_DIR/rootfs" FLAVOR=desktop bash "$BASE_SECURITY_DIR/install-pinned-in-chroot.sh"
else
  echo "WARN: base-security install script missing at $BASE_SECURITY_DIR" >&2
fi
for m in dev/pts dev sys proc; do sudo umount -lf "$WORK_DIR/rootfs/$m" 2>/dev/null || true; done
sudo rm -f "$WORK_DIR/rootfs/usr/sbin/policy-rc.d"

echo "=== [3] 安装 agentx / agentx-api / office ==="
sudo install -D -m 755 "$AGENTX_BINARY" "$WORK_DIR/rootfs/usr/local/bin/agentx"
sudo ln -sf /usr/local/bin/agentx "$WORK_DIR/rootfs/usr/bin/agentx"
# agentx-api: required IPC for native Desktop UI (LLM config @ 127.0.0.1:18086).
# HTML web console pages remain forbidden; binary+service are not the web shell.
if [ -x "$AGENTX_API_BINARY" ]; then
  sudo install -D -m 755 "$AGENTX_API_BINARY" "$WORK_DIR/rootfs/usr/local/bin/agentx-api"
  echo "  agentx-api → /usr/local/bin/agentx-api (IPC for LLM/native UI)"
else
  echo "ERR: agentx-api binary missing at AGENTX_API_BINARY=$AGENTX_API_BINARY" >&2
  echo "  Desktop requires agentx-api (模型配置等); set AGENTX_API_BINARY= FULL path" >&2
  exit 1
fi
if [ -x "$OFFICE_SUITE_API_BINARY" ]; then
  sudo install -D -m 755 "$OFFICE_SUITE_API_BINARY" "$WORK_DIR/rootfs/usr/local/bin/office-suite-api"
  echo "  office-suite-api → /usr/local/bin/office-suite-api ($(stat -c%s "$OFFICE_SUITE_API_BINARY" 2>/dev/null || echo ?)B from $OFFICE_SUITE_API_BINARY)"
else
  echo "ERR: office-suite-api missing — set OFFICE_SUITE_API_BINARY= FULL path (Desktop preinstall)" >&2
  echo "  tried OFFICE_SUITE_API_BINARY=${OFFICE_SUITE_API_BINARY:-unset}" >&2
  exit 1
fi

# Office 客户面入口（L0/L1 锁态 status · 2026-08-07 full pack 交接）
# 资产：deploy/desktop-image/office-entry/{agentos-office-status,net.agentnet.Office.desktop}
OFFICE_ENTRY_DIR="${OFFICE_ENTRY_DIR:-$SELF_DIR/office-entry}"
if [ -x "$OFFICE_ENTRY_DIR/agentos-office-status" ] && [ -f "$OFFICE_ENTRY_DIR/net.agentnet.Office.desktop" ]; then
  # FIXPLAN A2：vault prepare oneshot（Before=office-suite-api）
  if [ -f "$OFFICE_ENTRY_DIR/agentos-office-vault-prepare.sh" ]; then
    sudo install -D -m 755 "$OFFICE_ENTRY_DIR/agentos-office-vault-prepare.sh" \
      "$WORK_DIR/rootfs/usr/local/bin/agentos-office-vault-prepare"
  fi
  if [ -f "$OFFICE_ENTRY_DIR/agentos-office-vault-prepare.service" ]; then
    sudo install -D -m 644 "$OFFICE_ENTRY_DIR/agentos-office-vault-prepare.service" \
      "$WORK_DIR/rootfs/etc/systemd/system/agentos-office-vault-prepare.service"
  fi
  # Office local trust: generator only (no token in ISO); root oneshot at first boot
  if [ -f "$OFFICE_ENTRY_DIR/agentos-office-local-trust-generate.sh" ]; then
    sudo install -D -m 755 "$OFFICE_ENTRY_DIR/agentos-office-local-trust-generate.sh" \
      "$WORK_DIR/rootfs/usr/local/bin/agentos-office-local-trust-generate"
  fi
  if [ -f "$OFFICE_ENTRY_DIR/agentos-office-local-trust.service" ]; then
    sudo install -D -m 644 "$OFFICE_ENTRY_DIR/agentos-office-local-trust.service" \
      "$WORK_DIR/rootfs/etc/systemd/system/agentos-office-local-trust.service"
  fi
  sudo install -D -m 755 "$OFFICE_ENTRY_DIR/agentos-office-status" \
    "$WORK_DIR/rootfs/usr/local/bin/agentos-office-status"
  sudo install -D -m 644 "$OFFICE_ENTRY_DIR/net.agentnet.Office.desktop" \
    "$WORK_DIR/rootfs/usr/share/applications/net.agentnet.Office.desktop"
  echo "  office-entry → /usr/local/bin/agentos-office-status + applications/net.agentnet.Office.desktop"
else
  echo "ERR: office-entry assets missing under $OFFICE_ENTRY_DIR" >&2
  echo "  need agentos-office-status + net.agentnet.Office.desktop (Office full pack surface)" >&2
  exit 1
fi

# Live View 主视口（2026-08-08 · native eframe/egui · 禁止 HTML/浏览器壳）
# 资产：apps/agentos-live-view + deploy/desktop-image/live-view/net.agentnet.LiveView.desktop
# tip 下限 ≥ 79ffc43（原生 chrome + 无 HTML 产物）
echo "=== [3lv] Live View native viewport ==="
LIVE_VIEW_DIR="${LIVE_VIEW_DIR:-$SELF_DIR/live-view}"
_LIVE_VIEW_ELF=""
if [ -n "${AGENTOS_LIVE_VIEW_BIN:-}" ] && [ -x "${AGENTOS_LIVE_VIEW_BIN}" ]; then
  _LIVE_VIEW_ELF="$AGENTOS_LIVE_VIEW_BIN"
else
  for _lv in \
    "$BUILD_DIR/target/release/agentos-live-view" \
    "/srv/agentnet-data/dev/target/full/agentos-live-view" \
    "/srv/agentnet-data/dev/caches/cargo-target/release/agentos-live-view" \
    "${CARGO_TARGET_DIR:-}/release/agentos-live-view"
  do
    if [ -n "$_lv" ] && [ -x "$_lv" ]; then _LIVE_VIEW_ELF="$_lv"; break; fi
  done
fi
if [ -z "$_LIVE_VIEW_ELF" ] || [ ! -x "$_LIVE_VIEW_ELF" ]; then
  echo "ERR: native agentos-live-view ELF missing — build on Yu:" >&2
  echo "  cargo build --release -p agentos-live-view" >&2
  echo "  export AGENTOS_LIVE_VIEW_BIN=…/release/agentos-live-view" >&2
  exit 1
fi
# Refuse HTML/shell wrappers (must be real ELF)
if ! file "$_LIVE_VIEW_ELF" 2>/dev/null | grep -q ELF; then
  echo "ERR: agentos-live-view is not ELF (got shell/HTML wrapper?) → $_LIVE_VIEW_ELF" >&2
  exit 1
fi
if [ ! -f "$LIVE_VIEW_DIR/net.agentnet.LiveView.desktop" ]; then
  echo "ERR: missing $LIVE_VIEW_DIR/net.agentnet.LiveView.desktop" >&2
  exit 1
fi
sudo install -D -m 755 "$_LIVE_VIEW_ELF" "$WORK_DIR/rootfs/usr/local/bin/agentos-live-view"
sudo install -D -m 644 "$LIVE_VIEW_DIR/net.agentnet.LiveView.desktop" \
  "$WORK_DIR/rootfs/usr/share/applications/net.agentnet.LiveView.desktop"
# hard ban: no HTML viewport in rootfs
if sudo test -e "$WORK_DIR/rootfs/usr/share/agentos-x/live-view/index.html" \
  || sudo test -e "$WORK_DIR/rootfs/usr/share/agentos-x/live-view/index.html.deprecated"; then
  echo "ERR: HTML live-view asset present in rootfs — product is native ELF only" >&2
  exit 1
fi
echo "  agentos-live-view ELF: $_LIVE_VIEW_ELF ($(stat -c%s "$_LIVE_VIEW_ELF" 2>/dev/null || echo ?)B) + desktop"

echo "=== [3ota] OTA 验签公钥 + 产品源底座（sources.env / apt BASE-ONLY）==="
OTA_PUBKEY_OTA_2026_06="slk2MgMQOLjV0655uME4sndOE3xw2QW0OPT95BS53hk="
OTA_PUBKEY_OTA_2026_07_18="qKDW0yIW2soeNa3T/c65SCDap5DDW8Jd+hiqHrPkb0g="
OTA_PUBKEYS_EXTRA="${OTA_PUBKEYS_EXTRA:-}"
sudo mkdir -p "$WORK_DIR/rootfs/etc/agentx/ota" "$WORK_DIR/rootfs/etc/agentx/office"
sudo tee "$WORK_DIR/rootfs/etc/agentx/ota/pubkeys.ed25519" >/dev/null <<OTA_EOF
# AgentOS X Desktop · OTA runtime 包 Ed25519 验签公钥
# 契约: 地基/文档/对接契约/OTA_RELEASE_SIGN.md
# key_id=ota-2026-06
# key_id=ota-2026-07-18
$OTA_PUBKEY_OTA_2026_07_18
$OTA_PUBKEY_OTA_2026_06
OTA_EOF
if [ -n "$OTA_PUBKEYS_EXTRA" ] && [ -f "$OTA_PUBKEYS_EXTRA" ]; then
  sudo tee -a "$WORK_DIR/rootfs/etc/agentx/ota/pubkeys.ed25519" >/dev/null < "$OTA_PUBKEYS_EXTRA"
fi
sudo chmod 644 "$WORK_DIR/rootfs/etc/agentx/ota/pubkeys.ed25519"
# 产品源真源（OTA / 树根 / AGPK / AgentOS-Sources / ISO / apt BASE-ONLY）
# 决策：delivery/DECISION_AgentOS_公开源托管分工_R2镜像_GitHub模块包_2026-07-18.md
PRODUCT_SOURCES_ENV="${PRODUCT_SOURCES_ENV:-$SELF_DIR/agentos-product-sources.env}"
APPLY_PRODUCT_SOURCES="${APPLY_PRODUCT_SOURCES:-$SELF_DIR/agentos-apply-product-sources.sh}"
require_file "$PRODUCT_SOURCES_ENV" "agentos-product-sources.env"
require_file "$APPLY_PRODUCT_SOURCES" "agentos-apply-product-sources.sh"
# 装盘后底座 apt 与 bake 时 MIRROR 对齐（仅 BASE-ONLY，非系统更新）
export AGENTOS_BASE_APT_MIRROR="${AGENTOS_BASE_APT_MIRROR:-$MIRROR}"
export AGENTOS_BASE_APT_SUITE="${AGENTOS_BASE_APT_SUITE:-$SUITE}"
sudo env \
  ROOTFS="$WORK_DIR/rootfs" \
  SOURCES_ENV="$PRODUCT_SOURCES_ENV" \
  AGENTOS_BASE_APT_MIRROR="$AGENTOS_BASE_APT_MIRROR" \
  AGENTOS_BASE_APT_SUITE="$AGENTOS_BASE_APT_SUITE" \
  bash "$APPLY_PRODUCT_SOURCES"
echo "  OTA pubkeys + product sources (sources.env/ota.env/root.env/apt BASE-ONLY) 已烤入"

echo "=== [3install] install-to-disk + autoinstall 守卫（P0 装盘）==="
# 真·裸盘装盘器（live 内把 rootfs 落到磁盘·UEFI grub）
if [ ! -f "$SELF_DIR/install-to-disk.sh" ]; then
  echo "ERR: missing $SELF_DIR/install-to-disk.sh" >&2
  exit 1
fi
sudo install -D -m 755 "$SELF_DIR/install-to-disk.sh" \
  "$WORK_DIR/rootfs/usr/local/lib/agentx/install-to-disk.sh"
sudo ln -sf /usr/local/lib/agentx/install-to-disk.sh \
  "$WORK_DIR/rootfs/usr/local/bin/agentos-install-to-disk"
if [ ! -f "$SELF_DIR/assert-rootfs-setuid.sh" ]; then
  echo "ERR: missing $SELF_DIR/assert-rootfs-setuid.sh (agentos-x deploy source required)" >&2
  exit 1
fi
sudo install -D -m 755 "$SELF_DIR/assert-rootfs-setuid.sh" \
  "$WORK_DIR/rootfs/usr/local/lib/agentx/assert-rootfs-setuid.sh"
if [ ! -f "$SELF_DIR/assert-desktop-systemd-enable.sh" ]; then
  echo "ERR: missing $SELF_DIR/assert-desktop-systemd-enable.sh" >&2
  exit 1
fi
# 装盘 chroot 路径（双路径，install-to-disk 会找）
sudo install -D -m 755 "$SELF_DIR/assert-desktop-systemd-enable.sh" \
  "$WORK_DIR/rootfs/usr/local/lib/agentx/assert-desktop-systemd-enable.sh"
sudo install -D -m 755 "$SELF_DIR/assert-desktop-systemd-enable.sh" \
  "$WORK_DIR/rootfs/usr/local/lib/agentos-x/assert-desktop-systemd-enable.sh"
# 无人值守：cmdline agentx.autoinstall=<disk|auto> 才执行；装好后从磁盘启动 no-op
sudo tee "$WORK_DIR/rootfs/usr/local/lib/agentx/autoinstall-guard.sh" >/dev/null <<'AIEOF'
#!/usr/bin/env bash
# Desktop 无人值守装盘守卫：cmdline agentx.autoinstall=<disk|auto> 触发
# v2.2 主路径 = 单槽 + btrfs 快照 + recovery（install-to-disk.sh）。
# A/B / RAUC 已废弃；仅 AGENTOS_ALLOW_AB_INSTALL=1 且产物齐全时才尝试 A/B（诊断/过渡）。
set -uo pipefail
CMDLINE="$(cat /proc/cmdline 2>/dev/null || true)"
DISK=""
for tok in $CMDLINE; do
  case "$tok" in agentx.autoinstall=*) DISK="${tok#agentx.autoinstall=}" ;; esac
done
[[ -z "$DISK" ]] && exit 0
echo "[autoinstall] 触发无人值守装盘 → ${DISK}"

# 事故 2026-07-28：unit After=local-fs 过早 → rsync 时 /etc/passwd 仍是 minbase
# （无 agentx/sshd）→ 装后 gdm/ssh 全滅。必须等 live 根完整。
wait_live_root_ready() {
  local i
  for i in $(seq 1 180); do
    if grep -q '^agentx:' /etc/passwd 2>/dev/null \
      && grep -q '^sshd:' /etc/passwd 2>/dev/null \
      && { [ -x /usr/sbin/gdm3 ] || [ -x /usr/sbin/gdm ]; } \
      && [ -x /usr/bin/gnome-shell ] \
      && [ -x /usr/local/lib/agentx/install-to-disk.sh ]; then
      echo "[autoinstall] live root ready (agentx+sshd+gdm+shell) t=${i}s"
      return 0
    fi
    sleep 1
  done
  echo "[autoinstall][ERR] live root 180s 内未就绪（passwd 缺 agentx/sshd 或无 gdm）" >&2
  echo "[autoinstall][ERR] passwd users=$(wc -l </etc/passwd) agentx=$(grep -c '^agentx:' /etc/passwd || true)" >&2
  return 1
}

# 探测 ISO 介质挂载路径（live-boot 标准）
ISO_MEDIUM=""
for cand in /run/live/medium /lib/live/mount/medium /live /cdrom /run/initramfs/live; do
  if [ -d "$cand" ] && {
    [ -f "$cand/live/filesystem.squashfs" ] \
      || [ -f "$cand/agentos/recovery.squashfs" ] \
      || [ -f "$cand/live/recovery.squashfs" ]
  }; then
    ISO_MEDIUM="$cand"
    break
  fi
done

fail_stay_live() {
  echo "" >&2
  echo "!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!" >&2
  echo "[autoinstall][ERR] 装盘失败 — ★ 请勿 reboot / 请勿关机 ★" >&2
  echo "[autoinstall][ERR] 目标盘可能已 wipe/半写入且无 GRUB，重启将无启动项。" >&2
  echo "[autoinstall][ERR] 保持 live：journalctl -u agentx-autoinstall -b ; dmesg | tail" >&2
  echo "[autoinstall][ERR] 修复：live 内重跑 install 或换盘显式 agentx.autoinstall=/dev/…" >&2
  echo "!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!" >&2
  exit 1
}

run_single_slot() {
  wait_live_root_ready || fail_stay_live
  echo "[autoinstall] 单槽主路径：install-to-disk.sh (v2.2 single-slot + recovery)"
  echo "[autoinstall] 目标参数：$DISK （auto=安全选盘，优先唯一 NVMe，排除 ISO 所在盘）"
  if /usr/local/lib/agentx/install-to-disk.sh "$DISK"; then
    echo "[autoinstall] 装盘成功，3s 后 poweroff（请移除 ISO 后从磁盘启动）"
    sleep 3; systemctl poweroff
  else
    fail_stay_live
  fi
}

# 可选 A/B（默认关闭；与 v2.2 / RAUC DEPRECATED 一致）
if [ "${AGENTOS_ALLOW_AB_INSTALL:-0}" = "1" ]; then
  AB_INSTALLER="/usr/local/lib/agentos-x/install-to-disk-ab.sh"
  AB_DIR="${ISO_MEDIUM}/install-ab"
  AB_ROOTFS=""
  if [ -f "${AB_DIR}/rootfs.ext4" ]; then
    AB_ROOTFS="${AB_DIR}/rootfs.ext4"
  elif [ -f "${ISO_MEDIUM}/live/filesystem.squashfs" ]; then
    AB_ROOTFS="${ISO_MEDIUM}/live/filesystem.squashfs"
  elif [ -f "${ISO_MEDIUM}/casper/filesystem.squashfs" ]; then
    AB_ROOTFS="${ISO_MEDIUM}/casper/filesystem.squashfs"
  fi
  if [ -x "$AB_INSTALLER" ] && [ -n "$AB_ROOTFS" ] \
    && [ -f "${AB_DIR}/recovery.squashfs" ] \
    && [ -f "${AB_DIR}/edition-profile.json" ] \
    && [ -d "${AB_DIR}/boot-artifacts" ]; then
    echo "[autoinstall] AGENTOS_ALLOW_AB_INSTALL=1 → A/B 模式 install-to-disk-ab.sh"
    TARGET_DISK="$DISK"
    if [ "$DISK" = "auto" ]; then
      # 禁止 A/B 旁路用「第一块盘」；交由 install-to-disk auto_pick_disk
      TARGET_DISK="auto"
    fi
    if bash "$AB_INSTALLER" \
      --disk "$TARGET_DISK" \
      --edition-profile "${AB_DIR}/edition-profile.json" \
      --rootfs-image "$AB_ROOTFS" \
      --boot-artifacts "${AB_DIR}/boot-artifacts" \
      --recovery-image "${AB_DIR}/recovery.squashfs"; then
      echo "[autoinstall] A/B 装盘成功，3s 后 poweroff"
      sleep 3; systemctl poweroff
    else
      echo "[autoinstall][ERR] A/B 装盘失败 → fallback 单槽" >&2
      run_single_slot
    fi
    exit 0
  fi
  echo "[autoinstall] ALLOW_AB 但产物不全 → 单槽主路径"
fi

run_single_slot
AIEOF
sudo chmod 755 "$WORK_DIR/rootfs/usr/local/lib/agentx/autoinstall-guard.sh"
sudo tee "$WORK_DIR/rootfs/etc/systemd/system/agentx-autoinstall.service" >/dev/null <<'AISVC'
[Unit]
Description=AgentOS X Desktop 无人值守装盘（cmdline agentx.autoinstall 触发·否则 no-op）
# 勿 After=multi-user + Before=agentx-daemon（ordering cycle 会删 job）
# live 完整性靠 guard 内 wait_live_root_ready（agentx/sshd/gdm，最长 180s）
DefaultDependencies=yes
After=local-fs.target systemd-udev-settle.service network-online.target
Wants=systemd-udev-settle.service network-online.target
ConditionKernelCommandLine=agentx.autoinstall

[Service]
Type=oneshot
ExecStart=/usr/local/lib/agentx/autoinstall-guard.sh
StandardOutput=journal+console
StandardError=journal+console
RemainAfterExit=yes

[Install]
WantedBy=multi-user.target
AISVC
# enable permanently (ConditionKernelCommandLine still gates runtime)
sudo mkdir -p "$WORK_DIR/rootfs/etc/systemd/system/multi-user.target.wants"
sudo ln -sf ../agentx-autoinstall.service \
  "$WORK_DIR/rootfs/etc/systemd/system/multi-user.target.wants/agentx-autoinstall.service"
# 人类入口：装盘向导（枚举磁盘 · 禁止 No disks found 假空）
if [ ! -f "$SELF_DIR/agentos-install-wizard" ]; then
  echo "ERR: missing $SELF_DIR/agentos-install-wizard" >&2
  exit 1
fi
sudo install -D -m 755 "$SELF_DIR/agentos-install-wizard" \
  "$WORK_DIR/rootfs/usr/local/bin/agentos-install-wizard"
sudo tee "$WORK_DIR/rootfs/usr/share/applications/agentos-install-to-disk.desktop" >/dev/null <<'DESK'
[Desktop Entry]
Type=Application
Name=Install AgentOS X to disk
Name[zh_CN]=安装 AgentOS X 到本机磁盘
Comment=Select a disk and install (single-slot + recovery). Live USB is excluded.
Comment[zh_CN]=选择磁盘并安装（单槽+恢复）。自动排除 live U 盘。
Exec=agentos-install-wizard
TryExec=agentos-install-wizard
Icon=agentos-install
Terminal=false
Categories=System;Settings;
Keywords=install;disk;setup;装盘;
StartupNotify=true
DESK
echo "  install-to-disk.sh + autoinstall unit + GUI install wizard 已烤入"

echo "=== [3install-ab] legacy A/B tools (OPTIONAL · default off) + common/data for single-slot ==="
# v2.2 主路径 = 单槽。A/B 装盘器仅 AGENTOS_BAKE_INCLUDE_LEGACY_AB=1 时烤入。
# agentos-common + data/pg snapshot 脚本对单槽 recovery 仍有用，默认仍装。
_AB_SRC="$SELF_DIR/install-to-disk-ab.sh"
_COMMON_SRC="$SELF_DIR/../lib/agentos-common.sh"
_EDITION_PROFILE_SRC="$SELF_DIR/edition-profile-desktop.json"
_SETUP_BTRFS_SRC="$SELF_DIR/../data/setup-btrfs-subvolumes.sh"
_MOUNT_DATA_SRC="$SELF_DIR/../data/mount-data-subvolumes.sh"
_PG_SAFE_SNAP_SRC="$SELF_DIR/../data/pg-safe-snapshot.sh"
_PG_RESTORE_SNAP_SRC="$SELF_DIR/../data/pg-restore-snapshot.sh"

require_file "$_COMMON_SRC" "agentos-common.sh"
require_file "$_EDITION_PROFILE_SRC" "edition-profile-desktop.json"

if [ "${AGENTOS_BAKE_INCLUDE_LEGACY_AB:-0}" = "1" ] && [ -f "$_AB_SRC" ]; then
  sudo install -D -m 755 "$_AB_SRC" \
    "$WORK_DIR/rootfs/usr/local/lib/agentos-x/install-to-disk-ab.sh"
  sudo ln -sf /usr/local/lib/agentos-x/install-to-disk-ab.sh \
    "$WORK_DIR/rootfs/usr/local/bin/agentos-install-to-disk-ab"
  echo "  WARN: LEGACY A/B installer baked in (AGENTOS_BAKE_INCLUDE_LEGACY_AB=1)"
else
  echo "  skip legacy install-to-disk-ab (default; set AGENTOS_BAKE_INCLUDE_LEGACY_AB=1 to include)"
fi

# agentos-common.sh → 两个位置（recovery / optional legacy relative source）
sudo install -D -m 644 "$_COMMON_SRC" \
  "$WORK_DIR/rootfs/usr/local/lib/agentos-x/agentos-common.sh"
sudo install -D -m 644 "$_COMMON_SRC" \
  "$WORK_DIR/rootfs/usr/local/lib/agentos-common.sh"

# edition-profile-desktop.json → /etc/agentos-x/edition-profile.json
sudo install -D -m 644 "$_EDITION_PROFILE_SRC" \
  "$WORK_DIR/rootfs/etc/agentos-x/edition-profile.json"

# data 脚本 → /usr/local/lib/agentos-x/
for _ds in "$_SETUP_BTRFS_SRC" "$_MOUNT_DATA_SRC" "$_PG_SAFE_SNAP_SRC" "$_PG_RESTORE_SNAP_SRC"; do
  if [ -f "$_ds" ]; then
    sudo install -D -m 755 "$_ds" \
      "$WORK_DIR/rootfs/usr/local/lib/agentos-x/$(basename "$_ds")"
  else
    echo "  WARN: missing data script $(basename "$_ds")" >&2
  fi
done

# btrfs-progs：单槽 install-to-disk + data subvolumes 需要
sudo chroot "$WORK_DIR/rootfs" apt-get install -y --no-install-recommends btrfs-progs 2>/dev/null || \
  echo "  WARN: btrfs-progs install failed (single-slot snapshots may fail)" >&2

echo "  [3lib] agentos-common + edition-profile + data scripts 已烤入（legacy A/B installer: ${AGENTOS_BAKE_INCLUDE_LEGACY_AB:-0})"

echo "=== [3ctrl] OTA 控制面：agentos-updated + agentos-boot-commit + systemd units ==="
# agentos-updated（D-Bus OTA 控制面守护进程）
AGENTOS_UPDATED_BINARY="${AGENTOS_UPDATED_BINARY:-$BUILD_DIR/target/release/agentos-updated}"
AGENTOS_BOOT_COMMIT_BINARY="${AGENTOS_BOOT_COMMIT_BINARY:-$BUILD_DIR/target/release/agentos-boot-commit}"

if [ -x "$AGENTOS_UPDATED_BINARY" ]; then
  sudo install -D -m 755 "$AGENTOS_UPDATED_BINARY" \
    "$WORK_DIR/rootfs/usr/local/bin/agentos-updated"
  echo "  agentos-updated binary: $AGENTOS_UPDATED_BINARY"
else
  echo "ERR: AGENTOS_UPDATED_BINARY not found or not executable: ${AGENTOS_UPDATED_BINARY}" >&2
  echo "  build on Yu: cargo build --release -p agentos-updated" >&2
  exit 1
fi

if [ -x "$AGENTOS_BOOT_COMMIT_BINARY" ]; then
  sudo install -D -m 755 "$AGENTOS_BOOT_COMMIT_BINARY" \
    "$WORK_DIR/rootfs/usr/local/bin/agentos-boot-commit"
  echo "  agentos-boot-commit binary: $AGENTOS_BOOT_COMMIT_BINARY"
else
  echo "ERR: AGENTOS_BOOT_COMMIT_BINARY not found or not executable: ${AGENTOS_BOOT_COMMIT_BINARY}" >&2
  echo "  build on Yu: cargo build --release -p agentos-boot-commit" >&2
  exit 1
fi

# agentos-updated systemd unit (CDN env + write paths for runtime tar apply)
_UPDATED_SVC_SRC="$SELF_DIR/../../apps/agentos-updated/agentos-updated.service"
if [ -f "$_UPDATED_SVC_SRC" ]; then
  sudo install -D -m 644 "$_UPDATED_SVC_SRC" \
    "$WORK_DIR/rootfs/etc/systemd/system/agentos-updated.service"
else
  echo "ERR: missing agentos-updated.service at $_UPDATED_SVC_SRC" >&2
  exit 1
fi
# Runtime tar apply helper (panel 立即更新 → agentos-updated Download)
_OTA_APPLY_SRC="$SELF_DIR/../ota/ota-runtime-apply.sh"
if [ -f "$_OTA_APPLY_SRC" ]; then
  sudo install -D -m 755 "$_OTA_APPLY_SRC" \
    "$WORK_DIR/rootfs/usr/local/lib/agentos-x/ota-runtime-apply"
  echo "  ota-runtime-apply helper installed"
else
  echo "ERR: missing ota-runtime-apply.sh at $_OTA_APPLY_SRC" >&2
  exit 1
fi
# Strip legacy RAUC Wants= if unit file still carries it (v2.2 single-slot)
if [ -f "$WORK_DIR/rootfs/etc/systemd/system/agentos-updated.service" ]; then
  sudo sed -i \
    -e '/^Wants=rauc\.service/d' \
    -e '/^After=rauc\.service/d' \
    "$WORK_DIR/rootfs/etc/systemd/system/agentos-updated.service" 2>/dev/null || true
fi

# agentos-boot-commit systemd unit
_BOOT_COMMIT_SVC_SRC="$SELF_DIR/../../apps/agentos-boot-commit/agentos-boot-commit.service"
if [ -f "$_BOOT_COMMIT_SVC_SRC" ]; then
  sudo install -D -m 644 "$_BOOT_COMMIT_SVC_SRC" \
    "$WORK_DIR/rootfs/etc/systemd/system/agentos-boot-commit.service"
else
  sudo tee "$WORK_DIR/rootfs/etc/systemd/system/agentos-boot-commit.service" >/dev/null <<'EOF'
[Unit]
Description=AgentOS X Boot Commit (first-boot health gate)
Type=oneshot
TimeoutStartSec=300
RemainAfterExit=yes
Before=systemd-user-sessions.service
After=agentos-updated.service

[Service]
ExecStart=/usr/local/bin/agentos-boot-commit
StandardOutput=journal+console
StandardError=journal+console

[Install]
WantedBy=multi-user.target
EOF
fi

# D-Bus service activation file（D-Bus 自动激活 agentos-updated）
sudo mkdir -p "$WORK_DIR/rootfs/usr/share/dbus-1/system-services"
sudo tee "$WORK_DIR/rootfs/usr/share/dbus-1/system-services/cloud.aiagentnet.UpdateManager.service" >/dev/null <<'EOF'
[D-BUS Service]
Name=cloud.aiagentnet.UpdateManager
Exec=/usr/local/bin/agentos-updated
User=root
SystemdService=agentos-updated.service
EOF

# D-Bus 策略文件：允许 root own 服务名 + agentx 桌面用户调用 agentos-updated 的方法
# 缺失此文件会导致：
#   1. agentos-updated 服务无法启动（不能 own 服务名）
#   2. GNOME 控制中心 OTA 面板按钮全部失效（D-Bus 默认拒绝非 root 用户调用 root 服务）
sudo mkdir -p "$WORK_DIR/rootfs/usr/share/dbus-1/system.d"
sudo tee "$WORK_DIR/rootfs/usr/share/dbus-1/system.d/cloud.aiagentnet.UpdateManager.conf" >/dev/null <<'EOF'
<!DOCTYPE busconfig PUBLIC
 "-//freedesktop//DTD D-BUS Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <policy user="root">
    <allow own="cloud.aiagentnet.UpdateManager"/>
  </policy>
  <policy user="agentx">
    <allow send_destination="cloud.aiagentnet.UpdateManager"/>
    <allow send_destination="cloud.aiagentnet.UpdateManager"
           send_interface="cloud.aiagentnet.UpdateManager"/>
    <allow send_destination="cloud.aiagentnet.UpdateManager"
           send_interface="org.freedesktop.DBus.Properties"/>
    <allow send_destination="cloud.aiagentnet.UpdateManager"
           send_interface="org.freedesktop.DBus.Introspectable"/>
  </policy>
  <policy context="default">
    <allow send_destination="cloud.aiagentnet.UpdateManager"
           send_interface="org.freedesktop.DBus.Introspectable"/>
  </policy>
</busconfig>
EOF

# enable 服务
sudo mkdir -p "$WORK_DIR/rootfs/etc/systemd/system/multi-user.target.wants"
sudo ln -sf ../agentos-updated.service \
  "$WORK_DIR/rootfs/etc/systemd/system/multi-user.target.wants/agentos-updated.service"
sudo ln -sf ../agentos-boot-commit.service \
  "$WORK_DIR/rootfs/etc/systemd/system/multi-user.target.wants/agentos-boot-commit.service"

echo "  [3ctrl] agentos-updated + agentos-boot-commit + D-Bus service + systemd units 已烤入"

echo "=== [3sue] system-update-entry → rootfs（v2.2 人入口 · fail-closed）==="
# tip 真源：deploy/ota/system-update-entry/（替代已退役 settings-panel-system-ota）
_SUE_DIR="$SELF_DIR/../ota/system-update-entry"
if [ ! -d "$_SUE_DIR" ]; then
  echo "ERR: system-update-entry dir missing: $_SUE_DIR" >&2
  exit 1
fi
require_file "$_SUE_DIR/agentos-system-update" "agentos-system-update launcher"
require_file "$_SUE_DIR/agentos-system-update.desktop" "agentos-system-update.desktop"
require_file "$_SUE_DIR/gnome-agentos-panel.desktop" "gnome-agentos-panel.desktop"
sudo install -D -m 755 "$_SUE_DIR/agentos-system-update" \
  "$WORK_DIR/rootfs/usr/local/bin/agentos-system-update"
# N3: only /usr/share/applications (no dual /usr/local twin)
sudo install -D -m 644 "$_SUE_DIR/agentos-system-update.desktop" \
  "$WORK_DIR/rootfs/usr/share/applications/agentos-system-update.desktop"
# CC 侧栏 panel desktop（NoDisplay；由 settings-shell Categories 控制可见性）
sudo mkdir -p "$WORK_DIR/rootfs/opt/agentos-control-center/share/applications"
sudo install -D -m 644 "$_SUE_DIR/gnome-agentos-panel.desktop" \
  "$WORK_DIR/rootfs/opt/agentos-control-center/share/applications/gnome-agentos-panel.desktop"
# 源码副本（settings-shell / tip-vertical 回退路径）
sudo mkdir -p "$WORK_DIR/rootfs/usr/share/agentos-x/system-update-entry"
sudo install -D -m 755 "$_SUE_DIR/agentos-system-update" \
  "$WORK_DIR/rootfs/usr/share/agentos-x/system-update-entry/agentos-system-update"
sudo install -D -m 644 "$_SUE_DIR/agentos-system-update.desktop" \
  "$WORK_DIR/rootfs/usr/share/agentos-x/system-update-entry/agentos-system-update.desktop"
sudo install -D -m 644 "$_SUE_DIR/gnome-agentos-panel.desktop" \
  "$WORK_DIR/rootfs/usr/share/agentos-x/system-update-entry/gnome-agentos-panel.desktop"
if ! sudo test -x "$WORK_DIR/rootfs/usr/local/bin/agentos-system-update"; then
  echo "ERR: agentos-system-update not installed into rootfs" >&2
  exit 1
fi
echo "  [3sue] agentos-system-update + desktop + gnome-agentos-panel 已烤入 rootfs"

echo "=== [3rauc] SKIP by default (RAUC/A-B DEPRECATED v2.2) ==="
if [ "${AGENTOS_BAKE_INCLUDE_LEGACY_AB:-0}" = "1" ]; then
  echo "  WARN: AGENTOS_BAKE_INCLUDE_LEGACY_AB=1 → optional RAUC package/scripts (not product path)"
  sudo chroot "$WORK_DIR/rootfs" apt-get install -y --no-install-recommends rauc 2>/dev/null || \
    echo "  WARN: rauc package install failed" >&2
  _RAUC_KEY_SETUP="$SELF_DIR/../rauc/rauc-key-setup.sh"
  _RAUC_KEY_DIR="$WORK_DIR/rauc-keys"
  _RAUC_CA_PEM="$_RAUC_KEY_DIR/rauc-ca.pem"
  if [ ! -f "$_RAUC_CA_PEM" ] && [ -f "$_RAUC_KEY_SETUP" ]; then
    bash "$_RAUC_KEY_SETUP" \
      --key-dir "$_RAUC_KEY_DIR" \
      --common-name "agentos-x-desktop-test" \
      --validity-days 365 \
      --offline-root false 2>/dev/null || true
  fi
  if [ -f "$_RAUC_CA_PEM" ]; then
    sudo install -D -m 644 "$_RAUC_CA_PEM" \
      "$WORK_DIR/rootfs/etc/rauc/keyring/rauc-ca.pem" 2>/dev/null || true
  fi
  for _rs in \
    "$SELF_DIR/../rauc/generate-system-conf.sh" \
    "$SELF_DIR/../rauc/setup-grub-ab.sh" \
    "$SELF_DIR/../rauc/grub-slot.cfg.tmpl"
  do
    [ -f "$_rs" ] || continue
    sudo install -D -m 755 "$_rs" \
      "$WORK_DIR/rootfs/usr/local/lib/agentos-x/$(basename "$_rs")"
  done
  echo "  [3rauc] legacy RAUC tools baked (non-default)"
else
  echo "  skip RAUC apt/scripts (product OTA = agentos-updated + agentx upgrade)"
fi

echo "=== [3data] data subvolume mount service + migration scripts ==="
# agentos-data-mount.service：单槽装盘后 fstab 已挂 data 子卷；本 unit 仅作补挂/幂等。
# 禁止无 --data-device 就失败拖垮 multi-user（装后 gdm/ssh 级联 FAILED 事故）。
sudo tee "$WORK_DIR/rootfs/etc/systemd/system/agentos-data-mount.service" >/dev/null <<'EOF'
[Unit]
Description=AgentOS X Data Subvolume Mount (Btrfs · fstab-first · auto LABEL=agentos-data)
DefaultDependencies=yes
After=local-fs.target
# 不 Before=gdm：补挂失败不得挡登录（fstab nofail 已是主路径）
Before=agentx-daemon.service agentos-updated.service
ConditionPathExists=/usr/local/lib/agentos-x/mount-data-subvolumes.sh

[Service]
Type=oneshot
# 无参：脚本内 blkid LABEL=agentos-data 或 fstab 已挂则 exit 0；source/common 缺失亦 soft 0
ExecStart=/usr/local/lib/agentos-x/mount-data-subvolumes.sh
RemainAfterExit=yes
# 任何非零也记 journal 但不标 FAILED 刷屏（产品主挂靠 fstab）
SuccessExitStatus=0 1 2
TimeoutStartSec=30
StandardOutput=journal
StandardError=journal

[Install]
WantedBy=multi-user.target
EOF
sudo ln -sf ../agentos-data-mount.service \
  "$WORK_DIR/rootfs/etc/systemd/system/multi-user.target.wants/agentos-data-mount.service"

echo "  [3data] agentos-data-mount.service 已烤入（auto-detect / fstab no-op）"

echo "=== [3im] IM Desktop（硬需求 · 无 stub · 同源 provenance）==="
if [ ! -x "$IM_DESKTOP_APP_BINARY" ] && [ -x "$DESKTOP_PREINSTALL_DIR/usr/bin/agentnet-im-app" ]; then
  IM_DESKTOP_APP_BINARY="$DESKTOP_PREINSTALL_DIR/usr/bin/agentnet-im-app"
fi
_IM_ASSERT="${SELF_DIR}/../gates/assert-im-desktop-binary.sh"
if [ ! -f "$_IM_ASSERT" ]; then
  echo "ERR: missing $_IM_ASSERT" >&2
  exit 1
fi
if [ ! -x "$IM_DESKTOP_APP_BINARY" ]; then
  echo "ERR: agentnet-im-app missing — build monorepo tip on Yu data disk:" >&2
  echo "  source /etc/profile.d/agentnet-dev.sh" >&2
  echo "  cd /srv/agentnet-data/src/project/产品线/IM产品/代码/clients/linux-desktop" >&2
  echo "  cargo build --release -p im-desktop-app" >&2
  echo "  export IM_DESKTOP_APP_BINARY=\$PWD/target/release/agentnet-im-app" >&2
  exit 1
fi
# fail-closed: ELF + ban known-stale md5 36a8a37c… + has_bearer (operator_session Bearer)
if ! bash "$_IM_ASSERT" --print-meta "$IM_DESKTOP_APP_BINARY" | tee /tmp/agentos-im-assert-meta.$$; then
  echo "ERR: [3im] IM provenance FAIL — refuse bake (stale preinstall or pre-operator-bearer binary)" >&2
  rm -f /tmp/agentos-im-assert-meta.$$
  exit 1
fi
# shellcheck disable=SC1090
IM_APP_SHA256=$(grep -E '^IM_APP_SHA256=' /tmp/agentos-im-assert-meta.$$ | head -1 | cut -d= -f2- || true)
IM_APP_MD5=$(grep -E '^IM_APP_MD5=' /tmp/agentos-im-assert-meta.$$ | head -1 | cut -d= -f2- || true)
IM_APP_MONOREPO_SHA=$(grep -E '^IM_APP_MONOREPO_SHA=' /tmp/agentos-im-assert-meta.$$ | head -1 | cut -d= -f2- || true)
rm -f /tmp/agentos-im-assert-meta.$$
export IM_DESKTOP_APP_BINARY IM_APP_SHA256 IM_APP_MD5 IM_APP_MONOREPO_SHA
if [ -x "$DESKTOP_PREINSTALL_DIR/install-im-desktop.sh" ]; then
  sudo bash "$DESKTOP_PREINSTALL_DIR/install-im-desktop.sh" "$WORK_DIR/rootfs" "$IM_DESKTOP_APP_BINARY"
  # Ensure launcher wrapper is latest (raise on re-click)
  if [ -f "$DESKTOP_PREINSTALL_DIR/usr/bin/agentnet-im" ]; then
    sudo install -D -m 755 "$DESKTOP_PREINSTALL_DIR/usr/bin/agentnet-im" \
      "$WORK_DIR/rootfs/usr/bin/agentnet-im"
  fi
else
  echo "ERR: install-im-desktop.sh missing under desktop-preinstall" >&2
  exit 1
fi
# Re-assert on installed rootfs binary (no swap after gate)
if ! bash "$_IM_ASSERT" "$WORK_DIR/rootfs/usr/bin/agentnet-im-app"; then
  echo "ERR: [3im] rootfs agentnet-im-app failed provenance after install" >&2
  exit 1
fi
# wmctrl for raise-on-dock-click (IM + others)
sudo chroot "$WORK_DIR/rootfs" apt-get install -y --no-install-recommends wmctrl xdotool 2>/dev/null || true

echo "=== [3browser] agentos-browser launcher（硬需求 · WebKit+nouveau 环境）==="
# E-20260801-1 / E-20260802: webkit env must ship; stock org.gnome.Epiphany.desktop
# launches bare /usr/bin/epiphany (no env) → white screen on reopen. Wrap binary + desktop.
if [ ! -f "$SELF_DIR/epiphany-webkit-env.sh" ]; then
  echo "ERR: missing $SELF_DIR/epiphany-webkit-env.sh (browser white-screen mitigation)" >&2
  exit 1
fi
sudo install -D -m 644 "$SELF_DIR/epiphany-webkit-env.sh" \
  "$WORK_DIR/rootfs/usr/local/lib/agentos-x/epiphany-webkit-env.sh"
sudo install -D -m 755 "$SELF_DIR/agentos-browser-launch.sh" \
  "$WORK_DIR/rootfs/usr/local/lib/agentos-x/agentos-browser-launch.sh"
sudo ln -sfn /usr/local/lib/agentos-x/agentos-browser-launch.sh \
  "$WORK_DIR/rootfs/usr/local/bin/agentos-browser"
sudo ln -sfn /usr/local/lib/agentos-x/agentos-browser-launch.sh \
  "$WORK_DIR/rootfs/usr/bin/agentos-browser"
if ! grep -q 'epiphany-webkit-env' "$WORK_DIR/rootfs/usr/local/lib/agentos-x/agentos-browser-launch.sh"; then
  echo "ERR: agentos-browser-launch.sh must source epiphany-webkit-env" >&2
  exit 1
fi
# Divert real epiphany → epiphany.real; install env-loading wrapper as /usr/bin/epiphany
# so GIO/org.gnome.Epiphany.desktop / 模型配置 OAuth 打开路径也带 WebKit 缓解 env。
_EPIPHANY_BIN="$WORK_DIR/rootfs/usr/bin/epiphany"
if sudo test -x "$_EPIPHANY_BIN" && ! sudo test -e "$WORK_DIR/rootfs/usr/bin/epiphany.real"; then
  # only divert if current epiphany is the real ELF (not already our wrapper)
  if sudo head -c 4 "$_EPIPHANY_BIN" 2>/dev/null | grep -q $'\x7fELF'; then
    sudo mv "$_EPIPHANY_BIN" "$WORK_DIR/rootfs/usr/bin/epiphany.real"
  fi
fi
# Always install wrapper as /usr/bin/epiphany when we have (or just created) epiphany.real
if sudo test -x "$WORK_DIR/rootfs/usr/bin/epiphany.real"; then
  sudo tee "$_EPIPHANY_BIN" >/dev/null <<'EPWRAP'
#!/usr/bin/env bash
# AgentOS X · epiphany wrapper — force WebKit env on every launch path (E-20260802)
set -euo pipefail
if [ -f /usr/local/lib/agentos-x/epiphany-webkit-env.sh ]; then
  # shellcheck disable=SC1091
  . /usr/local/lib/agentos-x/epiphany-webkit-env.sh
fi
export WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS="${WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS:-1}"
export WEBKIT_DISABLE_COMPOSITING_MODE="${WEBKIT_DISABLE_COMPOSITING_MODE:-1}"
export WEBKIT_DISABLE_DMABUF_RENDERER="${WEBKIT_DISABLE_DMABUF_RENDERER:-1}"
export GDK_BACKEND="${GDK_BACKEND:-x11}"
export GTK_A11Y="${GTK_A11Y:-none}"
# nouveau / unknown GPU: software path (CPU heavy but paints; avoid white screen)
if [ "${AGENTOS_WEBKIT_ALLOW_GPU:-0}" != "1" ]; then
  if [ -r /proc/modules ] && grep -q '^nouveau ' /proc/modules 2>/dev/null; then
    export LIBGL_ALWAYS_SOFTWARE=1
    export GALLIUM_DRIVER=llvmpipe
    export GSK_RENDERER=cairo
  fi
fi
if [ -x /usr/bin/epiphany.real ]; then
  exec /usr/bin/epiphany.real "$@"
fi
# fallbacks if divert not present
for b in /usr/bin/epiphany-browser /usr/bin/epiphany; do
  if [ -x "$b" ] && [ "$b" != "/usr/bin/epiphany" ]; then
    exec "$b" "$@"
  fi
done
echo "ERR: epiphany.real missing" >&2
exit 127
EPWRAP
  sudo chmod 755 "$_EPIPHANY_BIN"
fi
# Stock GNOME desktop must not bypass product launcher
for _desk in \
  "$WORK_DIR/rootfs/usr/share/applications/org.gnome.Epiphany.desktop" \
  "$WORK_DIR/rootfs/usr/local/share/applications/org.gnome.Epiphany.desktop"
do
  if sudo test -f "$_desk"; then
    sudo sed -i \
      -e 's|^Exec=epiphany |Exec=/usr/bin/epiphany |g' \
      -e 's|^Exec=epiphany$|Exec=/usr/bin/epiphany|g' \
      "$_desk" 2>/dev/null || true
  fi
done
# Gate: wrapper or agentos-browser must reference webkit env
if ! sudo grep -q 'WEBKIT_DISABLE_COMPOSITING_MODE\|epiphany-webkit-env' "$_EPIPHANY_BIN" 2>/dev/null \
  && ! sudo grep -q 'epiphany-webkit-env' "$WORK_DIR/rootfs/usr/local/lib/agentos-x/agentos-browser-launch.sh"; then
  echo "ERR: browser env mitigation missing after [3browser]" >&2
  exit 1
fi

echo "=== [3b] AgentX 墓碑入口 REMOVED（2026-08-06）==="
# agentos-agentx 为「禁止 HTML 壳」zenity 报错桩，产品面由 IM Talk/模型配置/设置承接。
# 不再安装 launcher 脚本与 net.agentnet.AgentX.desktop；若旧层残留则清除。
sudo rm -f "$WORK_DIR/rootfs/usr/local/bin/agentos-agentx" \
  "$WORK_DIR/rootfs/usr/bin/agentos-agentx" \
  "$WORK_DIR/rootfs/usr/share/applications/net.agentnet.AgentX.desktop" 2>/dev/null || true
# 禁止烤入 COSMIC applet 为产品路径
if [ -e "$WORK_DIR/rootfs/usr/bin/cosmic-applet-agentx" ]; then
  sudo rm -f "$WORK_DIR/rootfs/usr/bin/cosmic-applet-agentx" || true
fi

echo "=== [3b2] web console REMOVED — no HTML pages in desktop (禁止 web 套壳) ==="
# DECISION 2026-07-23: 桌面禁止 web 页面套壳。不装 index.html / firstboot.html / talk.html。
# agentx-api.service 仍须 enable：原生 UI（模型配置 LLM / 本地 IPC）依赖 127.0.0.1:18086。
# 事故 2026-07-28：为「去 web 控制台」误 disable api → Dock「模型配置」永久「连不上 agentx-api」。
# OTA 设置 = 原生 GTK4 cc-agentos-panel（D-Bus），不走 web HTML。
sudo rm -rf "$WORK_DIR/rootfs/usr/share/agentos-x/web" 2>/dev/null || true
sudo mkdir -p "$WORK_DIR/rootfs/usr/share/agentos-x"  # keep dir for icons-final etc.
echo "  web HTML removed; agentx-api.service stays enabled for native LLM/IPC"

echo "=== [3b3] FINAL dock icons + Chinese launchers (early desktop entries; icons re-pinned after UI) ==="
# Stage icon sources: icons-final (if present) OR AgentOS-Sources icon-kit / monorepo legacy path
_ICON_STAGE="$WORK_DIR/rootfs/usr/share/agentos-x/icons-final"
sudo mkdir -p "$_ICON_STAGE"
_icon_staged=0
for _ic_src in \
  "$SELF_DIR/icons-final" \
  "${AGENTOS_SOURCES:-}/components/ui/icon-kit/icons" \
  "/Users/kentlee/project/AgentOS X/agentos-x/AgentOS-Sources/components/ui/icon-kit/icons" \
  "/Users/kentlee/project/AgentOS X/AgentOS-Sources/components/ui/icon-kit/icons" \
  "/srv/agentnet-data/src/agentos-x/AgentOS-Sources/components/ui/icon-kit/icons" \
  "/Users/kentlee/project/产品线/AGENT X/代码/deploy/desktop-image/icons-final"
do
  if [ -n "$_ic_src" ] && [ -d "$_ic_src" ] && ls "$_ic_src"/agentos-files*.png >/dev/null 2>&1; then
    sudo cp -a "$_ic_src"/. "$_ICON_STAGE/"
    _icon_staged=1
    echo "  staged dock icons from $_ic_src"
    break
  fi
done
if [ "$_icon_staged" != "1" ]; then
  echo "  [WARN] no early icon stage (will require icon-kit after UI install)" >&2
fi
if [ -x "$SELF_DIR/install-final-dock.sh" ] || [ -f "$SELF_DIR/install-final-dock.sh" ]; then
  sudo cp "$SELF_DIR/install-final-dock.sh" "$WORK_DIR/rootfs/tmp/install-final-dock.sh"
  sudo chmod +x "$WORK_DIR/rootfs/tmp/install-final-dock.sh"
  sudo mount --bind /proc "$WORK_DIR/rootfs/proc" 2>/dev/null || true
  # Early pass: desktop entries; icon hard-fail deferred to post-UI re-pin
  sudo chroot "$WORK_DIR/rootfs" /bin/bash /tmp/install-final-dock.sh /usr/share/agentos-x/icons-final \
    || echo "  [WARN] early install-final-dock soft (icons re-pin after UI)" >&2
  sudo umount -lf "$WORK_DIR/rootfs/proc" 2>/dev/null || true
  sudo rm -f "$WORK_DIR/rootfs/tmp/install-final-dock.sh"
  echo "  install-final-dock early applied"
else
  echo "  [ERR] install-final-dock.sh missing" >&2
  exit 1
fi


echo "=== [3cc] AgentOS control-center fork + independent OTA surface (1.2.0) ==="
# Dual-track: when baking ISO (ISO_VER=kent-only), assemble the locked tip directly.
# Never overlay an OTA tar into the ISO. OTA_VER may differ; not every OTA requires a new ISO.
# Prefer CONTROL_CENTER_PAYLOAD tar / vendor L1 payload; host ws path is fallback only.
AGENTOS_CC_PREFIX="${AGENTOS_CC_PREFIX:-/opt/agentos-control-center}"
AGENTOS_CC_BIN="${AGENTOS_CC_BIN-}"
# CONTROL_CENTER_PAYLOAD may be:
#   - L1 tar.gz (preferred full fork tree)
#   - bare ELF binary (agentos-control-center) — do NOT tar -xzf (bake crash 2026-07-27)
#   - directory prefix containing bin/agentos-control-center
if [ -n "${CONTROL_CENTER_PAYLOAD:-}" ]; then
  if [ -d "$CONTROL_CENTER_PAYLOAD" ]; then
    if [ -x "$CONTROL_CENTER_PAYLOAD/bin/agentos-control-center" ]; then
      AGENTOS_CC_PREFIX="$CONTROL_CENTER_PAYLOAD"
      AGENTOS_CC_BIN="$CONTROL_CENTER_PAYLOAD/bin/agentos-control-center"
      echo "  CONTROL_CENTER_PAYLOAD=dir prefix $AGENTOS_CC_PREFIX"
    elif [ -x "$CONTROL_CENTER_PAYLOAD/opt/agentos-control-center/bin/agentos-control-center" ]; then
      AGENTOS_CC_PREFIX="$CONTROL_CENTER_PAYLOAD/opt/agentos-control-center"
      AGENTOS_CC_BIN="$AGENTOS_CC_PREFIX/bin/agentos-control-center"
      echo "  CONTROL_CENTER_PAYLOAD=dir staged $AGENTOS_CC_PREFIX"
    else
      echo "ERR: CONTROL_CENTER_PAYLOAD dir has no bin/agentos-control-center: $CONTROL_CENTER_PAYLOAD" >&2
      exit 1
    fi
  elif [ -f "$CONTROL_CENTER_PAYLOAD" ]; then
    _cc_ft=$(file -b "$CONTROL_CENTER_PAYLOAD" 2>/dev/null || true)
    if printf '%s' "$_cc_ft" | grep -qiE 'ELF|executable'; then
      AGENTOS_CC_BIN="$CONTROL_CENTER_PAYLOAD"
      echo "  CONTROL_CENTER_PAYLOAD=ELF binary → AGENTOS_CC_BIN=$AGENTOS_CC_BIN (stock panels via package-set)"
    elif tar -tzf "$CONTROL_CENTER_PAYLOAD" >/dev/null 2>&1; then
      _cc_stage=$(mktemp -d)
      tar -xzf "$CONTROL_CENTER_PAYLOAD" -C "$_cc_stage"
      if [ -x "$_cc_stage/control-center/opt/agentos-control-center/bin/agentos-control-center" ]; then
        AGENTOS_CC_PREFIX="$_cc_stage/control-center/opt/agentos-control-center"
        AGENTOS_CC_BIN="$AGENTOS_CC_PREFIX/bin/agentos-control-center"
      elif [ -x "$_cc_stage/opt/agentos-control-center/bin/agentos-control-center" ]; then
        AGENTOS_CC_PREFIX="$_cc_stage/opt/agentos-control-center"
        AGENTOS_CC_BIN="$AGENTOS_CC_PREFIX/bin/agentos-control-center"
      else
        echo "ERR: CONTROL_CENTER_PAYLOAD tar has no agentos-control-center binary" >&2
        exit 1
      fi
      echo "  CONTROL_CENTER_PAYLOAD tar unpacked → $AGENTOS_CC_BIN"
    else
      echo "ERR: CONTROL_CENTER_PAYLOAD is neither ELF nor gzip tar: $CONTROL_CENTER_PAYLOAD ($_cc_ft)" >&2
      exit 1
    fi
  else
    echo "ERR: CONTROL_CENTER_PAYLOAD not found: $CONTROL_CENTER_PAYLOAD" >&2
    exit 1
  fi
fi
if [ -z "${AGENTOS_CC_BIN}" ]; then
  for cand in \
    "/srv/agentnet-data/dev/target/full/agentos-control-center" \
    "/srv/agentnet-data/ws/agentos-cc-build/stage-l1/opt/agentos-control-center/bin/agentos-control-center" \
    "/srv/agentnet-data/ws/agentos-cc-build/control-center/opt/agentos-control-center/bin/agentos-control-center" \
    "${AGENTOS_CC_PREFIX}/bin/agentos-control-center" \
    "${HOME}/ws/agentos-settings-src/agentos-control-center-46.0.1/build/shell/agentos-control-center" \
    "$SELF_DIR/../../vendor/agentos-control-center/dist/opt/agentos-control-center/bin/agentos-control-center"
  do
    if [ -x "$cand" ]; then
      AGENTOS_CC_BIN="$cand"
      if [ -d "$(dirname "$cand")/../share" ] || [ -d "$(dirname "$cand")/../lib" ]; then
        AGENTOS_CC_PREFIX="$(cd "$(dirname "$cand")/.." && pwd)"
      fi
      break
    fi
  done
fi
if [ ! -x "${AGENTOS_CC_BIN:-}" ]; then
  echo "ERR: agentos-control-center binary missing — set CONTROL_CENTER_PAYLOAD= or build L1 payload:" >&2
  echo "  vendor/agentos-control-center/scripts/build-l1-payload.sh  (Yu)" >&2
  exit 1
fi
# 先保全 stock gnome-control-center ELF（apt 装入 /usr/bin）再写 wrapper
# 事故：fork stage-l1 只有 shell 无 panels → 分辨率/电源等灰掉；必须能回退 stock
sudo mkdir -p "$WORK_DIR/rootfs/usr/libexec/agentos"
if sudo test -x "$WORK_DIR/rootfs/usr/bin/gnome-control-center" \
  && ! sudo grep -q 'agentos-control-center' "$WORK_DIR/rootfs/usr/bin/gnome-control-center" 2>/dev/null; then
  # 真实 ELF（非我们的 shell wrapper）
  if sudo file -b "$WORK_DIR/rootfs/usr/bin/gnome-control-center" 2>/dev/null | grep -qi 'ELF'; then
    sudo cp -a "$WORK_DIR/rootfs/usr/bin/gnome-control-center" \
      "$WORK_DIR/rootfs/usr/libexec/agentos/gnome-control-center-stock"
    echo "  preserved stock gnome-control-center → /usr/libexec/agentos/gnome-control-center-stock"
  fi
fi

if [ -d "$AGENTOS_CC_PREFIX/share" ] || [ -d "$AGENTOS_CC_PREFIX" ]; then
  sudo mkdir -p "$WORK_DIR/rootfs/opt/agentos-control-center"
  if [ -d "$AGENTOS_CC_PREFIX/share" ] || [ -d "$AGENTOS_CC_PREFIX/bin" ] || [ -d "$AGENTOS_CC_PREFIX/lib" ]; then
    sudo rsync -a \
      --exclude 'share/locale' \
      "$AGENTOS_CC_PREFIX/" "$WORK_DIR/rootfs/opt/agentos-control-center/" || true
  fi
fi
sudo install -D -m 755 "$AGENTOS_CC_BIN" \
  "$WORK_DIR/rootfs/opt/agentos-control-center/bin/agentos-control-center"

# CC fork panels / stock ELF = diagnostics only (product Settings = native agentos-settings)
_CC_PANELS_OK=0
if sudo find "$WORK_DIR/rootfs/opt/agentos-control-center" \
  \( -path '*/gnome-control-center*/panels/*' -o -path '*/panels/*display*' \) \
  \( -name '*.so' -o -name 'libdisplay*' -o -name '*display*.so' \) 2>/dev/null | grep -q .; then
  _CC_PANELS_OK=1
  echo "  [OK] agentos-control-center fork has panel plugins (diagnostic only)"
else
  echo "  [WARN] CC fork panels absent — OK: product path is native agentos-settings" >&2
fi
if ! sudo test -x "$WORK_DIR/rootfs/usr/libexec/agentos/gnome-control-center-stock"; then
  echo "  [WARN] stock gnome-control-center not preserved — OK for native settings product path" >&2
fi
# 标记给兼容层 / 自检（非产品门禁）
echo "$_CC_PANELS_OK" | sudo tee "$WORK_DIR/rootfs/etc/agentos-x/cc-fork-panels.ok" >/dev/null

# agentos-settings：原生设置入口（2026-07-30 · 非 Ubuntu CC 产品路径）
# 真源：deploy/desktop-image/settings-launcher/ + apps/agentos-settings
_SETTINGS_LAUNCHER_DIR="$SELF_DIR/settings-launcher"
if [ ! -x "$_SETTINGS_LAUNCHER_DIR/install-settings-launcher.sh" ]; then
  echo "ERR: missing $_SETTINGS_LAUNCHER_DIR/install-settings-launcher.sh" >&2
  exit 1
fi
# Resolve native settings ELF (required for product path)
# When AGENTOS_SETTINGS_BIN unset: pick newest mtime among candidates so stale
# full/ does not shadow tip IME rebuild under caches/cargo-target/agentos-settings.
_SETTINGS_ELF="${AGENTOS_SETTINGS_BIN:-}"
if [ -z "$_SETTINGS_ELF" ] || [ ! -x "$_SETTINGS_ELF" ]; then
  _SETTINGS_BEST=""
  _SETTINGS_BEST_MT=0
  for _cand in \
    "$BUILD_DIR/target/release/agentos-settings" \
    "/srv/agentnet-data/dev/target/full/agentos-settings" \
    "/srv/agentnet-data/dev/caches/cargo-target/agentos-settings/release/agentos-settings" \
    "/srv/agentnet-data/dev/caches/cargo-target/release/agentos-settings" \
    "${CARGO_TARGET_DIR:-}/release/agentos-settings"
  do
    [ -n "$_cand" ] && [ -x "$_cand" ] || continue
    _mt=$(stat -c %Y "$_cand" 2>/dev/null || stat -f %m "$_cand" 2>/dev/null || echo 0)
    if [ "$_mt" -gt "$_SETTINGS_BEST_MT" ]; then
      _SETTINGS_BEST="$_cand"
      _SETTINGS_BEST_MT="$_mt"
    fi
  done
  _SETTINGS_ELF="$_SETTINGS_BEST"
fi
if [ -z "$_SETTINGS_ELF" ] || [ ! -x "$_SETTINGS_ELF" ]; then
  echo "ERR: native agentos-settings ELF missing — build on Yu:" >&2
  echo "  cargo build --release -p agentos-settings" >&2
  echo "  export AGENTOS_SETTINGS_BIN=…/target/release/agentos-settings" >&2
  exit 1
fi
export AGENTOS_SETTINGS_BIN="$_SETTINGS_ELF"
echo "  agentos-settings ELF: $_SETTINGS_ELF ($(stat -c%s "$_SETTINGS_ELF" 2>/dev/null || echo ?)B)"
sudo bash "$_SETTINGS_LAUNCHER_DIR/install-settings-launcher.sh" "$WORK_DIR/rootfs"

# fail-closed: product launcher + native binary
if [ ! -x "$WORK_DIR/rootfs/usr/local/bin/agentos-settings" ]; then
  echo "ERR: rootfs missing agentos-settings launcher after [3cc]" >&2
  exit 1
fi
if [ ! -x "$WORK_DIR/rootfs/usr/local/lib/agentos-x/agentos-settings" ]; then
  echo "ERR: rootfs missing native agentos-settings ELF at /usr/local/lib/agentos-x/agentos-settings" >&2
  exit 1
fi
if sudo grep -qE '^set -e' "$WORK_DIR/rootfs/usr/local/bin/agentos-settings"; then
  echo "ERR: agentos-settings uses set -e" >&2
  exit 1
fi
if sudo grep -q 'gnome-control-center-stock' "$WORK_DIR/rootfs/usr/local/bin/agentos-settings"; then
  echo "ERR: agentos-settings must not use stock GNOME CC product path" >&2
  exit 1
fi
if sudo grep -qE '_run_stock|_run_fork' "$WORK_DIR/rootfs/usr/local/bin/agentos-settings"; then
  echo "ERR: agentos-settings still launches fork/stock CC" >&2
  exit 1
fi
# CC fork optional for legacy diagnostics only — not required for settings product entry
echo "  [3cc] settings entry OK (native ELF=yes launcher=native-only cc_fork=$(sudo test -x "$WORK_DIR/rootfs/opt/agentos-control-center/bin/agentos-control-center" && echo yes || echo no))"
# Desktop entry for 系统更新 → native settings (not agentos-control-center agentos)
sudo mkdir -p "$WORK_DIR/rootfs/usr/share/applications" \
  "$WORK_DIR/rootfs/usr/local/share/applications"
# Prefer tip system-update-entry desktop (Icon=agentos-system-update · not settings)
if [ -f "$_SUE_DIR/agentos-system-update.desktop" ]; then
  sudo install -D -m 644 "$_SUE_DIR/agentos-system-update.desktop" \
    "$WORK_DIR/rootfs/usr/share/applications/agentos-system-update.desktop"
else
  sudo tee "$WORK_DIR/rootfs/usr/share/applications/agentos-system-update.desktop" >/dev/null <<'DESK'
[Desktop Entry]
Name=System Update
Name[zh_CN]=系统更新
Comment=AgentOS signed system OTA (not Ubuntu apt)
Comment[zh_CN]=AgentOS 签名系统更新（非 Ubuntu apt）
Exec=/usr/local/bin/agentos-system-update
Icon=agentos-system-update
Terminal=false
Type=Application
StartupNotify=true
Categories=GNOME;GTK;Settings;
Keywords=OTA;Upgrade;AgentOS;System;Update;系统更新;升级;
DESK
fi
# N3: do NOT dual-copy to /usr/local/share/applications
# talk.html REMOVED — no web pages in desktop (禁止 web 套壳)
# Default tracks public OTA 1.x line (kent 2026-07-30: natural 1.x growth; not 0.0.x)
AGENTOS_RUNTIME_VERSION="${AGENTOS_RUNTIME_VERSION:-1.3.22}"
# /opt/agentx must exist even when web overlay skipped (mkdir was only in that branch)
sudo mkdir -p "$WORK_DIR/rootfs/opt/agentx/bin" "$WORK_DIR/rootfs/opt/agentx/trigger" \
  "$WORK_DIR/rootfs/opt/agentx/evidence"
echo "$AGENTOS_RUNTIME_VERSION" | sudo tee "$WORK_DIR/rootfs/opt/agentx/runtime.version" >/dev/null
echo "$AGENTOS_RUNTIME_VERSION" | sudo tee "$WORK_DIR/rootfs/opt/agentx/version" >/dev/null
# E-20260802: agentos-updated ProtectSystem=strict needs this path or fails 226/NAMESPACE
echo "$AGENTOS_RUNTIME_VERSION" | sudo tee "$WORK_DIR/rootfs/etc/agentos-version" >/dev/null
sudo install -D -m 755 "$SELF_DIR/agentos-disable-ubuntu-update-surface.sh" \
  "$WORK_DIR/rootfs/usr/local/bin/agentos-disable-ubuntu-update-surface.sh"
sudo install -D -m 755 "$SELF_DIR/agentos-disable-ubuntu-update-surface.sh" \
  "$WORK_DIR/rootfs/opt/agentx/bin/agentos-disable-ubuntu-update-surface.sh"
if [ -f "$SELF_DIR/ota-overlay/bin/agentos-post-ota-dock.sh" ]; then
  sudo install -D -m 755 "$SELF_DIR/ota-overlay/bin/agentos-post-ota-dock.sh" \
    "$WORK_DIR/rootfs/usr/local/bin/agentos-post-ota-dock.sh"
  sudo install -D -m 755 "$SELF_DIR/ota-overlay/bin/agentos-post-ota-dock.sh" \
    "$WORK_DIR/rootfs/opt/agentx/bin/agentos-post-ota-dock.sh"
fi
sudo bash "$WORK_DIR/rootfs/usr/local/bin/agentos-disable-ubuntu-update-surface.sh" 2>/dev/null || true
sudo mkdir -p "$WORK_DIR/rootfs/etc/dconf/db/local.d" "$WORK_DIR/rootfs/etc/dconf/db/local.d/locks"
sudo tee "$WORK_DIR/rootfs/etc/dconf/db/local.d/00-agentos-dock" >/dev/null <<'DCONF'
[org/gnome/shell]
favorite-apps=['agentos-files.desktop', 'agentos-talk.desktop', 'agentos-settings.desktop', 'agentos-browser.desktop', 'agentos-term.desktop']
DCONF
sudo tee "$WORK_DIR/rootfs/etc/dconf/db/local.d/locks/00-agentos-dock" >/dev/null <<'LOCK'
/org/gnome/shell/favorite-apps
LOCK
sudo mkdir -p "$WORK_DIR/rootfs/usr/local/share/applications"
# N3: stock Settings 隐藏；唯一可见入口 = agentos-settings.desktop
sudo tee "$WORK_DIR/rootfs/usr/local/share/applications/org.gnome.Settings.desktop" >/dev/null <<'SETDESK'
[Desktop Entry]
Type=Application
Name=Settings
Name[zh_CN]=设置
NoDisplay=true
Hidden=true
Exec=true
SETDESK
if [ -f "$WORK_DIR/rootfs/usr/share/applications/org.gnome.Settings.desktop" ]; then
  sudo sed -i \
    -e 's|^Exec=.*|Exec=agentos-settings|' \
    -e 's|^TryExec=.*|TryExec=agentos-settings|' \
    -e 's|^NoDisplay=.*|NoDisplay=true|' \
    "$WORK_DIR/rootfs/usr/share/applications/org.gnome.Settings.desktop" || true
  grep -q '^NoDisplay=' "$WORK_DIR/rootfs/usr/share/applications/org.gnome.Settings.desktop" \
    || echo 'NoDisplay=true' | sudo tee -a "$WORK_DIR/rootfs/usr/share/applications/org.gnome.Settings.desktop" >/dev/null
fi
# PATH wrapper: stock Exec=gnome-control-center → AgentOS fork
sudo tee "$WORK_DIR/rootfs/usr/local/bin/gnome-control-center" >/dev/null <<'GCCWRAP'
#!/bin/bash
export XDG_DATA_DIRS="/opt/agentos-control-center/share:${XDG_DATA_DIRS:-/usr/local/share:/usr/share}"
if [ -x /opt/agentos-control-center/bin/agentos-control-center ]; then
  exec /opt/agentos-control-center/bin/agentos-control-center "$@"
fi
[ -x /usr/bin/gnome-control-center ] && exec /usr/bin/gnome-control-center "$@"
exit 127
GCCWRAP
sudo chmod 755 "$WORK_DIR/rootfs/usr/local/bin/gnome-control-center"
echo "  agentos-control-center fork + independent OTA surface baked (runtime $AGENTOS_RUNTIME_VERSION)"


echo "=== [3c] privileged-settings + brand（firstboot 已移除 2026-08-06）==="
# Session brand + NTP (live vs installed; fix 00:00 UTC clock)
if [ -f "$SELF_DIR/agentos-session-brand.sh" ]; then
  sudo install -D -m 755 "$SELF_DIR/agentos-session-brand.sh" \
    "$WORK_DIR/rootfs/usr/local/bin/agentos-session-brand"
  # bake-time stamp for offline clock seed when RTC is epoch
  sudo mkdir -p "$WORK_DIR/rootfs/etc/agentos-x"
  date -u +"%Y-%m-%d %H:%M:%S" | sudo tee "$WORK_DIR/rootfs/etc/agentos-x/build-time" >/dev/null
  sudo tee "$WORK_DIR/rootfs/etc/systemd/system/agentos-session-brand.service" >/dev/null <<'EOF'
[Unit]
Description=AgentOS X session brand + time sync
After=network-online.target systemd-timesyncd.service
Wants=network-online.target

[Service]
Type=oneshot
ExecStart=/usr/local/bin/agentos-session-brand
RemainAfterExit=yes

[Install]
WantedBy=multi-user.target
EOF
  sudo ln -sf ../agentos-session-brand.service \
    "$WORK_DIR/rootfs/etc/systemd/system/multi-user.target.wants/agentos-session-brand.service"
  sudo tee "$WORK_DIR/rootfs/etc/xdg/autostart/agentos-session-brand.desktop" >/dev/null <<'EOF'
[Desktop Entry]
Type=Application
Name=AgentOS session brand
Exec=/usr/local/bin/agentos-session-brand
X-GNOME-Autostart-enabled=true
NoDisplay=true
EOF
fi
# firstboot REMOVED（2026-08-06）：首启 HTML 壳（WebKit→18086/agentx/firstboot）违反
# 禁 web 套壳决策；模型配置/网络/IM 登录均有原生入口（模型配置 AGPK UI、设置面板、IM Talk），
# 无需首启向导。旧层残留一律清除。
sudo rm -f "$WORK_DIR/rootfs/usr/local/bin/agentos-x-firstboot" \
  "$WORK_DIR/rootfs/etc/xdg/autostart/agentos-x-firstboot.desktop" 2>/dev/null || true
if [ ! -f "$SELF_DIR/privileged-settings.sh" ]; then
  echo "  [WARN] privileged-settings.sh missing — writing minimal stub" >&2
  sudo tee "$WORK_DIR/rootfs/usr/local/lib/agentos-x/privileged-settings" >/dev/null <<'PS'
#!/bin/sh
# minimal stub
case "$1" in
  ssh_enable|ssh_restart) systemctl enable --now ssh 2>/dev/null || systemctl enable --now sshd 2>/dev/null || true ;;
  *) echo "usage: privileged-settings <apply_network|ssh_enable|ssh_restart>" >&2; exit 1 ;;
esac
PS
  sudo chmod 755 "$WORK_DIR/rootfs/usr/local/lib/agentos-x/privileged-settings"
else
  require_file "$SELF_DIR/privileged-settings.sh" "privileged-settings"
  sudo install -D -m 755 "$SELF_DIR/privileged-settings.sh" \
    "$WORK_DIR/rootfs/usr/local/lib/agentos-x/privileged-settings"
  if [ -f "$SELF_DIR/sudoers-agentos-x-settings" ]; then
    sudo install -D -m 440 "$SELF_DIR/sudoers-agentos-x-settings" \
      "$WORK_DIR/rootfs/etc/sudoers.d/99-agentos-x-settings"
    sudo chown root:root "$WORK_DIR/rootfs/etc/sudoers.d/99-agentos-x-settings" 2>/dev/null || true
  fi
fi

# Brand: **transparent only** (no charcoal-field mark-flat). Opaque derived/mark-flat-512 = FAIL.
MARK_SRC=""
for cand in \
  "$SELF_DIR/desktop-base/src/brand/mark-clear-512.png" \
  "$SELF_DIR/desktop-base/src/brand/mark-flat-512.png" \
  "$SELF_DIR/../brand/desktop/mark-clear-512.png" \
  "$SELF_DIR/../brand/desktop/mark-flat-512.png" \
  "/Users/kentlee/project/brand/derived/transparent/mark-clear-512.png" \
  "$BUILD_DIR/../project/brand/derived/transparent/mark-clear-512.png"
do
  [ -f "$cand" ] || continue
  # reject known opaque monorepo flat if someone reintroduces it in path list later
  case "$cand" in
    */derived/mark-flat-512.png) continue ;;
  esac
  MARK_SRC="$cand"
  break
done
if [ -z "$MARK_SRC" ]; then
  echo "ERR: no transparent AgentOS mark (need desktop-base brand or brand/derived/transparent/mark-clear-512.png)" >&2
  exit 1
fi
# hard-ban opaque monorepo flat as accidental MARK_SRC
if [ "$(basename "$MARK_SRC")" = "mark-flat-512.png" ] && echo "$MARK_SRC" | grep -q '/derived/mark-flat-512.png$'; then
  echo "ERR: refused opaque brand/derived/mark-flat-512.png — use transparent mark-clear-*" >&2
  exit 1
fi
sudo install -D -m 644 "$MARK_SRC" \
  "$WORK_DIR/rootfs/usr/share/icons/hicolor/512x512/apps/net.agentnet.AgentX.png"
sudo install -D -m 644 "$MARK_SRC" \
  "$WORK_DIR/rootfs/usr/share/pixmaps/net.agentnet.AgentX.png"
sudo install -D -m 644 "$MARK_SRC" \
  "$WORK_DIR/rootfs/usr/share/agentos-x/brand/desktop/mark-flat-512.png"
sudo install -D -m 644 "$MARK_SRC" \
  "$WORK_DIR/rootfs/usr/share/agentos-x/brand/desktop/mark-clear-512.png"
sudo mkdir -p "$WORK_DIR/rootfs/usr/share/agentos-x/desktop-base/brand"
sudo install -D -m 644 "$MARK_SRC" \
  "$WORK_DIR/rootfs/usr/share/agentos-x/desktop-base/brand/mark-clear-512.png"
sudo install -D -m 644 "$MARK_SRC" \
  "$WORK_DIR/rootfs/usr/share/agentos-x/desktop-base/brand/mark-flat-512.png"
echo "  brand mark installed (transparent): $MARK_SRC"

# wallpaper brand
if [ -f "$SELF_DIR/../brand/desktop/wallpaper.png" ]; then
  sudo install -D -m 644 "$SELF_DIR/../brand/desktop/wallpaper.png" \
    "$WORK_DIR/rootfs/usr/share/backgrounds/agentos-x/wallpaper.png"
fi

# UI meta-lib wallpaper (AgentOS-Sources tip — not OTA tar)
# Prefer REPO_NAV path AgentOS X/AgentOS-Sources or env AGENTOS_SOURCES_UI
_UI_SRC="${AGENTOS_SOURCES_UI:-}"
for _cand in \
  "$_UI_SRC" \
  "/Users/kentlee/project/AgentOS X/agentos-x/AgentOS-Sources/components/ui/wallpaper-agentos" \
  "/Users/kentlee/project/AgentOS X/AgentOS-Sources/components/ui/wallpaper-agentos" \
  "/srv/agentnet-data/src/agentos-x/AgentOS-Sources/components/ui/wallpaper-agentos" \
  "/srv/agentnet-data/src/AgentOS-Sources/components/ui/wallpaper-agentos"
do
  if [ -n "$_cand" ] && [ -f "$_cand/assets/agentos-default.svg" ]; then
    # 壁纸库全量（default+light+后续新增）：与组件 install.sh/[3ui-all] 同值，禁单张漏装
    for _wp in "$_cand"/assets/*.svg; do
      [ -f "$_wp" ] || continue
      sudo install -D -m 644 "$_wp" \
        "$WORK_DIR/rootfs/usr/share/backgrounds/agentos/$(basename "$_wp")"
    done
    if [ -f "$_cand/properties/agentos-wallpapers.xml" ]; then
      sudo install -D -m 644 "$_cand/properties/agentos-wallpapers.xml" \
        "$WORK_DIR/rootfs/usr/share/gnome-background-properties/agentos-wallpapers.xml"
    fi
    echo "  UI meta wallpaper from AgentOS-Sources → backgrounds/agentos/ (all SVGs)"
    break
  fi
done

# UI meta-lib: OTA helper scripts (settings-panel-system-ota) — REMOVED in v2.2
# Legacy shell helper channel retired; OTA now goes exclusively through
# cloud.aiagentnet.UpdateManager D-Bus (cc-agentos-panel / agentos-updated).
# Do NOT bake ota-apply.sh / agentos-ota-apply / ota-check.sh / ota-status.sh
# into the ISO. See docs/DESIGN-reinstall-upgrade-v2-single-slot-snapshot.md.

# UI meta-lib: agentx-llm-config (OAuth device pairing · from Sources tip)
_LLM_UI="${AGENTOS_SOURCES_LLM_UI:-}"
for _cand in \
  "$_LLM_UI" \
  "/Users/kentlee/project/AgentOS X/agentos-x/AgentOS-Sources/components/ui/agentx-llm-config" \
  "/Users/kentlee/project/AgentOS X/AgentOS-Sources/components/ui/agentx-llm-config" \
  "/srv/agentnet-data/src/agentos-x/AgentOS-Sources/components/ui/agentx-llm-config" \
  "/srv/agentnet-data/src/AgentOS-Sources/components/ui/agentx-llm-config"
do
  if [ -n "$_cand" ] && [ -x "$_cand/bin/agentos-llm-config" ]; then
    sudo mkdir -p "$WORK_DIR/rootfs/usr/share/agentos-x/ui/agentx-llm-config/bin" \
      "$WORK_DIR/rootfs/usr/share/agentos-x/ui/agentx-llm-config/web" \
      "$WORK_DIR/rootfs/usr/share/agentos-x/preinstall/org.agentnet.agentos-x.llm-config.ui" \
      "$WORK_DIR/rootfs/usr/share/applications" \
      "$WORK_DIR/rootfs/usr/local/bin"
    sudo install -m 755 "$_cand/bin/agentos-llm-config" \
      "$WORK_DIR/rootfs/usr/share/agentos-x/ui/agentx-llm-config/bin/agentos-llm-config"
    sudo ln -sfn /usr/share/agentos-x/ui/agentx-llm-config/bin/agentos-llm-config \
      "$WORK_DIR/rootfs/usr/local/bin/agentos-llm-config"
    sudo install -m 644 "$_cand/AGPK_MANIFEST.json" \
      "$WORK_DIR/rootfs/usr/share/agentos-x/ui/agentx-llm-config/" 2>/dev/null || true
    sudo install -m 644 "$_cand/agent-commands.json" \
      "$WORK_DIR/rootfs/usr/share/agentos-x/ui/agentx-llm-config/" 2>/dev/null || true
    sudo install -m 644 "$_cand/contract.json" \
      "$WORK_DIR/rootfs/usr/share/agentos-x/ui/agentx-llm-config/" 2>/dev/null || true
    if [ -f "$_cand/templates/agentos-llm-config.desktop" ]; then
      sudo install -m 644 "$_cand/templates/agentos-llm-config.desktop" \
        "$WORK_DIR/rootfs/usr/share/applications/agentos-llm-config.desktop"
    fi
    if [ -f "$_cand/web/llm-panel.js" ]; then
      sudo install -m 644 "$_cand/web/llm-panel.js" \
        "$WORK_DIR/rootfs/usr/share/agentos-x/ui/agentx-llm-config/web/"
      sudo install -m 644 "$_cand/web/llm-panel.css" \
        "$WORK_DIR/rootfs/usr/share/agentos-x/ui/agentx-llm-config/web/" 2>/dev/null || true
    fi
    sudo install -m 644 "$_cand/AGPK_MANIFEST.json" \
      "$WORK_DIR/rootfs/usr/share/agentos-x/preinstall/org.agentnet.agentos-x.llm-config.ui/" 2>/dev/null || true
    printf '%s\n' \
      '{"package_id":"org.agentnet.agentos-x.llm-config.ui","version":"0.6.0","immutable":true,"source":"system_preinstall","ota":"1.3.14"}' \
      | sudo tee "$WORK_DIR/rootfs/usr/share/agentos-x/preinstall/org.agentnet.agentos-x.llm-config.ui/preinstall.json" >/dev/null
    echo "  agentx-llm-config 0.6.0 baked from $_cand"
    break
  fi
done

# UI meta-lib: settings-shell zh_CN desktop overlays + gettext .mo into control-center LOCALEDIR
_SHELL_UI="${AGENTOS_SOURCES_SETTINGS_SHELL:-}"
for _cand in \
  "$_SHELL_UI" \
  "/Users/kentlee/project/AgentOS X/agentos-x/AgentOS-Sources/components/ui/settings-shell" \
  "/Users/kentlee/project/AgentOS X/AgentOS-Sources/components/ui/settings-shell" \
  "/srv/agentnet-data/src/agentos-x/AgentOS-Sources/components/ui/settings-shell" \
  "/srv/agentnet-data/src/AgentOS-Sources/components/ui/settings-shell"
do
  if [ -n "$_cand" ] && [ -f "$_cand/panel-registry.json" ]; then
    # registry on rootfs
    sudo mkdir -p "$WORK_DIR/rootfs/usr/share/agentos-x/ui/settings-shell/schemas"
    sudo install -m 644 "$_cand/panel-registry.json" \
      "$WORK_DIR/rootfs/usr/share/agentos-x/ui/settings-shell/panel-registry.json"
    [ -f "$_cand/schemas/panel.schema.json" ] && sudo install -m 644 "$_cand/schemas/panel.schema.json" \
      "$WORK_DIR/rootfs/usr/share/agentos-x/ui/settings-shell/schemas/panel.schema.json"
    # desktop Name[zh_CN] → AgentOS control-center applications (if prefix exists in rootfs)
    if [ -d "$_cand/i18n/zh_CN" ]; then
      for _apps in \
        "$WORK_DIR/rootfs/opt/agentos-control-center/share/applications" \
        "$WORK_DIR/rootfs/usr/share/applications"
      do
        if [ -d "$_apps" ] || mkdir -p "$_apps" 2>/dev/null; then
          sudo mkdir -p "$_apps"
          sudo cp -a "$_cand/i18n/zh_CN/." "$_apps/" 2>/dev/null || true
          echo "  settings-shell zh_CN desktops → ${_apps#$WORK_DIR/rootfs}"
          break
        fi
      done
    fi
    # gettext mo into control-center LOCALEDIR
    _mo="$_cand/i18n/locale/zh_CN/LC_MESSAGES/gnome-control-center-2.0.mo"
    if [ -f "$_mo" ]; then
      sudo mkdir -p "$WORK_DIR/rootfs/opt/agentos-control-center/share/locale/zh_CN/LC_MESSAGES"
      sudo install -m 644 "$_mo" \
        "$WORK_DIR/rootfs/opt/agentos-control-center/share/locale/zh_CN/LC_MESSAGES/gnome-control-center-2.0.mo"
      echo "  settings-shell gettext mo → opt/agentos-control-center/share/locale/"
    fi
    break
  fi
done


# Language pack meta (AgentOS-Sources lang-zh-CN) — optional on bake host
_LANG_SRC="${AGENTOS_SOURCES_LANG_ZH:-}"
for _cand in \
  "$_LANG_SRC" \
  "/Users/kentlee/project/AgentOS X/agentos-x/AgentOS-Sources/lang/lang-zh-CN" \
  "/Users/kentlee/project/AgentOS X/AgentOS-Sources/lang/lang-zh-CN" \
  "/srv/agentnet-data/src/agentos-x/AgentOS-Sources/lang/lang-zh-CN" \
  "/srv/agentnet-data/src/AgentOS-Sources/lang/lang-zh-CN"
do
  if [ -n "$_cand" ] && [ -f "$_cand/packages.list" ]; then
    sudo mkdir -p "$WORK_DIR/rootfs/usr/share/agentos-x/lang/zh-CN"
    sudo install -m 644 "$_cand/packages.list" "$WORK_DIR/rootfs/usr/share/agentos-x/lang/zh-CN/packages.list"
    sudo install -m 644 "$_cand/AGPK_MANIFEST.json" "$WORK_DIR/rootfs/usr/share/agentos-x/lang/zh-CN/AGPK_MANIFEST.json"
    [ -f "$_cand/install.sh" ] && sudo install -m 755 "$_cand/install.sh"       "$WORK_DIR/rootfs/usr/share/agentos-x/lang/zh-CN/install.sh"
    [ -f "$_cand/apply-user.sh" ] && sudo install -m 755 "$_cand/apply-user.sh"       "$WORK_DIR/rootfs/usr/share/agentos-x/lang/zh-CN/apply-user.sh"
    # seed language packs into rootfs apt stage if available (best-effort note)
    echo "  lang-zh-CN meta baked → /usr/share/agentos-x/lang/zh-CN"
    break
  fi
done

# UI meta-lib FULL set (AgentOS-Sources tip) — sole UI install path in bake
# AUDIT 2026-07-20: must not omit icon-kit / applications-browser / software-manager
echo "=== [3ui-all] AgentOS-Sources install-all-ui (full UI components) ==="
_SOURCES_ROOT=""
for _sr in \
  "${AGENTOS_SOURCES:-}" \
  "/Users/kentlee/project/AgentOS X/agentos-x/AgentOS-Sources" \
  "/Users/kentlee/project/AgentOS X/AgentOS-Sources" \
  "/srv/agentnet-data/src/agentos-x/AgentOS-Sources" \
  "/srv/agentnet-data/src/AgentOS-Sources"
do
  if [ -n "$_sr" ] && [ -f "$_sr/scripts/install-all-ui.sh" ] && [ -d "$_sr/components/ui" ]; then
    _SOURCES_ROOT="$_sr"
    break
  fi
done
if [ -z "$_SOURCES_ROOT" ]; then
  echo "ERR: AgentOS-Sources missing install-all-ui.sh — cannot bake full UI" >&2
  exit 1
fi
# Gate: every component in install-all ORDER must exist
_UI_ORDER="theme-yaru-agentos wallpaper-agentos window-chrome-gtk settings-shell system-notify files-nautilus terminal-gnome icon-kit app-entry-kit applications-browser software-manager agentx-llm-config dock-agentos shell-chrome-gnome"
_ui_miss=0
for _comp in $_UI_ORDER; do
  if [ ! -f "$_SOURCES_ROOT/components/ui/$_comp/install.sh" ]; then
    echo "ERR: UI component missing install.sh: $_comp" >&2
    _ui_miss=1
  fi
done
if [ "$_ui_miss" -ne 0 ]; then
  exit 1
fi
echo "  SOURCES=$_SOURCES_ROOT (15 UI components OK)"

# Stage Sources into rootfs and run install-all-ui inside chroot (product install, not partial copy)
sudo mkdir -p "$WORK_DIR/rootfs/usr/share/agentos-x/AgentOS-Sources"
sudo rsync -a --delete \
  --exclude '.git' \
  --exclude 'docs/surveys' \
  --exclude 'dist' \
  "$_SOURCES_ROOT/" "$WORK_DIR/rootfs/usr/share/agentos-x/AgentOS-Sources/"
sudo find "$WORK_DIR/rootfs/usr/share/agentos-x/AgentOS-Sources" -name 'install.sh' -exec chmod 755 {} \;
sudo chmod 755 "$WORK_DIR/rootfs/usr/share/agentos-x/AgentOS-Sources/scripts/"*.sh 2>/dev/null || true

for m in proc sys dev dev/pts; do
  sudo mkdir -p "$WORK_DIR/rootfs/$m"
  sudo mountpoint -q "$WORK_DIR/rootfs/$m" 2>/dev/null || sudo mount --bind "/$m" "$WORK_DIR/rootfs/$m" 2>/dev/null || true
done
# FAIL closed: install-all-ui hard-fail 单组件失败（AGENTOS_UI_SOFT=1 仅事故）
# 禁止半烤：无 preflight stamp 不得继续本段
if [ ! -f "${AGENTOS_PREFLIGHT_STAMP:-}" ]; then
  echo "ERR: missing PREFLIGHT stamp — refuse UI install (half-bake ban)" >&2
  exit 1
fi
if [ "${AGENTOS_UI_SOFT:-0}" = "1" ]; then
  echo "WARN: AGENTOS_UI_SOFT=1 — UI install soft mode (not for release ISO)" >&2
  sudo chroot "$WORK_DIR/rootfs" env AGENTOS_UI_SOFT=1 \
    /bin/bash /usr/share/agentos-x/AgentOS-Sources/scripts/install-all-ui.sh \
    || echo "WARN: install-all-ui soft-fail" >&2
else
  sudo chroot "$WORK_DIR/rootfs" /bin/bash -c '
    set -euo pipefail
    # hard-fail install (no || WARN inside script)
    bash /usr/share/agentos-x/AgentOS-Sources/scripts/install-all-ui.sh
    for c in '"$_UI_ORDER"'; do
      test -f "/usr/share/agentos-x/AgentOS-Sources/components/ui/$c/install.sh" || {
        echo "ERR: after install-all-ui missing Sources component $c" >&2
        exit 1
      }
    done
    # system-notify UI (tip 114b7f5+) must land
    test -x /usr/local/bin/agentos-system-notify \
      -o -f /usr/share/agentos-x/ui/system-notify/bin/agentos-system-notify \
      -o -f /usr/share/agentos-x/AgentOS-Sources/components/ui/system-notify/bin/agentos-system-notify
    echo "install-all-ui strict gate OK"
  '
fi
echo "  install-all-ui full set baked into rootfs"

# ── Re-pin dock icons AFTER icon-kit / app-entry-kit (x.0.3-test blank dock root cause) ──
echo "=== [3ui-dock-repin] re-run install-final-dock with icon-kit sources ==="
if [ -f "$SELF_DIR/install-final-dock.sh" ]; then
  sudo cp "$SELF_DIR/install-final-dock.sh" "$WORK_DIR/rootfs/tmp/install-final-dock.sh"
  sudo chmod +x "$WORK_DIR/rootfs/tmp/install-final-dock.sh"
  for m in proc sys dev; do
    sudo mountpoint -q "$WORK_DIR/rootfs/$m" 2>/dev/null || sudo mount --bind "/$m" "$WORK_DIR/rootfs/$m" 2>/dev/null || true
  done
  # Prefer in-rootfs icon-kit path written by install-all-ui
  _repin_src="/usr/share/agentos-x/ui/icon-kit/icons"
  if ! sudo test -d "$WORK_DIR/rootfs$_repin_src"; then
    _repin_src="/usr/share/agentos-x/icons-final"
  fi
  sudo chroot "$WORK_DIR/rootfs" /bin/bash /tmp/install-final-dock.sh "$_repin_src" \
    || { echo "ERR: post-UI install-final-dock failed (dock icons)" >&2; exit 1; }
  sudo rm -f "$WORK_DIR/rootfs/tmp/install-final-dock.sh"
  # hard assert 48px favorites
  for _ic in agentos-files agentos-settings agentos-browser agentos-talk agentos-term \
    agentos-applications agentos-software agentos-llm-config; do
    if ! sudo test -f "$WORK_DIR/rootfs/usr/share/icons/hicolor/48x48/apps/${_ic}.png" \
      && ! sudo test -f "$WORK_DIR/rootfs/usr/share/icons/hicolor/128x128/apps/${_ic}.png"; then
      echo "ERR: missing dock icon after repin: $_ic" >&2
      exit 1
    fi
  done
  echo "  dock icons re-pinned + asserted"
else
  echo "ERR: install-final-dock.sh missing for repin" >&2
  exit 1
fi

# ── [3ui-tombstone-final] UI 装完后再清一次 AgentX/firstboot 墓碑（fail-closed）──
# 事故 2026-08-06：shell-chrome install 在 [3b] 之后回装 /usr/bin/agentos-agentx → self-check FAIL。
echo "=== [3ui-tombstone-final] purge AgentX/firstboot tombstone after install-all-ui ==="
sudo rm -f \
  "$WORK_DIR/rootfs/usr/local/bin/agentos-agentx" \
  "$WORK_DIR/rootfs/usr/bin/agentos-agentx" \
  "$WORK_DIR/rootfs/usr/share/applications/net.agentnet.AgentX.desktop" \
  "$WORK_DIR/rootfs/usr/local/share/applications/net.agentnet.AgentX.desktop" \
  "$WORK_DIR/rootfs/usr/local/bin/agentos-x-firstboot" \
  "$WORK_DIR/rootfs/etc/xdg/autostart/agentos-x-firstboot.desktop" \
  "$WORK_DIR/rootfs/etc/xdg/autostart/agentos-agentx-hint.desktop" \
  "$WORK_DIR/rootfs/usr/share/agentos-x/ui/shell-chrome-gnome/bin/agentos-agentx" 2>/dev/null || true
for _tomb in \
  usr/local/bin/agentos-agentx \
  usr/bin/agentos-agentx \
  usr/share/applications/net.agentnet.AgentX.desktop \
  usr/local/bin/agentos-x-firstboot \
  etc/xdg/autostart/agentos-x-firstboot.desktop \
  etc/xdg/autostart/agentos-agentx-hint.desktop
do
  if sudo test -e "$WORK_DIR/rootfs/$_tomb"; then
    echo "ERR: [3ui-tombstone-final] still present after purge: /$_tomb" >&2
    exit 1
  fi
done
echo "  tombstone purge OK"

# settings-shell / install-all-ui 可能改写入口；再钉一次 native-only launcher + ELF
_SETTINGS_LAUNCHER_DIR="${_SETTINGS_LAUNCHER_DIR:-$SELF_DIR/settings-launcher}"
if [ -x "$_SETTINGS_LAUNCHER_DIR/install-settings-launcher.sh" ]; then
  # Prefer already-resolved bake ELF if still set
  if [ -n "${AGENTOS_SETTINGS_BIN:-}" ] && [ -x "${AGENTOS_SETTINGS_BIN}" ]; then
    export AGENTOS_SETTINGS_BIN
  fi
  sudo --preserve-env=AGENTOS_SETTINGS_BIN,AGENTOS_SETTINGS_ELF,CARGO_TARGET_DIR \
    bash "$_SETTINGS_LAUNCHER_DIR/install-settings-launcher.sh" "$WORK_DIR/rootfs"
  if [ ! -x "$WORK_DIR/rootfs/usr/local/lib/agentos-x/agentos-settings" ]; then
    echo "ERR: re-pin left rootfs without native agentos-settings ELF" >&2
    exit 1
  fi
  if sudo grep -qE 'gnome-control-center-stock|_run_stock|_run_fork' \
    "$WORK_DIR/rootfs/usr/local/bin/agentos-settings" 2>/dev/null; then
    echo "ERR: re-pin left stock/fork CC product path in agentos-settings" >&2
    exit 1
  fi
  echo "  re-pinned agentos-settings native launcher + ELF after install-all-ui"
else
  echo "ERR: settings-launcher missing for re-pin after UI install" >&2
  exit 1
fi

# meta apply + autostart (session gsettings)
_UI_COMP_ROOT="$_SOURCES_ROOT/components/ui"
for _meta in \
  "$_UI_COMP_ROOT/shell-chrome-gnome/bin/apply-system-ui-desktop.sh" \
  "$_SOURCES_ROOT/scripts/apply-system-ui-desktop.sh"
do
  if [ -f "$_meta" ]; then
    sudo install -m 755 "$_meta" "$WORK_DIR/rootfs/usr/local/bin/agentos-apply-system-ui"
    echo "  agentos-apply-system-ui baked"
    break
  fi
done
if [ -f "$_UI_COMP_ROOT/shell-chrome-gnome/mask-ubuntu-update-surfaces.sh" ]; then
  sudo install -m 755 "$_UI_COMP_ROOT/shell-chrome-gnome/mask-ubuntu-update-surfaces.sh" \
    "$WORK_DIR/rootfs/usr/local/bin/agentos-mask-ubuntu-update-surfaces"
fi
# N3: AppInfo dedupe hide (活动网格)
if [ -f "$SELF_DIR/apply-appinfo-dedupe-hide.sh" ]; then
  sudo install -m 755 "$SELF_DIR/apply-appinfo-dedupe-hide.sh" \
    "$WORK_DIR/rootfs/usr/local/bin/agentos-apply-appinfo-dedupe-hide"
  sudo ROOTFS="$WORK_DIR/rootfs" bash "$SELF_DIR/apply-appinfo-dedupe-hide.sh" \
    || { echo "ERR: apply-appinfo-dedupe-hide failed" >&2; exit 1; }
  echo "  [N3] appinfo dedupe hide applied"
fi
# P1: Desktop Control + Screen Record 系统预装（官方 AGPK 已 AHCP 签）
if [ -f "$SELF_DIR/../desktop-preinstall/install-agpk-system-packages.sh" ]; then
  echo "=== [3agpk] system preinstall desktop.control + screen.record ==="
  sudo env ROOTFS="$WORK_DIR/rootfs" \
    AGPK_OFFICIAL_DIR="${AGPK_OFFICIAL_DIR:-}" \
    bash "$SELF_DIR/../desktop-preinstall/install-agpk-system-packages.sh" \
    || { echo "ERR: install-agpk-system-packages failed (set AGPK_OFFICIAL_DIR if needed)" >&2; exit 1; }
fi
sudo mkdir -p "$WORK_DIR/rootfs/etc/xdg/autostart"
sudo tee "$WORK_DIR/rootfs/etc/xdg/autostart/agentos-apply-system-ui.desktop" >/dev/null <<'EOF'
[Desktop Entry]
Type=Application
Name=AgentOS System UI Apply
Comment=Apply AgentOS UI meta-lib gsettings (theme/dock/window/shell)
Exec=/usr/local/bin/agentos-apply-system-ui
X-GNOME-Autostart-enabled=true
NoDisplay=true
OnlyShowIn=GNOME;Unity;
EOF

echo "=== [4] systemd units (agent services · gdm · no cosmic session) ==="
UNIT_DST="$WORK_DIR/rootfs/etc/systemd/system"
sudo mkdir -p "$UNIT_DST"
# 系统通知总线 poll timer（CDN → $AGENTX_HOME/notify/inbox.json）
NOTIFY_UNIT_SRC="$(cd "$(dirname "$0")" && pwd)/systemd"
for _nu in agentx-notify-poll.service agentx-notify-poll.timer; do
  if [ -f "$NOTIFY_UNIT_SRC/$_nu" ]; then
    sudo install -D -m 644 "$NOTIFY_UNIT_SRC/$_nu" "$UNIT_DST/$_nu"
    echo "  installed $_nu"
  else
    echo "  WARN: missing $NOTIFY_UNIT_SRC/$_nu" >&2
  fi
done

sudo tee "$UNIT_DST/agentx-api.service" >/dev/null <<'EOF'
[Unit]
Description=AgentOS X agentx-api (native IPC: LLM config / chat / auth)
After=network.target
[Service]
Type=simple
User=agentx
Group=agentx
Environment=AGENTX_HOME=/opt/agentx
Environment=AGENTX_API_BIND_ADDR=127.0.0.1:18086
Environment=AGENTX_NETWORK_BACKEND=network_manager
EnvironmentFile=-/etc/agentx/sources.env
EnvironmentFile=-/etc/agentx/root.env
EnvironmentFile=-/etc/agentx/ota.env
ExecStart=/usr/local/bin/agentx-api
Restart=on-failure
RestartSec=3
[Install]
WantedBy=multi-user.target
EOF

sudo tee "$UNIT_DST/agentx-daemon.service" >/dev/null <<'EOF'
[Unit]
Description=AgentOS X agentx daemon (Desktop)
After=network-online.target
Wants=network-online.target
# 装盘 oneshot 若触发则等它结束（live autoinstall 路径）
After=agentx-autoinstall.service agentos-office-local-trust.service
Wants=agentos-office-local-trust.service

[Service]
Type=simple
User=agentx
Group=agentx
Environment=AGENTX_HOME=/opt/agentx
# 公网树根 / IM 默认；正式值以 EnvironmentFile sources/root 为准
Environment=ROOT_IDENTITY_URL=https://api.agentnet.ink/identity
Environment=AGENTX_TREE_ROOT_BASE=https://api.agentnet.ink
Environment=AGENTX_IM_API_BASE=https://api.agentnet.ink
Environment=AGENTX_PERMISSION_PROFILE=operator_full
Environment=AGENTX_OPERATOR_ALLOWED_TOOLS=*
Environment=AGENTX_AGENT_FIRST_AUTONOMY=1
Environment=AGENTX_OPERATOR_DIRECT_EXECUTION=1
# Agent-first 出厂：主机 L10 + 自驱 L3 + 高风险直执（与 sources.env / 源码 default 一致）
Environment=AGENTX_HOST_GOVERNANCE_PERMISSION_LEVEL=l10
Environment=AGENTX_PERMISSION_LEVEL=l10
# 产品源真源：sources.env（含 OTA/AGPK/模块）；root/ota 与之对齐
EnvironmentFile=-/etc/agentx/sources.env
EnvironmentFile=-/etc/agentx/root.env
EnvironmentFile=-/etc/agentx/ota.env
EnvironmentFile=-/etc/agentx/eos.env
EnvironmentFile=-/etc/agentx/market.env
# root:root 0400 — PID1 loads; User=agentx cannot read file via SSH (Office local trust)
EnvironmentFile=-/etc/agentx/office_local_trust.env
# 网络就绪门（2026-08-06）：默认路由 + DNS 就绪再放行 daemon，消启动竞态；
# best-effort（超时 60s 仍起，降级态），运行期周期身份自检兜底。
ExecStartPre=/usr/local/bin/agentx wait-network-ready
ExecStart=/usr/local/bin/agentx run --foreground --restart-policy on_failure
# 停 crash loop：限速重启；凭据缺失应由 CLI 降级常驻，不应 3s 狂刷
Restart=on-failure
RestartSec=10
StartLimitIntervalSec=300
StartLimitBurst=10
StandardOutput=journal
StandardError=journal

[Install]
WantedBy=multi-user.target
EOF

if [ -x "$OFFICE_SUITE_API_BINARY" ] || [ -x "$WORK_DIR/rootfs/usr/local/bin/office-suite-api" ]; then
  sudo tee "$UNIT_DST/office-suite-api.service" >/dev/null <<'EOF'
[Unit]
Description=AgentOS X office suite API
After=network.target agentos-office-vault-prepare.service agentos-office-local-trust.service
Wants=agentos-office-vault-prepare.service agentos-office-local-trust.service
[Service]
Type=simple
User=agentx
Group=agentx
Environment=AGENTX_HOME=/opt/agentx
# E-13 端口收敛：binary 只读 OFFICE_SUITE_API_BIND_ADDR（旧写法 OFFICE_SUITE_API_BIND 是无效死配置），
# 统一 18090 = binary 默认 = agentx office_bridge 默认（office_mount.rs），三处一致。
Environment=OFFICE_SUITE_API_BIND_ADDR=127.0.0.1:18090
# 2026-08-05 复审修复（P4）：显式设 AGENTX_PG_BIN_DIR env——
# 虽然 resolve_office_pg_bin_dir() 的 glob 自愈 + [4pg] 软链双保险兜底，
# 但显式 env 最保险（万一 glob 和软链都失效，env 是最后一道）。
Environment=AGENTX_PG_BIN_DIR=/opt/agentx/runtime/pg/bin
# FIXPLAN A：/run/agentx 供 gocryptfs mount + office-pg socket（缺则 vault 挂不上 → 503）
RuntimeDirectory=agentx
RuntimeDirectoryMode=0755
Environment=RUST_LOG=info
# root:root 0400 — PID1 loads; User=agentx cannot read file via SSH (Office local trust)
EnvironmentFile=-/etc/agentx/office_local_trust.env
ExecStart=/usr/local/bin/office-suite-api
Restart=on-failure
[Install]
WantedBy=multi-user.target
EOF
fi

# === [4pg] 嵌入式 PG runtime（自带数据库模式 · fail-closed）===
# 消费方：pg_embedded.rs（daemon 记忆 + IM 会话历史共享池，unix socket 不监听 TCP）
#   + office-suite-api（AGENTX_PG_BIN_DIR 默认 /opt/agentx/runtime/pg/bin）。
# 无 bundle → daemon 记忆/会话历史降级、office 恒 no_database
# （2026-08-04 宇机实证：旧死分支 `[ -f "$SELF_DIR/../embedded-pg" ]` 对目录用 -f 永假，
#   Desktop 从未打进 bundle → agent 答用户「Office 缺数据库链接」）。
echo "=== [4pg] 嵌入式 PG runtime → rootfs /opt/agentx/runtime/pg ==="
sudo mkdir -p "$WORK_DIR/rootfs/opt/agentx"
if [ -n "${PG_RUNTIME:-}" ]; then
  require_file "$PG_RUNTIME/bin/initdb" "预组装 PG (PG_RUNTIME/bin/initdb)"
  sudo mkdir -p "$WORK_DIR/rootfs/opt/agentx/runtime/pg"
  sudo cp -a "$PG_RUNTIME/." "$WORK_DIR/rootfs/opt/agentx/runtime/pg/"
else
  sudo bash "$SELF_DIR/../embedded-pg/assemble_embedded_pg.sh" \
    "$WORK_DIR/rootfs/opt/agentx" "$PG_MAJOR"
fi
# 2026-08-05 复审修复（P1 续）：postgres 二进制检测兼容两种布局——
# assemble 布局（usr/lib/postgresql/MAJ/bin/postgres）+ PG_RUNTIME 扁平布局（bin/postgres）。
# 旧检测只查 assemble 布局 → PG_RUNTIME 扁平布局 glob 不匹配 → 误炸。
if ls "$WORK_DIR"/rootfs/opt/agentx/runtime/pg/usr/lib/postgresql/*/bin/postgres >/dev/null 2>&1 \
   || [ -x "$WORK_DIR/rootfs/opt/agentx/runtime/pg/bin/postgres" ]; then
  echo "  [4pg] embedded PG bundle OK（daemon 记忆/IM 历史/Office 共一套 PG binary）"
else
  echo "ERR: [4pg] embedded PG bundle 缺 postgres 二进制（assemble 失败 + PG_RUNTIME 非扁平布局）" >&2
  exit 1
fi
# 2026-08-05 事故修复：office-suite-api 默认 pg_bin_dir = /opt/agentx/runtime/pg/bin，
# 但 assemble 产物布局是 usr/lib/postgresql/MAJ/bin/。建 bin 软链桥接默认路径
# （office-suite-api 代码层另有 resolve_office_pg_bin_dir glob 自愈兜底·双保险），
# 否则桌面 ISO 首装 initdb 找不到 → 嵌入式 PG spawn 失败 → office 503 fail-closed。
# 2026-08-05 复审修复（P1）：PG_RUNTIME 分支若走扁平布局（$PG_RUNTIME/bin/initdb
# 直接在根目录），cp 后 rootfs 只有 runtime/pg/bin/ 没有 usr/lib/postgresql/MAJ/bin/
# → 软链循环 glob 不匹配 → 软链永远建不了 → 静默失败 → 首装 503。
# 软链循环后加 fail-closed 验证 bin/initdb 可执行（覆盖两种布局），不再静默。
for _pgbin in "$WORK_DIR"/rootfs/opt/agentx/runtime/pg/usr/lib/postgresql/*/bin; do
  if [ -x "$_pgbin/initdb" ]; then
    _pgmaj="$(basename "$(dirname "$_pgbin")")"
    sudo ln -sfn "usr/lib/postgresql/$_pgmaj/bin" \
      "$WORK_DIR/rootfs/opt/agentx/runtime/pg/bin"
    echo "  [4pg] bin 软链 → usr/lib/postgresql/$_pgmaj/bin（office-suite-api 默认路径桥接）"
    break
  fi
done
# fail-closed：软链循环后 bin/initdb 必须可执行（PG_RUNTIME 扁平布局 cp 后已就位；
# assemble 布局由上面软链桥接）。缺失即 503 根因，必须炸烤盘不再静默。
if [ ! -x "$WORK_DIR/rootfs/opt/agentx/runtime/pg/bin/initdb" ]; then
  echo "ERR: [4pg] bin/initdb 不可执行（软链建不了 + PG_RUNTIME 非扁平布局）— refuse bake" >&2
  exit 1
fi
echo "  [4pg] bin/initdb 可执行 OK（软链或 PG_RUNTIME 扁平布局兜底）"

echo "=== [5] 用户 agentx / SSH / gdm autologin / graphical ==="
sudo mount --bind /proc "$WORK_DIR/rootfs/proc"
sudo mount --bind /sys "$WORK_DIR/rootfs/sys"
sudo mount --bind /dev "$WORK_DIR/rootfs/dev"
sudo chroot "$WORK_DIR/rootfs" /bin/sh -eux -c '
  getent group agentx >/dev/null || groupadd -g 1000 agentx
  getent passwd agentx >/dev/null || \
    useradd -u 1000 -g agentx -m -d /home/agentx -s /bin/bash \
      -G sudo,video,render,audio,plugdev,netdev -c "AgentOS X" agentx
  echo "root:agentx" | chpasswd
  echo "agentx:agentx" | chpasswd
  usermod -U root || true
  usermod -U agentx || true
  # hostname 禁止烤成宿主机名（乱码/脏数据根因之一）
  echo agentos-x > /etc/hostname
  hostname agentos-x || true
  grep -q agentos-x /etc/hosts || printf "127.0.1.1\\tagentos-x\\n" >> /etc/hosts
  mkdir -p /etc/ssh/sshd_config.d
  printf "%s\\n" \
    "# AgentOS X Desktop product remote access" \
    "PasswordAuthentication yes" \
    "KbdInteractiveAuthentication yes" \
    "PermitRootLogin yes" \
    "PubkeyAuthentication yes" \
    "UsePAM yes" \
    > /etc/ssh/sshd_config.d/99-agentos-x-ssh.conf
  chmod 644 /etc/ssh/sshd_config.d/99-agentos-x-ssh.conf
  # SSH: try both names; at least one must succeed (Desktop 远程排障)
  if ! systemctl enable ssh.service 2>/dev/null && ! systemctl enable sshd.service 2>/dev/null; then
    echo "ERR: [5] systemctl enable ssh/sshd failed" >&2
    exit 1
  fi
  mkdir -p /opt/agentx /home/agentx /etc/agentx /var/lib/agentx
  # 2026-08-05 事故修复：office-suite-api 以 agentx 身份写 /etc/agentx/office.key
  # 和 /var/lib/agentx/office-enc（gocryptfs vault）；烤盘早期 sudo 建 /etc/agentx 为
  # root:root，且 /var/lib/agentx 未建 → agentx 无权写 → gocryptfs 挂载 503。补建 + chown。
  chown -R agentx:agentx /opt/agentx /home/agentx /etc/agentx /var/lib/agentx

  systemctl disable systemd-networkd.service 2>/dev/null || true
  # 产品硬门禁：关键服务 enable 失败必须炸烤盘（禁止 || true 吞掉）
  systemctl enable NetworkManager.service \
    || { echo "ERR: [5] enable NetworkManager.service failed" >&2; exit 1; }
  systemctl enable systemd-resolved.service \
    || { echo "ERR: [5] enable systemd-resolved.service failed" >&2; exit 1; }
  systemctl enable systemd-timesyncd.service \
    || { echo "ERR: [5] enable systemd-timesyncd.service failed" >&2; exit 1; }
  systemctl enable agentos-session-brand.service 2>/dev/null || true
  # seed reasonable timezone if unset (user can change in Settings)
  if [ ! -e /etc/localtime ] || [ -L /etc/localtime ]; then
    ln -sfn /usr/share/zoneinfo/Asia/Shanghai /etc/localtime 2>/dev/null || true
    echo Asia/Shanghai >/etc/timezone 2>/dev/null || true
  fi
  # agentx-api = native IPC (LLM 配置 UI 等) · 禁止再为「去 web」而 disable
  if [ -x /usr/local/bin/agentx-api ]; then
    systemctl enable agentx-api.service \
      || { echo "ERR: [5] enable agentx-api.service failed" >&2; exit 1; }
  else
    echo "ERR: [5] agentx-api binary missing but required for Desktop native UI" >&2
    exit 1
  fi
  systemctl enable agentx-daemon.service \
    || { echo "ERR: [5] enable agentx-daemon.service failed" >&2; exit 1; }
  systemctl enable agentx-autoinstall.service \
    || { echo "ERR: [5] enable agentx-autoinstall.service failed" >&2; exit 1; }
  # office vault prepare（FIXPLAN A2）+ office-suite-api
  if [ -x /usr/local/bin/agentos-office-vault-prepare ] \
     && [ -f /etc/systemd/system/agentos-office-vault-prepare.service ]; then
    systemctl enable agentos-office-vault-prepare.service \
      || { echo "ERR: [5] enable agentos-office-vault-prepare.service failed" >&2; exit 1; }
  fi
  # Office local trust oneshot (root-only token; SSH agentx cannot read)
  if [ -x /usr/local/bin/agentos-office-local-trust-generate ] \
     && [ -f /etc/systemd/system/agentos-office-local-trust.service ]; then
    systemctl enable agentos-office-local-trust.service \
      || { echo "ERR: [5] enable agentos-office-local-trust.service failed" >&2; exit 1; }
  fi
  # office-suite-api：二进制已进盘则 enable 失败必须炸（禁止 || true 吞掉）
  if [ -x /usr/local/bin/office-suite-api ]; then
    systemctl enable office-suite-api.service \
      || { echo "ERR: [5] enable office-suite-api.service failed" >&2; exit 1; }
  else
    echo "ERR: [5] office-suite-api binary missing" >&2
    exit 1
  fi
  # vault 目录 + key 属主双保险（与 prepare unit 同口径）
  mkdir -p /var/lib/agentx/office-enc /etc/agentx
  chown -R agentx:agentx /var/lib/agentx 2>/dev/null || true
  # /etc/agentx: agentx 可读目录，但 trust token 必须保持 root:root 0400（禁止 chown -R）
  chown root:root /etc/agentx 2>/dev/null || true
  chmod 755 /etc/agentx 2>/dev/null || true
  if [ -f /etc/agentx/office.key ]; then
    chown agentx:agentx /etc/agentx/office.key
    chmod 0600 /etc/agentx/office.key
  fi
  # re-assert trust files if present (never agentx-readable)
  for _tf in /etc/agentx/office_local_trust.token /etc/agentx/office_local_trust.env; do
    if [ -f "$_tf" ]; then
      chown root:root "$_tf"
      chmod 400 "$_tf"
    fi
  done
  systemctl enable agentx-notify-poll.timer 2>/dev/null || true
  # 不默认 deny-all 防火墙（保证 :22）
  systemctl disable agentx-firewall.service 2>/dev/null || true
  systemctl mask agentx-firewall.service 2>/dev/null || true
  if ! systemctl enable gdm.service 2>/dev/null && ! systemctl enable gdm3.service 2>/dev/null; then
    echo "ERR: [5] enable gdm.service/gdm3.service failed" >&2
    exit 1
  fi
  systemctl set-default graphical.target \
    || { echo "ERR: [5] set-default graphical.target failed" >&2; exit 1; }
  # SSH host keys at bake (install path also regenerates) — 无 key 时 ssh.service 循环 FAILED
  command -v ssh-keygen >/dev/null 2>&1 && ssh-keygen -A 2>/dev/null || true
  # 产品不默认 snap 商店；mask 避免 snapd/seeded 刷 FAILED（现场截图）
  for _snapu in snapd.service snapd.socket snapd.seeded.service snapd.failure.service; do
    systemctl disable "$_snapu" 2>/dev/null || true
    systemctl mask "$_snapu" 2>/dev/null || true
  done
  # wpa_supplicant：禁止 mask。NM 经 D-Bus 激活它；mask 会导致
  # mask 会导致 supplicant interface 初始化失败 → Wi-Fi 卡在 unavailable、无法扫描。
  # 不 enable 独立 multi-user wants 即可；保持 unit 可被 D-Bus 拉起。
  systemctl unmask wpa_supplicant.service 2>/dev/null || true
  systemctl disable wpa_supplicant.service 2>/dev/null || true
  # notify：只 enable timer，禁止 enable service@multi-user
  systemctl disable agentx-notify-poll.service 2>/dev/null || true
  rm -f /etc/systemd/system/multi-user.target.wants/agentx-notify-poll.service 2>/dev/null || true
  # boot-commit：仅装盘后有 /etc/agentos-x/installed 才跑（unit ConditionPathExists）
  mkdir -p /var/lib/agentos-state /etc/agentx /etc/agentos-x /boot/efi/EFI/agentos 2>/dev/null || true

  # GDM 自动登录 agentx + 钉死产品会话 agentos-x（非 ubuntu.desktop）
  mkdir -p /etc/gdm3 /var/lib/AccountsService/users
  if [ -f /etc/gdm3/custom.conf ]; then
    sed -i "s/^# *AutomaticLoginEnable.*/AutomaticLoginEnable=true/" /etc/gdm3/custom.conf || true
    sed -i "s/^# *AutomaticLogin *=.*/AutomaticLogin=agentx/" /etc/gdm3/custom.conf || true
    sed -i "s/^AutomaticLoginEnable=.*/AutomaticLoginEnable=true/" /etc/gdm3/custom.conf || true
    sed -i "s/^AutomaticLogin=.*/AutomaticLogin=agentx/" /etc/gdm3/custom.conf || true
    grep -q "^AutomaticLoginEnable=" /etc/gdm3/custom.conf || \
      printf "\\n[daemon]\\nAutomaticLoginEnable=true\\nAutomaticLogin=agentx\\nWaylandEnable=true\\n" >> /etc/gdm3/custom.conf
    grep -q "^AutomaticLogin=" /etc/gdm3/custom.conf || \
      printf "AutomaticLogin=agentx\\n" >> /etc/gdm3/custom.conf
    grep -q "^WaylandEnable=" /etc/gdm3/custom.conf || \
      printf "WaylandEnable=true\\n" >> /etc/gdm3/custom.conf
  else
    printf "[daemon]\\nAutomaticLoginEnable=true\\nAutomaticLogin=agentx\\nWaylandEnable=true\\n" \
      > /etc/gdm3/custom.conf
  fi
  # AccountsService: Session=agentos-x (GDM default session pin)
  printf "%s\\n" \
    "[User]" \
    "Session=agentos-x" \
    "XSession=agentos-x" \
    "SystemAccount=false" \
    > /var/lib/AccountsService/users/agentx
  chmod 644 /var/lib/AccountsService/users/agentx
  # dmrc fallback if AccountsService ignored
  mkdir -p /home/agentx
  printf "%s\\n" "[Desktop]" "Session=agentos-x" > /home/agentx/.dmrc
  chown agentx:agentx /home/agentx/.dmrc 2>/dev/null || true
'
for m in dev sys proc; do sudo umount -lf "$WORK_DIR/rootfs/$m" 2>/dev/null || true; done

echo "=== [5a] Desktop systemd enable 硬门禁（wants + default.target）==="
# 与 install-to-disk 共用 assert-desktop-systemd-enable.sh；缺 wants 禁止进 [7] squash
_ASSERT_SYS="$SELF_DIR/assert-desktop-systemd-enable.sh"
if [ ! -f "$_ASSERT_SYS" ]; then
  echo "ERR: missing $_ASSERT_SYS" >&2
  exit 1
fi
ROOTFS="$WORK_DIR/rootfs" bash "$_ASSERT_SYS" assert \
  || { echo "ERR: [5a] Desktop systemd enable assert FAIL — refuse bake" >&2; exit 1; }
echo "  [OK]   [5a] DESKTOP_SYSTEMD_ENABLE_PASS"

echo "=== [5b] GNOME favorites / 产品启动器（FINAL 01 底栏信息架构）==="
# dconf user defaults for agentx
sudo mkdir -p "$WORK_DIR/rootfs/etc/dconf/db/local.d" \
  "$WORK_DIR/rootfs/etc/dconf/profile" \
  "$WORK_DIR/rootfs/usr/share/glib-2.0/schemas"
sudo tee "$WORK_DIR/rootfs/etc/dconf/profile/user" >/dev/null <<'EOF'
user-db:user
system-db:local
EOF
sudo tee "$WORK_DIR/rootfs/etc/dconf/db/local.d/00-agentos-desktop" >/dev/null <<'EOF'
[org/gnome/shell]
# FINAL 01 bottom dock five keys (agentos-* monochrome wrappers preferred)
favorite-apps=['agentos-files.desktop', 'agentos-talk.desktop', 'agentos-settings.desktop', 'agentos-browser.desktop', 'agentos-term.desktop']

[org/gnome/shell/extensions/dash-to-dock]
dock-position='BOTTOM'
extend-height=false
dock-fixed=true
show-trash=false
show-mounts=false
show-show-apps-button=false
show-running=false
show-favorites=true
always-center-icons=true
dash-max-icon-size=48
autohide=false
intellihide=false
transparency-mode='FIXED'
background-opacity=0.72
multi-monitor=true
disable-overview-on-startup=true

[org/gnome/desktop/background]
# 出厂即显品牌壁纸（与 90_agentos-desktop.gschema.override 同值，禁双轨）
picture-uri='file:///usr/share/backgrounds/agentos/agentos-default.svg'
picture-uri-dark='file:///usr/share/backgrounds/agentos/agentos-default.svg'
picture-options='zoom'
primary-color='#1D1D1F'
secondary-color='#1D1D1F'
color-shading-type='solid'

[org/gnome/desktop/interface]
color-scheme='prefer-dark'
font-name='Cantarell 11'
document-font-name='Cantarell 11'
monospace-font-name='DejaVu Sans Mono 11'
gtk-theme='Yaru-dark'
icon-theme='Yaru'

# 快捷键体系 v1 应用启动层 L3（docs/design/AGENTOS_X_快捷键体系_2026-08-04.md §2/§4）
# relocatable custom-keybindings 只能 dconf 层落；wm show-desktop 在 gschema override 层
[org/gnome/settings-daemon/plugins/media-keys]
custom-keybindings=['/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/custom0/', '/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/custom1/', '/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/custom2/', '/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/custom3/']

[org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/custom0]
name='Files'
command='nautilus'
binding='<Super>e'

[org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/custom1]
name='Browser'
command='agentos-browser'
binding='<Super>b'

[org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/custom2]
name='Settings'
command='agentos-settings'
binding='<Super>i'

[org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/custom3]
name='IM Talk'
command='agentos-talk'
binding='<Super><Shift>m'
EOF

# 登录后跑产品化脚本（底栏/字体/关 Ubuntu 垃圾 autostart）
sudo install -D -m 755 "$SELF_DIR/agentos-desktop-productize.sh" \
  "$WORK_DIR/rootfs/usr/local/bin/agentos-desktop-productize"
if [ -f "$SELF_DIR/agentos-sync-user-locale.sh" ]; then
  sudo install -D -m 755 "$SELF_DIR/agentos-sync-user-locale.sh" \
    "$WORK_DIR/rootfs/usr/local/bin/agentos-sync-user-locale"
fi
sudo tee "$WORK_DIR/rootfs/etc/xdg/autostart/agentos-desktop-productize.desktop" >/dev/null <<'EOF'
[Desktop Entry]
Type=Application
Name=AgentOS Desktop Productize
Exec=/usr/local/bin/agentos-desktop-productize
X-GNOME-Autostart-enabled=true
OnlyShowIn=GNOME;
EOF

# fontconfig 全局优先 Noto CJK（zenity/GTK 不走 GNOME 设置时仍可读中文）
sudo mkdir -p "$WORK_DIR/rootfs/etc/fonts/conf.d"
sudo tee "$WORK_DIR/rootfs/etc/fonts/conf.d/64-agentos-cjk.conf" >/dev/null <<'FCEOF'
<?xml version="1.0"?>
<!DOCTYPE fontconfig SYSTEM "fonts.dtd">
<fontconfig>
  <alias>
    <family>sans-serif</family>
    <prefer>
      <family>Noto Sans CJK SC</family>
      <family>Noto Sans CJK TC</family>
      <family>Noto Sans</family>
    </prefer>
  </alias>
  <alias>
    <family>serif</family>
    <prefer>
      <family>Noto Serif CJK SC</family>
    </prefer>
  </alias>
  <alias>
    <family>monospace</family>
    <prefer>
      <family>Noto Sans Mono CJK SC</family>
      <family>Noto Sans Mono</family>
    </prefer>
  </alias>
</fontconfig>
FCEOF
# compile dconf if tool present in rootfs
sudo mount --bind /proc "$WORK_DIR/rootfs/proc"
sudo chroot "$WORK_DIR/rootfs" /bin/sh -c 'command -v dconf >/dev/null && dconf update || true' || true
sudo umount -lf "$WORK_DIR/rootfs/proc" 2>/dev/null || true

# autostart AgentX hint REMOVED（2026-08-06）：墓碑入口已摘，就绪通知无对象。

echo "=== [6] MOTD ==="
sudo tee "$WORK_DIR/rootfs/etc/motd" >/dev/null <<'MOTD'
AgentOS X Desktop (AgentOS-manufactured desktop base)

SSH (product default · change after first login):
  ssh agentx@<this-host-ip>   password: agentx
  ssh root@<this-host-ip>     password: agentx

Native UI: agentos-settings / agentos-llm-config / agentnet-im-app (no HTML shell)
Brand mark: /usr/share/agentos-x/brand/desktop/mark-flat-512.png
COSMIC is NOT the product desktop base.
MOTD

echo "=== [6b] 镜像质量：顶层 / 与 /etc 必须 root:root 755（非「宇特殊」）==="
# mksquashfs 会保留 rootfs 顶层 owner；若 bake 宿主机/umask 导致 uid 漂移，装盘后 / 与 /etc 错主。
sudo chown root:root "$WORK_DIR/rootfs" "$WORK_DIR/rootfs/etc"
sudo chmod 755 "$WORK_DIR/rootfs" "$WORK_DIR/rootfs/etc"
_own_root="$(sudo stat -c '%U:%G %a' "$WORK_DIR/rootfs" 2>/dev/null || true)"
_own_etc="$(sudo stat -c '%U:%G %a' "$WORK_DIR/rootfs/etc" 2>/dev/null || true)"
echo "  rootfs /   → $_own_root"
echo "  rootfs /etc → $_own_etc"
case "$_own_root" in
  root:root\ 755|root:root\ 555) ;;
  *) echo "ERR: squashfs 顶层 / 必须 root:root 且模式宜 755，实际：$_own_root" >&2; exit 1 ;;
esac
case "$_own_etc" in
  root:root\ 755|root:root\ 555) ;;
  *) echo "ERR: squashfs 顶层 /etc 必须 root:root 且模式宜 755，实际：$_own_etc" >&2; exit 1 ;;
esac

echo "=== [6d] tip 封盘门禁（事实源=git tip · 禁止再合 OTA tar 盖盘）==="
# 事故 2026-07-21：tip 已 install-all-ui @ f48e4ab (shell-chrome 0.5.5)，
# [6d] 再 apply-ota-package 把 OTA 包内旧 Sources@2948127 (0.5.4) 盖回去。
# 正确双轨：tip → 打 OTA（已装盘升级）与 tip → 烤 ISO（新装）各走一次装配；
# ISO bake **不再**把 OTA tar 当二次事实源解包进 rootfs。
# apply-ota-package-into-rootfs.sh 已删除（v2.2 tip-only）；禁止 bake 再合 OTA tar。
export AGENTOS_RUNTIME_VERSION="${AGENTOS_RUNTIME_VERSION:-}"
if [ -n "${AGENTOS_RUNTIME_VERSION}" ]; then
  echo "$AGENTOS_RUNTIME_VERSION" | sudo tee "$WORK_DIR/rootfs/opt/agentx/runtime.version" >/dev/null
  echo "$AGENTOS_RUNTIME_VERSION" | sudo tee "$WORK_DIR/rootfs/opt/agentx/version" >/dev/null
fi
_AX_TIP=""
_SRC_TIP=""
if [ -d "$BUILD_DIR/.git" ] || [ -f "$BUILD_DIR/.git" ]; then
  _AX_TIP="$(git -C "$BUILD_DIR" rev-parse HEAD 2>/dev/null || true)"
fi
if [ -n "${AGENTOS_SOURCES:-}" ] && { [ -d "$AGENTOS_SOURCES/.git" ] || [ -f "$AGENTOS_SOURCES/.git" ]; }; then
  _SRC_TIP="$(git -C "$AGENTOS_SOURCES" rev-parse HEAD 2>/dev/null || true)"
fi
sudo mkdir -p "$WORK_DIR/rootfs/etc/agentx"
{
  echo "fact_source=tip"
  echo "bake_policy=no_ota_tar_reapply"
  echo "agentos_x_tip=${_AX_TIP:-unknown}"
  echo "sources_tip=${_SRC_TIP:-unknown}"
  echo "runtime_version=${AGENTOS_RUNTIME_VERSION:-}"
  echo "sealed_at=$(date -u +%Y-%m-%dT%H:%M:%SZ)"
} | sudo tee "$WORK_DIR/rootfs/etc/agentx/bake-tip.manifest" >/dev/null
# Tip-assembled product surface must already be present (from earlier bake steps)
for _need in \
  /usr/local/bin/agentx \
  /usr/local/bin/agentx-api \
  /usr/local/lib/agentos-x/privileged-settings \
  /opt/agentos-control-center/bin/agentos-control-center \
  /usr/share/agentos-x/ui/shell-chrome-gnome \
  /etc/agentx/bake-tip.manifest
do
  if ! sudo test -e "$WORK_DIR/rootfs$_need" && ! sudo test -L "$WORK_DIR/rootfs$_need" && ! sudo test -d "$WORK_DIR/rootfs$_need"; then
    echo "ERR: tip seal gate MISS: $_need (must be installed from tip earlier in bake)" >&2
    exit 1
  fi
done
# settings-panel-system-ota REMOVED in v2.2 — refuse if legacy helpers leaked back in
for _banned in \
  /usr/local/bin/agentos-ota-status \
  /usr/local/bin/agentos-ota-check \
  /usr/local/bin/agentos-ota-apply \
  /usr/local/lib/agentos/ui/settings-panel-system-ota
do
  if sudo test -e "$WORK_DIR/rootfs$_banned" || sudo test -L "$WORK_DIR/rootfs$_banned"; then
    echo "ERR: legacy tar OTA helper leaked into ISO: $_banned (retired in v2.2, see DESIGN doc)" >&2
    exit 1
  fi
done
# Refuse accidental re-entry: if someone set FORCE_OTA_TAR_INTO_ISO=1, hard fail (explicit ban)
if [ "${FORCE_OTA_TAR_INTO_ISO:-0}" = "1" ]; then
  echo "ERR: FORCE_OTA_TAR_INTO_ISO=1 forbidden — tip is sole fact source for ISO content" >&2
  exit 1
fi
echo "  [6d] tip seal OK agentos-x=${_AX_TIP:-?} sources=${_SRC_TIP:-?} runtime=${AGENTOS_RUNTIME_VERSION:-unset}"

echo "=== [6e] setuid/sudoers 硬门禁（禁止 agentx 拥有 sudo/pkexec）==="
# Linux chown of setuid binaries CLEARS the setuid bit. Agents that chown -R agentx
# over iso-bake/work/*/rootfs destroy the image. Fail bake hard; optional REPAIR once.
SETUID_ASSERT="${SETUID_ASSERT:-$SELF_DIR/assert-rootfs-setuid.sh}"
if [ ! -f "$SETUID_ASSERT" ]; then
  echo "ERR: missing $SETUID_ASSERT" >&2
  exit 1
fi
# Repair if previous agent ops wrecked ownership, then assert (still fail if irreparable)
sudo -E env ROOTFS="$WORK_DIR/rootfs" REPAIR=1 bash "$SETUID_ASSERT"
sudo -E env ROOTFS="$WORK_DIR/rootfs" REPAIR=0 bash "$SETUID_ASSERT"
# product data must remain agentx after repair
# 2026-08-05 复审修复（P2）：去掉 || true fail-open——chown 失败必须炸烤盘不再静默
# （否则 [6e] 到 [5-office-perm-final] 之间若其他步骤失败，rootfs 属主仍是错的）。
if sudo test -d "$WORK_DIR/rootfs/opt/agentx"; then
  sudo chown -R agentx:agentx "$WORK_DIR/rootfs/opt/agentx" \
    || { echo "ERR: [6e] chown /opt/agentx agentx FAIL" >&2; exit 1; }
fi
if sudo test -d "$WORK_DIR/rootfs/home/agentx"; then
  sudo chown -R agentx:agentx "$WORK_DIR/rootfs/home/agentx" \
    || { echo "ERR: [6e] chown /home/agentx agentx FAIL" >&2; exit 1; }
fi
echo "  [6e] setuid/sudoers PASS"

echo "=== [6c] 装盘 seed：内核/initrd 写入 squashfs 内（mksquashfs -e boot 后装盘仍可取）==="
# ISO live 用 iso/boot/vmlinuz；装盘 rsync 拿不到 -e boot 排除的 /boot，故 seed 进产品路径。
KVER=$(ls "$WORK_DIR/rootfs/boot/vmlinuz-"* 2>/dev/null | head -1 | sed 's/.*vmlinuz-//')
if [ -z "$KVER" ]; then
  echo "ERR: rootfs 无 /boot/vmlinuz-*，无法 seed install-boot" >&2
  exit 1
fi
sudo install -d -m 755 "$WORK_DIR/rootfs/usr/lib/agentos-x/install-boot"
sudo cp -a "$WORK_DIR/rootfs/boot/vmlinuz-$KVER" \
  "$WORK_DIR/rootfs/usr/lib/agentos-x/install-boot/vmlinuz"
sudo cp -a "$WORK_DIR/rootfs/boot/vmlinuz-$KVER" \
  "$WORK_DIR/rootfs/usr/lib/agentos-x/install-boot/vmlinuz-$KVER"
if [ -f "$WORK_DIR/rootfs/boot/initrd.img-$KVER" ]; then
  sudo cp -a "$WORK_DIR/rootfs/boot/initrd.img-$KVER" \
    "$WORK_DIR/rootfs/usr/lib/agentos-x/install-boot/initrd.img"
  sudo cp -a "$WORK_DIR/rootfs/boot/initrd.img-$KVER" \
    "$WORK_DIR/rootfs/usr/lib/agentos-x/install-boot/initrd.img-$KVER"
elif [ -f "$WORK_DIR/rootfs/boot/initrd.img" ]; then
  sudo cp -a "$WORK_DIR/rootfs/boot/initrd.img" \
    "$WORK_DIR/rootfs/usr/lib/agentos-x/install-boot/initrd.img"
else
  echo "ERR: rootfs 无 initrd，无法 seed install-boot" >&2
  exit 1
fi
printf '%s\n' "$KVER" | sudo tee "$WORK_DIR/rootfs/usr/lib/agentos-x/install-boot/KVER" >/dev/null
sudo chown -R root:root "$WORK_DIR/rootfs/usr/lib/agentos-x/install-boot"
sudo chmod 644 "$WORK_DIR/rootfs/usr/lib/agentos-x/install-boot/"* 2>/dev/null || true
echo "  install-boot seed kver=$KVER"

echo "=== [7r] recovery.squashfs（产品装盘硬依赖 · fail-closed）==="
# install-to-disk 硬依赖 agentos/recovery.squashfs 或 install-boot/recovery.squashfs
# 禁止放进 iso/live/*.squashfs：live-boot 会叠层 upper 盖掉 filesystem 的 /etc/passwd
# （2026-07-28 QEMU：live 只见 recovery 用户库 → 装后无 agentx/sshd）
# 不得仅 WARN 后出盘（x.0.3-test 实测：缺 recovery → wipe 后 die → 无启动项）
_RECOVERY_OUT_DIR="$WORK_DIR/recovery-out"
_RECOVERY_SQUASH="$_RECOVERY_OUT_DIR/recovery.squashfs"
sudo rm -rf "$_RECOVERY_OUT_DIR"
mkdir -p "$_RECOVERY_OUT_DIR"
_RECOVERY_BUILDER="$SELF_DIR/../recovery/build-recovery-image.sh"
_RECOVERY_ENTRY="$SELF_DIR/../recovery/recovery-entry.sh"
_RECOVERY_KEY_DIR="$WORK_DIR/recovery-keys"
mkdir -p "$_RECOVERY_KEY_DIR"
if [ ! -f "$_RECOVERY_KEY_DIR/rauc-cert.pem" ] || [ ! -f "$_RECOVERY_KEY_DIR/rauc-key.pem" ]; then
  # 烤盘用临时自签 key（仅签 recovery 镜像；产品 OTA 不走 RAUC）
  openssl req -x509 -newkey rsa:2048 -nodes -days 3650 \
    -keyout "$_RECOVERY_KEY_DIR/rauc-key.pem" \
    -out "$_RECOVERY_KEY_DIR/rauc-cert.pem" \
    -subj "/CN=AgentOS-X-Recovery-Bake/O=AgentNet/" 2>/dev/null \
    || { echo "ERR: [7r] openssl gen recovery key failed" >&2; exit 1; }
fi
if [ ! -f "$_RECOVERY_BUILDER" ] || [ ! -f "$_RECOVERY_ENTRY" ]; then
  echo "ERR: [7r] missing recovery builder/entry: $_RECOVERY_BUILDER / $_RECOVERY_ENTRY" >&2
  exit 1
fi
if ! bash "$_RECOVERY_BUILDER" \
  --output-dir "$_RECOVERY_OUT_DIR" \
  --recovery-entry "$_RECOVERY_ENTRY" \
  --key-dir "$_RECOVERY_KEY_DIR" \
  --version "${AGENTOS_RUNTIME_VERSION:-x.0.3-test}" \
  --edition desktop; then
  echo "ERR: [7r] build-recovery-image.sh failed — refuse ISO without recovery.squashfs" >&2
  exit 1
fi
if [ ! -s "$_RECOVERY_SQUASH" ]; then
  echo "ERR: [7r] recovery.squashfs missing/empty after build: $_RECOVERY_SQUASH" >&2
  exit 1
fi
_rsz=$(stat -c%s "$_RECOVERY_SQUASH" 2>/dev/null || stat -f%z "$_RECOVERY_SQUASH")
if [ "${_rsz:-0}" -lt 1048576 ]; then
  echo "ERR: [7r] recovery.squashfs too small (${_rsz}) — refuse" >&2
  exit 1
fi
# seed 进 rootfs install-boot（装盘 resolve 回退路径）
sudo install -D -m 644 "$_RECOVERY_SQUASH" \
  "$WORK_DIR/rootfs/usr/lib/agentos-x/install-boot/recovery.squashfs"
# ISO 介质：/agentos/ 而非 /live/ —— live-boot 会叠 /live/*.squashfs
# recovery 作 upper 会盖掉 filesystem 的 passwd（无 agentx/sshd）→ 装后 gdm/ssh 全滅
sudo install -d -m 755 "$WORK_DIR/iso/agentos" "$WORK_DIR/iso/live"
sudo install -D -m 644 "$_RECOVERY_SQUASH" \
  "$WORK_DIR/iso/agentos/recovery.squashfs"
# 确保 live/ 内无 recovery.squashfs 残留（旧 work 复用时）
sudo rm -f "$WORK_DIR/iso/live/recovery.squashfs"
echo "  [7r] recovery.squashfs=${_rsz}B → install-boot + iso/agentos/ (not live/ stack)"

echo "=== [7] squashfs ==="
# 铁律（2026-07-21 双事故）：
# 1) mksquashfs 前必须卸掉 chroot bind。仍挂 host /proc → 扫 kcore(~128T) 静默挂死数小时。
# 2) 卸挂后必须保留空目录 /dev /proc /sys /run 进 squash。
#    禁止 -e proc/sys/dev/run（会整目录剔除）→ 装盘后 pivot 报
#    「mounting /dev on /root/dev failed: No such file or directory」→ kernel panic kill init。
for m in rootfs/dev/pts rootfs/dev rootfs/sys rootfs/proc rootfs/run; do
  sudo umount -lf "$WORK_DIR/$m" 2>/dev/null || true
done
if mount 2>/dev/null | grep -F "$WORK_DIR/rootfs" | grep -E "proc|sysfs|devtmpfs|devpts|tmpfs" >/dev/null; then
  echo "ERR: [7] rootfs still has host binds after umount — refuse mksquashfs" >&2
  mount | grep -F "$WORK_DIR/rootfs" || true
  exit 1
fi
# 空挂载点目录必须存在（装盘/initramfs pivot 依赖）
sudo install -d -m 755 \
  "$WORK_DIR/rootfs/dev" \
  "$WORK_DIR/rootfs/proc" \
  "$WORK_DIR/rootfs/sys" \
  "$WORK_DIR/rootfs/run" \
  "$WORK_DIR/rootfs/tmp"
# 最小节点：无 console 时部分 init 会找不到 /dev/console
if [ ! -e "$WORK_DIR/rootfs/dev/console" ]; then
  sudo mknod -m 600 "$WORK_DIR/rootfs/dev/console" c 5 1 2>/dev/null || true
fi
if [ ! -e "$WORK_DIR/rootfs/dev/null" ]; then
  sudo mknod -m 666 "$WORK_DIR/rootfs/dev/null" c 1 3 2>/dev/null || true
fi
if [ ! -e "$WORK_DIR/rootfs/dev/zero" ]; then
  sudo mknod -m 666 "$WORK_DIR/rootfs/dev/zero" c 1 5 2>/dev/null || true
fi
if [ ! -e "$WORK_DIR/rootfs/dev/tty" ]; then
  sudo mknod -m 666 "$WORK_DIR/rootfs/dev/tty" c 5 0 2>/dev/null || true
fi
# 再次钉死顶层 owner（install-boot 等步骤后）— 仅顶层，禁止 chown -R 整棵 rootfs
sudo chown root:root "$WORK_DIR/rootfs" "$WORK_DIR/rootfs/etc"
sudo chmod 755 "$WORK_DIR/rootfs" "$WORK_DIR/rootfs/etc"
# [5-office-perm-final] 0460b3a 续：四目录全钉 agentx 可写（消除潜在风险点·2026-08-05 复审）
# - /etc/agentx/office.key + /etc/agentx/office/license.dat → office-suite-api(agentx) 写
# - /var/lib/agentx vault → gocryptfs 挂载点(agentx) 写
# - /opt/agentx → daemon(agentx) 写 agent-status.json/llm_routing.json/evidence/
# - /home/agentx → 用户 home(gdm autologin agentx) 写
# [5] 已 chown，但后续 tip seal / productize 以 root 再写 → 目录被冲回 root:root，
# 首装 503 / 状态写不了。mksquashfs 前最后一次钉 agentx 可写（四目录全覆盖·
# 不再只钉 /etc/agentx + /var/lib/agentx——/opt/agentx + /home/agentx 同样可能被冲）。
echo "=== [5-office-perm-final] /etc/agentx + /var/lib/agentx + /opt/agentx + /home/agentx → agentx ==="
sudo mkdir -p "$WORK_DIR/rootfs/etc/agentx/office" "$WORK_DIR/rootfs/var/lib/agentx" \
              "$WORK_DIR/rootfs/opt/agentx" "$WORK_DIR/rootfs/home/agentx"
sudo chown -R agentx:agentx \
  "$WORK_DIR/rootfs/etc/agentx" \
  "$WORK_DIR/rootfs/var/lib/agentx" \
  "$WORK_DIR/rootfs/opt/agentx" \
  "$WORK_DIR/rootfs/home/agentx" \
  || { echo "ERR: [5-office-perm-final] chown agentx FAIL" >&2; exit 1; }
for _d in etc/agentx etc/agentx/office var/lib/agentx opt/agentx home/agentx; do
  _own="$(sudo stat -c '%U:%G' "$WORK_DIR/rootfs/$_d" 2>/dev/null || true)"
  echo "  /$_d → $_own"
  case "$_own" in agentx:agentx) ;; *)
    echo "ERR: [5-office-perm-final] /$_d want agentx:agentx got $_own" >&2; exit 1 ;;
  esac
done
# [6e-final] squash 前最后一次 setuid 硬门禁（防 [6e] 之后被 agent chown 毒化 residual/盘）
echo "=== [6e-final] setuid assert immediately before mksquashfs ==="
sudo -E env ROOTFS="$WORK_DIR/rootfs" REPAIR=0 bash "$SETUID_ASSERT" \
  || { echo "ERR: [6e-final] setuid assert FAIL before mksquashfs — refuse squash" >&2; exit 1; }
echo "  [6e-final] setuid PASS"
# 压缩：默认 xz（live 兼容）· -b 1M + 全核；可用 SQUASHFS_COMP=zstd 加速测试盘
# 禁止裸 -comp xz 无 -b/-processors（宇 sda 上曾 ~2h+）
_SQUASH_COMP="${SQUASHFS_COMP:-xz}"
_SQUASH_PROCS="${SQUASHFS_PROCESSORS:-$(nproc 2>/dev/null || echo 4)}"
_SQUASH_EXTRA=()
case "$_SQUASH_COMP" in
  xz)   _SQUASH_EXTRA=(-comp xz -b 1M -Xdict-size 1M) ;;
  zstd) _SQUASH_EXTRA=(-comp zstd -Xcompression-level "${SQUASHFS_ZSTD_LEVEL:-15}" -b 1M) ;;
  gzip) _SQUASH_EXTRA=(-comp gzip -b 1M) ;;
  *)
    echo "ERR: SQUASHFS_COMP=$_SQUASH_COMP unsupported (xz|zstd|gzip)" >&2
    exit 1
    ;;
esac
# 硬闸：空挂载点必须在 rootfs 上（禁止 -e 掉它们）
for _mp in dev proc sys run; do
  if [ ! -d "$WORK_DIR/rootfs/$_mp" ]; then
    echo "ERR: [7] missing mountpoint dir rootfs/$_mp — refuse mksquashfs" >&2
    exit 1
  fi
done
# 硬闸：禁止把仍挂着的虚拟 fs 打进盘（二次确认无 kcore）
if [ -e "$WORK_DIR/rootfs/proc/kcore" ]; then
  echo "ERR: [7] rootfs/proc/kcore still present after umount — refuse mksquashfs" >&2
  exit 1
fi
echo "  mksquashfs comp=$_SQUASH_COMP processors=$_SQUASH_PROCS (exclude boot only; keep empty dev/proc/sys/run)"
# -e boot：内核/initrd 由 [8] 另拷 ISO 介质侧；装盘走 install-boot seed
# 禁止 -e proc/sys/dev/run — 空目录必须进 squash
sudo mksquashfs "$WORK_DIR/rootfs" "$WORK_DIR/iso/live/filesystem.squashfs" \
  "${_SQUASH_EXTRA[@]}" -processors "$_SQUASH_PROCS" \
  -e boot -noappend

echo "=== [7.5ab] optional legacy /install-ab/ media (default SKIP) ==="
if [ "${AGENTOS_BAKE_INCLUDE_LEGACY_AB:-0}" != "1" ]; then
  echo "  skip [7.5ab] (product path does not need /install-ab/; set AGENTOS_BAKE_INCLUDE_LEGACY_AB=1 to assemble)"
else
_AB_ISO_DIR="$WORK_DIR/iso/install-ab"
sudo mkdir -p "$_AB_ISO_DIR/boot-artifacts"
if [ -n "${KVER:-}" ]; then
  sudo cp -a "$WORK_DIR/rootfs/boot/vmlinuz-$KVER" "$_AB_ISO_DIR/boot-artifacts/vmlinuz-$KVER"
  sudo cp -a "$WORK_DIR/rootfs/boot/vmlinuz-$KVER" "$_AB_ISO_DIR/boot-artifacts/vmlinuz"
  if [ -f "$WORK_DIR/rootfs/boot/initrd.img-$KVER" ]; then
    sudo cp -a "$WORK_DIR/rootfs/boot/initrd.img-$KVER" "$_AB_ISO_DIR/boot-artifacts/initrd.img-$KVER"
    sudo cp -a "$WORK_DIR/rootfs/boot/initrd.img-$KVER" "$_AB_ISO_DIR/boot-artifacts/initrd.img"
  fi
  printf '%s\n' "$KVER" | sudo tee "$_AB_ISO_DIR/boot-artifacts/KVER" >/dev/null
else
  echo "  WARN: [7.5ab] KVER not set — skip boot-artifacts" >&2
fi
_AB_VERSION="${AGENTOS_RUNTIME_VERSION:-x.0.3-test}"
printf '%s\n' "$_AB_VERSION" | sudo tee "$_AB_ISO_DIR/boot-artifacts/VERSION" >/dev/null
if [ -n "${KVER:-}" ] && [ -d "$WORK_DIR/rootfs/lib/modules/$KVER" ]; then
  sudo mkdir -p "$_AB_ISO_DIR/boot-artifacts/modules"
  sudo cp -a "$WORK_DIR/rootfs/lib/modules/$KVER" "$_AB_ISO_DIR/boot-artifacts/modules/"
fi
sudo cp -a "$SELF_DIR/edition-profile-desktop.json" "$_AB_ISO_DIR/edition-profile.json"
_RECOVERY_BUILDER="$SELF_DIR/../recovery/build-recovery-image.sh"
_RECOVERY_ENTRY="$SELF_DIR/../recovery/recovery-entry.sh"
if [ -f "$_RECOVERY_BUILDER" ] && [ -f "$_RECOVERY_ENTRY" ]; then
  bash "$_RECOVERY_BUILDER" \
    --output-dir "$_AB_ISO_DIR" \
    --recovery-entry "$_RECOVERY_ENTRY" \
    --key-dir "${_RAUC_KEY_DIR:-$WORK_DIR/rauc-keys}" \
    --version "$_AB_VERSION" \
    --edition desktop 2>/dev/null || \
    echo "  WARN: build-recovery-image.sh failed" >&2
fi
echo "  [7.5ab] legacy install-ab media assembled (non-default)"
fi

echo "=== [8] kernel + initrd（ISO 介质侧 · live / GRUB 安装菜单）==="
# 铁律：GRUB 必须能从 ISO9660 读到内核。hybrid ISO 的 EFI 小分区上没有 vmlinuz，
# 若 grub.cfg 不 search 设 root → 「error: file '/boot/vmlinuz' not found」。
sudo install -d -m 755 "$WORK_DIR/iso/boot" "$WORK_DIR/iso/boot/grub"
if [ ! -f "$WORK_DIR/rootfs/boot/vmlinuz-$KVER" ]; then
  echo "ERR: rootfs missing /boot/vmlinuz-$KVER for ISO medium" >&2
  exit 1
fi
sudo cp -a "$WORK_DIR/rootfs/boot/vmlinuz-$KVER" "$WORK_DIR/iso/boot/vmlinuz"
if [ -f "$WORK_DIR/rootfs/boot/initrd.img-$KVER" ]; then
  sudo cp -a "$WORK_DIR/rootfs/boot/initrd.img-$KVER" "$WORK_DIR/iso/boot/initrd.img"
elif [ -f "$WORK_DIR/rootfs/boot/initrd.img" ]; then
  sudo cp -a "$WORK_DIR/rootfs/boot/initrd.img" "$WORK_DIR/iso/boot/initrd.img"
else
  echo "ERR: rootfs missing initrd for ISO medium" >&2
  exit 1
fi
# 根路径别名（search fallback · 部分 hybrid 布局）
sudo cp -a "$WORK_DIR/iso/boot/vmlinuz" "$WORK_DIR/iso/vmlinuz"
sudo cp -a "$WORK_DIR/iso/boot/initrd.img" "$WORK_DIR/iso/initrd.img"
# 硬闸：介质侧文件非空
for _f in "$WORK_DIR/iso/boot/vmlinuz" "$WORK_DIR/iso/boot/initrd.img"; do
  if [ ! -s "$_f" ]; then
    echo "ERR: ISO medium kernel payload empty/missing: $_f" >&2
    exit 1
  fi
done
_vsz=$(stat -c%s "$WORK_DIR/iso/boot/vmlinuz" 2>/dev/null || stat -f%z "$WORK_DIR/iso/boot/vmlinuz")
_isz=$(stat -c%s "$WORK_DIR/iso/boot/initrd.img" 2>/dev/null || stat -f%z "$WORK_DIR/iso/boot/initrd.img")
echo "  ISO medium: boot/vmlinuz=${_vsz}B boot/initrd.img=${_isz}B kver=$KVER"
# 内核通常 >2MB；initrd 通常 >5MB（过小=假文件）
if [ "${_vsz:-0}" -lt 2000000 ]; then
  echo "ERR: ISO boot/vmlinuz too small (${_vsz}) — refuse broken kernel payload" >&2
  exit 1
fi
if [ "${_isz:-0}" -lt 1000000 ]; then
  echo "ERR: ISO boot/initrd.img too small (${_isz}) — refuse broken initrd payload" >&2
  exit 1
fi

echo "=== [9] grub（live + 安装模式 · search root 才能读 kernel）==="
# 硬闸：缺 mformat/xorriso 禁止进入 mkrescue（事故 2026-07-20 白烧 squash）
for _need in grub-mkrescue mformat mcopy xorriso; do
  if ! command -v "$_need" >/dev/null 2>&1; then
    echo "ERR: missing $_need for [9] grub-mkrescue — run deploy/gates/ensure-iso-bake-host-deps.sh" >&2
    exit 1
  fi
done
# 每个 menuentry 内 search：hybrid EFI 启动时 root 常在小 FAT，不含 /boot/vmlinuz
# 所有 menuentry 必须带 --id：grub-reboot 按 --id 匹配（不是按 title），否则
# 桌面「重装系统」面板通过 D-Bus 触发 grub-reboot agentos-reinstall 会失败。
# linux 行必须带 findiso=$iso_path：从宿主机 GRUB loopback 加载 ISO 时，
# live-boot 需要该参数定位 ISO 介质（否则 "Unable to find a medium containing a live file system"）。
sudo tee "$WORK_DIR/iso/boot/grub/grub.cfg" >/dev/null <<'EOF'
# AgentOS X Desktop · ISO GRUB
# MUST search ISO9660 volume for /boot/vmlinuz (EFI partition has no kernel).
# loopback.cfg is sourced by host GRUB 40_custom (see install-to-disk-ab.sh).
set default=0
set timeout=8
insmod all_video
insmod gzio
insmod part_gpt
insmod part_msdos
insmod iso9660
insmod fat
insmod ext2
insmod loopback
# zstd/xz initrd on noble+
insmod zstd
insmod xzio
insmod lzopio

# Global probe (may fail silently on early path; menuentry re-searches)
search --no-floppy --set=root --file /boot/vmlinuz
if [ ! -e /boot/vmlinuz ]; then
  search --no-floppy --set=root --file /vmlinuz
fi

menuentry "AgentOS X Desktop (live)" --id agentos-live {
  insmod gzio
  insmod iso9660
  search --no-floppy --set=root --file /boot/vmlinuz
  if [ -e /boot/vmlinuz ]; then
    linux /boot/vmlinuz boot=live components findiso=$iso_path quiet splash
    initrd /boot/initrd.img
  elif [ -e /vmlinuz ]; then
    linux /vmlinuz boot=live components findiso=$iso_path quiet splash
    initrd /initrd.img
  else
    echo "ERROR: kernel not found on ISO (/boot/vmlinuz or /vmlinuz)"
    sleep 10
  fi
}
# auto：装盘器安全选盘（优先唯一 NVMe；排除 live/ISO 所在盘；多盘拒绝盲选）
# 双盘机（数据盘 sda + 系统 nvme）请用显式 agentx.autoinstall=/dev/nvme0n1
menuentry "AgentOS X Desktop — Install (auto · safe pick; prefer NVMe, never ISO disk)" --id agentos-reinstall {
  insmod gzio
  insmod iso9660
  search --no-floppy --set=root --file /boot/vmlinuz
  if [ -e /boot/vmlinuz ]; then
    linux /boot/vmlinuz boot=live components findiso=$iso_path agentx.autoinstall=auto quiet splash
    initrd /boot/initrd.img
  elif [ -e /vmlinuz ]; then
    linux /vmlinuz boot=live components findiso=$iso_path agentx.autoinstall=auto quiet splash
    initrd /initrd.img
  else
    echo "ERROR: kernel not found on ISO — cannot install"
    sleep 10
  fi
}
menuentry "AgentOS X Desktop — Install to /dev/nvme0n1 (explicit)" --id agentos-reinstall-nvme0n1 {
  insmod gzio
  insmod iso9660
  search --no-floppy --set=root --file /boot/vmlinuz
  if [ -e /boot/vmlinuz ]; then
    linux /boot/vmlinuz boot=live components findiso=$iso_path agentx.autoinstall=/dev/nvme0n1 quiet splash
    initrd /boot/initrd.img
  elif [ -e /vmlinuz ]; then
    linux /vmlinuz boot=live components findiso=$iso_path agentx.autoinstall=/dev/nvme0n1 quiet splash
    initrd /initrd.img
  else
    echo "ERROR: kernel not found on ISO — cannot install"
    sleep 10
  fi
}
menuentry "AgentOS X Desktop — Install to /dev/vda (QEMU)" --id agentos-reinstall-vda {
  insmod gzio
  insmod iso9660
  search --no-floppy --set=root --file /boot/vmlinuz
  if [ -e /boot/vmlinuz ]; then
    linux /boot/vmlinuz boot=live components findiso=$iso_path agentx.autoinstall=/dev/vda quiet splash
    initrd /boot/initrd.img
  elif [ -e /vmlinuz ]; then
    linux /vmlinuz boot=live components findiso=$iso_path agentx.autoinstall=/dev/vda quiet splash
    initrd /initrd.img
  else
    echo "ERROR: kernel not found on ISO"
    sleep 10
  fi
}
EOF
# loopback.cfg — 由宿主机 GRUB 40_custom 通过 `source` 加载（见 install-to-disk-ab.sh）
# 宿主机已 set iso_path=/path/to.iso 并 loopback loop $iso_path，这里只需切 root 并启动。
# 与 grub.cfg 共享 menuentry --id，保证 grub-reboot agentos-reinstall 在两种场景下都匹配。
sudo tee "$WORK_DIR/iso/boot/grub/loopback.cfg" >/dev/null <<'EOF'
# AgentOS X Desktop · loopback.cfg (sourced by host GRUB 40_custom)
# Pre-conditions (set by 40_custom before sourcing):
#   $iso_path  — host path to the .iso file
#   (loop)     — loopback device already set by `loopback loop $iso_path`
menuentry "AgentOS X Desktop (live)" --id agentos-live {
  set root=(loop)
  linux /boot/vmlinuz boot=live components findiso=$iso_path quiet splash
  initrd /boot/initrd.img
}
menuentry "AgentOS X Desktop — Install (auto · safe pick; prefer NVMe, never ISO disk)" --id agentos-reinstall {
  set root=(loop)
  linux /boot/vmlinuz boot=live components findiso=$iso_path agentx.autoinstall=auto quiet splash
  initrd /boot/initrd.img
}
menuentry "AgentOS X Desktop — Install to /dev/nvme0n1 (explicit)" --id agentos-reinstall-nvme0n1 {
  set root=(loop)
  linux /boot/vmlinuz boot=live components findiso=$iso_path agentx.autoinstall=/dev/nvme0n1 quiet splash
  initrd /boot/initrd.img
}
menuentry "AgentOS X Desktop — Install to /dev/vda (QEMU)" --id agentos-reinstall-vda {
  set root=(loop)
  linux /boot/vmlinuz boot=live components findiso=$iso_path agentx.autoinstall=/dev/vda quiet splash
  initrd /boot/initrd.img
}
EOF
# 烤盘源内 grub.cfg 必须含 search（preflight/烤后双验）
if ! grep -q 'search --no-floppy --set=root --file /boot/vmlinuz' "$WORK_DIR/iso/boot/grub/grub.cfg"; then
  echo "ERR: iso/boot/grub/grub.cfg missing kernel search — refuse mkrescue" >&2
  exit 1
fi
# 硬闸：所有 menuentry 必须带 --id（grub-reboot 按 --id 匹配）
if ! grep -q -- '--id agentos-reinstall' "$WORK_DIR/iso/boot/grub/grub.cfg" \
  || ! grep -q -- '--id agentos-reinstall' "$WORK_DIR/iso/boot/grub/loopback.cfg"; then
  echo "ERR: grub.cfg/loopback.cfg missing --id agentos-reinstall — refuse mkrescue" >&2
  exit 1
fi
# 硬闸：linux 行必须带 findiso=$iso_path（live-boot 定位 ISO 介质）
if ! grep -q 'findiso=\$iso_path' "$WORK_DIR/iso/boot/grub/grub.cfg" \
  || ! grep -q 'findiso=\$iso_path' "$WORK_DIR/iso/boot/grub/loopback.cfg"; then
  echo "ERR: grub.cfg/loopback.cfg missing findiso=\$iso_path — refuse mkrescue" >&2
  exit 1
fi
# 写 partial，禁止先落最终路径 + 假收据（2026-07-21 事故）
rm -f "$ISO_PARTIAL" "${ISO_OUT}.RECEIPT.txt" "${ISO_OUT}.sha256"
if ! sudo grub-mkrescue --output="$ISO_PARTIAL" "$WORK_DIR/iso" 2>&1; then
  echo "ERR: grub-mkrescue failed — ISO not written (check mtools/mformat/xorriso)" >&2
  rm -f "$ISO_PARTIAL"
  exit 1
fi
if [ ! -s "$ISO_PARTIAL" ]; then
  echo "ERR: ISO_PARTIAL missing or empty after grub-mkrescue: $ISO_PARTIAL" >&2
  exit 1
fi
_iso_sz=$(stat -c%s "$ISO_PARTIAL" 2>/dev/null || stat -f%z "$ISO_PARTIAL")
if [ "${_iso_sz:-0}" -lt 100000000 ]; then
  echo "ERR: ISO too small (${_iso_sz}B) — refuse" >&2
  rm -f "$ISO_PARTIAL"
  exit 1
fi
echo "  [OK]   grub-mkrescue → $ISO_PARTIAL (${_iso_sz}B) (pending self-check)"
# ── 出盘后：ISO 内必须真有 kernel + 保留 search 配置 ──
echo "=== [9b] ISO 介质 GRUB/kernel 硬闸 ==="
_iso_chk_fail=0
if command -v xorriso >/dev/null 2>&1; then
  if ! xorriso -indev "$ISO_PARTIAL" -find /boot/vmlinuz -exec report_lba -- 2>/dev/null | grep -q .; then
    echo "ERR: ISO missing /boot/vmlinuz (xorriso)" >&2
    _iso_chk_fail=1
  else
    echo "  [OK]   ISO contains /boot/vmlinuz"
  fi
  if ! xorriso -indev "$ISO_PARTIAL" -find /boot/initrd.img -exec report_lba -- 2>/dev/null | grep -q .; then
    echo "ERR: ISO missing /boot/initrd.img (xorriso)" >&2
    _iso_chk_fail=1
  else
    echo "  [OK]   ISO contains /boot/initrd.img"
  fi
  # extract grub.cfg and require search
  _gcfg_tmp=$(mktemp)
  if xorriso -osirrox on -indev "$ISO_PARTIAL" -extract /boot/grub/grub.cfg "$_gcfg_tmp" 2>/dev/null \
    || xorriso -osirrox on -indev "$ISO_PARTIAL" -extract /boot/grub/grub.cfg "$_gcfg_tmp" 2>/dev/null; then
    if grep -q 'search --no-floppy --set=root --file /boot/vmlinuz' "$_gcfg_tmp" \
      && grep -q 'agentx.autoinstall=auto' "$_gcfg_tmp"; then
      echo "  [OK]   ISO grub.cfg has search + autoinstall"
    else
      echo "ERR: ISO grub.cfg lost search/autoinstall after mkrescue" >&2
      _iso_chk_fail=1
    fi
  else
    # fallback: mount-less check via isoinfo
    if command -v isoinfo >/dev/null 2>&1; then
      if isoinfo -i "$ISO_PARTIAL" -l 2>/dev/null | grep -qi 'VMLINUZ'; then
        echo "  [OK]   ISO lists VMLINUZ (isoinfo)"
      else
        echo "ERR: cannot extract grub.cfg and no VMLINUZ via isoinfo" >&2
        _iso_chk_fail=1
      fi
    else
      echo "  [WARN] cannot extract ISO grub.cfg (no xorriso extract); medium files pre-checked"
    fi
  fi
  rm -f "$_gcfg_tmp"
elif command -v isoinfo >/dev/null 2>&1; then
  if isoinfo -i "$ISO_PARTIAL" -l 2>/dev/null | grep -qi 'VMLINUZ'; then
    echo "  [OK]   ISO lists VMLINUZ (isoinfo)"
  else
    echo "ERR: ISO does not list VMLINUZ (isoinfo)" >&2
    _iso_chk_fail=1
  fi
else
  echo "  [WARN] no xorriso/isoinfo — skip post-ISO path probe (pre-mkrescue size gate still applied)"
fi
if [ "$_iso_chk_fail" -ne 0 ]; then
  echo "ERR: ISO GRUB/kernel gate failed — refuse deliverable" >&2
  rm -f "$ISO_PARTIAL" "${ISO_OUT}.RECEIPT.txt" "${ISO_OUT}.sha256"
  exit 1
fi
echo "  [OK]   ISO GRUB/kernel gate PASS"

# ── 自检必须在 [9c] 收据之前（2026-07-21：先收据后自检 → 失败盘假绿）──
echo "=== 自检（禁止 COSMIC 产品真源 · 先于收据）==="
ROOTFS="$WORK_DIR/rootfs"
CHECK_OK=1
check() {
  if sudo test -e "$2"; then printf '  [OK]   %s\n' "$1"
  else printf '  [MISS] %s → %s\n' "$1" "$2"; CHECK_OK=0; fi
}
check "agentx" "$ROOTFS/usr/local/bin/agentx"
# agentx-api binary REQUIRED (native LLM/IPC; HTML console still forbidden)
if sudo test -x "$ROOTFS/usr/local/bin/agentx-api"; then
  printf "  [OK]   agentx-api binary (service must be enabled for LLM/IPC)\n"
else
  printf "  [MISS] agentx-api binary absent — Desktop native UI (LLM config) will fail\n"
  CHECK_OK=0
fi
if sudo test -x "$ROOTFS/usr/local/bin/office-suite-api"; then
  printf "  [OK]   office-suite-api binary (Desktop preinstall)\n"
else
  printf "  [MISS] office-suite-api binary absent — Office preinstall service missing\n"
  CHECK_OK=0
fi
if sudo test -f "$ROOTFS/etc/systemd/system/office-suite-api.service" \
  || sudo test -f "$ROOTFS/lib/systemd/system/office-suite-api.service" \
  || sudo test -f "$ROOTFS/usr/lib/systemd/system/office-suite-api.service"; then
  printf "  [OK]   office-suite-api.service unit present\n"
else
  printf "  [MISS] office-suite-api.service unit missing\n"
  CHECK_OK=0
fi
# Office local trust 链路（2026-08-08）：oneshot 生成 + Desktop unit EnvironmentFile 注入
# 禁止只装 generate 却漏 unit 注入（SSH 同用户不可读 token 文件，只能靠 PID1 EnvironmentFile）
_OFFICE_UNIT=""
for _u in "$ROOTFS/etc/systemd/system/office-suite-api.service" \
  "$ROOTFS/lib/systemd/system/office-suite-api.service" \
  "$ROOTFS/usr/lib/systemd/system/office-suite-api.service"; do
  if sudo test -f "$_u"; then _OFFICE_UNIT="$_u"; break; fi
done
_DAEMON_UNIT=""
for _u in "$ROOTFS/etc/systemd/system/agentx-daemon.service" \
  "$ROOTFS/lib/systemd/system/agentx-daemon.service" \
  "$ROOTFS/usr/lib/systemd/system/agentx-daemon.service"; do
  if sudo test -f "$_u"; then _DAEMON_UNIT="$_u"; break; fi
done
if sudo test -x "$ROOTFS/usr/local/bin/agentos-office-local-trust-generate" \
  && sudo test -f "$ROOTFS/etc/systemd/system/agentos-office-local-trust.service"; then
  printf "  [OK]   agentos-office-local-trust generate + unit\n"
else
  printf "  [MISS] agentos-office-local-trust generate/unit absent\n"
  CHECK_OK=0
fi
if [ -n "$_OFFICE_UNIT" ] \
  && sudo grep -q 'office_local_trust.env' "$_OFFICE_UNIT" 2>/dev/null; then
  printf "  [OK]   office-suite-api EnvironmentFile office_local_trust.env\n"
else
  printf "  [MISS] office-suite-api.service missing EnvironmentFile=-/etc/agentx/office_local_trust.env\n"
  CHECK_OK=0
fi
if [ -n "$_DAEMON_UNIT" ] \
  && sudo grep -q 'office_local_trust.env' "$_DAEMON_UNIT" 2>/dev/null; then
  printf "  [OK]   agentx-daemon EnvironmentFile office_local_trust.env\n"
else
  printf "  [MISS] agentx-daemon.service missing EnvironmentFile=-/etc/agentx/office_local_trust.env\n"
  CHECK_OK=0
fi
# ISO 内禁止烤入明文 trust token（首启 oneshot 才生成）
if sudo test -e "$ROOTFS/etc/agentx/office_local_trust.token" \
  || sudo test -e "$ROOTFS/etc/agentx/office_local_trust.env"; then
  printf "  [MISS] office_local_trust.* baked into ISO (forbidden — first-boot only)\n"
  CHECK_OK=0
fi
# Office 客户面入口（full pack · 2026-08-07）：status CLI + .desktop
if sudo test -x "$ROOTFS/usr/local/bin/agentos-office-status"; then
  printf "  [OK]   agentos-office-status (Office surface CLI)\n"
else
  printf "  [MISS] agentos-office-status absent — office-entry not installed\n"
  CHECK_OK=0
fi
if sudo test -f "$ROOTFS/usr/share/applications/net.agentnet.Office.desktop"; then
  printf "  [OK]   net.agentnet.Office.desktop (Office app grid entry)\n"
else
  printf "  [MISS] net.agentnet.Office.desktop absent — office-entry not installed\n"
  CHECK_OK=0
fi
# Live View 原生主视口（2026-08-08 · eframe/egui · 禁 HTML）
if sudo test -x "$ROOTFS/usr/local/bin/agentos-live-view" \
  && sudo file "$ROOTFS/usr/local/bin/agentos-live-view" 2>/dev/null | grep -q ELF; then
  printf "  [OK]   agentos-live-view native ELF (Live View main viewport)\n"
else
  printf "  [MISS] agentos-live-view missing or not ELF — Live View not installed\n"
  CHECK_OK=0
fi
if sudo test -f "$ROOTFS/usr/share/applications/net.agentnet.LiveView.desktop"; then
  printf "  [OK]   net.agentnet.LiveView.desktop\n"
else
  printf "  [MISS] net.agentnet.LiveView.desktop absent\n"
  CHECK_OK=0
fi
if sudo test -e "$ROOTFS/usr/share/agentos-x/live-view/index.html" \
  || sudo test -e "$ROOTFS/usr/share/agentos-x/live-view/index.html.deprecated"; then
  printf "  [MISS] HTML live-view residue present (forbidden)\n"
  CHECK_OK=0
fi
# AgentX 墓碑入口已摘（2026-08-06）：反向断言——launcher/desktop 不得出现
for stale in "$ROOTFS/usr/local/bin/agentos-agentx" "$ROOTFS/usr/bin/agentos-agentx" \
  "$ROOTFS/usr/share/applications/net.agentnet.AgentX.desktop" \
  "$ROOTFS/usr/local/bin/agentos-x-firstboot" \
  "$ROOTFS/etc/xdg/autostart/agentos-x-firstboot.desktop" \
  "$ROOTFS/etc/xdg/autostart/agentos-agentx-hint.desktop"; do
  if sudo test -e "$stale"; then
    printf "  [MISS] stale AgentX-tombstone/firstboot artifact present: %s\n" "$stale"
    CHECK_OK=0
  fi
done
# 桌面禁止 web 套壳（DECISION 2026-07-23）：不装任何 HTML 页面
if sudo test -d "$ROOTFS/usr/share/agentos-x/web" \
  && sudo test -n "$(ls -A "$ROOTFS/usr/share/agentos-x/web" 2>/dev/null)"; then
  printf "  [MISS] /usr/share/agentos-x/web must be empty (web shell forbidden)\n"
  CHECK_OK=0
else
  printf "  [OK]   no web pages in desktop (web console removed)\n"
fi
check "productize" "$ROOTFS/usr/local/bin/agentos-desktop-productize"
check "privileged-settings" "$ROOTFS/usr/local/lib/agentos-x/privileged-settings"
check "ssh drop-in" "$ROOTFS/etc/ssh/sshd_config.d/99-agentos-x-ssh.conf"
check "dconf dock BOTTOM" "$ROOTFS/etc/dconf/db/local.d/00-agentos-desktop"
check "gdm custom.conf" "$ROOTFS/etc/gdm3/custom.conf"
check "AccountsService agentos-x session" "$ROOTFS/var/lib/AccountsService/users/agentx"
if sudo grep -q 'Session=agentos-x' "$ROOTFS/var/lib/AccountsService/users/agentx" 2>/dev/null; then
  printf '  [OK]   AccountsService Session=agentos-x\n'
else
  printf '  [MISS] AccountsService Session!=agentos-x\n'
  CHECK_OK=0
fi
if sudo grep -q 'AutomaticLoginEnable=true' "$ROOTFS/etc/gdm3/custom.conf" 2>/dev/null \
  && sudo grep -q 'AutomaticLogin=agentx' "$ROOTFS/etc/gdm3/custom.conf" 2>/dev/null; then
  printf '  [OK]   gdm AutomaticLogin=agentx\n'
else
  printf '  [MISS] gdm AutomaticLogin not agentx\n'
  CHECK_OK=0
fi
check "wayland session agentos-x" "$ROOTFS/usr/share/wayland-sessions/agentos-x.desktop"
check "install-to-disk.sh" "$ROOTFS/usr/local/lib/agentx/install-to-disk.sh"
check "install-boot seed vmlinuz" "$ROOTFS/usr/lib/agentos-x/install-boot/vmlinuz"
check "install-boot seed initrd" "$ROOTFS/usr/lib/agentos-x/install-boot/initrd.img"
check "install-boot seed KVER" "$ROOTFS/usr/lib/agentos-x/install-boot/KVER"
check "install-boot recovery.squashfs" "$ROOTFS/usr/lib/agentos-x/install-boot/recovery.squashfs"
# ISO 介质 agentos/recovery（装盘；禁止 live/ 叠层毒 passwd）
if sudo test -s "$WORK_DIR/iso/agentos/recovery.squashfs"; then
  printf '  [OK]   iso/agentos/recovery.squashfs present\n'
else
  printf '  [MISS] iso/agentos/recovery.squashfs missing — install-to-disk will die after wipe\n'
  CHECK_OK=0
fi
if sudo test -e "$WORK_DIR/iso/live/recovery.squashfs"; then
  printf "  [MISS] iso/live/recovery.squashfs must NOT exist (live-boot stack poison)\n"
  CHECK_OK=0
else
  printf '  [OK]   iso/live/ has no recovery.squashfs\n'
fi
# iptables / nftables 必须进盘（用户/agent 防火墙工具）
if sudo test -x "$ROOTFS/usr/sbin/iptables" || sudo test -x "$ROOTFS/sbin/iptables" \
  || sudo chroot "$ROOTFS" sh -c 'command -v iptables' >/dev/null 2>&1; then
  printf '  [OK]   iptables present in rootfs\n'
else
  printf "  [MISS] iptables missing in rootfs (package-set must include iptables)\n"
  CHECK_OK=0
fi
if sudo test -x "$ROOTFS/usr/sbin/nft" || sudo test -x "$ROOTFS/sbin/nft" \
  || sudo chroot "$ROOTFS" sh -c 'command -v nft' >/dev/null 2>&1; then
  printf "  [OK]   nftables (nft) present in rootfs\n"
else
  printf '  [MISS] nft missing in rootfs\n'
  CHECK_OK=0
fi
# 设置面板产品路径：原生 agentos-settings（2026-07-30 · 非 Ubuntu CC stock/fork）
if sudo test -x "$ROOTFS/usr/local/lib/agentos-x/agentos-settings"; then
  printf '  [OK]   native agentos-settings ELF at /usr/local/lib/agentos-x/\n'
else
  printf "  [MISS] native agentos-settings ELF missing (product Settings path)\n"
  CHECK_OK=0
fi
if sudo test -x "$ROOTFS/usr/local/bin/agentos-settings" \
  && sudo grep -q 'not falling back to GNOME Control Center' \
    "$ROOTFS/usr/local/bin/agentos-settings" 2>/dev/null \
  && ! sudo grep -qE 'gnome-control-center-stock|_run_stock|_run_fork|_fork_has_panels' \
    "$ROOTFS/usr/local/bin/agentos-settings" 2>/dev/null; then
  printf "  [OK]   agentos-settings launcher is native-only (no stock/fork product path)\n"
else
  printf '  [MISS] agentos-settings not native-only product launcher\n'
  CHECK_OK=0
fi
# CC fork/stock optional diagnostics only — do not fail bake if absent
check "autoinstall-guard" "$ROOTFS/usr/local/lib/agentx/autoinstall-guard.sh"
check "autoinstall unit" "$ROOTFS/etc/systemd/system/agentx-autoinstall.service"
check "autoinstall enabled" "$ROOTFS/etc/systemd/system/multi-user.target.wants/agentx-autoinstall.service"
check "install wizard desktop" "$ROOTFS/usr/share/applications/agentos-install-to-disk.desktop"
check "install wizard binary" "$ROOTFS/usr/local/bin/agentos-install-wizard"
# wizard must enumerate disks (not empty stub)
if sudo grep -q 'enumerate_disks\|No installable disks' "$ROOTFS/usr/local/bin/agentos-install-wizard" 2>/dev/null; then
  printf '  [OK]   install wizard has disk enumeration\n'
else
  printf '  [MISS] install wizard missing disk enumeration\n'
  CHECK_OK=0
fi
if sudo test -x "$ROOTFS/usr/local/bin/agentos-session-brand"; then
  printf '  [OK]   agentos-session-brand present\n'
else
  printf '  [MISS] agentos-session-brand missing\n'
  CHECK_OK=0
fi
# dock product icons must exist in hicolor
_icon_miss=0
for _ic in agentos-files agentos-settings agentos-browser agentos-talk agentos-applications agentos-software agentos-llm-config; do
  if ! sudo test -f "$ROOTFS/usr/share/icons/hicolor/48x48/apps/${_ic}.png" \
    && ! sudo test -f "$ROOTFS/usr/share/icons/hicolor/128x128/apps/${_ic}.png"; then
    printf '  [MISS] dock icon missing: %s\n' "$_ic"
    _icon_miss=1
  fi
done
if [ "$_icon_miss" = "0" ]; then
  printf '  [OK]   product dock icons present in hicolor\n'
else
  CHECK_OK=0
fi
# v2.2 单槽主路径 + OTA 控制面（不要求 RAUC / install-to-disk-ab / /install-ab）
check "agentos-common.sh (abs)" "$ROOTFS/usr/local/lib/agentos-x/agentos-common.sh"
check "agentos-common.sh (rel)" "$ROOTFS/usr/local/lib/agentos-common.sh"
check "edition-profile.json" "$ROOTFS/etc/agentos-x/edition-profile.json"
check "agentos-updated binary" "$ROOTFS/usr/local/bin/agentos-updated"
check "agentos-boot-commit binary" "$ROOTFS/usr/local/bin/agentos-boot-commit"
check "agentos-updated.service" "$ROOTFS/etc/systemd/system/agentos-updated.service"
check "agentos-boot-commit.service" "$ROOTFS/etc/systemd/system/agentos-boot-commit.service"
check "D-Bus UpdateManager service" "$ROOTFS/usr/share/dbus-1/system-services/cloud.aiagentnet.UpdateManager.service"
check "D-Bus UpdateManager policy" "$ROOTFS/usr/share/dbus-1/system.d/cloud.aiagentnet.UpdateManager.conf"
check "agentos-updated enabled" "$ROOTFS/etc/systemd/system/multi-user.target.wants/agentos-updated.service"
check "agentos-boot-commit enabled" "$ROOTFS/etc/systemd/system/multi-user.target.wants/agentos-boot-commit.service"
# unit must not pull rauc
if sudo grep -q 'Wants=rauc.service\|After=rauc.service' "$ROOTFS/etc/systemd/system/agentos-updated.service" 2>/dev/null; then
  printf '  [MISS] agentos-updated.service still depends on rauc\n'
  CHECK_OK=0
else
  printf '  [OK]   agentos-updated.service has no rauc Wants/After\n'
fi
# E-20260802-9: /etc/agentos-version MUST exist (or unit uses -/etc/agentos-version).
# Missing bare path under ProtectSystem=strict → 226/NAMESPACE → 系统更新页死/卡。
if sudo test -s "$ROOTFS/etc/agentos-version"; then
  printf '  [OK]   /etc/agentos-version stamp present (%s)\n' "$(sudo cat "$ROOTFS/etc/agentos-version" 2>/dev/null | tr -d '\n')"
else
  printf '  [MISS] /etc/agentos-version missing or empty (agentos-updated NAMESPACE)\n'
  CHECK_OK=0
fi
if sudo grep -Eq 'ReadWritePaths=.*-/etc/agentos-version|ReadWritePaths=.*/etc/agentos-version' \
  "$ROOTFS/etc/systemd/system/agentos-updated.service" 2>/dev/null; then
  if sudo grep -Eq 'ReadWritePaths=.*-/etc/agentos-version' \
    "$ROOTFS/etc/systemd/system/agentos-updated.service" 2>/dev/null; then
    printf '  [OK]   agentos-updated ReadWritePaths uses optional -/etc/agentos-version\n'
  else
    printf '  [OK]   agentos-updated ReadWritePaths lists /etc/agentos-version (file must exist)\n'
  fi
else
  printf '  [MISS] agentos-updated.service ReadWritePaths missing agentos-version entry\n'
  CHECK_OK=0
fi
# E-20260802-10: every epiphany launch path must load WebKit env (not only agentos-browser)
if sudo test -x "$ROOTFS/usr/bin/epiphany.real" \
  && sudo test -x "$ROOTFS/usr/bin/epiphany" \
  && sudo grep -q 'WEBKIT_DISABLE_COMPOSITING_MODE\|epiphany-webkit-env' "$ROOTFS/usr/bin/epiphany" 2>/dev/null; then
  printf '  [OK]   epiphany diverted: epiphany.real + env wrapper\n'
else
  printf '  [MISS] epiphany not diverted/wrappered (stock GIO path → white screen)\n'
  CHECK_OK=0
fi
if sudo test -f "$ROOTFS/usr/local/lib/agentos-x/epiphany-webkit-env.sh" \
  && sudo test -x "$ROOTFS/usr/local/bin/agentos-browser" \
  && sudo grep -q 'epiphany-webkit-env' "$ROOTFS/usr/local/lib/agentos-x/agentos-browser-launch.sh" 2>/dev/null; then
  printf '  [OK]   agentos-browser + epiphany-webkit-env.sh present\n'
else
  printf '  [MISS] agentos-browser / epiphany-webkit-env incomplete\n'
  CHECK_OK=0
fi
check "setup-btrfs-subvolumes.sh" "$ROOTFS/usr/local/lib/agentos-x/setup-btrfs-subvolumes.sh"
check "mount-data-subvolumes.sh" "$ROOTFS/usr/local/lib/agentos-x/mount-data-subvolumes.sh"
check "agentos-data-mount.service" "$ROOTFS/etc/systemd/system/agentos-data-mount.service"
check "agentos-data-mount enabled" "$ROOTFS/etc/systemd/system/multi-user.target.wants/agentos-data-mount.service"
# system-update entry (v2.2) — ISO tip 必须齐；禁止只靠事后 tip-vertical OTA
if sudo test -x "$ROOTFS/usr/local/bin/agentos-system-update" \
  && sudo test -f "$ROOTFS/usr/share/applications/agentos-system-update.desktop"; then
  printf '  [OK]   system-update entry present on rootfs\n'
else
  printf "  [MISS] system-update entry missing on rootfs (agentos-system-update + .desktop required)\n"
  CHECK_OK=0
fi
# edition-profile 不得再描述 A/B rootfs_a/rootfs_b（v2.2 单槽）
if sudo test -f "$ROOTFS/etc/agentos-x/edition-profile.json"; then
  if sudo grep -qE '"rootfs_a"|"rootfs_b"' "$ROOTFS/etc/agentos-x/edition-profile.json" 2>/dev/null; then
    printf "  [MISS] edition-profile still has rootfs_a/rootfs_b (must be single-slot)\n"
    CHECK_OK=0
  else
    printf '  [OK]   edition-profile has no rootfs_a/rootfs_b\n'
  fi
fi
# legacy A/B media optional
if [ "${AGENTOS_BAKE_INCLUDE_LEGACY_AB:-0}" = "1" ]; then
  check "LEGACY AB install-to-disk-ab" "$ROOTFS/usr/local/lib/agentos-x/install-to-disk-ab.sh"
  check "LEGACY AB media vmlinuz" "$WORK_DIR/iso/install-ab/boot-artifacts/vmlinuz"
else
  printf "  [OK]   legacy A/B installer/media not required (default off)\n"
fi
# Desktop 服务 enable 再验（与 [5a] 双保险 · 禁止 wants 丢失仍出盘）
if ROOTFS="$ROOTFS" bash "$SELF_DIR/assert-desktop-systemd-enable.sh" assert; then
  printf "  [OK]   desktop systemd enable (default graphical + gdm + agentx + NM)\n"
else
  printf '  [MISS] desktop systemd enable assert failed\n'
  CHECK_OK=0
fi
# 键环/PAM 进 ISO（不靠装完再 apt）
for _pkg in ubuntu-keyring gnupg gpgv libpam-modules libpam-runtime libpam-systemd; do
  if sudo chroot "$ROOTFS" dpkg-query -W -f='${Status}' "$_pkg" 2>/dev/null | grep -q 'install ok installed'; then
    printf '  [OK]   package %s\n' "$_pkg"
  elif sudo test -e "$ROOTFS/usr/share/keyrings/ubuntu-archive-keyring.gpg" && [ "$_pkg" = "ubuntu-keyring" ]; then
    printf "  [OK]   package %s (keyring file present)\n" "$_pkg"
  elif sudo test -d "$ROOTFS/lib/x86_64-linux-gnu/security" && [[ "$_pkg" == libpam* ]]; then
    # dpkg-query 在部分 chroot 无完整 dpkg db 时降级到文件存在
    printf "  [OK]   package %s (pam modules dir present)\n" "$_pkg"
  else
    # 再试文件级
    case "$_pkg" in
      ubuntu-keyring)
        if sudo test -e "$ROOTFS/etc/apt/trusted.gpg.d" || sudo test -e "$ROOTFS/usr/share/keyrings/ubuntu-archive-keyring.gpg"; then
          printf "  [OK]   package %s (files)\n" "$_pkg"
        else
          printf '  [MISS] package %s\n' "$_pkg"; CHECK_OK=0
        fi
        ;;
      gnupg|gpgv)
        if sudo test -x "$ROOTFS/usr/bin/gpg" || sudo test -x "$ROOTFS/usr/bin/gpgv" || sudo test -x "$ROOTFS/bin/gpgv"; then
          printf "  [OK]   package %s (bin)\n" "$_pkg"
        else
          printf '  [MISS] package %s\n' "$_pkg"; CHECK_OK=0
        fi
        ;;
      libpam-modules|libpam-runtime|libpam-systemd)
        if sudo test -e "$ROOTFS/etc/pam.d/common-auth" || sudo test -d "$ROOTFS/lib/x86_64-linux-gnu/security"; then
          printf "  [OK]   package %s (pam files)\n" "$_pkg"
        else
          printf '  [MISS] package %s\n' "$_pkg"; CHECK_OK=0
        fi
        ;;
      *) printf '  [MISS] package %s\n' "$_pkg"; CHECK_OK=0 ;;
    esac
  fi
done
# 顶层 owner 再验一次
_chk_root="$(sudo stat -c '%U:%G %a' "$ROOTFS" 2>/dev/null || echo missing)"
_chk_etc="$(sudo stat -c '%U:%G %a' "$ROOTFS/etc" 2>/dev/null || echo missing)"
if [[ "$_chk_root" == root:root\ 755 || "$_chk_root" == root:root\ 555 ]]; then
  printf '  [OK]   rootfs / owner %s\n' "$_chk_root"
else
  printf '  [MISS] rootfs / owner want root:root 755 got %s\n' "$_chk_root"
  CHECK_OK=0
fi
if [[ "$_chk_etc" == root:root\ 755 || "$_chk_etc" == root:root\ 555 ]]; then
  printf '  [OK]   rootfs /etc owner %s\n' "$_chk_etc"
else
  printf '  [MISS] rootfs /etc owner want root:root 755 got %s\n' "$_chk_etc"
  CHECK_OK=0
fi
# install-to-disk 脚本必须含内核 seed / purge live-boot / Found linux
if sudo grep -q 'install-boot' "$ROOTFS/usr/local/lib/agentx/install-to-disk.sh" 2>/dev/null \
  && sudo grep -q 'live-boot' "$ROOTFS/usr/local/lib/agentx/install-to-disk.sh" 2>/dev/null \
  && sudo grep -q 'Found linux image' "$ROOTFS/usr/local/lib/agentx/install-to-disk.sh" 2>/dev/null; then
  printf "  [OK]   install-to-disk quality gates (kernel seed + purge live + Found linux)\n"
else
  printf '  [MISS] install-to-disk missing quality gates\n'
  CHECK_OK=0
fi
check "OTA pubkeys" "$ROOTFS/etc/agentx/ota/pubkeys.ed25519"
check "sources.env" "$ROOTFS/etc/agentx/sources.env"
check "ota.env" "$ROOTFS/etc/agentx/ota.env"
check "root.env" "$ROOTFS/etc/agentx/root.env"
check "apt BASE-ONLY list" "$ROOTFS/etc/apt/sources.list.d/agentos-base-ubuntu.list"
check "SOURCES.md" "$ROOTFS/etc/agentx/SOURCES.md"
check "agentnet-im-app" "$ROOTFS/usr/bin/agentnet-im-app"
check "agentnet-im launcher" "$ROOTFS/usr/bin/agentnet-im"
check "agentos-browser" "$ROOTFS/usr/local/bin/agentos-browser"
if sudo test -f "$ROOTFS/usr/local/lib/agentos-x/epiphany-webkit-env.sh" \
  && sudo grep -q 'epiphany-webkit-env\|WEBKIT_DISABLE_COMPOSITING' \
    "$ROOTFS/usr/local/lib/agentos-x/agentos-browser-launch.sh" 2>/dev/null; then
  printf '  [OK]   browser WebKit env mitigation (E-20260801-1)\n'
else
  printf '  [MISS] browser WebKit env mitigation missing\n'
  CHECK_OK=0
fi
if sudo test -f "$ROOTFS/usr/share/backgrounds/agentos/agentos-default.svg" \
  || sudo test -f "$ROOTFS/usr/share/backgrounds/agentos-x/wallpaper.png"; then
  printf '  [OK]   agentos wallpaper asset present (E-20260801-3)\n'
else
  printf '  [MISS] agentos wallpaper asset missing\n'
  CHECK_OK=0
fi
check "agentos-talk.desktop" "$ROOTFS/usr/share/applications/agentos-talk.desktop"
check "agentos-browser.desktop" "$ROOTFS/usr/share/applications/agentos-browser.desktop"
check "ISO partial" "$ISO_PARTIAL"
# Browser binary must exist (not just desktop stub)
BROWSER_OK=0
for b in \
  "$ROOTFS/usr/bin/firefox" \
  "$ROOTFS/usr/bin/firefox-esr" \
  "$ROOTFS/opt/firefox/firefox" \
  "$ROOTFS/usr/local/bin/firefox" \
  "$ROOTFS/usr/bin/chromium-browser" \
  "$ROOTFS/usr/bin/chromium" \
  "$ROOTFS/usr/bin/epiphany" \
  "$ROOTFS/usr/bin/epiphany-browser" \
  "$ROOTFS/snap/bin/firefox" \
  "$ROOTFS/snap/bin/chromium"
do
  if sudo test -x "$b"; then BROWSER_OK=1; break; fi
done
if [ "$BROWSER_OK" -eq 1 ]; then
  printf '  [OK]   browser binary present\n'
else
  printf "  [MISS] browser binary (firefox/chromium/epiphany)\n"
  CHECK_OK=0
fi
# IM: ELF + provenance (operator-bearer · ban stale preinstall)
if sudo test -x "$ROOTFS/usr/bin/agentnet-im-app"; then
  if sudo file -b "$ROOTFS/usr/bin/agentnet-im-app" 2>/dev/null | grep -qiE 'ELF|executable'; then
    printf '  [OK]   agentnet-im-app is binary\n'
  else
    printf '  [MISS] agentnet-im-app not a real binary\n'
    CHECK_OK=0
  fi
  _im_assert_sc="${SELF_DIR}/../gates/assert-im-desktop-binary.sh"
  if [ -f "$_im_assert_sc" ]; then
    # copy out of rootfs for host assert (rootfs may be unreadable tools)
    _im_tmp=$(mktemp)
    if sudo cat "$ROOTFS/usr/bin/agentnet-im-app" >"$_im_tmp" 2>/dev/null; then
      chmod +x "$_im_tmp" 2>/dev/null || true
      if bash "$_im_assert_sc" "$_im_tmp"; then
        printf "  [OK]   agentnet-im-app provenance (has_bearer · not known-stale)\n"
      else
        printf "  [MISS] agentnet-im-app provenance FAIL (stale or pre-operator-bearer)\n"
        CHECK_OK=0
      fi
    else
      printf '  [MISS] cannot read rootfs agentnet-im-app for provenance\n'
      CHECK_OK=0
    fi
    rm -f "$_im_tmp"
  fi
fi
if sudo grep -q 'ota-2026-06' "$ROOTFS/etc/agentx/ota/pubkeys.ed25519" 2>/dev/null \
  && sudo grep -q 'slk2MgMQOLjV0655uME4sndOE3xw2QW0OPT95BS53hk=' "$ROOTFS/etc/agentx/ota/pubkeys.ed25519" 2>/dev/null; then
  printf '  [OK]   OTA 真公钥 ota-2026-06\n'
else
  printf '  [MISS] OTA 真公钥 ota-2026-06\n'
  CHECK_OK=0
fi
# GRUB must expose autoinstall + search root (else hybrid EFI 读不到 kernel)
if sudo grep -q 'agentx.autoinstall=auto' "$WORK_DIR/iso/boot/grub/grub.cfg" 2>/dev/null; then
  printf '  [OK]   grub autoinstall menuentry\n'
else
  printf '  [MISS] grub autoinstall menuentry\n'
  CHECK_OK=0
fi
if sudo grep -q 'search --no-floppy --set=root --file /boot/vmlinuz' "$WORK_DIR/iso/boot/grub/grub.cfg" 2>/dev/null; then
  printf '  [OK]   grub.cfg search root for /boot/vmlinuz\n'
else
  printf "  [MISS] grub.cfg missing search --file /boot/vmlinuz (EFI hybrid 读不到 kernel)\n"
  CHECK_OK=0
fi
if sudo test -s "$WORK_DIR/iso/boot/vmlinuz" && sudo test -s "$WORK_DIR/iso/boot/initrd.img"; then
  printf '  [OK]   iso/boot kernel+initrd non-empty\n'
else
  printf '  [MISS] iso/boot vmlinuz or initrd empty\n'
  CHECK_OK=0
fi
# soft checks for dock wrappers
if sudo test -f "$ROOTFS/usr/share/applications/agentos-files.desktop"; then
  printf '  [OK]   agentos-files.desktop\n'
else
  printf "  [WARN] agentos-files.desktop missing (install-final-dock)\n"
fi
# FAIL if cosmic product binaries required path still present as only UI
if sudo test -x "$ROOTFS/usr/bin/cosmic-comp" && ! sudo test -x "$ROOTFS/usr/bin/gnome-shell" && ! sudo test -d "$ROOTFS/usr/share/gnome-shell"; then
  echo "  [FAIL] cosmic-comp present without GNOME desktop system" >&2
  CHECK_OK=0
fi
if sudo test -x "$ROOTFS/usr/bin/cosmic-applet-agentx"; then
  echo "  [FAIL] cosmic-applet-agentx must not be product path" >&2
  CHECK_OK=0
fi
# desktop system present?
if sudo test -x "$ROOTFS/usr/bin/gnome-shell" || sudo test -d "$ROOTFS/usr/share/gnome-shell" || sudo test -x "$ROOTFS/usr/sbin/gdm3" || sudo test -x "$ROOTFS/usr/sbin/gdm"; then
  printf '  [OK]   Ubuntu/GNOME desktop system markers\n'
else
  printf '  [MISS] GNOME desktop system markers\n'
  CHECK_OK=0
fi
ls -lah "$ISO_PARTIAL"
file "$ISO_PARTIAL" || true
if [ "$CHECK_OK" -ne 1 ]; then
  echo "❌ self-check failed — discard partial ISO and any receipt (no ISO_RECEIPT_PASS)" >&2
  rm -f "$ISO_PARTIAL" "${ISO_OUT}.RECEIPT.txt" "${ISO_OUT}.sha256" "$ISO_OUT"
  exit 1
fi

# 自检全绿 → atomic 晋升最终路径，再封 [9c] 收据
echo "=== [9c] ISO 出盘对账收据（自检通过后 · 双次 sha256 + 落盘）==="
mv -f "$ISO_PARTIAL" "$ISO_OUT"
if [ ! -f "$ISO_OUT" ]; then
  echo "ERR: [9c] ISO_OUT missing after promote: $ISO_OUT" >&2
  exit 1
fi
_iso_sz=$(stat -c%s "$ISO_OUT" 2>/dev/null || stat -f%z "$ISO_OUT")
_iso_mtime=$(stat -c %y "$ISO_OUT" 2>/dev/null || stat -f %Sm "$ISO_OUT")
if ! command -v sha256sum >/dev/null 2>&1; then
  echo "ERR: [9c] sha256sum missing — cannot seal ISO receipt" >&2
  rm -f "$ISO_OUT"
  exit 1
fi
_h1=$(sha256sum "$ISO_OUT" | awk '{print $1}')
_h2=$(sha256sum "$ISO_OUT" | awk '{print $1}')
if [ -z "$_h1" ] || [ "$_h1" != "$_h2" ]; then
  echo "ERR: [9c] sha256 mismatch or empty (h1=$_h1 h2=$_h2) — refuse" >&2
  rm -f "$ISO_OUT"
  exit 1
fi
if command -v xorriso >/dev/null 2>&1; then
  xorriso -indev "$ISO_OUT" -find /live/filesystem.squashfs -exec report_lba -- 2>/dev/null | grep -q . \
    || { echo "ERR: [9c] ISO missing /live/filesystem.squashfs" >&2; rm -f "$ISO_OUT"; exit 1; }
  xorriso -indev "$ISO_OUT" -find /agentos/recovery.squashfs -exec report_lba -- 2>/dev/null | grep -q . \
    || { echo "ERR: [9c] ISO missing /agentos/recovery.squashfs (P2 install hard-dep)" >&2; rm -f "$ISO_OUT"; exit 1; }
  if xorriso -indev "$ISO_OUT" -find /live/recovery.squashfs -exec report_lba -- 2>/dev/null | grep -q .; then
    echo "ERR: [9c] ISO still has /live/recovery.squashfs (live-boot stack poison)" >&2
    rm -f "$ISO_OUT"
    exit 1
  fi
fi
_receipt="${ISO_OUT}.RECEIPT.txt"
_shafile="${ISO_OUT}.sha256"
{
  echo "AgentOS_X_ISO_RECEIPT_v1"
  echo "ts_utc=$(date -u +%Y-%m-%dT%H:%M:%SZ)"
  echo "iso_path=$ISO_OUT"
  echo "size_bytes=${_iso_sz}"
  echo "mtime_host=${_iso_mtime}"
  echo "sha256=${_h1}"
  echo "sha256_verify=${_h2}"
  echo "sha256_match=yes"
  echo "host=$(hostname -f 2>/dev/null || hostname)"
  echo "work_dir=${WORK_DIR:-}"
  echo "runtime_version=${AGENTOS_RUNTIME_VERSION:-}"
  echo "fact_source=tip"
  echo "bake_policy=no_ota_tar_reapply"
  echo "sources_tip=${_SRC_TIP:-}"
  # legacy field: not applied into rootfs (kept empty / unset for receipts)
  echo "ota_package_not_reapplied=1"
  echo "git_pin=$(cd "${BUILD_DIR:-$SELF_DIR/../..}" 2>/dev/null && git rev-parse HEAD 2>/dev/null || echo unknown)"
  echo "self_check=PASS"
  # IM product binary provenance (P6 / [3im] · ban anonymous stale preinstall)
  echo "im_app_path=${IM_DESKTOP_APP_BINARY:-}"
  echo "im_app_sha256=${IM_APP_SHA256:-}"
  echo "im_app_md5=${IM_APP_MD5:-}"
  echo "im_app_monorepo_sha=${IM_APP_MONOREPO_SHA:-}"
  if [ -x "${WORK_DIR:-}/rootfs/usr/bin/agentnet-im-app" ] && command -v sha256sum >/dev/null 2>&1; then
    echo "im_rootfs_sha256=$(sha256sum "$WORK_DIR/rootfs/usr/bin/agentnet-im-app" | awk '{print $1}')"
  fi
} | tee "$_receipt"
printf '%s  %s\n' "$_h1" "$(basename "$ISO_OUT")" | tee "$_shafile"
if ! (cd "$(dirname "$ISO_OUT")" && sha256sum -c "$(basename "$_shafile")"); then
  echo "ERR: [9c] sha256sum -c failed — refuse" >&2
  rm -f "$ISO_OUT" "$_receipt" "$_shafile"
  exit 1
fi
echo "  [OK]   [9c] RECEIPT sealed: $_receipt"
echo "  [OK]   [9c] sha256=$_h1 size=${_iso_sz}"
echo "ISO_RECEIPT_PASS sha256=$_h1"
echo "✅ AgentOS X Desktop ISO ready (self-check PASS · receipt after self-check · no COSMIC)"
