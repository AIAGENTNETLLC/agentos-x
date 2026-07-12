#!/usr/bin/env bash
# Server/headless 设置面冒烟：不写生产系统、不烤盘。
# 用法：./scripts/mature-os/settings-cli-matrix.sh [--out DIR]
set -euo pipefail
OUT="${1:-/tmp/agentos-settings-matrix}"
if [[ "${1:-}" == "--out" ]]; then OUT="${2:-/tmp/agentos-settings-matrix}"; fi
mkdir -p "$OUT"
HOME_TMP=$(mktemp -d /tmp/agentx-home-XXXXXX)
export AGENTX_HOME="$HOME_TMP"
AGENTX_BIN="${AGENTX_BIN:-agentx}"
if ! command -v "$AGENTX_BIN" >/dev/null 2>&1; then
  if [[ -x ./target/debug/agentx ]]; then AGENTX_BIN=./target/debug/agentx
  elif [[ -x ./target/release/agentx ]]; then AGENTX_BIN=./target/release/agentx
  else
    echo "agentx binary not found; build with cargo build -p agentx-cli" | tee "$OUT/SKIP.txt"
    exit 0
  fi
fi

{
  echo "AGENTX_HOME=$AGENTX_HOME"
  echo "bin=$AGENTX_BIN"
  echo "=== whoami / guest default ==="
  "$AGENTX_BIN" --home "$AGENTX_HOME" whoami 2>&1 || true
  echo "=== settings doctor ==="
  "$AGENTX_BIN" --home "$AGENTX_HOME" settings doctor 2>&1 || true
  echo "=== settings show (json head) ==="
  "$AGENTX_BIN" --home "$AGENTX_HOME" settings show 2>&1 | head -80 || true
  echo "=== settings locale-show ==="
  "$AGENTX_BIN" --home "$AGENTX_HOME" settings locale-show 2>&1 || true
  echo "=== settings session ==="
  "$AGENTX_BIN" --home "$AGENTX_HOME" settings session 2>&1 || true
  echo "=== settings office ==="
  "$AGENTX_BIN" --home "$AGENTX_HOME" settings office 2>&1 || true
  echo "=== settings ssh-status ==="
  "$AGENTX_BIN" --home "$AGENTX_HOME" settings ssh-status 2>&1 || true
  echo "=== hostname validation reject ==="
  "$AGENTX_BIN" --home "$AGENTX_HOME" settings set-hostname --name '../bad' 2>&1 || true
} | tee "$OUT/cli-matrix.txt"

echo "wrote $OUT/cli-matrix.txt"
echo "NOTE: smoke only; not mature-OS acceptance."
rm -rf "$HOME_TMP"
