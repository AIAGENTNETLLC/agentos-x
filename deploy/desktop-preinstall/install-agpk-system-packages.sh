#!/bin/bash
# =============================================================================
# install-agpk-system-packages.sh — ISO/烤盘预装官方 AGPK 系统包
# =============================================================================
# Desktop Control + Screen Record 作为系统预装（非装机后再 market 装）。
#
# 环境：
#   ROOTFS              目标 rootfs（必填）
#   AGPK_OFFICIAL_DIR   monorepo delivery/agpk-official（可选）
#   AGPK_PACKAGE_TARBALLS  逗号分隔已签 tar 路径（可选）
#
# 装入：
#   $ROOTFS/opt/agentx/agpk/packages/<id>/
#   commands/ surfaces/ installed.json 种子
# =============================================================================
set -euo pipefail

ROOTFS="${ROOTFS:-}"
[ -n "$ROOTFS" ] && [ -d "$ROOTFS" ] || {
  echo "ERR: ROOTFS required and must exist" >&2
  exit 1
}

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
# monorepo layout: AgentOS X/agentos-x/deploy/desktop-preinstall → ../../../delivery/agpk-official
CANDIDATES=(
  "${AGPK_OFFICIAL_DIR:-}"
  "$SCRIPT_DIR/../../../../delivery/agpk-official"
  "$SCRIPT_DIR/../../../delivery/agpk-official"
  "/srv/agentnet-data/src/project/delivery/agpk-official"
  "/Users/kentlee/project/delivery/agpk-official"
)

OFFICIAL=""
for c in "${CANDIDATES[@]}"; do
  [ -z "$c" ] && continue
  if [ -d "$c/org.agentnet.desktop.control.core" ]; then
    OFFICIAL="$(cd "$c" && pwd)"
    break
  fi
done

PKGS=(
  org.agentnet.desktop.control.core
  org.agentnet.screen.record.core
)

AGPK_ROOT="$ROOTFS/opt/agentx/agpk"
mkdir -p "$AGPK_ROOT/packages" "$AGPK_ROOT/commands" "$AGPK_ROOT/surfaces"

install_pkg_dir() {
  local id="$1"
  local src="$2"
  local dest="$AGPK_ROOT/packages/$id"
  echo "  install $id from $src"
  rm -rf "$dest"
  mkdir -p "$dest"
  cp -a "$src"/. "$dest"/
  chmod +x "$dest/payload/bin/"* 2>/dev/null || true
  chmod +x "$dest/INSTALL" "$dest/UNINSTALL" 2>/dev/null || true

  # Prefer package INSTALL with AGPK_INSTALL_ROOT into dest
  if [ -f "$dest/INSTALL" ]; then
    (cd "$dest" && AGPK_INSTALL_ROOT="$dest" AGENTX_HOME="$ROOTFS/opt/agentx" sh INSTALL) \
      || echo "WARN: INSTALL non-zero for $id (tree still copied)" >&2
  fi

  if [ -f "$dest/agent-commands.json" ]; then
    cp -f "$dest/agent-commands.json" "$AGPK_ROOT/commands/${id}.commands.json"
  fi
  if [ -f "$dest/surface.json" ]; then
    cp -f "$dest/surface.json" "$AGPK_ROOT/surfaces/${id}.surface.json"
  fi
}

INSTALLED_JSON="["
first=1
for id in "${PKGS[@]}"; do
  src=""
  if [ -n "$OFFICIAL" ] && [ -d "$OFFICIAL/$id" ]; then
    src="$OFFICIAL/$id"
  fi
  # tarball fallback
  if [ -z "$src" ] && [ -n "${AGPK_PACKAGE_TARBALLS:-}" ]; then
    IFS=',' read -ra TBS <<<"$AGPK_PACKAGE_TARBALLS"
    for tb in "${TBS[@]}"; do
      case "$tb" in
        *"$id"*) src="$tb" ;;
      esac
    done
  fi
  if [ -z "$src" ]; then
    # try versioned tarball next to official
    if [ -n "$OFFICIAL" ]; then
      for tb in "$OFFICIAL"/${id}*.tar.gz "$OFFICIAL"/${id}.tar.gz; do
        [ -f "$tb" ] || continue
        tmp=$(mktemp -d)
        tar -xzf "$tb" -C "$tmp"
        # unwrap single top dir if present
        if [ -d "$tmp/$id" ]; then
          src="$tmp/$id"
        else
          src="$tmp"
        fi
        break
      done
    fi
  fi
  if [ -z "$src" ] || [ ! -d "$src" ]; then
    echo "ERR: package tree not found for $id (set AGPK_OFFICIAL_DIR)" >&2
    exit 1
  fi
  install_pkg_dir "$id" "$src"

  ver="0.0.0"
  if [ -f "$AGPK_ROOT/packages/$id/agpk.json" ]; then
    ver=$(python3 -c "import json;print(json.load(open('$AGPK_ROOT/packages/$id/agpk.json')).get('version','0.0.0'))" 2>/dev/null || echo "0.0.0")
  fi
  ahcp=true
  name="$id"
  if [ -f "$AGPK_ROOT/packages/$id/agpk.json" ]; then
    name=$(python3 -c "import json;d=json.load(open('$AGPK_ROOT/packages/$id/agpk.json'));print(d.get('name','$id'))" 2>/dev/null || echo "$id")
    ahcp=$(python3 -c "import json;d=json.load(open('$AGPK_ROOT/packages/$id/agpk.json'));print('true' if d.get('ahcp',{}).get('signed') else 'false')" 2>/dev/null || echo true)
  fi
  [ "$first" = 1 ] || INSTALLED_JSON+=","
  first=0
  surface_line=""
  if [ -f "$AGPK_ROOT/surfaces/${id}.surface.json" ]; then
    surface_line=", \"surface_path\": \"/opt/agentx/agpk/surfaces/${id}.surface.json\""
  fi
  INSTALLED_JSON+=$(printf '\n  {"package_id":"%s","name":"%s","version":"%s","source":"system_preinstall","ahcp_signed":%s,"install_path":"/opt/agentx/agpk/packages/%s","commands_path":"/opt/agentx/agpk/commands/%s.commands.json"%s,"replaceable":true,"immutable":false}' \
    "$id" "$name" "$ver" "$ahcp" "$id" "$id" "$surface_line")
done
INSTALLED_JSON+=$'\n]\n'
printf '%s' "$INSTALLED_JSON" >"$AGPK_ROOT/installed.json"

mkdir -p "$ROOTFS/opt/agentx"
chown -R 1000:1000 "$ROOTFS/opt/agentx/agpk" 2>/dev/null || true

echo "OK install-agpk-system-packages: ${PKGS[*]}"
echo "  installed.json → $AGPK_ROOT/installed.json"
