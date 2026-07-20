#!/usr/bin/env bash
# Bootstrap gnome-shell sources for agentos-gnome-shell. Prefer 宇.
set -euo pipefail
SELF="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$SELF/.." && pwd)"
WORKDIR="${AGENTOS_GNOME_SHELL_SRC:-$ROOT/upstream-src}"
mkdir -p "$WORKDIR"
echo "bootstrap agentos-gnome-shell → $WORKDIR"
if command -v apt-get >/dev/null 2>&1; then
  (cd "$WORKDIR" && apt-get source gnome-shell 2>/dev/null || sudo apt-get source gnome-shell) || true
fi
date -u +%Y-%m-%dT%H:%M:%SZ >"$ROOT/.bootstrap-attempted"
cat <<EOF
Next on 宇:
  source /etc/profile.d/agentnet-dev.sh
  # ensure agentos-mutter built/installed first
  bash scripts/build-deb.sh
EOF
