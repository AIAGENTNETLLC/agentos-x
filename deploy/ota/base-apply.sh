#!/usr/bin/env bash
# AgentOS OTA · base stage: security pins + desktop-base re-adapt (penetrate OS base)
# Invoked from package base/apply.sh or apply-ota-package-into-rootfs before system-ui.
# FORBIDDEN: empty no-op that only re-runs system-ui-install.
set -euo pipefail

if [ "$(id -u)" -ne 0 ]; then
  if command -v sudo >/dev/null 2>&1 && sudo -n true 2>/dev/null; then
    exec sudo -n bash "$0" "$@"
  fi
  echo "base-apply: need root" >&2
  exit 1
fi

HERE="$(cd "$(dirname "$0")" && pwd)"
FLAVOR="${1:-desktop}"
# package layout: base/ next to system-ui/ or cwd is package root
BASE_DIR="$HERE"
if [ ! -f "$BASE_DIR/apply-base-security.sh" ] && [ -f "$HERE/base/apply-base-security.sh" ]; then
  BASE_DIR="$HERE/base"
fi
# staged under /tmp during bake apply
for cand in \
  "$BASE_DIR" \
  "$HERE" \
  "$(pwd)/base" \
  "$(pwd)"
do
  if [ -f "$cand/apply-base-security.sh" ] || [ -f "$cand/package-pins.json" ]; then
    BASE_DIR="$cand"
    break
  fi
done

echo "base-apply: BASE_DIR=$BASE_DIR flavor=$FLAVOR"

# ── 1) base-security pins (kernel/tar/ntfs …) ─────────────────────────
# FAIL-CLOSED (L1-02 / W2): missing pool + no ALLOW_APT + no explicit DRY_RUN → hard FAIL.
# Forbidden: silent stamp-only success that claims base penetrate Completed.
if [ -f "$BASE_DIR/apply-base-security.sh" ]; then
  export BASE_SECURITY_PINS_JSON="${BASE_SECURITY_PINS_JSON:-$BASE_DIR/package-pins.json}"
  export BASE_SECURITY_POOL_DIR="${BASE_SECURITY_POOL_DIR:-$BASE_DIR/pool}"
  POOL_HAS_DEB=0
  if [ -d "$BASE_SECURITY_POOL_DIR" ] && ls "$BASE_SECURITY_POOL_DIR"/*.deb >/dev/null 2>&1; then
    POOL_HAS_DEB=1
  fi
  export AGENTOS_BASE_ALLOW_APT="${AGENTOS_BASE_ALLOW_APT:-0}"
  export BASE_SECURITY_DRY_RUN="${BASE_SECURITY_DRY_RUN:-0}"
  if [ "$POOL_HAS_DEB" -eq 0 ]; then
    if [ "$BASE_SECURITY_DRY_RUN" = "1" ]; then
      echo "base-apply: DRY_RUN=1 · pool empty · stamp-only (explicit)" >&2
    elif [ "$AGENTOS_BASE_ALLOW_APT" = "1" ]; then
      echo "base-apply: pool empty · AGENTOS_BASE_ALLOW_APT=1 · will apt-pin" >&2
    else
      echo "base-apply: ERR no offline pool debs in $BASE_SECURITY_POOL_DIR" >&2
      echo "  and AGENTOS_BASE_ALLOW_APT!=1 and BASE_SECURITY_DRY_RUN!=1 — refuse stamp-only" >&2
      exit 1
    fi
  fi
  bash "$BASE_DIR/apply-base-security.sh" "$FLAVOR" || {
    echo "base-apply: ERR apply-base-security failed" >&2
    exit 1
  }
  echo "base-apply: base-security OK"
elif [ -f "$BASE_DIR/package-pins.json" ]; then
  echo "base-apply: ERR package-pins.json present but apply-base-security.sh missing — refuse stamp-only" >&2
  exit 1
else
  echo "base-apply: ERR no base-security materials in package" >&2
  exit 1
fi

# ── 2) desktop-base adapt (mask + product identity) ───────────────────
DB=""
for cand in \
  "$BASE_DIR/desktop-base/adapt-agentos-desktop-base.sh" \
  "$HERE/desktop-base/adapt-agentos-desktop-base.sh" \
  "$HERE/../desktop-base/adapt-agentos-desktop-base.sh" \
  "$(pwd)/desktop-base/adapt-agentos-desktop-base.sh" \
  "$(pwd)/base/desktop-base/adapt-agentos-desktop-base.sh"
do
  if [ -f "$cand" ]; then DB="$cand"; break; fi
done
if [ -n "$DB" ]; then
  # live root (not ROOTFS) during OTA apply on installed system
  unset ROOTFS || true
  bash "$DB" || {
    echo "base-apply: ERR desktop-base adapt failed" >&2
    exit 1
  }
  if [ -f "$(dirname "$DB")/assert-desktop-base.sh" ]; then
    bash "$(dirname "$DB")/assert-desktop-base.sh" || exit 1
  fi
  echo "base-apply: desktop-base adapt OK"
else
  if [ "$FLAVOR" = "server" ]; then
    echo "base-apply: skip desktop-base (server)"
  else
    echo "base-apply: ERR desktop-base adapt missing (desktop flavor requires penetrate)" >&2
    exit 1
  fi
fi

echo "base-apply: done (penetrate OS base)"
