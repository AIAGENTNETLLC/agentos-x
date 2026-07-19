#!/usr/bin/env bash
# Install agentos-control-center tree from OTA package (root).
# Layout under control-center/:
#   opt/agentos-control-center/   → /opt/agentos-control-center/
#   usr/local/bin/*               → /usr/local/bin/
#   META.json                     → /etc/agentx/control-center-ota.json
set -euo pipefail

if [ "$(id -u)" -ne 0 ]; then
  if command -v sudo >/dev/null 2>&1 && sudo -n true 2>/dev/null; then
    exec sudo -n bash "$0" "$@"
  fi
  echo "control-center-install: need root or sudo -n" >&2
  exit 1
fi

HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT=""
for cand in \
  "$HERE" \
  "$HERE/control-center" \
  "$(pwd)/control-center" \
  "$(pwd)/../control-center" \
  "$HERE/../control-center"
do
  if [ -x "$cand/opt/agentos-control-center/bin/agentos-control-center" ] \
    || [ -x "$cand/bin/agentos-control-center" ]; then
    ROOT="$cand"
    break
  fi
done

if [ -z "$ROOT" ]; then
  echo "control-center-install: tree not found" >&2
  exit 1
fi

echo "control-center-install: ROOT=$ROOT"

if [ -d "$ROOT/opt/agentos-control-center" ]; then
  mkdir -p /opt
  rsync -a --delete "$ROOT/opt/agentos-control-center/" /opt/agentos-control-center/
elif [ -x "$ROOT/bin/agentos-control-center" ]; then
  mkdir -p /opt/agentos-control-center/bin
  install -m 755 "$ROOT/bin/agentos-control-center" /opt/agentos-control-center/bin/agentos-control-center
fi

if [ -d "$ROOT/usr/local/bin" ]; then
  mkdir -p /usr/local/bin
  for f in "$ROOT/usr/local/bin/"*; do
    [ -f "$f" ] || continue
    install -m 755 "$f" "/usr/local/bin/$(basename "$f")"
  done
fi

# Ensure wrappers exist even if payload only has prefix
if [ -x /opt/agentos-control-center/bin/agentos-control-center ]; then
  cat >/usr/local/bin/agentos-control-center <<'W'
#!/bin/bash
export XDG_DATA_DIRS="/opt/agentos-control-center/share:${XDG_DATA_DIRS:-/usr/local/share:/usr/share}"
exec /opt/agentos-control-center/bin/agentos-control-center "$@"
W
  cat >/usr/local/bin/agentos-settings <<'W'
#!/bin/bash
export XDG_DATA_DIRS="/opt/agentos-control-center/share:${XDG_DATA_DIRS:-/usr/local/share:/usr/share}"
exec /opt/agentos-control-center/bin/agentos-control-center "$@"
W
  chmod 755 /usr/local/bin/agentos-control-center /usr/local/bin/agentos-settings
fi

mkdir -p /etc/agentx
if [ -f "$ROOT/META.json" ]; then
  install -m 644 "$ROOT/META.json" /etc/agentx/control-center-ota.json
fi
if [ -x /opt/agentos-control-center/bin/agentos-control-center ]; then
  sha256sum /opt/agentos-control-center/bin/agentos-control-center \
    | awk '{print $1}' >/etc/agentx/control-center.sha256
  echo "control-center-install: binary sha256=$(cat /etc/agentx/control-center.sha256)"
fi
echo "control-center-install: done"
