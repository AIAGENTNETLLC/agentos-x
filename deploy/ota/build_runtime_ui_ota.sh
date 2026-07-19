#!/usr/bin/env bash
# Build agentx-runtime OTA tarball = binary (optional) + system-ui (AgentOS-Sources) + web + browser launch.
# Usage:
#   AGENTX_BINARY=... AGENTOS_SOURCES=... OUT=... bash build_runtime_ui_ota.sh
set -euo pipefail

SELF="$(cd "$(dirname "$0")" && pwd)"
VERSION="${VERSION:-1.3.0}"
BUILD="${BUILD:-2026071910}"
# 真源钉死（kent 2026-07-19 · 补 monorepo clone 2026-07-19）：
# 优先 monorepo 嵌套 clone（agent 工作区），否则 github-company 工作副本
if [ -z "${AGENTOS_SOURCES:-}" ]; then
  if [ -d "/Users/kentlee/project/AgentOS-Sources/components/ui" ]; then
    AGENTOS_SOURCES="/Users/kentlee/project/AgentOS-Sources"
  else
    AGENTOS_SOURCES="/Users/kentlee/github-company/AgentOS-Sources"
  fi
fi
if [ ! -d "$AGENTOS_SOURCES/components/ui" ]; then
  echo "ERR: AgentOS-Sources UI missing at $AGENTOS_SOURCES" >&2
  echo "  expected monorepo clone: /Users/kentlee/project/AgentOS-Sources" >&2
  echo "  or company worktree:    /Users/kentlee/github-company/AgentOS-Sources" >&2
  exit 1
fi
MONOREPO_WEB="${MONOREPO_WEB:-}"
AGENTX_WEB_DIR="${AGENTX_WEB_DIR:-$SELF/../../apps/agentx-api/src/web}"
BROWSER_LAUNCH="${BROWSER_LAUNCH:-$SELF/../desktop-image/agentos-browser-launch.sh}"
AGENTX_BINARY="${AGENTX_BINARY:-}"
OUT="${OUT:-$(pwd)/agentx-${VERSION}.tar.gz}"
STAGE="$(mktemp -d "${TMPDIR:-/tmp}/agentos-runtime-ota.XXXXXX")"
cleanup() { rm -rf "$STAGE"; }
trap cleanup EXIT

mkdir -p "$STAGE/bin" "$STAGE/web" "$STAGE/system-ui/AgentOS-Sources" "$STAGE/config"

# --- AgentOS-Sources UI tree (full components + scripts) ---
if [ ! -d "$AGENTOS_SOURCES/components/ui" ]; then
  echo "ERR: AGENTOS_SOURCES missing ui: $AGENTOS_SOURCES" >&2
  exit 1
fi
# Prefer git tip when available
if [ -d "$AGENTOS_SOURCES/.git" ]; then
  (cd "$AGENTOS_SOURCES" && git rev-parse --short HEAD) | tee "$STAGE/system-ui/SOURCES_REV.txt" || true
fi
rsync -a --delete \
  --exclude '.git' \
  --exclude 'dist' \
  --exclude 'docs/surveys' \
  "$AGENTOS_SOURCES/" "$STAGE/system-ui/AgentOS-Sources/"
# tarball-safe: force install scripts executable
find "$STAGE/system-ui/AgentOS-Sources" -type f \( -name 'install.sh' -o -name '*.sh' \) -exec chmod 755 {} +
install -m 755 "$SELF/system-ui-install.sh" "$STAGE/system-ui/install.sh"
# privileged-settings helper (ota-apply) for dual-track with bake sudoers
mkdir -p "$STAGE/system-ui/lib"
if [ -f "$SELF/../desktop-image/privileged-settings.sh" ]; then
  install -m 755 "$SELF/../desktop-image/privileged-settings.sh" \
    "$STAGE/system-ui/lib/privileged-settings"
fi
# Compat: pre-1.3 UpgradeExecutor only runs base/apply.sh (not system-ui/).
# Dual-write same installer so 0.9/1.2 clients still apply UI on jump to 1.3.0.
mkdir -p "$STAGE/base"
install -m 755 "$SELF/system-ui-install.sh" "$STAGE/base/apply.sh"
# minimal pins so base path is recognized if some builds require pins file
printf '%s\n' '{"schema":"agentos.base_security.pins/v1","version":"1.3.0","build":'"$BUILD"',"packages":{"common":[],"desktop":[],"server":[]},"notes":"UI dual-path marker; real apply is system-ui install"}' \
  >"$STAGE/base/package-pins.json"

# --- web HTML (monorepo IA preferred if provided) ---
if [ -n "$MONOREPO_WEB" ] && [ -f "$MONOREPO_WEB/agentx.html" ]; then
  cp -a "$MONOREPO_WEB/." "$STAGE/web/"
elif [ -f "$AGENTX_WEB_DIR/agentx.html" ]; then
  cp -a "$AGENTX_WEB_DIR/." "$STAGE/web/"
else
  echo "ERR: agentx.html not found" >&2
  exit 1
fi

# --- browser launch ---
if [ -f "$BROWSER_LAUNCH" ]; then
  install -m 755 "$BROWSER_LAUNCH" "$STAGE/bin/agentos-browser-launch.sh"
fi

# --- agentx binary (optional; prefer shipping for full runtime upgrade) ---
if [ -n "$AGENTX_BINARY" ] && [ -x "$AGENTX_BINARY" ]; then
  install -m 755 "$AGENTX_BINARY" "$STAGE/bin/agentx"
elif [ -x /usr/local/bin/agentx ]; then
  install -m 755 /usr/local/bin/agentx "$STAGE/bin/agentx"
elif [ -x /usr/bin/agentx ]; then
  install -m 755 /usr/bin/agentx "$STAGE/bin/agentx"
else
  echo "WARN: no agentx binary; UI-only package (apply needs existing binary or system-ui path)" >&2
fi

SOURCES_TIP_SHORT="$(cat "$STAGE/system-ui/SOURCES_REV.txt" 2>/dev/null || echo unknown)"
cat >"$STAGE/META.json" <<EOF
{
  "product": "agentx-runtime",
  "version": "$VERSION",
  "build": $BUILD,
  "kind": "runtime+system-ui",
  "sources_tip": "AgentOS-Sources@${SOURCES_TIP_SHORT} path=${AGENTOS_SOURCES}",
  "includes": ["system-ui", "web", "browser-launch", "agentx-binary-if-present"]
}
EOF

mkdir -p "$(dirname "$OUT")"
tar -C "$STAGE" -czf "$OUT" .
echo "STAGED $OUT"
sha256sum "$OUT" 2>/dev/null || shasum -a 256 "$OUT"
ls -lah "$OUT"
tar -tzf "$OUT" | head -40
