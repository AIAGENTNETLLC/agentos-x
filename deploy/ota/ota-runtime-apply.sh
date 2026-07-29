#!/bin/bash
# Apply a signed AgentOS runtime OTA tar (product path for agentos-updated Download).
# Usage: ota-runtime-apply /path/to/agentx-VERSION.tar.gz
# Must run as root (agentos-updated is Type=dbus User=root).
set -euo pipefail

if [[ "$(id -u)" -ne 0 ]]; then
  echo "ota-runtime-apply: must run as root" >&2
  exit 1
fi

PKG="${1:-}"
if [[ -z "$PKG" || ! -f "$PKG" ]]; then
  echo "usage: ota-runtime-apply <agentx-VERSION.tar.gz>" >&2
  exit 2
fi

TD="$(mktemp -d /var/cache/agentos-update/apply.XXXXXX)"
cleanup() { rm -rf "$TD"; }
trap cleanup EXIT

tar -xzf "$PKG" -C "$TD"

# FULL bins
if [[ -x "$TD/bin/agentx" ]]; then
  install -m 755 "$TD/bin/agentx" /usr/local/bin/agentx
fi
if [[ -x "$TD/bin/agentx-api" ]]; then
  install -m 755 "$TD/bin/agentx-api" /usr/local/bin/agentx-api
fi

# settings-shell + Categories iron (Personalization anti-remap, agentos panel)
INSTALL="$TD/system-ui/AgentOS-Sources/components/ui/settings-shell/install.sh"
if [[ -f "$INSTALL" ]]; then
  bash "$INSTALL" || true
fi

# control-center panel desktops from package
SRC_APPS="$TD/control-center/opt/agentos-control-center/share/applications"
DST_APPS="/opt/agentos-control-center/share/applications"
if [[ -d "$SRC_APPS" && -d "$DST_APPS" ]]; then
  cp -a "$SRC_APPS"/gnome-*-panel.desktop "$DST_APPS"/ 2>/dev/null || true
fi

# version stamp from META.json if present
if [[ -f "$TD/META.json" ]]; then
  VER="$(python3 -c "import json; print(json.load(open('$TD/META.json')).get('version',''))" 2>/dev/null || true)"
  if [[ -n "$VER" ]]; then
    mkdir -p /opt/agentx /etc/agentx
    printf '%s\n' "$VER" >/opt/agentx/version
    printf '%s\n' "$VER" >/opt/agentx/runtime.version
    printf '%s\n' "$VER" >/etc/agentx/version
    printf '%s\n' "$VER" >/etc/agentos-version 2>/dev/null || true
  fi
fi

# refresh agentos-updated unit env if packaged
if [[ -f "$TD/system-ui/agentos-updated.service" ]]; then
  install -m 644 "$TD/system-ui/agentos-updated.service" /etc/systemd/system/agentos-updated.service
  systemctl daemon-reload || true
fi

echo "ota-runtime-apply: OK package=$PKG"
exit 0
