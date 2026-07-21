#!/usr/bin/env bash
# Install rustup (if missing) + cargo config for rsproxy.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")" && pwd)"
TARGET_USER="${SUDO_USER:-$USER}"
HOME_DIR="$(eval echo "~${TARGET_USER}")"
mkdir -p "${HOME_DIR}/.cargo"
cp -f "$ROOT/templates/cargo-config.toml" "${HOME_DIR}/.cargo/config.toml"
chown -R "${TARGET_USER}:${TARGET_USER}" "${HOME_DIR}/.cargo" 2>/dev/null || true
if ! command -v rustup >/dev/null 2>&1; then
  echo "rustup not found — install via: curl --proto '=https' --tlsv1.2 -sSf https://rsproxy.cn/rustup-init.sh | sh"
  echo "config.toml written to ${HOME_DIR}/.cargo/config.toml"
  exit 0
fi
echo "OK: wrote ${HOME_DIR}/.cargo/config.toml (rsproxy sparse)"
rustc --version 2>/dev/null || true
