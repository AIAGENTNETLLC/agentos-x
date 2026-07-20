#!/usr/bin/env bash
# Bootstrap mutter sources for agentos-mutter. RUN ON 宇 data disk only for real work.
# Usage:
#   cd vendor/agentos-mutter && bash scripts/bootstrap-from-upstream.sh
set -euo pipefail
SELF="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$SELF/.." && pwd)"
WORKDIR="${AGENTOS_MUTTER_SRC:-$ROOT/upstream-src}"
SUITE="${SUITE:-noble}"

echo "bootstrap agentos-mutter → $WORKDIR"
echo "NOTE: full source download/build expected on 宇 (/srv/agentnet-data)."

mkdir -p "$WORKDIR"
if command -v apt-get >/dev/null 2>&1 && [ "$(id -u)" -eq 0 ] || sudo -n true 2>/dev/null; then
  echo "Attempting apt-get source mutter ($SUITE)…"
  (
    cd "$WORKDIR"
    apt-get source mutter 2>/dev/null || sudo apt-get source mutter
  )
  echo "OK: sources under $WORKDIR — copy into packaging layout next."
else
  cat <<EOF
Manual bootstrap:
  1) On 宇: source /etc/profile.d/agentnet-dev.sh
  2) mkdir -p /srv/agentnet-data/src/agentos-shell-stack/mutter
  3) cd … && apt-get source mutter
  4) rsync into $ROOT/upstream-src or set submodule
  5) quilt push patches; bash scripts/build-deb.sh
EOF
fi

# stamp
mkdir -p "$ROOT"
date -u +%Y-%m-%dT%H:%M:%SZ >"$ROOT/.bootstrap-attempted"
echo "bootstrap-from-upstream: done (see UPSTREAM.md)"
