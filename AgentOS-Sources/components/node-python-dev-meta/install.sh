#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")" && pwd)"
TARGET_USER="${SUDO_USER:-$USER}"
HOME_DIR="$(eval echo "~${TARGET_USER}")"
if [[ "$(id -u)" -eq 0 ]]; then
  export DEBIAN_FRONTEND=noninteractive
  mapfile -t PKGS < <(grep -vE '^\s*(#|$)' "$ROOT/packages.list")
  apt-get update -y
  apt-get install -y --no-install-recommends "${PKGS[@]}" || true
fi
mkdir -p "${HOME_DIR}/.pip" "${HOME_DIR}/.npm-global" 2>/dev/null || true
cp -f "$ROOT/templates/pip.conf" "${HOME_DIR}/.pip/pip.conf"
cp -f "$ROOT/templates/npmrc" "${HOME_DIR}/.npmrc"
chown -R "${TARGET_USER}:${TARGET_USER}" "${HOME_DIR}/.pip" "${HOME_DIR}/.npmrc" 2>/dev/null || true
echo "OK: pip.conf + .npmrc mirrors installed for ${TARGET_USER}"
echo "Node: install via https://npmmirror.com/mirrors/node or fnm/nvm as needed"
