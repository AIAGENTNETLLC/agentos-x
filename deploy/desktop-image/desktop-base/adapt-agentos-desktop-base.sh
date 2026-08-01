#!/usr/bin/env bash
# AgentOS Desktop Base · 改造管线（必须在装完显式包后立刻跑）
# 禁止：装完上游包不改造就宣称 AgentOS 桌面
set -euo pipefail

SELF="$(cd "$(dirname "$0")" && pwd)"
ROOTFS="${ROOTFS:-}"
# When ROOTFS set, operate via chroot; else live root
RUN() {
  if [ -n "$ROOTFS" ] && [ -d "$ROOTFS" ]; then
    chroot "$ROOTFS" "$@"
  else
    "$@"
  fi
}
COPY_TO() {
  # COPY_TO src dest_in_root
  local src="$1" dest="$2"
  if [ -n "$ROOTFS" ] && [ -d "$ROOTFS" ]; then
    mkdir -p "$(dirname "$ROOTFS$dest")"
    cp -a "$src" "$ROOTFS$dest"
  else
    mkdir -p "$(dirname "$dest")"
    cp -a "$src" "$dest"
  fi
}

if [ "$(id -u)" -ne 0 ] && [ -z "${ROOTFS:-}" ]; then
  echo "adapt-agentos-desktop-base: need root (or ROOTFS= for bake host)" >&2
  exit 1
fi

echo "=== adapt-agentos-desktop-base ==="

# 0) SOURCE overlays first (session / gdm / shell CSS / gschema) — real source tree
SRC_APPLY="$SELF/src/scripts/apply-source-overlays.sh"
if [ -f "$SRC_APPLY" ]; then
  export ROOTFS="${ROOTFS:-}"
  bash "$SRC_APPLY"
  echo "  OK source overlays applied"
else
  echo "  ERR missing source overlays script $SRC_APPLY" >&2
  exit 1
fi

# 1) Disable Ubuntu update UX (same policy as product)
DISABLE_SRC=""
for c in \
  "$SELF/../agentos-disable-ubuntu-update-surface.sh" \
  "$SELF/agentos-disable-ubuntu-update-surface.sh"
do
  [ -f "$c" ] && DISABLE_SRC="$c" && break
done
if [ -z "$DISABLE_SRC" ]; then
  echo "  ERR disable-ubuntu-update-surface.sh missing (L0-04 required)" >&2
  exit 1
fi
if [ -n "$ROOTFS" ]; then
  # bake/dry: install script into rootfs; run when chroot usable, else stamp mask marker
  mkdir -p "$ROOTFS/usr/local/sbin" "$ROOTFS/etc/agentx"
  install -m 755 "$DISABLE_SRC" "$ROOTFS/usr/local/sbin/agentos-disable-ubuntu-update-surface.sh"
  if [ -x "$ROOTFS/bin/bash" ] || [ -x "$ROOTFS/usr/bin/bash" ]; then
    chroot "$ROOTFS" bash /usr/local/sbin/agentos-disable-ubuntu-update-surface.sh 2>/dev/null || true
  fi
  echo "update_surface_disable_script=1" >"$ROOTFS/etc/agentx/ubuntu-update-surface.disabled"
  echo "  OK ubuntu update surface disable script installed"
else
  bash "$DISABLE_SRC" || true
  mkdir -p /etc/agentx
  echo "update_surface_disable_script=1" >/etc/agentx/ubuntu-update-surface.disabled
  echo "  OK ubuntu update surface disabled"
fi

# 2) Product identity stamps (not stock Ubuntu-only narrative)
if [ -n "$ROOTFS" ]; then
  mkdir -p "$ROOTFS/etc/agentx"
  cat >"$ROOTFS/etc/agentos-release" <<'EOF'
NAME="AgentOS X"
PRETTY_NAME="AgentOS X Desktop"
ID=agentos
ID_LIKE=ubuntu debian
HOME_URL="https://www.aiagentnet.cloud"
SUPPORT_URL="https://www.aiagentnet.cloud"
BUG_REPORT_URL="https://www.aiagentnet.cloud"
AGENTOS_EDITION=desktop
AGENTOS_BASE_MANUFACTURE=agentos-desktop-base
EOF
  # Append product keys to os-release without wiping Ubuntu ABI fields apps may need
  if [ -f "$ROOTFS/etc/os-release" ]; then
    if ! grep -q 'AGENTOS_EDITION=' "$ROOTFS/etc/os-release" 2>/dev/null; then
      {
        echo ""
        echo "# AgentOS product identity (desktop-base adapt)"
        echo "AGENTOS_EDITION=desktop"
        echo "AGENTOS_BASE_MANUFACTURE=agentos-desktop-base"
        echo "VARIANT=\"AgentOS X Desktop\""
        echo "VARIANT_ID=agentos-desktop"
      } >>"$ROOTFS/etc/os-release"
    fi
  fi
else
  mkdir -p /etc/agentx
  cat >/etc/agentos-release <<'EOF'
NAME="AgentOS X"
PRETTY_NAME="AgentOS X Desktop"
ID=agentos
ID_LIKE=ubuntu debian
HOME_URL="https://www.aiagentnet.cloud"
SUPPORT_URL="https://www.aiagentnet.cloud"
BUG_REPORT_URL="https://www.aiagentnet.cloud"
AGENTOS_EDITION=desktop
AGENTOS_BASE_MANUFACTURE=agentos-desktop-base
EOF
  if [ -f /etc/os-release ] && ! grep -q 'AGENTOS_EDITION=' /etc/os-release 2>/dev/null; then
    {
      echo ""
      echo "# AgentOS product identity (desktop-base adapt)"
      echo "AGENTOS_EDITION=desktop"
      echo "AGENTOS_BASE_MANUFACTURE=agentos-desktop-base"
      echo "VARIANT=\"AgentOS X Desktop\""
      echo "VARIANT_ID=agentos-desktop"
    } >>/etc/os-release
  fi
fi

# 2b) Edition + system version stamps (read by agentos-updated + boot-commit)
# /etc/agentx/edition — agentos-updated DeviceProfile.edition 真源（替代硬编码）
# /etc/agentos-version — rootfs 健康门禁 version stamp（health_gates/rootfs.rs 读取）
# Always stamp /etc/agentos-version (agentos-updated ReadWritePaths + health_gates).
# Empty AGENTOS_RUNTIME_VERSION used to skip the file → unit 226/NAMESPACE on Desktop (E-20260802).
AGENTOS_RUNTIME_VERSION="${AGENTOS_RUNTIME_VERSION:-1.3.22}"
if [ -n "$ROOTFS" ]; then
  mkdir -p "$ROOTFS/etc/agentx"
  echo "desktop" >"$ROOTFS/etc/agentx/edition"
  echo "$AGENTOS_RUNTIME_VERSION" >"$ROOTFS/etc/agentos-version"
else
  mkdir -p /etc/agentx
  echo "desktop" >/etc/agentx/edition
  echo "$AGENTOS_RUNTIME_VERSION" >/etc/agentos-version
fi

# 3) Manifest + ADAPTATION evidence
MANIFEST_BODY="# AgentOS desktop-base manufacture
manufactured=1
source_overlays=1
meta_package_forbidden=ubuntu-desktop-minimal,ubuntu-desktop
session=agentos-x
gnome_shell_theme=AgentOS
adapted_at=$(date -u +%Y-%m-%dT%H:%M:%SZ)
adapt_script=adapt-agentos-desktop-base.sh
src_tree=deploy/desktop-image/desktop-base/src
"

if [ -n "$ROOTFS" ]; then
  printf '%s\n' "$MANIFEST_BODY" >"$ROOTFS/etc/agentx/desktop-base.manifest"
  mkdir -p "$ROOTFS/usr/share/agentos-x/desktop-base"
  [ -f "$SELF/ADAPTATION.md" ] && cp -a "$SELF/ADAPTATION.md" "$ROOTFS/usr/share/agentos-x/desktop-base/ADAPTATION.md"
  [ -f "$SELF/package-set.list" ] && cp -a "$SELF/package-set.list" "$ROOTFS/usr/share/agentos-x/desktop-base/package-set.list"
  # version stamp for base layer (content rev, not system X.Y.Z — system number needs kent)
  echo "desktop-base-1" >"$ROOTFS/etc/agentx/desktop-base.version"
else
  printf '%s\n' "$MANIFEST_BODY" >/etc/agentx/desktop-base.manifest
  mkdir -p /usr/share/agentos-x/desktop-base
  [ -f "$SELF/ADAPTATION.md" ] && cp -a "$SELF/ADAPTATION.md" /usr/share/agentos-x/desktop-base/ADAPTATION.md
  [ -f "$SELF/package-set.list" ] && cp -a "$SELF/package-set.list" /usr/share/agentos-x/desktop-base/package-set.list
  echo "desktop-base-1" >/etc/agentx/desktop-base.version
fi

# 4) dpkg-query note: record that we did NOT install meta packages as goal
echo "adapt-agentos-desktop-base: done"
