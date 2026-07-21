#!/usr/bin/env bash
# =============================================================================
# PRE-FLIGHT · Desktop ISO 烤盘前硬门禁（SpaceX 式：点火前检查，不是爆炸后复盘）
# =============================================================================
# 必须在 debootstrap / rm -rf WORK_DIR 之前全部 PASS。
# 任一 FAIL → exit 1 · 禁止开烤。
#
# ── 同源 + 版本分治（强制 · 2026-07-20 修订）──────────────────────────────
#   tip = 能力真相。OTA_VER 随发包自增；ISO_VER 仅 kent 批准（本脚本不设 ISO_VER）。
#   本脚本在「批准烤 ISO」时跑：校验合入用的 OTA 包（OTA_VER）与 tip 材料，
#   不是要求每次 OTA 都烤盘，也不是 OTA_VER == ISO_VER。
#   AGENTOS_RUNTIME_VERSION = 合入包 OTA_VER（与包名/META 一致）
#   AGENTOS_OTA_PACKAGE = 烤时 tip 上 GATE 的 agentx-{OTA_VER}.tar.gz
#   禁止：扫盘 max 文件名 tar；禁止未批 ISO 却当发版。
#   真源：delivery/DECISION_源码_OTA_ISO_同源三角_口径统一_2026-07-20.md
#
# 用法（仅 kent 已批 ISO 发版时）:
#   export AGENTOS_RUNTIME_VERSION=OTA_VER
#   export AGENTOS_OTA_PACKAGE=/path/to/agentx-OTA_VER.tar.gz
#   bash deploy/gates/preflight-desktop-iso-bake.sh
#
# 环境变量:
#   AGENTX_BINARY · AGENTX_API_BINARY · AGENTOS_OTA_PACKAGE（合入用 OTA_VER 包）
#   AGENTOS_RUNTIME_VERSION（OTA_VER）· AGENTOS_SHELL_STACK_DEB_DIR
#   AGENTOS_SOURCES（远端 tip · clean）· IM · CONTROL_CENTER_PAYLOAD
#   BUILD_DIR · SELF_DIR（可选）
#
# 禁止: ALLOW_SKIP_PREFLIGHT=1 跳过（仅 kent 明文授权事故恢复时可设 · 仍打日志）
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
SHELL_DEB_DIR="${AGENTOS_SHELL_STACK_DEB_DIR:-/srv/agentnet-data/dev/debs/agentos-shell-stack}"

echo "=============================================="
echo " PRE-FLIGHT Desktop ISO bake (fail-closed)"
echo "=============================================="
echo "  BUILD_DIR=$BUILD_DIR"
echo "  SELF_DIR=$SELF_DIR"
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

# ── P1 · 烤盘脚本齐套 ──────────────────────────────────────────────────────
echo "--- P1 bake scripts ---"
for f in \
  "$SELF_DIR/build-desktop-iso.sh" \
  "$SELF_DIR/install-to-disk.sh" \
  "$SELF_DIR/assert-rootfs-setuid.sh" \
  "$SELF_DIR/assert-desktop-systemd-enable.sh" \
  "$SELF_DIR/apply-ota-package-into-rootfs.sh" \
  "$SELF_DIR/desktop-base/install-agentos-desktop-base.sh" \
  "$SELF_DIR/desktop-base/package-set.list" \
  "$SELF_DIR/desktop-base/src/scripts/apply-login-brand.sh" \
  "$SELF_DIR/desktop-base/src/scripts/apply-material-rebrand.sh"
do
  if [ -f "$f" ]; then ok "script $(basename "$f")"; else bad "missing $f"; fi
done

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
  if "$AGENTX_BINARY" upgrade --help 2>&1 | grep -q -- '--package' \
    && "$AGENTX_BINARY" upgrade --help 2>&1 | grep -q -- '--ota-manifest'; then
    ok "agentx upgrade --package + --ota-manifest"
  else
    bad "agentx missing --package/--ota-manifest (thin CLI)"
  fi
else
  bad "AGENTX_BINARY not executable (${AGENTX_BINARY:-unset})"
fi

if [ -x "${AGENTX_API_BINARY:-}" ]; then
  ok "agentx-api present ($AGENTX_API_BINARY)"
else
  bad "agentx-api missing (${AGENTX_API_BINARY:-unset})"
fi

# ── P3 · 烤盘合入用 OTA 包（OTA_VER · 非 ISO_VER · 非盘上乱抓）──────────────
# AGENTOS_RUNTIME_VERSION = 合入 OTA 的 OTA_VER（runtime 戳）
# ISO 产品发版号 ISO_VER 不在本脚本内设定（仅 kent 批准后的命名/发布）
echo "--- P3 dual-track OTA package (bake-in OTA_VER) ---"
if [ -z "${AGENTOS_RUNTIME_VERSION:-}" ]; then
  bad "AGENTOS_RUNTIME_VERSION unset — 须为合入 OTA 的 OTA_VER（禁止猜盘上最新 tar）"
else
  ok "AGENTOS_RUNTIME_VERSION=$AGENTOS_RUNTIME_VERSION（合入 OTA_VER · ≠ISO 发版号）"
fi

_OTA="${AGENTOS_OTA_PACKAGE:-}"
# 仅允许按 OTA_VER 解析固定路径 — 禁止 ls 目录取 max 文件名
if [ -z "$_OTA" ] && [ -n "${AGENTOS_RUNTIME_VERSION:-}" ]; then
  for _c in \
    "/srv/agentnet-data/dev/ota-build/agentx-${AGENTOS_RUNTIME_VERSION}.tar.gz" \
    "/srv/agentnet-data/iso-bake/out/agentx-${AGENTOS_RUNTIME_VERSION}.tar.gz"
  do
    [ -f "$_c" ] && _OTA="$_c" && break
  done
fi
if [ -n "$_OTA" ] && [ -f "$_OTA" ]; then
  _base=$(basename "$_OTA")
  if [ -n "${AGENTOS_RUNTIME_VERSION:-}" ] && [[ "$_base" != *"${AGENTOS_RUNTIME_VERSION}"* ]]; then
    bad "OTA basename $_base 不含 OTA_VER=$AGENTOS_RUNTIME_VERSION — 须烤时 tip 对应 GATE 包"
  else
    _osz=$(stat -c%s "$_OTA" 2>/dev/null || stat -f%z "$_OTA" 2>/dev/null || echo 0)
    if [ "$_osz" -gt 10000000 ]; then
      ok "bake-in OTA package $_OTA ($_osz bytes · OTA_VER=$AGENTOS_RUNTIME_VERSION)"
      _meta_ver=""
      if command -v tar >/dev/null 2>&1; then
        # set -euo pipefail: first path may miss; never abort preflight on tar miss
        _meta_ver=$(tar -xOf "$_OTA" META.json 2>/dev/null | sed -n 's/.*"version"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' | head -1) || true
        if [ -z "$_meta_ver" ]; then
          _meta_ver=$(tar -xOf "$_OTA" ./META.json 2>/dev/null | sed -n 's/.*"version"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' | head -1) || true
        fi
        if [ -z "$_meta_ver" ]; then
          _meta_ver=$(tar -xOf "$_OTA" ././META.json 2>/dev/null | sed -n 's/.*"version"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' | head -1) || true
        fi
      fi
      if [ -n "$_meta_ver" ]; then
        if [ "$_meta_ver" = "${AGENTOS_RUNTIME_VERSION}" ]; then
          ok "OTA META.json version=$_meta_ver == OTA_VER"
        else
          bad "OTA META version=$_meta_ver != OTA_VER=$AGENTOS_RUNTIME_VERSION"
        fi
      else
        warn "OTA 包内无 META.json version — 请确认包由烤时 tip GATE 打出"
      fi
    else
      bad "OTA package too small $_osz — $_OTA"
    fi
  fi
else
  bad "合入用 OTA 包缺失 — 须 tip 上 GATE 的 agentx-\${AGENTOS_RUNTIME_VERSION}.tar.gz（禁止无关库存 tar）"
fi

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

# ── P5 · AgentOS-Sources UI 全量 + 必须 = 远端 tip ─────────────────────────
echo "--- P5 AgentOS-Sources install-all-ui + remote tip ---"
# 铁律（kent）：烤盘 UI 必须是远端 tip，不是工作区随便 checkout / 不是「文件齐就行」
# 默认 remote=origin branch=main；可用 AGENTOS_SOURCES_REMOTE / AGENTOS_SOURCES_BRANCH 覆盖
_SOURCES=""
for _sr in \
  "${AGENTOS_SOURCES:-}" \
  "/Users/kentlee/project/AgentOS X/AgentOS-Sources" \
  "/srv/agentnet-data/src/AgentOS-Sources" \
  "$BUILD_DIR/../AgentOS-Sources"
do
  if [ -n "$_sr" ] && [ -f "$_sr/scripts/install-all-ui.sh" ] && [ -d "$_sr/components/ui" ]; then
    _SOURCES="$_sr"
    break
  fi
done
if [ -z "$_SOURCES" ]; then
  bad "AgentOS-Sources not found (need scripts/install-all-ui.sh + components/ui)"
else
  ok "Sources root=$_SOURCES"
  _ORDER="theme-yaru-agentos wallpaper-agentos window-chrome-gtk settings-shell settings-panel-system-ota system-notify files-nautilus terminal-gnome icon-kit app-entry-kit applications-browser software-manager agentx-llm-config dock-agentos shell-chrome-gnome"
  _miss=0
  for c in $_ORDER; do
    if [ ! -f "$_SOURCES/components/ui/$c/install.sh" ]; then
      bad "UI component missing install.sh: $c"
      _miss=1
    fi
  done
  [ "$_miss" = "0" ] && ok "all 14 UI components have install.sh"

  # --- 远端 tip 硬门禁 ---
  if [ ! -d "$_SOURCES/.git" ] && [ ! -f "$_SOURCES/.git" ]; then
    bad "AgentOS-Sources is not a git checkout — cannot verify remote tip ($_SOURCES)"
  else
    _SRC_REMOTE="${AGENTOS_SOURCES_REMOTE:-}"
    _SRC_BRANCH="${AGENTOS_SOURCES_BRANCH:-main}"
    if [ -z "$_SRC_REMOTE" ]; then
      for _r in origin github forgejo; do
        if git -C "$_SOURCES" remote get-url "$_r" >/dev/null 2>&1; then
          _SRC_REMOTE="$_r"
          break
        fi
      done
    fi
    if [ -z "$_SRC_REMOTE" ]; then
      bad "AgentOS-Sources has no git remote (origin/github/forgejo) — cannot verify tip"
    else
      _local_sha=$(git -C "$_SOURCES" rev-parse HEAD 2>/dev/null || echo "")
      _local_short=$(git -C "$_SOURCES" rev-parse --short HEAD 2>/dev/null || echo "?")
      if [ -z "$_local_sha" ]; then
        bad "cannot rev-parse HEAD in $_SOURCES"
      else
        ok "Sources local HEAD=$_local_short ($_local_sha)"
        # fetch remote tip (fail-closed if network/auth fails)
        if ! git -C "$_SOURCES" fetch --quiet "$_SRC_REMOTE" "$_SRC_BRANCH" 2>/tmp/agentos-sources-fetch.err; then
          bad "git fetch $_SRC_REMOTE $_SRC_BRANCH failed — refuse bake without remote tip (see /tmp/agentos-sources-fetch.err)"
          if [ -f /tmp/agentos-sources-fetch.err ]; then
            echo "         $(head -3 /tmp/agentos-sources-fetch.err | tr '\n' ' ')" >&2
          fi
        else
          _remote_sha=$(git -C "$_SOURCES" rev-parse "FETCH_HEAD" 2>/dev/null \
            || git -C "$_SOURCES" rev-parse "$_SRC_REMOTE/$_SRC_BRANCH" 2>/dev/null \
            || echo "")
          _remote_short=$(git -C "$_SOURCES" rev-parse --short "$_remote_sha" 2>/dev/null || echo "?")
          if [ -z "$_remote_sha" ]; then
            bad "cannot resolve remote tip after fetch $_SRC_REMOTE/$_SRC_BRANCH"
          elif [ "$_local_sha" = "$_remote_sha" ]; then
            ok "Sources == remote tip $_SRC_REMOTE/$_SRC_BRANCH @ $_remote_short"
          else
            bad "Sources HEAD $_local_short != remote tip $_remote_short ($_SRC_REMOTE/$_SRC_BRANCH) — must checkout remote tip before bake"
            echo "         fix: git -C \"$_SOURCES\" fetch $_SRC_REMOTE && git -C \"$_SOURCES\" checkout $_SRC_BRANCH && git -C \"$_SOURCES\" reset --hard $_SRC_REMOTE/$_SRC_BRANCH" >&2
          fi
          # dirty tree also refuse (not a clean tip)
          if ! git -C "$_SOURCES" diff --quiet 2>/dev/null \
            || ! git -C "$_SOURCES" diff --cached --quiet 2>/dev/null; then
            bad "AgentOS-Sources working tree dirty — bake requires clean remote tip checkout"
          else
            ok "Sources working tree clean"
          fi
        fi
      fi
    fi
  fi
fi

# ── P6 · IM Linux ELF ─────────────────────────────────────────────────────
echo "--- P6 IM desktop binary ---"
_IM="${IM_DESKTOP_APP_BINARY:-}"
if [ -z "$_IM" ]; then
  for cand in \
    "/srv/agentnet-data/ws/agentos-x/target/release/agentnet-im-app" \
    "$BUILD_DIR/target/release/agentnet-im-app" \
    "$SELF_DIR/../desktop-preinstall/usr/bin/agentnet-im-app"
  do
    [ -x "$cand" ] && _IM="$cand" && break
  done
fi
if [ -x "$_IM" ]; then
  if command -v file >/dev/null 2>&1 && file -b "$_IM" 2>/dev/null | grep -qi 'Mach-O'; then
    bad "IM binary is Mach-O (macOS): $_IM — rebuild Linux x86_64"
  elif command -v file >/dev/null 2>&1 && file -b "$_IM" 2>/dev/null | grep -qi 'ELF'; then
    ok "IM Linux ELF: $_IM"
  else
    warn "IM binary present but file(1) unclear: $_IM"
    ok "IM path exists: $_IM"
  fi
else
  bad "agentnet-im-app missing (Desktop hard requirement)"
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
  for _pid in office-suite-api agentos-x.core control-center im.desktop; do
    if grep -q "$_pid" "$_CATALOG"; then
      ok "preinstall-catalog mentions $_pid"
    else
      bad "preinstall-catalog missing $_pid"
    fi
  done
fi
# package-set 关键桌面预装包（apt 清单）
if [ -f "$SELF_DIR/desktop-base/package-set.list" ]; then
  for _need in gdm3 gnome-session nautilus gnome-terminal network-manager sudo accountsservice; do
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
# office-suite-api binary material (bake [3] copies it)
_OFFICE="${OFFICE_SUITE_API_BINARY:-}"
if [ -z "$_OFFICE" ] || [ ! -x "$_OFFICE" ]; then
  for cand in \
    "$BUILD_DIR/target/release/office-suite-api" \
    "/srv/agentnet-data/dev/target/agentos-x-ota-1321-full/release/office-suite-api" \
    "/srv/agentnet-data/ws/agentos-x/target/release/office-suite-api"
  do
    [ -x "$cand" ] && _OFFICE="$cand" && break
  done
fi
if [ -x "$_OFFICE" ]; then
  ok "office-suite-api binary: $_OFFICE"
else
  bad "office-suite-api binary missing (Desktop preinstall service)"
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
# GDM custom.conf 产品默认：autologin agentx + Wayland
if [ -f "$_GDM_SRC/custom.conf" ]; then
  if grep -Eiq 'WaylandEnable=true' "$_GDM_SRC/custom.conf"; then
    ok "gdm custom.conf: WaylandEnable=true"
  else
    bad "gdm custom.conf: missing WaylandEnable=true"
  fi
  if grep -Eq '^AutomaticLoginEnable=true' "$_GDM_SRC/custom.conf" \
    && grep -Eq '^AutomaticLogin=agentx' "$_GDM_SRC/custom.conf"; then
    ok "gdm custom.conf: AutomaticLogin=agentx"
  else
    bad "gdm custom.conf: must set AutomaticLoginEnable=true + AutomaticLogin=agentx"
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
