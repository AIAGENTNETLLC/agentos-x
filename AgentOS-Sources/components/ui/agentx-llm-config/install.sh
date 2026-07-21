#!/bin/sh
# org.agentnet.agentos-x.llm-config.ui 0.8.0 — system preinstalled AGPK UI (immutable)
# Native GTK app. FORBIDDEN: agentx.html / Talk web shell.
set -e
HERE="$(cd "$(dirname "$0")" && pwd)"
DEST="${AGENTOS_UI_LLM_DIR:-/usr/share/agentos-x/ui/agentx-llm-config}"
PRE="/usr/share/agentos-x/preinstall/org.agentnet.agentos-x.llm-config.ui"
echo "agentx-llm-config ui 0.8.2 (OAuth async login · browser/network errors · Local-UI)"

if [ "$(id -u)" -eq 0 ]; then
  mkdir -p "$DEST/bin" "$DEST/templates" "$DEST/web" "$PRE"
  install -m 755 "$HERE/bin/agentos-llm-config" "$DEST/bin/agentos-llm-config"
  ln -sfn "$DEST/bin/agentos-llm-config" /usr/local/bin/agentos-llm-config
  install -m 644 "$HERE/AGPK_MANIFEST.json" "$DEST/"
  install -m 644 "$HERE/agent-commands.json" "$DEST/"
  install -m 644 "$HERE/AGENT_CAPABILITIES.md" "$DEST/" 2>/dev/null || true
  install -m 644 "$HERE/contract.json" "$DEST/" 2>/dev/null || true
  install -m 644 "$HERE/templates/agentos-llm-config.desktop" \
    /usr/share/applications/agentos-llm-config.desktop
  # web helpers (optional host; not Talk shell)
  if [ -f "$HERE/web/llm-panel.js" ]; then
    install -m 644 "$HERE/web/llm-panel.js" "$DEST/web/"
    install -m 644 "$HERE/web/llm-panel.css" "$DEST/web/" 2>/dev/null || true
    install -m 644 "$HERE/web/FORBIDDEN.md" "$DEST/web/" 2>/dev/null || true
  fi
  # preinstall registry hint (runtime may merge)
  cp -a "$HERE/AGPK_MANIFEST.json" "$PRE/"
  cp -a "$HERE/agent-commands.json" "$PRE/"
  printf '%s\n' \
    '{"package_id":"org.agentnet.agentos-x.llm-config.ui","version":"0.8.0","immutable":true,"source":"system_preinstall"}' \
    >"$PRE/preinstall.json"
  # Do NOT install into /opt/agentx/web — HTML Talk shell banned
  rm -f /opt/agentx/web/llm/llm-panel.js /opt/agentx/web/llm/llm-panel.css 2>/dev/null || true
  rm -f /opt/agentx/web/agentx.html 2>/dev/null || true
  echo "installed agentos-llm-config → $DEST + desktop (immutable preinstall 0.8.0)"
else
  echo "non-root: skipped"
fi
