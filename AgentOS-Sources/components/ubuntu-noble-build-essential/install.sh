#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")" && pwd)"
if [[ "$(id -u)" -ne 0 ]]; then exec sudo "$0" "$@"; fi
export DEBIAN_FRONTEND=noninteractive
mapfile -t PKGS < <(grep -vE '^\s*(#|$)' "$ROOT/packages.list")
apt-get update -y
apt-get install -y --no-install-recommends "${PKGS[@]}"
echo "OK: build-essential meta installed (${#PKGS[@]} packages)"
