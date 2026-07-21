#!/usr/bin/env bash

# =============================================================================
# ⚠️  2026-07-21：本脚本 **禁止** 被 Desktop/Server ISO bake 调用。
# 事实源 = git tip。OTA tar 从 tip 打出给「已装盘升级」；烤盘再解包 = 二次假真相
# （事故：tip UI 0.5.5 被 OTA 包内 0.5.4 盖回）。
# 双轨 = tip→OTA 与 tip→ISO 各自装配，不是 ISO bake 再吃 OTA tar。
# 实验室/救援须：ACK_NOT_FOR_ISO_BAKE=1
# bake 见 build-desktop-iso.sh [6d] tip 封盘。
# =============================================================================
if [ "${ACK_NOT_FOR_ISO_BAKE:-}" != "1" ]; then
  echo "ERR: apply-ota-package-into-rootfs.sh is NOT for ISO bake." >&2
  echo "     Fact source = git tip. Dual-track ≠ re-apply OTA tar into squashfs." >&2
  echo "     Lab/rescue only: ACK_NOT_FOR_ISO_BAKE=1 $0 ..." >&2
  exit 2
fi

# Lab/rescue only (ACK_NOT_FOR_ISO_BAKE=1). Not ISO bake.
# OTA package layout (agentx-<ver>.tar.gz): bin/ · system-ui/ · control-center/ · web/ · META.json
#
# Usage (lab):
#   ACK_NOT_FOR_ISO_BAKE=1 ROOTFS=... AGENTOS_OTA_PACKAGE=.../agentx-VER.tar.gz \
#     bash apply-ota-package-into-rootfs.sh
#
set -euo pipefail

ROOTFS="${ROOTFS:?ROOTFS required}"
VERSION="${AGENTOS_RUNTIME_VERSION:-1.3.21}"
CDN_BASE="${AGENTOS_OTA_CDN_BASE:-https://downloads.aiagentnet.cloud/ota/agentx-runtime/stable}"
PACKAGE="${AGENTOS_OTA_PACKAGE:-}"
STAGE="${AGENTOS_OTA_STAGE:-}"

if [ ! -d "$ROOTFS" ]; then
  echo "ERR: ROOTFS not a directory: $ROOTFS" >&2
  exit 1
fi

cleanup() {
  if [ -n "${STAGE:-}" ] && [ "${STAGE_OWNED:-0}" = "1" ]; then
    rm -rf "$STAGE" 2>/dev/null || true
  fi
  for m in dev/pts dev sys proc; do
    umount -lf "$ROOTFS/$m" 2>/dev/null || true
  done
}
trap cleanup EXIT

if [ -z "$PACKAGE" ] || [ ! -f "$PACKAGE" ]; then
  # Prefer local known paths then CDN
  for cand in \
    "$PACKAGE" \
    "/srv/agentnet-data/dev/ota-build/agentx-${VERSION}.tar.gz" \
    "/srv/agentnet-data/iso-bake/out/agentx-${VERSION}.tar.gz" \
    "$HOME/iso-bake/out/agentx-${VERSION}.tar.gz"
  do
    if [ -n "$cand" ] && [ -f "$cand" ]; then
      PACKAGE="$cand"
      break
    fi
  done
fi

if [ -z "$PACKAGE" ] || [ ! -f "$PACKAGE" ]; then
  echo "apply-ota-package: downloading ${CDN_BASE}/agentx-${VERSION}.tar.gz"
  STAGE="$(mktemp -d "${TMPDIR:-/tmp}/ota-pkg.XXXXXX")"
  STAGE_OWNED=1
  PACKAGE="$STAGE/agentx-${VERSION}.tar.gz"
  if command -v curl >/dev/null 2>&1; then
    curl -fsSL -o "$PACKAGE" "${CDN_BASE}/agentx-${VERSION}.tar.gz"
  else
    wget -q -O "$PACKAGE" "${CDN_BASE}/agentx-${VERSION}.tar.gz"
  fi
fi

if [ -z "$STAGE" ] || [ ! -d "$STAGE" ]; then
  STAGE="$(mktemp -d "${TMPDIR:-/tmp}/ota-pkg.XXXXXX")"
  STAGE_OWNED=1
fi

echo "apply-ota-package: PACKAGE=$PACKAGE"
echo "apply-ota-package: ROOTFS=$ROOTFS"
echo "apply-ota-package: STAGE=$STAGE"

tar -xzf "$PACKAGE" -C "$STAGE"

# ── 1) Runtime binaries from OTA package (authoritative) ───────────────
if [ -x "$STAGE/bin/agentx" ]; then
  install -D -m 755 "$STAGE/bin/agentx" "$ROOTFS/usr/local/bin/agentx"
  ln -sfn /usr/local/bin/agentx "$ROOTFS/usr/bin/agentx" 2>/dev/null || true
  echo "  agentx from OTA package"
fi
if [ -x "$STAGE/bin/agentx-api" ]; then
  install -D -m 755 "$STAGE/bin/agentx-api" "$ROOTFS/usr/local/bin/agentx-api"
  echo "  agentx-api from OTA package"
fi
if [ -f "$STAGE/bin/agentos-browser-launch.sh" ]; then
  install -D -m 755 "$STAGE/bin/agentos-browser-launch.sh" \
    "$ROOTFS/usr/local/bin/agentos-browser-launch.sh"
fi

# ── 2) Version stamps from META or env ─────────────────────────────────
if [ -f "$STAGE/META.json" ]; then
  V="$(python3 -c "import json;print(json.load(open('$STAGE/META.json')).get('version',''))" 2>/dev/null || true)"
  if [ -n "$V" ]; then
    VERSION="$V"
  fi
fi
mkdir -p "$ROOTFS/opt/agentx"
printf '%s\n' "$VERSION" >"$ROOTFS/opt/agentx/version"
printf '%s\n' "$VERSION" >"$ROOTFS/opt/agentx/runtime.version"
if [ -f "$STAGE/META.json" ]; then
  install -D -m 644 "$STAGE/META.json" "$ROOTFS/etc/agentx/ota-package-meta.json"
fi
echo "  runtime.version=$VERSION"

# ── 3) privileged-settings from OTA (full OTA apply chain, not bake stub) ─
if [ -f "$STAGE/system-ui/lib/privileged-settings" ]; then
  install -D -m 755 "$STAGE/system-ui/lib/privileged-settings" \
    "$ROOTFS/usr/local/lib/agentos-x/privileged-settings"
  echo "  privileged-settings from OTA system-ui/lib"
elif [ -f "$STAGE/system-ui/lib/privileged-settings.sh" ]; then
  install -D -m 755 "$STAGE/system-ui/lib/privileged-settings.sh" \
    "$ROOTFS/usr/local/lib/agentos-x/privileged-settings"
fi

# ── 4) Stage package inside rootfs and chroot-apply system-ui + CC ──────
PKG_IN="/tmp/agentos-ota-pkg-$$"
mkdir -p "$ROOTFS$PKG_IN"
# copy only needed trees (avoid huge double if STAGE is huge - still needed for chroot paths)
cp -a "$STAGE/system-ui" "$ROOTFS$PKG_IN/" 2>/dev/null || true
cp -a "$STAGE/control-center" "$ROOTFS$PKG_IN/" 2>/dev/null || true
cp -a "$STAGE/web" "$ROOTFS$PKG_IN/" 2>/dev/null || true
cp -a "$STAGE/bin" "$ROOTFS$PKG_IN/" 2>/dev/null || true
cp -a "$STAGE/META.json" "$ROOTFS$PKG_IN/" 2>/dev/null || true
cp -a "$STAGE/base" "$ROOTFS$PKG_IN/" 2>/dev/null || true

# ensure tools for install-all-ui
for m in proc sys dev dev/pts; do
  mkdir -p "$ROOTFS/$m"
done
mount --bind /proc "$ROOTFS/proc" 2>/dev/null || true
mount --bind /sys "$ROOTFS/sys" 2>/dev/null || true
mount --bind /dev "$ROOTFS/dev" 2>/dev/null || true
mount --bind /dev/pts "$ROOTFS/dev/pts" 2>/dev/null || true

# chroot: base penetrate FIRST, then system-ui + control-center
chroot "$ROOTFS" /bin/bash -eux -c "
  export PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
  export DEBIAN_FRONTEND=noninteractive
  command -v rsync >/dev/null 2>&1 || (apt-get update -qq && apt-get install -y -qq rsync) || true
  # ── base OS penetrate (security + desktop-base) ──
  if [ -f '$PKG_IN/base/apply.sh' ]; then
    chmod +x '$PKG_IN/base/apply.sh' '$PKG_IN/base/apply-base-security.sh' 2>/dev/null || true
    chmod +x '$PKG_IN/base/desktop-base/'*.sh 2>/dev/null || true
    # bake rootfs may allow apt pin when pool empty
    export AGENTOS_BASE_ALLOW_APT=\"\${AGENTOS_BASE_ALLOW_APT:-1}\"
    export BASE_SECURITY_DRY_RUN=\"\${BASE_SECURITY_DRY_RUN:-0}\"
    cd '$PKG_IN'
    bash '$PKG_IN/base/apply.sh' desktop
    test -f /etc/agentx/desktop-base.manifest
    test -f /etc/agentos-release
  else
    echo 'ERR: base/apply.sh missing — dual-track OTA must penetrate OS base' >&2
    exit 1
  fi
  if [ -f '$PKG_IN/system-ui/install.sh' ]; then
    chmod +x '$PKG_IN/system-ui/install.sh' '$PKG_IN/control-center/install.sh' 2>/dev/null || true
    cd '$PKG_IN'
    # system-ui-install will re-run base-apply (idempotent) then UI
    bash '$PKG_IN/system-ui/install.sh' desktop
  else
    echo 'ERR: system-ui/install.sh missing in staged package' >&2
    exit 1
  fi
  test -x /usr/local/bin/agentos-ota-status || test -L /usr/local/bin/agentos-ota-status
  test -x /usr/local/bin/agentos-ota-check || test -L /usr/local/bin/agentos-ota-check
  test -x /usr/local/bin/agentos-ota-apply || test -L /usr/local/bin/agentos-ota-apply
  test -x /opt/agentos-control-center/bin/agentos-control-center
  test -x /usr/local/bin/agentos-llm-config || test -L /usr/local/bin/agentos-llm-config || \
    test -x /usr/share/agentos-x/ui/agentx-llm-config/bin/agentos-llm-config
  echo 'chroot OTA package apply: OK (base+ui)'
"

# cleanup staged package inside rootfs
rm -rf "$ROOTFS$PKG_IN"

# ── 5) Re-assert OTA privileged-settings AFTER install-all-ui (never leave bake stub) ──
if [ -f "$STAGE/system-ui/lib/privileged-settings" ]; then
  install -D -m 755 "$STAGE/system-ui/lib/privileged-settings" \
    "$ROOTFS/usr/local/lib/agentos-x/privileged-settings"
  echo "  privileged-settings re-asserted from OTA after UI install"
fi
# Re-assert version stamps (install scripts must not leave empty/old)
mkdir -p "$ROOTFS/opt/agentx" "$ROOTFS/etc/agentx"
printf '%s\n' "$VERSION" >"$ROOTFS/opt/agentx/version"
printf '%s\n' "$VERSION" >"$ROOTFS/opt/agentx/runtime.version"
if [ -f "$STAGE/META.json" ]; then
  install -D -m 644 "$STAGE/META.json" "$ROOTFS/etc/agentx/ota-package-meta.json"
fi

# ── 6) Smoke + hard fail (user-visible 'no OTA traces' bug) ────────────
echo "=== dual-track OTA traces in rootfs ==="
MISS=0
for p in \
  /usr/local/bin/agentos-ota-status \
  /usr/local/bin/agentos-ota-check \
  /usr/local/bin/agentos-ota-apply \
  /usr/local/bin/agentx \
  /usr/local/bin/agentx-api \
  /usr/local/lib/agentos-x/privileged-settings \
  /opt/agentos-control-center/bin/agentos-control-center \
  /opt/agentx/version \
  /etc/agentx/ota-package-meta.json \
  /usr/local/lib/agentos/ui/settings-panel-system-ota/bin/ota-apply.sh
do
  if [ -e "$ROOTFS$p" ] || [ -L "$ROOTFS$p" ]; then
    echo "  [OK] $p"
  else
    echo "  [MISS] $p" >&2
    MISS=1
  fi
done
if [ "$MISS" -ne 0 ]; then
  echo "ERR: dual-track FAIL — missing OTA product surface paths after package apply" >&2
  exit 1
fi
# privileged-settings must expose ota-apply (not bake stub)
if ! grep -q 'ota-apply' "$ROOTFS/usr/local/lib/agentos-x/privileged-settings" 2>/dev/null; then
  echo "ERR: dual-track FAIL — privileged-settings lacks ota-apply (stub/wrong file)" >&2
  exit 1
fi

# OTA must not leave setuid wrecked (chown -R agentx over rootfs / bad install scripts)
# Fail closed: missing assert script = refuse apply (no soft skip)
_SETUID_ASSERT="$(cd "$(dirname "$0")" && pwd)/assert-rootfs-setuid.sh"
if [ ! -f "$_SETUID_ASSERT" ]; then
  echo "ERR: missing assert-rootfs-setuid.sh next to apply-ota (refuse OTA into rootfs)" >&2
  exit 1
fi
ROOTFS="$ROOTFS" REPAIR=1 bash "$_SETUID_ASSERT"
ROOTFS="$ROOTFS" REPAIR=0 bash "$_SETUID_ASSERT"

echo "apply-ota-package-into-rootfs: DONE (version=$VERSION)"
