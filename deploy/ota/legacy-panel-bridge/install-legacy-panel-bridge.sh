#!/usr/bin/env bash
# Install agentos-ota-{check,apply,status} → D-Bus bridge for legacy L1 control-center.
set -euo pipefail
if [ "$(id -u)" -ne 0 ]; then
  echo "need root" >&2
  exit 1
fi
HERE="$(cd "$(dirname "$0")" && pwd)"
SRC=""
for cand in \
  "$HERE/agentos_ota_bridge.py" \
  "$HERE/../legacy-panel-bridge/agentos_ota_bridge.py" \
  "/usr/local/lib/agentos-x/agentos_ota_bridge.py"
do
  if [ -f "$cand" ]; then SRC="$cand"; break; fi
done
if [ -z "$SRC" ]; then
  echo "ERR: agentos_ota_bridge.py missing near $HERE" >&2
  exit 1
fi
install -D -m 755 "$SRC" /usr/local/lib/agentos-x/agentos_ota_bridge.py
for name in agentos-ota-check agentos-ota-apply agentos-ota-status; do
  cat >"/usr/local/bin/$name" <<EOF
#!/bin/bash
exec /usr/bin/python3 /usr/local/lib/agentos-x/agentos_ota_bridge.py
EOF
  # Force argv[0] to helper name for dispatcher
  cat >"/usr/local/bin/$name" <<EOF
#!/bin/bash
exec -a $name /usr/bin/python3 /usr/local/lib/agentos-x/agentos_ota_bridge.py
EOF
  chmod 755 "/usr/local/bin/$name"
done
echo "OK: legacy panel bridge → /usr/local/bin/agentos-ota-{check,apply,status}"
