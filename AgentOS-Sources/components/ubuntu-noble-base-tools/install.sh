#!/usr/bin/env bash
# Install base CLI packages via apt (uses system mirrors / AgentOS network).
set -euo pipefail
ROOT="$(cd "$(dirname "$0")" && pwd)"
if [[ "$(id -u)" -ne 0 ]]; then
  echo "re-run as root (sudo)" >&2
  exec sudo "$0" "$@"
fi
export DEBIAN_FRONTEND=noninteractive
mapfile -t PKGS < <(grep -vE '^\s*(#|$)' "$ROOT/packages.list")
apt-get update -y
apt-get install -y --no-install-recommends "${PKGS[@]}"
echo "OK: installed ${#PKGS[@]} packages from packages.list"
