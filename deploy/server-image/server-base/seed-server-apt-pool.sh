#!/usr/bin/env bash
# Seed C for Server base + bake extras — same offline-pool/archives as Desktop.
# Does NOT wipe Desktop debs; only adds Server package-set (+ optional bake extras).
#
# Usage (宇):
#   sudo bash deploy/server-image/server-base/seed-server-apt-pool.sh
#   # or seed both flavours into one pool:
#   sudo bash deploy/common/seed-apt-pool.sh \
#     deploy/desktop-image/desktop-base/package-set.list \
#     deploy/desktop-image/desktop-base/shell-runtime-deps.list \
#     deploy/server-image/server-base/package-set.list \
#     deploy/server-image/server-base/bake-extra-packages.list
set -euo pipefail
SELF="$(cd "$(dirname "$0")" && pwd)"
COMMON="$(cd "$SELF/../../common" && pwd)"
PKG_LIST="${AGENTOS_SERVER_BASE_PKG_LIST:-$SELF/package-set.list}"
EXTRA_LIST="${AGENTOS_SERVER_BAKE_EXTRA_LIST:-$SELF/bake-extra-packages.list}"
LISTS=("$PKG_LIST")
[ -f "$EXTRA_LIST" ] && LISTS+=("$EXTRA_LIST")
exec bash "$COMMON/seed-apt-pool.sh" "${LISTS[@]}"
