#!/usr/bin/env bash
# Compatibility shim — shared A+C env lives in deploy/common (Desktop+Server).
# shellcheck source=/dev/null
. "$(cd "$(dirname "${BASH_SOURCE[0]}")/../../common" && pwd)/apt-cache-env.sh"
