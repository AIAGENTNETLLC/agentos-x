#!/usr/bin/env bash
# bake 脚本在 rootfs chroot 内外调用：把 base-security 钉包装进 ISO rootfs。
# 用法：ROOTFS=... FLAVOR=desktop|server bash install-pinned-in-chroot.sh
set -euo pipefail
SELF_DIR="$(cd "$(dirname "$0")" && pwd)"
ROOTFS="${ROOTFS:?ROOTFS required}"
FLAVOR="${FLAVOR:-desktop}"

[[ -d "$ROOTFS" ]] || { echo "ERR: ROOTFS not a dir: $ROOTFS" >&2; exit 1; }

sudo mkdir -p "$ROOTFS/usr/local/lib/agentos-base-security"
# 方案 B：只带 json + apply。.env 已废弃（v2.2 起版本号由 sync-pins-from-archive.sh 生成）
# bake 可传 BASE_SECURITY_PINS_JSON 指向 WORK 内生成物，禁止为烤盘改脏 tip 仓 pins
_PINS_SRC="${BASE_SECURITY_PINS_JSON:-$SELF_DIR/package-pins.json}"
if [ ! -f "$_PINS_SRC" ]; then
  echo "ERR: package-pins.json missing: $_PINS_SRC" >&2
  exit 1
fi
sudo cp -a "$_PINS_SRC" \
  "$ROOTFS/usr/local/lib/agentos-base-security/package-pins.json"
sudo cp -a "$SELF_DIR/apply-base-security.sh" \
  "$ROOTFS/usr/local/lib/agentos-base-security/"
sudo chmod 755 "$ROOTFS/usr/local/lib/agentos-base-security/apply-base-security.sh"
echo "[bake] pins source: $_PINS_SRC"

# 构建期允许 apt 钉版本（非产品路径）
sudo cp -a "$SELF_DIR/apply-base-security.sh" "$ROOTFS/tmp/apply-base-security.sh"
sudo chroot "$ROOTFS" /bin/bash -c "
  export DEBIAN_FRONTEND=noninteractive
  export AGENTOS_BASE_ALLOW_APT=1
  export BASE_SECURITY_PINS_JSON=/usr/local/lib/agentos-base-security/package-pins.json
  export BASE_SECURITY_POOL_DIR=/usr/local/lib/agentos-base-security/pool
  bash /tmp/apply-base-security.sh '$FLAVOR'
  rm -f /tmp/apply-base-security.sh
"
echo "[bake] base-security pins applied flavor=$FLAVOR"
