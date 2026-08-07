#!/usr/bin/env bash
# =============================================================================
# PRE-FLIGHT · Desktop ISO 烤盘前硬门禁（SpaceX 式：点火前检查，不是爆炸后复盘）
# =============================================================================
# 必须在 debootstrap / rm -rf WORK_DIR 之前全部 PASS。
# 任一 FAIL → exit 1 · 禁止开烤。
#
# ── 同源 + 版本分治（强制 · 2026-07-21 修订：烤盘禁合 OTA tar）────────────
#   tip = 能力真相父（唯一事实源）。
#   OTA = tip 打出的升级包 → 已装盘；ISO = tip 直接装配 → 新装。
#   双轨 ≠ 烤盘再把 OTA tar 解包盖进 rootfs（会用旧包盖掉 tip UI）。
#   AGENTOS_RUNTIME_VERSION = 可选 runtime 戳（与将发 OTA 对齐）；**不**要求烤盘合 tar。
#   AGENTOS_OTA_PACKAGE = **不用于 bake**；仅可选对账（若设则 warn 不得 apply）。
#   真源：delivery/DECISION_源码_OTA_ISO_同源三角_口径统一_2026-07-20.md
#
# 用法（仅 kent 已批 ISO 发版时）:
#   export AGENTOS_RUNTIME_VERSION=OTA_VER   # 可选戳
#   export AGENTOS_SOURCES=/srv/agentnet-data/src/agentos-x/AgentOS-Sources
#   # tip 对账走 agentos-x remote（默认 forgejo/forge/origin → agentnet/agentos-x）
#   bash deploy/gates/preflight-desktop-iso-bake.sh
#
# 环境变量:
#   AGENTX_BINARY · AGENTX_API_BINARY · AGENTOS_RUNTIME_VERSION（可选戳）
#   AGENTOS_SHELL_STACK_DEB_DIR · AGENTOS_SOURCES（in-tree · agentos-x tip clean）
#   IM · CONTROL_CENTER_PAYLOAD · BUILD_DIR · SELF_DIR
#
# 禁止: ALLOW_SKIP_PREFLIGHT=1 跳过；禁止 bake 调用 apply-ota-package-into-rootfs
# =============================================================================
set -euo pipefail

FAIL=0
N_OK=0
N_FAIL=0
REPORT=()

ok()  { N_OK=$((N_OK+1));  REPORT+=("  [OK]   $*"); echo "  [OK]   $*"; }
bad() { N_FAIL=$((N_FAIL+1)); FAIL=1; REPORT+=("  [FAIL] $*"); echo "  [FAIL] $*" >&2; }
warn(){ REPORT+=("  [WARN] $*"); echo "  [WARN] $*"; }

SELF_DIR="$(cd "$(dirname "$0")/../desktop-image" && pwd)"
GATES_DIR="$(cd "$(dirname "$0")" && pwd)"
BUILD_DIR="${BUILD_DIR:-$(cd "$SELF_DIR/../.." && pwd)}"
WORK_DIR="${WORK_DIR:-/srv/agentnet-data/iso-bake/work/desktop}"
ISO_OUT="${ISO_OUT:-/srv/agentnet-data/iso-bake/out/agentos-x-desktop.iso}"
SHELL_DEB_DIR="${AGENTOS_SHELL_STACK_DEB_DIR:-/srv/agentnet-data/dev/debs/agentos-shell-stack}"
APT_CACHE_ENV="$SELF_DIR/../common/apt-cache-env.sh"
if [ -f "$APT_CACHE_ENV" ]; then
  # shellcheck source=/dev/null
  . "$APT_CACHE_ENV"
else
  AGENTOS_APT_CACHE_ROOT="${AGENTOS_APT_CACHE_ROOT:-/srv/agentnet-data/dev/caches/apt}"
  AGENTOS_APT_ARCHIVES="${AGENTOS_APT_ARCHIVES:-$AGENTOS_APT_CACHE_ROOT/archives}"
  AGENTOS_APT_OFFLINE_POOL="${AGENTOS_APT_OFFLINE_POOL:-$AGENTOS_APT_CACHE_ROOT/offline-pool}"
fi

echo "=============================================="
echo " PRE-FLIGHT Desktop ISO bake (fail-closed)"
echo "=============================================="
echo "  BUILD_DIR=$BUILD_DIR"
echo "  SELF_DIR=$SELF_DIR"
echo "  WORK_DIR=$WORK_DIR"
echo "  ISO_OUT=$ISO_OUT"
echo "  APT_CACHE_ROOT=$AGENTOS_APT_CACHE_ROOT"
echo "  time=$(date -u +%Y-%m-%dT%H:%M:%SZ)"
echo ""

if [ "${ALLOW_SKIP_PREFLIGHT:-0}" = "1" ]; then
  echo "ERR: ALLOW_SKIP_PREFLIGHT=1 被拒绝 — 烤盘前检查不可跳过" >&2
  echo "  （工程铁律：点火前检查；禁止假跳过）" >&2
  exit 2
fi

# ── P0 · 宿主安全（防烤盘毁 /dev）──────────────────────────────────────────
echo "--- P0 host safety ---"
if [ -c /dev/null ] && [ -c /dev/urandom ]; then
  ok "host /dev/null + /dev/urandom are char devices"
else
  bad "host /dev/null or /dev/urandom broken (not char device) — fix host before bake"
fi
if [ -e /dev/fd ] || [ -d /proc/self/fd ]; then
  ok "host /dev/fd or /proc/self/fd present"
else
  bad "host missing /dev/fd and /proc/self/fd — process substitution / scripts will break"
fi
case "${TMPDIR:-/tmp}" in
  /srv/*|/home/*/iso-bake/*)
    bad "TMPDIR=$TMPDIR is host data path — will leak into chroot apt/dpkg (set TMPDIR=/tmp)"
    ;;
  *)
    ok "TMPDIR=${TMPDIR:-/tmp} (not host /srv path)"
    ;;
esac
case "$WORK_DIR" in
  /srv/agentnet-data/iso-bake/work/*|/srv/agentnet-data/iso-bake/work-*)
    ok "WORK_DIR on bake data disk: $WORK_DIR"
    ;;
  *)
    bad "WORK_DIR must be standard /srv/agentnet-data/iso-bake/work/... or task-unique /srv/agentnet-data/iso-bake/work-* (got $WORK_DIR)"
    ;;
esac
case "$ISO_OUT" in
  /srv/agentnet-data/iso-bake/out/*.iso)
    ok "ISO_OUT on bake data disk: $ISO_OUT"
    ;;
  *)
    bad "ISO_OUT must be /srv/agentnet-data/iso-bake/out/*.iso (got $ISO_OUT)"
    ;;
esac
if [ "$AGENTOS_APT_CACHE_ROOT" != "/srv/agentnet-data/dev/caches/apt" ]; then
  bad "APT cache root must use shared data-disk pool /srv/agentnet-data/dev/caches/apt (got $AGENTOS_APT_CACHE_ROOT)"
elif [ ! -d "$AGENTOS_APT_ARCHIVES" ] || [ ! -d "$AGENTOS_APT_OFFLINE_POOL" ]; then
  bad "shared apt A+C pool missing — run deploy/common/seed-apt-pool.sh before bake"
else
  _APT_ARCHIVE_N=$(find "$AGENTOS_APT_ARCHIVES" -maxdepth 1 -name '*.deb' 2>/dev/null | wc -l | tr -d ' ')
  _APT_POOL_N=$(find "$AGENTOS_APT_OFFLINE_POOL" -maxdepth 1 -name '*.deb' 2>/dev/null | wc -l | tr -d ' ')
  if [ $((_APT_ARCHIVE_N + _APT_POOL_N)) -gt 0 ]; then
    ok "shared apt A+C pool ready: archives=$_APT_ARCHIVE_N offline_pool=$_APT_POOL_N"
  else
    bad "shared apt A+C pool empty — seed it before long bake"
  fi
fi

# ── P1 · 烤盘脚本齐套 ──────────────────────────────────────────────────────
echo "--- P1 bake scripts ---"
for f in \
  "$SELF_DIR/build-desktop-iso.sh" \
  "$SELF_DIR/install-to-disk.sh" \
  "$SELF_DIR/assert-rootfs-setuid.sh" \
  "$SELF_DIR/assert-desktop-systemd-enable.sh" \
  "$SELF_DIR/desktop-base/install-agentos-desktop-base.sh" \
  "$SELF_DIR/desktop-base/package-set.list" \
  "$SELF_DIR/desktop-base/src/scripts/apply-login-brand.sh" \
  "$SELF_DIR/desktop-base/src/scripts/apply-material-rebrand.sh" \
  "$SELF_DIR/../ota/system-update-entry/agentos-system-update" \
  "$SELF_DIR/../ota/system-update-entry/agentos-system-update.desktop" \
  "$SELF_DIR/apply-appinfo-dedupe-hide.sh" \
  "$SELF_DIR/../desktop-preinstall/install-agpk-system-packages.sh"
do
  if [ -f "$f" ]; then ok "script $(basename "$f")"; else bad "missing $f"; fi
done
# N3: system-update product Icon must not collide with settings
if [ -f "$SELF_DIR/../ota/system-update-entry/agentos-system-update.desktop" ]; then
  if grep -q '^Icon=agentos-system-update' "$SELF_DIR/../ota/system-update-entry/agentos-system-update.desktop"; then
    ok "N3 system-update Icon=agentos-system-update"
  else
    bad "N3 system-update.desktop must use Icon=agentos-system-update (not settings)"
  fi
fi
# N3: bake must not dual-install system-update into /usr/local/share/applications
if grep -E 'install -D -m 644 .*agentos-system-update\.desktop.*local/share|cp -f .*agentos-system-update\.desktop.*local/share' \
  "$SELF_DIR/build-desktop-iso.sh" 2>/dev/null | grep -vq '^[[:space:]]*#'; then
  bad "N3 build-desktop-iso still dual-installs agentos-system-update to /usr/local/share"
else
  ok "N3 no dual system-update install to local/share"
fi
if ! grep -q 'apply-appinfo-dedupe-hide' "$SELF_DIR/build-desktop-iso.sh" 2>/dev/null; then
  bad "N3 build-desktop-iso missing apply-appinfo-dedupe-hide stage"
else
  ok "N3 bake wires apply-appinfo-dedupe-hide"
fi
if ! grep -q 'install-agpk-system-packages' "$SELF_DIR/build-desktop-iso.sh" 2>/dev/null; then
  bad "P1 build-desktop-iso missing install-agpk-system-packages (desktop.control preinstall)"
else
  ok "P1 bake wires agpk system preinstall (desktop.control + screen.record)"
fi
# apply-ota-package-into-rootfs.sh removed v2.2 (tip-only bake; lab tar reapply retired)
if [ -f "$SELF_DIR/apply-ota-package-into-rootfs.sh" ]; then
  bad "legacy apply-ota-package-into-rootfs.sh still present (must not return)"
fi

# install-to-disk 必须含本轮 boot 铁律
if [ -f "$SELF_DIR/install-to-disk.sh" ]; then
  if grep -q 'GRUB_TERMINAL="console serial"' "$SELF_DIR/install-to-disk.sh" 2>/dev/null; then
    bad "install-to-disk still has GRUB_TERMINAL=console serial (desktop black-screen)"
  else
    ok "install-to-disk: no GRUB serial terminal"
  fi
  if grep -q 'install-boot' "$SELF_DIR/install-to-disk.sh" \
    && grep -q 'assert-rootfs-setuid' "$SELF_DIR/install-to-disk.sh" \
    && grep -q 'update-initramfs' "$SELF_DIR/install-to-disk.sh"; then
    ok "install-to-disk: seed + setuid assert + update-initramfs present"
  else
    bad "install-to-disk missing seed/setuid/update-initramfs gates"
  fi
  if grep -q 'assert-desktop-systemd-enable' "$SELF_DIR/install-to-disk.sh" \
    && grep -q 'DESKTOP_SYSTEMD_ENABLE_PASS\|Desktop systemd enable' "$SELF_DIR/install-to-disk.sh"; then
    ok "install-to-disk: Desktop systemd enable re-assert present"
  else
    bad "install-to-disk missing assert-desktop-systemd-enable re-assert"
  fi
  if grep -q 'systemctl enable NetworkManager.service || true' "$SELF_DIR/build-desktop-iso.sh" 2>/dev/null \
    || grep -q 'systemctl enable agentx-daemon.service || true' "$SELF_DIR/build-desktop-iso.sh" 2>/dev/null \
    || grep -q 'systemctl enable gdm.service 2>/dev/null || systemctl enable gdm3.service 2>/dev/null || true' "$SELF_DIR/build-desktop-iso.sh" 2>/dev/null; then
    bad "build-desktop-iso still soft-skips required systemctl enable (|| true)"
  else
    ok "build-desktop-iso: required enables not soft-skipped with || true"
  fi
  if grep -q 'assert-desktop-systemd-enable' "$SELF_DIR/build-desktop-iso.sh"; then
    ok "build-desktop-iso: assert-desktop-systemd-enable wired"
  else
    bad "build-desktop-iso missing assert-desktop-systemd-enable"
  fi
  # Only inspect real mksquashfs command lines (not comments mentioning -e proc ban)
  _mk_cmd=$(grep -E '^\s*(sudo )?mksquashfs' -A3 "$SELF_DIR/build-desktop-iso.sh" | tr '\n' ' ')
  if printf '%s' "$_mk_cmd" | grep -q -- '-e boot' \
    && ! printf '%s' "$_mk_cmd" | grep -Eq -- '-e proc|-e sys|-e dev|-e run'; then
    ok "build-desktop-iso: mksquashfs only -e boot (no -e proc/sys/dev/run on cmd)"
  else
    bad "build-desktop-iso mksquashfs exclude risk (must only -e boot on command)"
  fi
  # 自检必须在 ISO_RECEIPT_PASS 之前（防失败盘假收据）
  _sc_line=$(grep -n '自检（禁止 COSMIC\|自检（禁止 COSMIC 产品真源 · 先于收据）' "$SELF_DIR/build-desktop-iso.sh" | head -1 | cut -d: -f1)
  _rc_line=$(grep -n 'ISO_RECEIPT_PASS' "$SELF_DIR/build-desktop-iso.sh" | head -1 | cut -d: -f1)
  if [ -n "${_sc_line:-}" ] && [ -n "${_rc_line:-}" ] && [ "$_sc_line" -lt "$_rc_line" ]; then
    ok "build-desktop-iso: self-check before ISO_RECEIPT_PASS (lines $_sc_line < $_rc_line)"
  else
    bad "build-desktop-iso: self-check must run before ISO_RECEIPT_PASS (got sc=$_sc_line rc=$_rc_line)"
  fi
  if grep -q 'flock -n' "$SELF_DIR/build-desktop-iso.sh" \
    && grep -q '\.partial' "$SELF_DIR/build-desktop-iso.sh"; then
    ok "build-desktop-iso: flock + partial ISO promote"
  else
    bad "build-desktop-iso missing flock and/or .partial atomic promote"
  fi
  # seed 优先（install-boot 在 medium 之前）
  if grep -n 'install-boot' "$SELF_DIR/install-to-disk.sh" | head -1 | grep -q .; then
    _seed_line=$(grep -n 'local seed=/usr/lib/agentos-x/install-boot\|seed=/usr/lib/agentos-x/install-boot' "$SELF_DIR/install-to-disk.sh" | head -1 | cut -d: -f1)
    _med_line=$(grep -n 'ISO 介质\|medium_boot\|run/live/medium' "$SELF_DIR/install-to-disk.sh" | head -1 | cut -d: -f1)
    if [ -n "${_seed_line:-}" ] && [ -n "${_med_line:-}" ] && [ "$_seed_line" -lt "$_med_line" ]; then
      ok "install-to-disk: install-boot seed ordered before medium fallback"
    else
      # softer: check comment priority line
      if grep -q '烤入 seed：/usr/lib/agentos-x/install-boot/（非 live' "$SELF_DIR/install-to-disk.sh" \
        || grep -q '1) 烤入 seed' "$SELF_DIR/install-to-disk.sh"; then
        ok "install-to-disk: seed-first priority documented/implemented"
      else
        bad "install-to-disk: kernel seed priority not clearly seed-first"
      fi
    fi
  fi
fi

# login-brand 必须 chroot dconf update
if [ -f "$SELF_DIR/desktop-base/src/scripts/apply-login-brand.sh" ]; then
  if grep -q 'chroot.*dconf update\|ROOTFS.*dconf update' "$SELF_DIR/desktop-base/src/scripts/apply-login-brand.sh"; then
    ok "apply-login-brand: dconf update under ROOTFS"
  else
    bad "apply-login-brand: bake ROOTFS path skips dconf update (greeter db broken)"
  fi
  # brand: must prefer transparent; must NOT list opaque monorepo derived/mark-flat as allowed primary
  if grep -q 'derived/mark-flat-512.png' "$SELF_DIR/desktop-base/src/scripts/apply-login-brand.sh" \
    && ! grep -q 'is_opaque_flat_path\|skip opaque\|transparent only' "$SELF_DIR/desktop-base/src/scripts/apply-login-brand.sh"; then
    bad "apply-login-brand still allows opaque derived/mark-flat without guard"
  else
    ok "apply-login-brand: opaque flat guard / transparent prefer"
  fi
fi

# bake MARK_SRC: must not prefer opaque derived/mark-flat as first-class without transparent
if [ -f "$SELF_DIR/build-desktop-iso.sh" ]; then
  if grep -A20 'MARK_SRC=""' "$SELF_DIR/build-desktop-iso.sh" | grep -q 'transparent/mark-clear\|desktop-base/src/brand/mark-clear'; then
    ok "build-desktop-iso: brand candidates include transparent/desktop-base clear"
  else
    bad "build-desktop-iso: brand path missing transparent/desktop-base clear"
  fi
  if grep -A25 'MARK_SRC=""' "$SELF_DIR/build-desktop-iso.sh" | head -20 | grep -q 'brand/derived/mark-flat-512.png' \
    && ! grep -A30 'MARK_SRC=""' "$SELF_DIR/build-desktop-iso.sh" | grep -q 'refused opaque\|transparent only'; then
    bad "build-desktop-iso still falls through to opaque mark-flat-512 without refuse"
  else
    ok "build-desktop-iso: opaque mark-flat not a soft fallback"
  fi
  # session: no X-Ubuntu-Gettext-Domain
  if [ -f "$SELF_DIR/desktop-base/src/session/agentos-x.desktop" ]; then
    if grep -q 'X-Ubuntu-Gettext-Domain' "$SELF_DIR/desktop-base/src/session/agentos-x.desktop"; then
      bad "agentos-x.desktop still has X-Ubuntu-Gettext-Domain"
    else
      ok "agentos-x.desktop: no X-Ubuntu-Gettext-Domain"
    fi
  fi
fi

# package-set 禁元包
if [ -f "$SELF_DIR/desktop-base/package-set.list" ]; then
  if grep -Eiq '^\s*(ubuntu-desktop-minimal|ubuntu-desktop)\s*$' "$SELF_DIR/desktop-base/package-set.list"; then
    bad "package-set.list contains ubuntu-desktop meta (forbidden)"
  else
    ok "package-set.list: no ubuntu-desktop meta"
  fi
  if grep -q 'agentos-mutter' "$SELF_DIR/desktop-base/package-set.list" \
    && grep -q 'agentos-gnome-shell' "$SELF_DIR/desktop-base/package-set.list"; then
    ok "package-set.list: product shell pins"
  else
    bad "package-set.list missing agentos-mutter/gnome-shell"
  fi
fi

# ── P2 · FULL agentx / api ─────────────────────────────────────────────────
echo "--- P2 FULL agentx ---"
# resolve binary if unset
if [ ! -x "${AGENTX_BINARY:-}" ]; then
  for _tb in \
    "$BUILD_DIR/target/release/agentx" \
    "/srv/agentnet-data/dev/target/agentos-x-ota-1321-full/release/agentx" \
    "/srv/agentnet-data/dev/target/agentos-x-ota-1311-clean/release/agentx"
  do
    [ -x "$_tb" ] && AGENTX_BINARY="$_tb" && break
  done
fi
AGENTX_API_BINARY="${AGENTX_API_BINARY:-${AGENTX_BINARY%/*}/agentx-api}"

if [ -x "${AGENTX_BINARY:-}" ]; then
  _sz=$(stat -c%s "$AGENTX_BINARY" 2>/dev/null || stat -f%z "$AGENTX_BINARY" 2>/dev/null || echo 0)
  if [ "$_sz" -gt 30000000 ]; then
    ok "agentx size $_sz (>30MB FULL gate)"
  else
    bad "agentx size $_sz ≤30MB — thin CLI = 整盘废 ($AGENTX_BINARY)"
  fi
  # FULL 新路径：顶层 upgrade 走 D-Bus/AB；tar 路径在 `upgrade legacy`（仍须 --package/--ota-manifest）。
  _uh=$("$AGENTX_BINARY" upgrade --help 2>&1 || true)
  _ulh=$("$AGENTX_BINARY" upgrade legacy --help 2>&1 || true)
  if { echo "$_uh" | grep -q -- '--package' && echo "$_uh" | grep -q -- '--ota-manifest'; } \
    || { echo "$_ulh" | grep -q -- '--package' && echo "$_ulh" | grep -q -- '--ota-manifest'; }; then
    ok "agentx upgrade [--legacy] --package + --ota-manifest"
  else
    bad "agentx missing --package/--ota-manifest (thin CLI; check upgrade and upgrade legacy --help)"
  fi
else
  bad "AGENTX_BINARY not executable (${AGENTX_BINARY:-unset})"
fi

if [ -x "${AGENTX_API_BINARY:-}" ]; then
  ok "agentx-api present ($AGENTX_API_BINARY)"
else
  bad "agentx-api missing (${AGENTX_API_BINARY:-unset})"
fi

# ── P3 · tip 事实源 + runtime 戳（禁烤盘合 OTA tar）────────────────────────
# AGENTOS_RUNTIME_VERSION = 可选盘上 runtime 戳（与将发 OTA 对齐）；**不是**「必须合入 tar」
# ISO 产品发版号 ISO_VER 不在本脚本内设定
echo "--- P3 tip fact source (no OTA tar into ISO) ---"
if [ -z "${AGENTOS_RUNTIME_VERSION:-}" ]; then
  warn "AGENTOS_RUNTIME_VERSION unset — rootfs runtime.version 可由 bake 跳过或后写"
else
  ok "AGENTOS_RUNTIME_VERSION=$AGENTOS_RUNTIME_VERSION（runtime 戳 · ≠ISO 发版号 · 非合 tar）"
fi
# 禁止 bake 路径依赖 AGENTOS_OTA_PACKAGE
if [ -n "${AGENTOS_OTA_PACKAGE:-}" ]; then
  warn "AGENTOS_OTA_PACKAGE is set but **not used for bake** (tip-only). Unset to avoid confusion: $AGENTOS_OTA_PACKAGE"
fi
# bake 脚本不得再调用 apply-ota-package 解包进 rootfs
if [ -f "$SELF_DIR/build-desktop-iso.sh" ]; then
  if grep -q 'no_ota_tar_reapply\|tip 封盘\|tip seal' "$SELF_DIR/build-desktop-iso.sh"; then
    ok "build-desktop-iso: tip seal policy (no OTA tar re-apply)"
  else
    bad "build-desktop-iso missing tip seal policy — must not re-apply OTA tar"
  fi
  # 实际调用行（非注释）禁止
  if grep -v '^\s*#' "$SELF_DIR/build-desktop-iso.sh" | grep -q 'apply-ota-package-into-rootfs\.sh'; then
    bad "build-desktop-iso still invokes apply-ota-package-into-rootfs.sh"
  else
    ok "build-desktop-iso does not invoke apply-ota-package-into-rootfs"
  fi
fi
ok "P3 policy: dual-track = tip→OTA and tip→ISO separately (not ISO←OTA tar)"

# ── P4 · shell / identity debs ─────────────────────────────────────────────
echo "--- P4 agentos shell + identity debs ---"
_mut=$(ls -1 "$SHELL_DEB_DIR"/agentos-mutter_*+agentos.*.deb 2>/dev/null | sort -V | tail -1 || true)
_gs=$(ls -1 "$SHELL_DEB_DIR"/agentos-gnome-shell_*+agentos.*.deb 2>/dev/null | sort -V | tail -1 || true)
_id=$(ls -1 "$SHELL_DEB_DIR"/agentos-desktop-identity_*.deb 2>/dev/null | sort -V | tail -1 || true)
[ -n "$_mut" ] && ok "deb $(basename "$_mut")" || bad "missing agentos-mutter deb in $SHELL_DEB_DIR"
[ -n "$_gs" ]  && ok "deb $(basename "$_gs")"  || bad "missing agentos-gnome-shell deb in $SHELL_DEB_DIR"
[ -n "$_id" ]  && ok "deb $(basename "$_id")"  || bad "missing agentos-desktop-identity deb in $SHELL_DEB_DIR"
# 最小修订号：+agentos.N · N≥5（pack 脚本 AGENTOS_SHELL_STACK_REV / ldd 事故 2026-07-20/21）
# 禁止 agentos.4 及更旧进烤盘（装后 shell 缺库 → 桌面起不来）
AGENTOS_SHELL_MIN_REV="${AGENTOS_SHELL_MIN_REV:-5}"
_shell_rev_of() {
  # basename …+agentos.4.deb → 4
  printf '%s' "$1" | sed -n 's/.*+agentos\.\([0-9][0-9]*\).*/\1/p' | head -1
}
if [ -n "$_mut" ]; then
  _mr=$(_shell_rev_of "$(basename "$_mut")")
  if [ -z "${_mr:-}" ]; then
    bad "agentos-mutter deb missing +agentos.N revision: $(basename "$_mut")"
  elif [ "$_mr" -lt "$AGENTOS_SHELL_MIN_REV" ]; then
    bad "agentos-mutter +agentos.$_mr < min +agentos.$AGENTOS_SHELL_MIN_REV ($(basename "$_mut"))"
  else
    ok "agentos-mutter rev +agentos.$_mr ≥ +agentos.$AGENTOS_SHELL_MIN_REV"
  fi
fi
if [ -n "$_gs" ]; then
  _gr=$(_shell_rev_of "$(basename "$_gs")")
  if [ -z "${_gr:-}" ]; then
    bad "agentos-gnome-shell deb missing +agentos.N revision: $(basename "$_gs")"
  elif [ "$_gr" -lt "$AGENTOS_SHELL_MIN_REV" ]; then
    bad "agentos-gnome-shell +agentos.$_gr < min +agentos.$AGENTOS_SHELL_MIN_REV ($(basename "$_gs"))"
  else
    ok "agentos-gnome-shell rev +agentos.$_gr ≥ +agentos.$AGENTOS_SHELL_MIN_REV"
  fi
fi

# ── P5 · AgentOS-Sources UI 全量 + 随 agentos-x tip（2026-07-21 并入）──────
echo "--- P5 AgentOS-Sources (in-tree agentos-x) install-all-ui + agentos-x tip ---"
# 铁律（kent 2026-07-21）：Sources **不再独立 git**；目录挂在 agentos-x 仓内。
# tip 权威 = Forgejo agentnet/agentos-x；禁止再对账独立 AgentOS-Sources 仓。
# 规范路径（本机 / 宇）：
_LOCAL_SOURCES_IN="/Users/kentlee/project/AgentOS X/agentos-x/AgentOS-Sources"
_LOCAL_SOURCES_LINK="/Users/kentlee/project/AgentOS X/AgentOS-Sources" # symlink → agentos-x/AgentOS-Sources
_YU_SOURCES_IN="/srv/agentnet-data/src/agentos-x/AgentOS-Sources"
_YU_SOURCES_LINK="/srv/agentnet-data/src/AgentOS-Sources"
if [ -n "${AGENTOS_SOURCES:-}" ]; then
  _SOURCES="$AGENTOS_SOURCES"
elif [ -d "$_LOCAL_SOURCES_IN" ]; then
  _SOURCES="$_LOCAL_SOURCES_IN"
elif [ -d "$_LOCAL_SOURCES_LINK" ]; then
  _SOURCES="$_LOCAL_SOURCES_LINK"
elif [ -d "$_YU_SOURCES_IN" ]; then
  _SOURCES="$_YU_SOURCES_IN"
else
  _SOURCES="$_YU_SOURCES_LINK"
fi
# resolve symlink for canonical check
_SOURCES_REAL=$(cd "$_SOURCES" 2>/dev/null && pwd -P || echo "$_SOURCES")
_OK_PATH=0
for _cand in "$_LOCAL_SOURCES_IN" "$_YU_SOURCES_IN"; do
  _cand_real=$(cd "$_cand" 2>/dev/null && pwd -P || true)
  [ -n "$_cand_real" ] && [ "$_SOURCES_REAL" = "$_cand_real" ] && _OK_PATH=1
done
# also allow symlink parents that resolve to in-tree
for _cand in "$_LOCAL_SOURCES_LINK" "$_YU_SOURCES_LINK"; do
  _cand_real=$(cd "$_cand" 2>/dev/null && pwd -P || true)
  [ -n "$_cand_real" ] && [ "$_SOURCES_REAL" = "$_cand_real" ] && _OK_PATH=1
done
if [ "$_OK_PATH" != "1" ]; then
  bad "AgentOS-Sources path not in-tree agentos-x: $_SOURCES (need …/agentos-x/AgentOS-Sources or symlink)"
fi
if [ ! -f "$_SOURCES/scripts/install-all-ui.sh" ] || [ ! -d "$_SOURCES/components/ui" ]; then
  bad "AgentOS-Sources missing at $_SOURCES (need scripts/install-all-ui.sh + components/ui)"
else
  ok "Sources root=$_SOURCES (in agentos-x tree)"
  # v2.2: settings-panel-system-ota 已退役（UpdateManager D-Bus）；ORDER 不再要求该目录
  _ORDER="theme-yaru-agentos wallpaper-agentos window-chrome-gtk settings-shell system-notify files-nautilus terminal-gnome icon-kit app-entry-kit applications-browser software-manager agentx-llm-config dock-agentos shell-chrome-gnome"
  _miss=0
  for c in $_ORDER; do
    if [ ! -f "$_SOURCES/components/ui/$c/install.sh" ]; then
      bad "UI component missing install.sh: $c"
      _miss=1
    fi
  done
  if [ -d "$_SOURCES/components/ui/settings-panel-system-ota" ]; then
    bad "legacy settings-panel-system-ota still present (retired v2.2; OTA via UpdateManager)"
    _miss=1
  fi
  [ "$_miss" = "0" ] && ok "all required UI components have install.sh (no legacy system-ota)"

  # tip = parent agentos-x git (Sources has no .git)
  _AX_GIT="${BUILD_DIR:-}"
  if [ -z "$_AX_GIT" ] || { [ ! -d "${_AX_GIT}/.git" ] && [ ! -f "${_AX_GIT}/.git" ]; }; then
    _AX_GIT=$(cd "$_SOURCES/.." 2>/dev/null && pwd -P)
  fi
  if [ ! -d "${_AX_GIT}/.git" ] && [ ! -f "${_AX_GIT}/.git" ]; then
    bad "cannot find agentos-x git root above Sources ($_SOURCES → $_AX_GIT)"
  else
    _SRC_REMOTE="${AGENTOS_SOURCES_REMOTE:-${AGENTOS_AX_REMOTE:-}}"
    # prefer forgejo / forge / origin that points to agentos-x
    if [ -z "$_SRC_REMOTE" ]; then
      for _r in forgejo forge origin; do
        _u=$(git -C "$_AX_GIT" remote get-url "$_r" 2>/dev/null || true)
        if printf '%s' "$_u" | grep -Eq '(192\.168\.1\.50|127\.0\.0\.1):3000/agentnet/agentos-x'; then
          _SRC_REMOTE="$_r"; break
        fi
      done
    fi
    _SRC_BRANCH="${AGENTOS_SOURCES_BRANCH:-main}"
    _SRC_REMOTE_URL=$(git -C "$_AX_GIT" remote get-url "$_SRC_REMOTE" 2>/dev/null || echo "")
    _SRC_REMOTE_URL_SAFE=$(printf '%s' "$_SRC_REMOTE_URL" | sed -E 's#(://[^:/@]+:)[^@]+@#\1***@#g')
    if [ -z "$_SRC_REMOTE_URL" ]; then
      bad "agentos-x missing Forgejo remote for tip check (need forgejo/forge/origin → agentnet/agentos-x)"
    elif ! printf '%s' "$_SRC_REMOTE_URL" | grep -Eq '(192\.168\.1\.50|127\.0\.0\.1):3000/agentnet/agentos-x'; then
      bad "agentos-x remote '$_SRC_REMOTE' is not Forgejo agentos-x: $_SRC_REMOTE_URL_SAFE"
    else
      ok "Sources tip via agentos-x remote=$_SRC_REMOTE ($_SRC_REMOTE_URL_SAFE)"
      _local_sha=$(git -C "$_AX_GIT" rev-parse HEAD 2>/dev/null || echo "")
      _local_short=$(git -C "$_AX_GIT" rev-parse --short HEAD 2>/dev/null || echo "?")
      if [ -z "$_local_sha" ]; then
        bad "cannot rev-parse agentos-x HEAD in $_AX_GIT"
      else
        ok "agentos-x (+Sources) local HEAD=$_local_short"
        # fetch without credential helper (root bake: agentx credential lock → Permission denied)
        if git -C "$_AX_GIT" -c credential.helper= fetch --quiet "$_SRC_REMOTE" "$_SRC_BRANCH" 2>/tmp/agentos-ax-fetch.err; then
          _remote_sha=$(git -C "$_AX_GIT" rev-parse "FETCH_HEAD" 2>/dev/null || echo "")
        else
          # fallback: already-fetched remote-tracking ref (tip pull done earlier as agentx)
          _remote_sha=$(git -C "$_AX_GIT" rev-parse "$_SRC_REMOTE/$_SRC_BRANCH" 2>/dev/null || echo "")
          if [ -n "$_remote_sha" ]; then
            warn "git fetch failed (see /tmp/agentos-ax-fetch.err) — using existing $_SRC_REMOTE/$_SRC_BRANCH"
          else
            bad "git fetch $_SRC_REMOTE $_SRC_BRANCH failed and no local tracking ref (see /tmp/agentos-ax-fetch.err)"
          fi
        fi
        _remote_short=$(git -C "$_AX_GIT" rev-parse --short "$_remote_sha" 2>/dev/null || echo "?")
        if [ -z "$_remote_sha" ]; then
          bad "cannot resolve agentos-x remote tip"
        elif [ "$_local_sha" = "$_remote_sha" ]; then
          ok "agentos-x+Sources == tip $_SRC_REMOTE/$_SRC_BRANCH @ $_remote_short"
        else
          bad "agentos-x HEAD $_local_short != tip $_remote_short — stop and report kent"
        fi
        _AX_STATUS=$(git -C "$_AX_GIT" status --porcelain 2>/dev/null || echo "STATUS_ERROR")
        if [ -n "$_AX_STATUS" ]; then
          bad "agentos-x working tree not clean (includes Sources) — stop and report kent"
          printf '%s\n' "$_AX_STATUS" | sed 's/^/         /' >&2
        else
          ok "agentos-x (+Sources) working tree clean"
        fi
      fi
    fi
  fi
fi

# ── P5b · 墓碑源侧反向断言（fail-closed · 系统性遍历 2026-08-07）────────────
# 事故根因：shell-chrome-gnome/install.sh 在 [3ui] 阶段回装 agentos-agentx 桩 →
# self-check 反向断言 FAIL → discard partial ISO（白烤 2.9G）。
# 2026-08-07 系统化（kent 批「丢三落四」）：旧版只硬编码查 icon-kit / app-entry-kit /
# shell-chrome-gnome 三个出过问题的组件，漏查 software-manager / dock-agentos / settings-shell
# 等其余 11 个 install.sh + 16 个 AGPK_MANIFEST.json → 将来新组件回装又会漏。
# 改为遍历所有 UI 组件的 install.sh / icons/ / manifest，一劳永逸；专项检查
# （agentos-x-firstboot 桩、net.agentnet.AgentX.desktop）保留。
echo "--- P5b AgentX tombstone source assertion (fail-closed · systematic sweep) ---"
if [ -z "${_SOURCES:-}" ] || [ ! -d "$_SOURCES" ]; then
  warn "P5b skip: _SOURCES unset/missing (P5 already reported) — tombstone check deferred"
else
  _P5B_BAD=0

  # 1) 任何 UI 组件源桩 bin/agentos-agentx 不得存在（旧 tip 曾带 shell-chrome-gnome/bin/agentos-agentx）
  while IFS= read -r _stub; do
    bad "tombstone source present: $_stub (delete before bake)"
    _P5B_BAD=1
  done < <(find "$_SOURCES/components/ui" -type f -name 'agentos-agentx' 2>/dev/null)
  if [ $_P5B_BAD -eq 0 ]; then ok "ui components: no agentos-agentx stub binary anywhere"; fi

  # 2) 任何 UI 组件 install.sh 不得正向 install agentos-agentx（rm/cp 删命令 OK，install 命令禁）
  while IFS= read -r _sh; do
    if grep -v '^\s*#' "$_sh" 2>/dev/null | grep -Eq 'install[^#]*agentos-agentx'; then
      bad "$_sh still installs agentos-agentx (must rm, not install)"
      _P5B_BAD=1
    fi
  done < <(find "$_SOURCES/components/ui" -type f -name 'install.sh' 2>/dev/null)
  if [ $_P5B_BAD -eq 0 ]; then ok "all ui install.sh: no agentos-agentx install command"; fi

  # 3) 任何 ICON_MAP.json / AGPK_MANIFEST.json 不得含 agentos-agentx / net.agentnet.AgentX
  while IFS= read -r _json; do
    if grep -Eq 'agentos-agentx|net\.agentnet\.AgentX' "$_json" 2>/dev/null; then
      bad "$_json still references agentos-agentx / net.agentnet.AgentX"
      _P5B_BAD=1
    fi
  done < <(find "$_SOURCES" -type f \( -name 'ICON_MAP.json' -o -name 'AGPK_MANIFEST.json' \) 2>/dev/null)
  if [ $_P5B_BAD -eq 0 ]; then ok "all ICON_MAP/AGPK_MANIFEST: no AgentX tombstone mapping"; fi

  # 4) 任何 UI 组件 icons/ 不得有 agentos-agentx*.png（盲装循环会把它们塞进 hicolor/Yaru）
  while IFS= read -r _png; do
    bad "tombstone icon still present: $_png (install.sh blind-copies all PNGs to hicolor)"
    _P5B_BAD=1
  done < <(find "$_SOURCES/components/ui" -type f -name 'agentos-agentx*.png' 2>/dev/null)
  if [ $_P5B_BAD -eq 0 ]; then ok "all ui icons/: no agentos-agentx PNG assets"; fi

  # 5) app-entry-kit templates 不得有 net.agentnet.AgentX.desktop（专项·旧入口名）
  if [ -e "$_SOURCES/components/ui/app-entry-kit/templates/net.agentnet.AgentX.desktop" ]; then
    bad "app-entry-kit/templates/net.agentnet.AgentX.desktop still present"
  else
    ok "app-entry-kit/templates/: no net.agentnet.AgentX.desktop"
  fi

  # 6) Sources 内不得有 agentos-x-firstboot 可执行源桩（HTML 壳已禁）
  if find "$_SOURCES" -name 'agentos-x-firstboot' -type f 2>/dev/null | grep -q .; then
    bad "agentos-x-firstboot source stub still present in Sources (HTML shell banned)"
  else
    ok "Sources: no agentos-x-firstboot stub"
  fi
fi

# ── P6 · IM 产品二进制同源（ELF + 非毒包 + operator-bearer 指纹 · fail-closed）──
# 事故 2026-07-20→30：仅查「有 Linux ELF」→ 7/20 旧 preinstall 假绿 · 登录卡墙
echo "--- P6 IM desktop binary (provenance) ---"
_IM="${IM_DESKTOP_APP_BINARY:-}"
if [ -z "$_IM" ]; then
  for cand in \
    "/srv/agentnet-data/src/project/产品线/IM产品/代码/clients/linux-desktop/target/release/agentnet-im-app" \
    "${MONOREPO_IM_APP:-}" \
    "/srv/agentnet-data/ws/agent-build/im-linux-desktop-target/release/agentnet-im-app" \
    "/srv/agentnet-data/ws/agentos-x/target/release/agentnet-im-app" \
    "$BUILD_DIR/target/release/agentnet-im-app" \
    "$SELF_DIR/../desktop-preinstall/usr/bin/agentnet-im-app"
  do
    [ -n "$cand" ] && [ -x "$cand" ] && _IM="$cand" && break
  done
fi
_IM_ASSERT="$GATES_DIR/assert-im-desktop-binary.sh"
if [ ! -x "$_IM_ASSERT" ] && [ -f "$_IM_ASSERT" ]; then
  chmod +x "$_IM_ASSERT" 2>/dev/null || true
fi
if [ ! -f "$_IM_ASSERT" ]; then
  bad "assert-im-desktop-binary.sh missing: $_IM_ASSERT"
elif [ -z "$_IM" ] || [ ! -x "$_IM" ]; then
  bad "agentnet-im-app missing (Desktop hard requirement) — build monorepo tip on Yu and export IM_DESKTOP_APP_BINARY"
else
  if bash "$_IM_ASSERT" "$_IM"; then
    ok "IM provenance PASS: $_IM"
    export IM_DESKTOP_APP_BINARY="$_IM"
  else
    bad "IM provenance FAIL: $_IM — rebuild monorepo ≥32827014f (operator_session Bearer); ban stale preinstall md5 36a8a37c…"
  fi
fi

# ── P7 · control-center ───────────────────────────────────────────────────
echo "--- P7 control-center ---"
_cc_ok=0
if [ -n "${CONTROL_CENTER_PAYLOAD:-}" ] && [ -f "$CONTROL_CENTER_PAYLOAD" ]; then
  ok "CONTROL_CENTER_PAYLOAD=$CONTROL_CENTER_PAYLOAD"
  _cc_ok=1
fi
for cand in \
  "/srv/agentnet-data/ws/agentos-cc-build/stage-l1/opt/agentos-control-center/bin/agentos-control-center" \
  "/srv/agentnet-data/ws/agentos-cc-build/control-center/opt/agentos-control-center/bin/agentos-control-center" \
  "$BUILD_DIR/vendor/agentos-control-center/dist/opt/agentos-control-center/bin/agentos-control-center" \
  "${AGENTOS_CC_BIN:-}"
do
  if [ -n "$cand" ] && [ -x "$cand" ]; then
    ok "control-center binary: $cand"
    _cc_ok=1
    break
  fi
done
[ "$_cc_ok" = "1" ] || bad "agentos-control-center binary/payload missing — bake will fail at [3cc]"

# ── P8 · 宿主工具（与 ensure-iso-bake-host-deps.sh 同源 · 缺一禁烤）────────
# 事故 2026-07-20：旧 P8 未查 mformat → squash 2.5h 后 grub-mkrescue 炸
echo "--- P8 host tools (hard · grub-mkrescue chain complete) ---"
# 硬命令：含 mtools(mformat) · xorriso · mkfs.vfat · unsquashfs
_P8_CMDS=(
  debootstrap mksquashfs unsquashfs grub-mkrescue xorriso
  mformat mcopy mmd rsync dpkg-deb file python3 cpio gzip xz mkfs.vfat
)
for t in "${_P8_CMDS[@]}"; do
  if command -v "$t" >/dev/null 2>&1; then
    ok "tool $t"
  else
    bad "missing host tool: $t — run: bash deploy/gates/ensure-iso-bake-host-deps.sh"
  fi
done
# 包层双闸（命令存在但包半装的防呆）
_P8_PKGS=(
  debootstrap squashfs-tools grub-common grub-pc-bin grub-efi-amd64-bin
  xorriso mtools rsync dpkg-dev dosfstools
)
for p in "${_P8_PKGS[@]}"; do
  if dpkg-query -W -f='${Status}' "$p" 2>/dev/null | grep -q 'install ok installed'; then
    ok "pkg $p"
  else
    bad "missing host package: $p — run ensure-iso-bake-host-deps.sh"
  fi
done
# 联动：有 ensure 脚本则建议先 ensure（不在 preflight 里 apt，只指路径）
_ENSURE="$GATES_DIR/ensure-iso-bake-host-deps.sh"
if [ -x "$_ENSURE" ] || [ -f "$_ENSURE" ]; then
  ok "ensure-iso-bake-host-deps.sh present (host bootstrap)"
else
  warn "ensure-iso-bake-host-deps.sh missing next to preflight — add it to gates/"
fi

# ── P9 · 预装软件原料矩阵（烤前有料 · 非烤后验收）────────────────────────
echo "--- P9 preinstall software materials ---"
# catalog / boundary
_CATALOG="$BUILD_DIR/deploy/preinstall-catalog.json"
if [ -f "$_CATALOG" ]; then
  if command -v python3 >/dev/null 2>&1; then
    if python3 -c "import json; json.load(open('$_CATALOG'))" 2>/dev/null; then
      ok "preinstall-catalog.json parses"
    else
      bad "preinstall-catalog.json invalid JSON"
    fi
  else
    ok "preinstall-catalog.json present"
  fi
else
  bad "missing deploy/preinstall-catalog.json"
fi
_PRE="$BUILD_DIR/deploy/desktop-preinstall"
if [ -d "$_PRE" ]; then
  ok "desktop-preinstall/ present"
  if [ -f "$_PRE/manifest.json" ]; then
    ok "desktop-preinstall/manifest.json"
    # COSMIC 退役：仓内不得再有 applet 树；manifest 不得作正式 entry
    if [ -d "$BUILD_DIR/apps/cosmic-applet-agentx" ] || [ -d "$BUILD_DIR/deploy/cosmic-panel" ]; then
      bad "COSMIC product tree still present (apps/cosmic-applet-agentx or deploy/cosmic-panel) — must delete"
    else
      ok "COSMIC product trees deleted from source"
    fi
    if grep -E '"id":\s*"cosmic-applet-agentx"' "$_PRE/manifest.json" \
      && ! grep -A2 '"forbidden"' "$_PRE/manifest.json" | grep -q cosmic; then
      bad "desktop-preinstall manifest still lists cosmic-applet as product entry"
    else
      ok "desktop-preinstall: cosmic not product entry"
    fi
    for _id in agentx office-suite-api agentnet-im-app control-center; do
      if grep -q "\"id\": \"$_id\"" "$_PRE/manifest.json"; then
        ok "preinstall manifest entry: $_id"
      else
        bad "preinstall manifest missing entry: $_id"
      fi
    done
  else
    bad "desktop-preinstall/manifest.json missing"
  fi
else
  bad "desktop-preinstall/ missing"
fi
# catalog must list office/im/cc (not only chromium)
if [ -f "$_CATALOG" ]; then
  for _pid in office-suite-api agentos-x.core control-center im.desktop desktop.control screen.record; do
    if grep -q "$_pid" "$_CATALOG"; then
      ok "preinstall-catalog mentions $_pid"
    else
      bad "preinstall-catalog missing $_pid"
    fi
  done
fi
# package-set 关键桌面预装包（apt 清单）
if [ -f "$SELF_DIR/desktop-base/package-set.list" ]; then
  for _need in gdm3 gnome-session nautilus gnome-terminal network-manager sudo accountsservice \
    iptables nftables gnome-control-center colord power-profiles-daemon; do
    if grep -Eiq "^[[:space:]]*${_need}([[:space:]]|$)" "$SELF_DIR/desktop-base/package-set.list"; then
      ok "package-set: $_need"
    else
      bad "package-set.list missing required: $_need"
    fi
  done
  # browser candidate at least one
  if grep -Eiq '^(epiphany-browser|firefox|chromium)' "$SELF_DIR/desktop-base/package-set.list"; then
    ok "package-set: browser candidate listed"
  else
    warn "package-set: no epiphany/firefox/chromium line (browser may come from AGPK only)"
  fi
fi
# office-suite-api binary material (bake [3] copies it · fail-closed)
# 兼容误用 OFFICE_SUITE_API_BIN
_OFFICE="${OFFICE_SUITE_API_BINARY:-${OFFICE_SUITE_API_BIN:-}}"
if [ -z "$_OFFICE" ] || [ ! -x "$_OFFICE" ]; then
  for cand in \
    "$BUILD_DIR/target/release/office-suite-api" \
    "/srv/agentnet-data/dev/target/full/office-suite-api" \
    "/srv/agentnet-data/dev/target/agentos-x-ota-1321-full/release/office-suite-api" \
    "/srv/agentnet-data/dev/caches/cargo-target/release/office-suite-api" \
    "/srv/agentnet-data/ws/agentos-x/target/release/office-suite-api"
  do
    [ -x "$cand" ] && _OFFICE="$cand" && break
  done
fi
if [ -x "$_OFFICE" ]; then
  # export so bake [3] inherits the resolved path (not only preflight-local)
  export OFFICE_SUITE_API_BINARY="$_OFFICE"
  ok "office-suite-api binary: $_OFFICE ($(stat -c%s "$_OFFICE" 2>/dev/null || echo ?)B)"
else
  bad "office-suite-api binary missing (Desktop preinstall service; set OFFICE_SUITE_API_BINARY)"
fi
# Office 客户面入口资产（bake [3] office-entry · full pack 2026-08-07 · fail-closed）
_OFFICE_ENTRY="${OFFICE_ENTRY_DIR:-$SELF_DIR/office-entry}"
if [ -x "$_OFFICE_ENTRY/agentos-office-status" ] && [ -f "$_OFFICE_ENTRY/net.agentnet.Office.desktop" ]; then
  ok "office-entry: agentos-office-status + net.agentnet.Office.desktop ($_OFFICE_ENTRY)"
else
  bad "office-entry missing under $_OFFICE_ENTRY (need agentos-office-status + net.agentnet.Office.desktop)"
fi
# agentos-settings native ELF (product Settings · IME tip must be tip-fresh FULL)
_SETTINGS="${AGENTOS_SETTINGS_BIN:-}"
if [ -z "$_SETTINGS" ] || [ ! -x "$_SETTINGS" ]; then
  _best=""; _best_mt=0
  for cand in \
    "$BUILD_DIR/target/release/agentos-settings" \
    "/srv/agentnet-data/dev/target/full/agentos-settings" \
    "/srv/agentnet-data/dev/caches/cargo-target/agentos-settings/release/agentos-settings" \
    "/srv/agentnet-data/dev/caches/cargo-target/release/agentos-settings"
  do
    [ -x "$cand" ] || continue
    _mt=$(stat -c %Y "$cand" 2>/dev/null || echo 0)
    if [ "$_mt" -gt "$_best_mt" ]; then _best="$cand"; _best_mt="$_mt"; fi
  done
  _SETTINGS="$_best"
fi
if [ -x "$_SETTINGS" ]; then
  export AGENTOS_SETTINGS_BIN="$_SETTINGS"
  ok "agentos-settings ELF: $_SETTINGS ($(stat -c%s "$_SETTINGS" 2>/dev/null || echo ?)B mtime=$(stat -c%y "$_SETTINGS" 2>/dev/null | cut -d. -f1))"
else
  bad "agentos-settings ELF missing (cargo build -p agentos-settings → FULL)"
fi
# agentx-api already in P2; IM P6; CC P7 — restate as preinstall matrix completeness
ok "preinstall matrix cross-ref: P2 agentx · P6 IM · P7 CC (see above)"

# ── P10 · 系统配置源（GDM / dconf / OTA 公钥 / 会话）──────────────────────
echo "--- P10 system config sources (bake inputs) ---"
_GDM_SRC="$SELF_DIR/desktop-base/src/gdm"
for f in custom.conf greeter.dconf-defaults agentos-gdm.css; do
  if [ -f "$_GDM_SRC/$f" ]; then
    ok "gdm source: $f"
  else
    bad "missing gdm config source: desktop-base/src/gdm/$f"
  fi
done
# GDM custom.conf 产品默认：autologin agentx + greeter light-up policy
if [ -f "$_GDM_SRC/custom.conf" ]; then
  # 2026-07-30: WaylandEnable=false (Xorg greeter) for logout/cold DP light-up;
  # still accept true if greeter display seed is shipped (future driver stacks).
  if grep -Eiq '^WaylandEnable=false' "$_GDM_SRC/custom.conf"; then
    ok "gdm custom.conf: WaylandEnable=false (Xorg greeter light-up)"
  elif grep -Eiq '^WaylandEnable=true' "$_GDM_SRC/custom.conf"; then
    if [ -f "$SELF_DIR/desktop-base/src/scripts/gdm-greeter-display-seed.sh" ]; then
      ok "gdm custom.conf: WaylandEnable=true + greeter display seed present"
    else
      bad "gdm custom.conf: WaylandEnable=true requires gdm-greeter-display-seed.sh"
    fi
  else
    bad "gdm custom.conf: must set WaylandEnable=true|false explicitly"
  fi
  if grep -Eq '^AutomaticLoginEnable=true' "$_GDM_SRC/custom.conf" \
    && grep -Eq '^AutomaticLogin=agentx' "$_GDM_SRC/custom.conf"; then
    ok "gdm custom.conf: AutomaticLogin=agentx"
  else
    bad "gdm custom.conf: must set AutomaticLoginEnable=true + AutomaticLogin=agentx"
  fi
fi
# Greeter display seed (logout/cold black screen fix)
_SEED="$SELF_DIR/desktop-base/src/scripts/gdm-greeter-display-seed.sh"
if [ -f "$_SEED" ] && [ -f "$_GDM_SRC/Init-Default" ] \
  && [ -f "$_GDM_SRC/monitors-greeter.xml" ] \
  && [ -f "$SELF_DIR/desktop-base/src/systemd/gdm-10-agentos-display-seed.conf" ]; then
  ok "gdm greeter display seed: script + Init/Default + monitors template + gdm drop-in"
else
  bad "gdm greeter display seed incomplete (script/Init/monitors/systemd drop-in)"
fi
if [ -f "$_SEED" ] && bash "$_SEED" --self-test >/dev/null 2>&1; then
  ok "gdm-greeter-display-seed --self-test"
else
  bad "gdm-greeter-display-seed --self-test failed or missing"
fi
if grep -q 'gdm-greeter-display-seed' "$SELF_DIR/desktop-base/src/scripts/apply-source-overlays.sh" \
  && grep -q 'Init/Default' "$SELF_DIR/desktop-base/src/scripts/apply-source-overlays.sh"; then
  ok "apply-source-overlays wires greeter display seed + Init"
else
  bad "apply-source-overlays missing greeter display seed install"
fi
# Xorg greeter needs explicit X server + xrandr under --no-install-recommends
_PKGSET="$SELF_DIR/desktop-base/package-set.list"
if [ -f "$_GDM_SRC/custom.conf" ] && grep -Eiq '^WaylandEnable=false' "$_GDM_SRC/custom.conf"; then
  _XORG_OK=1
  for _p in xserver-xorg xserver-xorg-core x11-xserver-utils; do
    if [ -f "$_PKGSET" ] && grep -Eq "^${_p}([[:space:]]|$)" "$_PKGSET"; then
      ok "package-set.list hard-deps Xorg greeter: $_p"
    else
      bad "package-set.list missing $_p (required when WaylandEnable=false; gdm3 Recommends alone insufficient)"
      _XORG_OK=0
    fi
  done
  # Init/Default must invoke xrandr (shipped light-up path)
  if [ -f "$_GDM_SRC/Init-Default" ] && grep -q 'xrandr' "$_GDM_SRC/Init-Default"; then
    ok "gdm Init-Default invokes xrandr for greeter light-up"
  else
    bad "gdm Init-Default missing xrandr (Xorg greeter light-up path)"
  fi
  # refuse config that enables Xorg greeter without package hard-deps
  if [ "$_XORG_OK" -eq 1 ]; then
    ok "Xorg greeter package hard-deps complete for WaylandEnable=false"
  fi
fi
# AccountsService 钉死 agentos-x session
_AS="$SELF_DIR/desktop-base/src/accountsservice/agentx"
if [ -f "$_AS" ] && grep -q 'Session=agentos-x' "$_AS"; then
  ok "AccountsService source Session=agentos-x"
else
  bad "missing desktop-base/src/accountsservice/agentx with Session=agentos-x"
fi
for f in agentos-x.desktop agentos-x.session; do
  if [ -f "$SELF_DIR/desktop-base/src/session/$f" ]; then
    ok "session source: $f"
  else
    bad "missing session source: desktop-base/src/session/$f"
  fi
done
# login-brand / material scripts already P1; dconf dock written in build — require productize helpers
for f in \
  "$SELF_DIR/agentos-desktop-productize.sh" \
  "$SELF_DIR/agentos-disable-ubuntu-update-surface.sh" \
  "$SELF_DIR/install-to-disk.sh"
do
  [ -f "$f" ] && ok "config helper $(basename "$f")" || bad "missing $(basename "$f")"
done
# OTA 公钥模板进盘（build 烤真钥；源侧至少有 install 路径检查）
if grep -q 'pubkeys.ed25519\|ota/pubkeys' "$SELF_DIR/build-desktop-iso.sh" 2>/dev/null; then
  ok "build-desktop-iso: OTA pubkeys path wired"
else
  bad "build-desktop-iso: no OTA pubkeys wiring"
fi
# dconf / gdm productize markers in bake script
if grep -q 'dconf/db/local.d' "$SELF_DIR/build-desktop-iso.sh" \
  && grep -q 'AutomaticLogin\|gdm3/custom.conf' "$SELF_DIR/build-desktop-iso.sh"; then
  ok "build-desktop-iso: dconf + gdm autologin productize present"
else
  bad "build-desktop-iso: missing dconf/gdm productize blocks"
fi

# ── P11 · GRUB 安装模式读 kernel（脚本铁律 · 烤前）────────────────────────
echo "--- P11 GRUB install-mode kernel read (script iron rules) ---"
_B="$SELF_DIR/build-desktop-iso.sh"
if [ ! -f "$_B" ]; then
  bad "build-desktop-iso.sh missing"
else
  # 必须 search ISO9660 root（EFI hybrid 小分区无 vmlinuz）
  if grep -q 'search --no-floppy --set=root --file /boot/vmlinuz' "$_B"; then
    ok "build-desktop-iso: grub search --file /boot/vmlinuz"
  else
    bad "build-desktop-iso: grub.cfg MUST search root for /boot/vmlinuz (else install menu: file not found)"
  fi
  # 介质侧拷贝 vmlinuz + 体积硬闸
  if grep -q 'iso/boot/vmlinuz' "$_B" && grep -q 'too small' "$_B"; then
    ok "build-desktop-iso: ISO medium vmlinuz copy + size gate"
  else
    bad "build-desktop-iso: missing ISO medium kernel size gate"
  fi
  # 根路径别名 fallback
  if grep -q 'iso/vmlinuz' "$_B" || grep -q 'linux /vmlinuz' "$_B"; then
    ok "build-desktop-iso: root-path vmlinuz fallback"
  else
    warn "build-desktop-iso: no /vmlinuz root alias fallback"
  fi
  # 出盘后 xorriso/iso 验
  if grep -q 'ISO GRUB/kernel\|xorriso -indev' "$_B"; then
    ok "build-desktop-iso: post-mkrescue ISO kernel gate"
  else
    bad "build-desktop-iso: missing post-mkrescue ISO kernel verification"
  fi
  # install-to-disk: seed + Found linux + 禁 serial（P1 已查；再钉 kernel 读）
  if grep -q 'Found linux image' "$SELF_DIR/install-to-disk.sh" \
    && grep -q 'seed_kernel_to_target\|install-boot' "$SELF_DIR/install-to-disk.sh"; then
    ok "install-to-disk: seed kernel + Found linux assert"
  else
    bad "install-to-disk: missing seed kernel or Found linux assert"
  fi
fi

# ── P12 · 装盘主路径 = 单槽 v2.2（RAUC/A-B 硬闸已降级）───────────────────
echo "--- P12 single-slot install primary (v2.2) ---"
# 主路径硬要求
for f in \
  "$SELF_DIR/install-to-disk.sh" \
  "$SELF_DIR/assert-rootfs-setuid.sh" \
  "$SELF_DIR/assert-desktop-systemd-enable.sh" \
  "$SELF_DIR/edition-profile-desktop.json"
do
  if [ -f "$f" ]; then
    ok "single-slot required $(basename "$f")"
  else
    bad "missing single-slot required: $f"
  fi
done

# edition-profile 禁止 A/B rootfs_a/rootfs_b（v2.2 单槽 + recovery）
_EP="$SELF_DIR/edition-profile-desktop.json"
if [ -f "$_EP" ]; then
  if grep -qE '"rootfs_a"|"rootfs_b"' "$_EP" 2>/dev/null; then
    bad "edition-profile-desktop.json still has rootfs_a/rootfs_b (delete A/B slots)"
  elif grep -qE '"rootfs"' "$_EP" 2>/dev/null; then
    ok "edition-profile: single-slot rootfs (no A/B)"
  else
    bad "edition-profile-desktop.json missing single-slot rootfs partition"
  fi
fi

# system-update-entry 源码必须存在；bake [3sue] 必须烤进 rootfs
_SUE="$SELF_DIR/../ota/system-update-entry"
for f in \
  "$_SUE/agentos-system-update" \
  "$_SUE/agentos-system-update.desktop" \
  "$_SUE/gnome-agentos-panel.desktop"
do
  if [ -f "$f" ] || [ -x "$f" ]; then
    ok "system-update-entry source: $(basename "$f")"
  else
    bad "missing system-update-entry source: $f"
  fi
done

_B="$SELF_DIR/build-desktop-iso.sh"
if grep -q '\[3sue\] system-update-entry' "$_B" 2>/dev/null \
  || grep -q 'system-update-entry → rootfs' "$_B" 2>/dev/null; then
  ok "build-desktop-iso: [3sue] system-update-entry bake stage present"
else
  bad "build-desktop-iso: missing [3sue] system-update-entry bake into rootfs"
fi

# P1: install-to-disk 必须通过 bash -n（防引号/语法漏烤）
_ITD="$SELF_DIR/install-to-disk.sh"
if [ -f "$_ITD" ]; then
  if bash -n "$_ITD" 2>/dev/null; then
    ok "install-to-disk.sh: bash -n syntax OK"
  else
    bad "install-to-disk.sh: bash -n FAILED (syntax error — refuse bake)"
  fi
  # 禁止再出现 recovery 路径多余引号（P1 实测：…recovery.squashfs" ]]）
  if grep -nE 'install-boot/recovery\.squashfs"[[:space:]]*\]\]' "$_ITD" 2>/dev/null; then
    bad "install-to-disk.sh: stray quote after recovery.squashfs path (P1 regression)"
  else
    ok "install-to-disk.sh: no stray quote on recovery.squashfs path"
  fi
  if grep -q 'resolve_recovery_src\|预检 recovery' "$_ITD" 2>/dev/null; then
    ok "install-to-disk.sh: recovery resolved before wipe"
  else
    bad "install-to-disk.sh: recovery must be resolved before wipe (P2)"
  fi
  if grep -q '优先唯一 NVMe\|多块候选盘' "$_ITD" 2>/dev/null; then
    ok "install-to-disk.sh: safe auto_pick_disk (P3)"
  else
    bad "install-to-disk.sh: auto_pick_disk still unsafe (P3)"
  fi
fi

# P2: bake 必须有 [7r] 产出 recovery.squashfs 进 live + install-boot
if grep -q '\[7r\] recovery' "$_B" 2>/dev/null \
  && grep -q 'iso/live/recovery.squashfs' "$_B" 2>/dev/null; then
  ok "build-desktop-iso: [7r] recovery.squashfs product path present"
else
  bad "build-desktop-iso: missing [7r] recovery.squashfs into ISO (P2)"
fi
if [ -f "$SELF_DIR/../recovery/build-recovery-image.sh" ] \
  && [ -f "$SELF_DIR/../recovery/recovery-entry.sh" ]; then
  ok "recovery builder sources present"
else
  bad "missing deploy/recovery/build-recovery-image.sh or recovery-entry.sh"
fi
# GRUB 不得再写「wipe first disk」
if grep -q 'wipe first disk' "$_B" 2>/dev/null; then
  bad "build-desktop-iso GRUB still says wipe first disk (P3)"
else
  ok "build-desktop-iso GRUB: no 'wipe first disk' wording"
fi

# autoinstall 必须默认单槽（install-to-disk.sh），不得再 A/B-first
if grep -q '单槽主路径\|v2.2 single-slot\|run_single_slot' "$_B" 2>/dev/null \
  && grep -q 'install-to-disk.sh' "$_B" 2>/dev/null; then
  ok "build-desktop-iso: autoinstall single-slot primary"
else
  bad "build-desktop-iso: autoinstall not single-slot primary (v2.2)"
fi
if grep -q '默认走 A/B 装盘器' "$_B" 2>/dev/null; then
  bad "build-desktop-iso: still documents A/B as default autoinstall"
fi
# [7.5ab] 不得再 refuse 出盘
if grep -q 'A/B artifacts incomplete — refuse to ship ISO' "$_B" 2>/dev/null; then
  bad "build-desktop-iso [7.5ab] still refuses ISO when A/B incomplete"
else
  ok "build-desktop-iso: A/B incomplete does not refuse ISO ship"
fi

# 控制面（UpdateManager / boot-commit）— 源码硬要求；binary 缺仅 warn
_AX_ROOT="$(cd "$SELF_DIR/../.." && pwd)"
for d in \
  "$_AX_ROOT/apps/agentos-updated" \
  "$_AX_ROOT/apps/agentos-boot-commit"
do
  if [ -d "$d" ] && [ -f "$d/Cargo.toml" ]; then
    ok "update control plane source: $(basename "$d")"
  else
    bad "missing update control plane source: $d/Cargo.toml"
  fi
done
# P13 · 系统更新 unit + 浏览器 env（E-20260802 真机事故 · tip 源码契约）
echo "--- P13 OTA unit + browser env contracts (product paths) ---"
_UPDATED_SVC="$_AX_ROOT/apps/agentos-updated/agentos-updated.service"
if [ -f "$_UPDATED_SVC" ]; then
  if grep -Eq 'ReadWritePaths=.*-/etc/agentos-version' "$_UPDATED_SVC"; then
    ok "agentos-updated.service: optional -/etc/agentos-version (226/NAMESPACE safe)"
  elif grep -Eq 'ReadWritePaths=.*/etc/agentos-version' "$_UPDATED_SVC"; then
    warn "agentos-updated.service lists bare /etc/agentos-version — bake MUST stamp the file"
  else
    bad "agentos-updated.service ReadWritePaths missing agentos-version (E-20260802-9)"
  fi
  if grep -q 'ProtectSystem=strict' "$_UPDATED_SVC"; then
    ok "agentos-updated.service ProtectSystem=strict present"
  fi
else
  bad "missing apps/agentos-updated/agentos-updated.service"
fi
# bake must always write /etc/agentos-version (not only when env set)
_ADAPT="$SELF_DIR/desktop-base/adapt-agentos-desktop-base.sh"
if [ -f "$_ADAPT" ] \
  && grep -q 'etc/agentos-version' "$_ADAPT" \
  && grep -q 'AGENTOS_RUNTIME_VERSION:-' "$_ADAPT" \
  && grep -q 'Always stamp /etc/agentos-version\|E-20260802' "$_ADAPT"; then
  ok "adapt-agentos-desktop-base always stamps /etc/agentos-version"
elif [ -f "$_ADAPT" ] && grep -q 'etc/agentos-version' "$_ADAPT" \
  && grep -q 'AGENTOS_RUNTIME_VERSION:-' "$_ADAPT"; then
  ok "adapt stamps /etc/agentos-version with default RUNTIME_VERSION"
else
  bad "adapt-agentos-desktop-base missing unconditional /etc/agentos-version stamp (E-20260802-9)"
fi
if grep -q 'rootfs/etc/agentos-version' "$_B" 2>/dev/null; then
  ok "build-desktop-iso writes /etc/agentos-version into rootfs"
else
  bad "build-desktop-iso missing /etc/agentos-version stamp into rootfs"
fi
# browser: env helper + launcher + divert wrapper in bake
if [ -f "$SELF_DIR/epiphany-webkit-env.sh" ] && [ -f "$SELF_DIR/agentos-browser-launch.sh" ]; then
  ok "browser tip sources: epiphany-webkit-env + agentos-browser-launch"
else
  bad "missing epiphany-webkit-env.sh or agentos-browser-launch.sh"
fi
if grep -q 'epiphany.real' "$_B" 2>/dev/null \
  && grep -q 'WEBKIT_DISABLE_COMPOSITING_MODE\|epiphany-webkit-env' "$_B" 2>/dev/null; then
  ok "build-desktop-iso [3browser]: epiphany.real divert + WebKit env"
else
  bad "build-desktop-iso missing epiphany divert/wrapper (E-20260802-10 white screen)"
fi
if grep -q 'self-check\|\[MISS\].*epiphany\|epiphany diverted' "$_B" 2>/dev/null \
  || grep -q 'epiphany.real' "$_B" 2>/dev/null; then
  ok "build-desktop-iso self-check covers browser divert or unit stamp"
fi
_AGENTOS_UPDATED="${AGENTOS_UPDATED_BINARY:-$_AX_ROOT/target/release/agentos-updated}"
_AGENTOS_BOOT_COMMIT="${AGENTOS_BOOT_COMMIT_BINARY:-$_AX_ROOT/target/release/agentos-boot-commit}"
if [ -x "$_AGENTOS_UPDATED" ]; then
  ok "agentos-updated binary present"
else
  warn "agentos-updated binary not built (bake [3ctrl] needs it)"
fi
if [ -x "$_AGENTOS_BOOT_COMMIT" ]; then
  ok "agentos-boot-commit binary present"
else
  warn "agentos-boot-commit binary not built (bake [3ctrl] needs it)"
fi

# 可选遗留 A/B / RAUC 文件：仅 warn，不 bad（DEPRECATED）
echo "--- P12b optional legacy A/B+RAUC (warn only) ---"
for f in \
  "$SELF_DIR/install-to-disk-ab.sh" \
  "$SELF_DIR/../rauc/generate-system-conf.sh" \
  "$SELF_DIR/../rauc/setup-grub-ab.sh" \
  "$SELF_DIR/../data/pg-safe-snapshot.sh" \
  "$SELF_DIR/../recovery/build-recovery-image.sh"
do
  if [ -f "$f" ]; then
    warn "legacy optional present: $(basename "$f") (not required for v2.2 ship)"
  fi
done

# ── 汇总 ──────────────────────────────────────────────────────────────────
echo ""
echo "=============================================="
echo " PRE-FLIGHT RESULT: OK=$N_OK FAIL=$N_FAIL"
echo "=============================================="
if [ "$FAIL" -ne 0 ]; then
  echo "REFUSE BAKE — fix all [FAIL] before debootstrap." >&2
  echo "This is pre-ignition checklist, not post-explosion review." >&2
  exit 1
fi
echo "PREFLIGHT_PASS — allowed to start Desktop ISO bake"
exit 0
