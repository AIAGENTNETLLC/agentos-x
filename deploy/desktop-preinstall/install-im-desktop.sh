#!/usr/bin/env bash
# Install AgentNet IM Desktop into a rootfs (Desktop ISO bake / staging).
# Usage: install-im-desktop.sh <ROOTFS> [IM_DESKTOP_APP_BINARY]
set -euo pipefail

ROOTFS="${1:?rootfs path required}"
SELF_DIR="$(cd "$(dirname "$0")" && pwd)"
APP_BIN="${2:-${IM_DESKTOP_APP_BINARY:-}}"

install_file() {
  local mode="$1" src="$2" dest="$3"
  mkdir -p "$(dirname "$dest")"
  cp -f "$src" "$dest"
  chmod "$mode" "$dest"
}

# Prefer explicit binary; else preinstall tree staged binary
if [[ -z "${APP_BIN}" ]]; then
  if [[ -x "${SELF_DIR}/usr/bin/agentnet-im-app" ]]; then
    APP_BIN="${SELF_DIR}/usr/bin/agentnet-im-app"
  fi
fi

if [[ -z "${APP_BIN}" || ! -x "${APP_BIN}" ]]; then
  echo "ERR: agentnet-im-app binary missing. Set IM_DESKTOP_APP_BINARY or stage under ${SELF_DIR}/usr/bin/agentnet-im-app" >&2
  exit 1
fi
# Refuse macOS Mach-O / non-ELF (Linux ISO only)
if command -v file >/dev/null 2>&1; then
  if file -b "${APP_BIN}" 2>/dev/null | grep -qi 'Mach-O'; then
    echo "ERR: agentnet-im-app is Mach-O — rebuild on Yu Linux x86_64" >&2
    exit 1
  fi
  if ! file -b "${APP_BIN}" 2>/dev/null | grep -qiE 'ELF.*(executable|shared object)'; then
    echo "ERR: agentnet-im-app is not ELF executable: $(file -b "${APP_BIN}" 2>/dev/null)" >&2
    exit 1
  fi
fi

install_file 755 "${APP_BIN}" "${ROOTFS}/usr/bin/agentnet-im-app"
install_file 755 "${SELF_DIR}/usr/bin/agentnet-im" "${ROOTFS}/usr/bin/agentnet-im"
install_file 644 "${SELF_DIR}/usr/share/applications/agentnet-im.desktop" \
  "${ROOTFS}/usr/share/applications/agentnet-im.desktop"
if [[ -f "${SELF_DIR}/usr/share/applications/agentnet-im-url.desktop" ]]; then
  install_file 644 "${SELF_DIR}/usr/share/applications/agentnet-im-url.desktop" \
    "${ROOTFS}/usr/share/applications/agentnet-im-url.desktop"
fi
if [[ -f "${SELF_DIR}/usr/share/agentnet-im/avatar-field.html" ]]; then
  install_file 644 "${SELF_DIR}/usr/share/agentnet-im/avatar-field.html" \
    "${ROOTFS}/usr/share/agentnet-im/avatar-field.html"
fi

echo "  agentnet-im-app → ${ROOTFS}/usr/bin/agentnet-im-app"
echo "  agentnet-im     → ${ROOTFS}/usr/bin/agentnet-im"
echo "  IM desktop preinstall OK"
