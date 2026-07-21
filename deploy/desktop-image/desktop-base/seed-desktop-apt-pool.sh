#!/usr/bin/env bash
# Seed C for Desktop base — writes into shared A+C pool (same as Server).
# 国内源（默认 tuna）+ 直连（默认 AGENTOS_APT_DIRECT=1）。
set -euo pipefail
SELF="$(cd "$(dirname "$0")" && pwd)"
COMMON="$(cd "$SELF/../../common" && pwd)"
PKG_LIST="${AGENTOS_DESKTOP_BASE_PKG_LIST:-$SELF/package-set.list}"
RUNTIME_LIST="${AGENTOS_SHELL_RUNTIME_DEPS_LIST:-$SELF/shell-runtime-deps.list}"
exec bash "$COMMON/seed-apt-pool.sh" "$PKG_LIST" "$RUNTIME_LIST"
