#!/usr/bin/env bash
# AgentOS X system-ui OTA apply (root). Invoked from UpgradeExecutor after extract.
# Layout expected under OTA staging (cwd = staging root or system-ui/):
#   system-ui/AgentOS-Sources/  (or AgentOS-Sources/)
#   system-ui/web/agentx.html
#   system-ui/bin/agentos-browser-launch.sh (optional)
set -euo pipefail
# Optional flavor arg from UpgradeExecutor base path (desktop|server) — ignore.
_FLAVOR="${1:-}"

if [ "$(id -u)" -ne 0 ]; then
  if command -v sudo >/dev/null 2>&1 && sudo -n true 2>/dev/null; then
    exec sudo -n bash "$0" "$@"
  fi
  echo "system-ui-install: need root or passwordless sudo -n" >&2
  exit 1
fi

HERE="$(cd "$(dirname "$0")" && pwd)"
# staging may set cwd to package root; find tree
# Also support dual layout: system-ui/ AND base/apply.sh (compat for pre-1.3 apply)
UI_ROOT=""
for cand in \
  "$HERE/AgentOS-Sources" \
  "$HERE/../system-ui/AgentOS-Sources" \
  "$HERE/../AgentOS-Sources" \
  "$(pwd)/system-ui/AgentOS-Sources" \
  "$(pwd)/AgentOS-Sources" \
  "$(pwd)/base/../system-ui/AgentOS-Sources"
do
  if [ -f "$cand/scripts/install-all-ui.sh" ]; then
    UI_ROOT="$cand"
    break
  fi
done

if [ -z "$UI_ROOT" ]; then
  echo "system-ui-install: AgentOS-Sources tree not found" >&2
  exit 1
fi

echo "system-ui-install: UI_ROOT=$UI_ROOT"
bash "$UI_ROOT/scripts/install-all-ui.sh"

# Web hot-update paths (agentx-api load_web_html)
WEB_SRC=""
for cand in \
  "$HERE/web" \
  "$HERE/../web" \
  "$(pwd)/web" \
  "$(pwd)/system-ui/web"
do
  if [ -f "$cand/agentx.html" ]; then
    WEB_SRC="$cand"
    break
  fi
done
if [ -n "$WEB_SRC" ]; then
  mkdir -p /usr/share/agentos-x/web /opt/agentx/web /opt/agentos-x/web
  install -m 644 "$WEB_SRC/agentx.html" /usr/share/agentos-x/web/agentx.html
  install -m 644 "$WEB_SRC/agentx.html" /opt/agentx/web/agentx.html 2>/dev/null || true
  # optional companions
  for f in index.html firstboot.html talk.html; do
    if [ -f "$WEB_SRC/$f" ]; then
      install -m 644 "$WEB_SRC/$f" "/usr/share/agentos-x/web/$f"
    fi
  done
  echo "system-ui-install: web → /usr/share/agentos-x/web"
fi

# Browser launcher (reject snap stub)
LAUNCH=""
for cand in \
  "$HERE/bin/agentos-browser-launch.sh" \
  "$HERE/../bin/agentos-browser-launch.sh" \
  "$(pwd)/bin/agentos-browser-launch.sh" \
  "$HERE/agentos-browser-launch.sh"
do
  if [ -f "$cand" ]; then
    LAUNCH="$cand"
    break
  fi
done
if [ -n "$LAUNCH" ]; then
  install -m 755 "$LAUNCH" /usr/local/bin/agentos-browser-launch.sh
  install -m 755 "$LAUNCH" /usr/local/lib/agentx/agentos-browser-launch.sh 2>/dev/null || true
  # thin wrapper name used by desktop
  cat >/usr/local/bin/agentos-browser <<'WRAP'
#!/bin/sh
exec /usr/local/bin/agentos-browser-launch.sh "$@"
WRAP
  chmod 755 /usr/local/bin/agentos-browser
  echo "system-ui-install: browser launcher"
fi

# privileged-settings (ota-apply + other verbs; bake NOPASSWD target)
for cand in \
  "$HERE/lib/privileged-settings" \
  "$HERE/../system-ui/lib/privileged-settings" \
  "$(pwd)/system-ui/lib/privileged-settings"
do
  if [ -f "$cand" ]; then
    install -D -m 755 "$cand" /usr/local/lib/agentos-x/privileged-settings
    echo "system-ui-install: privileged-settings"
    break
  fi
done

# Stamp versions
mkdir -p /etc/agentx /opt/agentx
echo "1.3.3" >/opt/agentx/runtime.version
echo "1.3.3" >/opt/agentx/version
if [ -f "$UI_ROOT/.git/HEAD" ] || [ -f "$HERE/SOURCES_REV.txt" ]; then
  rev=$(cat "$HERE/SOURCES_REV.txt" 2>/dev/null || cat "$HERE/../system-ui/SOURCES_REV.txt" 2>/dev/null || echo unknown)
else
  rev=unknown
fi
echo "agentos-ui-sources=${rev}" >/etc/agentx/ui-ota.version
# Ensure every component install.sh is executable then re-run install-all-ui already done above
echo "system-ui-install: done"
