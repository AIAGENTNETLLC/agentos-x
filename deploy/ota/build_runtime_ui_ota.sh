#!/usr/bin/env bash
# Build agentx-runtime OTA tarball = agentx + system-ui (AgentOS-Sources) + control-center + web + browser.
# UI handoff §〇: 一体齐套 — 禁止只打元库不打定版设置壳.
# Usage:
#   VERSION=1.3.4 BUILD=… AGENTX_BINARY=… CONTROL_CENTER_PAYLOAD=… OUT=… bash build_runtime_ui_ota.sh
set -euo pipefail

SELF="$(cd "$(dirname "$0")" && pwd)"
VERSION="${VERSION:-1.3.4}"
BUILD="${BUILD:-2026071914}"
# 真源钉死（kent 2026-07-19 · monorepo clone）：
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
# control-center: tar.gz of layout control-center/{opt/agentos-control-center,usr/local/bin,META.json}
# or a directory with that layout
CONTROL_CENTER_PAYLOAD="${CONTROL_CENTER_PAYLOAD:-}"
REQUIRE_CONTROL_CENTER="${REQUIRE_CONTROL_CENTER:-1}"
OUT="${OUT:-$(pwd)/agentx-${VERSION}.tar.gz}"
STAGE="$(mktemp -d "${TMPDIR:-/tmp}/agentos-runtime-ota.XXXXXX")"
cleanup() { rm -rf "$STAGE"; }
trap cleanup EXIT

mkdir -p "$STAGE/bin" "$STAGE/web" "$STAGE/system-ui/AgentOS-Sources" "$STAGE/config" "$STAGE/control-center"

# --- AgentOS-Sources UI tree ---
if [ -d "$AGENTOS_SOURCES/.git" ]; then
  (cd "$AGENTOS_SOURCES" && git rev-parse --short HEAD) | tee "$STAGE/system-ui/SOURCES_REV.txt" || true
  (cd "$AGENTOS_SOURCES" && git rev-parse HEAD) >"$STAGE/system-ui/SOURCES_REV_FULL.txt" || true
fi
rsync -a --delete \
  --exclude '.git' \
  --exclude 'dist' \
  --exclude 'docs/surveys' \
  "$AGENTOS_SOURCES/" "$STAGE/system-ui/AgentOS-Sources/"
find "$STAGE/system-ui/AgentOS-Sources" -type f \( -name 'install.sh' -o -name '*.sh' \) -exec chmod 755 {} +
install -m 755 "$SELF/system-ui-install.sh" "$STAGE/system-ui/install.sh"
mkdir -p "$STAGE/system-ui/lib"
if [ -f "$SELF/../desktop-image/privileged-settings.sh" ]; then
  install -m 755 "$SELF/../desktop-image/privileged-settings.sh" \
    "$STAGE/system-ui/lib/privileged-settings"
fi
# Compat: pre-1.3 UpgradeExecutor only runs base/apply.sh
mkdir -p "$STAGE/base"
install -m 755 "$SELF/system-ui-install.sh" "$STAGE/base/apply.sh"
printf '%s\n' "{\"schema\":\"agentos.base_security.pins/v1\",\"version\":\"$VERSION\",\"build\":$BUILD,\"packages\":{\"common\":[],\"desktop\":[],\"server\":[]},\"notes\":\"UI+CC dual-path; apply is system-ui-install\"}" \
  >"$STAGE/base/package-pins.json"

# --- control-center 定版设置壳（UI 交接 §3 必含）---
CC_INCLUDED=0
if [ -n "$CONTROL_CENTER_PAYLOAD" ]; then
  if [ -f "$CONTROL_CENTER_PAYLOAD" ]; then
    tar -xzf "$CONTROL_CENTER_PAYLOAD" -C "$STAGE"
    # payload may extract as control-center/ already
    if [ ! -d "$STAGE/control-center/opt/agentos-control-center" ] && [ -d "$STAGE/opt/agentos-control-center" ]; then
      mkdir -p "$STAGE/control-center"
      mv "$STAGE/opt" "$STAGE/control-center/opt" 2>/dev/null || true
      mv "$STAGE/usr" "$STAGE/control-center/usr" 2>/dev/null || true
      mv "$STAGE/META.json" "$STAGE/control-center/META.json" 2>/dev/null || true
    fi
  elif [ -d "$CONTROL_CENTER_PAYLOAD" ]; then
    rsync -a "$CONTROL_CENTER_PAYLOAD/" "$STAGE/control-center/"
  fi
fi
if [ -x "$STAGE/control-center/opt/agentos-control-center/bin/agentos-control-center" ]; then
  CC_INCLUDED=1
  # also mirror install helper for apply
  install -m 755 "$SELF/control-center-install.sh" "$STAGE/control-center/install.sh" 2>/dev/null \
    || true
  if [ ! -f "$STAGE/control-center/install.sh" ]; then
    # inline minimal if helper not yet committed
    cat >"$STAGE/control-center/install.sh" <<'CCINST'
#!/usr/bin/env bash
set -euo pipefail
[ "$(id -u)" -eq 0 ] || exec sudo -n bash "$0" "$@"
HERE="$(cd "$(dirname "$0")" && pwd)"
if [ -d "$HERE/opt/agentos-control-center" ]; then
  mkdir -p /opt
  rsync -a --delete "$HERE/opt/agentos-control-center/" /opt/agentos-control-center/
fi
if [ -d "$HERE/usr/local/bin" ]; then
  install -m 755 "$HERE/usr/local/bin/"* /usr/local/bin/ 2>/dev/null || true
fi
echo "control-center-install: done"
CCINST
    chmod 755 "$STAGE/control-center/install.sh"
  fi
  echo "OK: control-center binary staged"
else
  if [ "$REQUIRE_CONTROL_CENTER" = "1" ]; then
    echo "ERR: control-center missing (REQUIRE_CONTROL_CENTER=1). Set CONTROL_CENTER_PAYLOAD=..." >&2
    exit 1
  fi
  echo "WARN: no control-center in package (half-pack)" >&2
fi

# --- web HTML ---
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

# --- agentx binary ---
if [ -n "$AGENTX_BINARY" ] && [ -x "$AGENTX_BINARY" ]; then
  install -m 755 "$AGENTX_BINARY" "$STAGE/bin/agentx"
elif [ -x /usr/local/bin/agentx ]; then
  install -m 755 /usr/local/bin/agentx "$STAGE/bin/agentx"
elif [ -x /usr/bin/agentx ]; then
  install -m 755 /usr/bin/agentx "$STAGE/bin/agentx"
else
  echo "ERR: no agentx binary" >&2
  exit 1
fi

SOURCES_TIP_SHORT="$(cat "$STAGE/system-ui/SOURCES_REV.txt" 2>/dev/null || echo unknown)"
SOURCES_TIP_FULL="$(cat "$STAGE/system-ui/SOURCES_REV_FULL.txt" 2>/dev/null || echo unknown)"
CC_SHA=""
if [ -f "$STAGE/control-center/META.json" ]; then
  CC_SHA="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1])).get("sha256",""))' "$STAGE/control-center/META.json" 2>/dev/null || true)"
fi
cat >"$STAGE/META.json" <<EOF
{
  "product": "agentx-runtime",
  "version": "$VERSION",
  "build": $BUILD,
  "kind": "runtime+system-ui+control-center",
  "sources_tip": "AgentOS-Sources@${SOURCES_TIP_SHORT}",
  "sources_sha_full": "${SOURCES_TIP_FULL}",
  "control_center_included": ${CC_INCLUDED},
  "control_center_sha256": "${CC_SHA}",
  "includes": ["bin/agentx", "system-ui", "control-center", "web", "browser-launch"]
}
EOF

mkdir -p "$(dirname "$OUT")"
tar -C "$STAGE" -czf "$OUT" .
echo "STAGED $OUT"
sha256sum "$OUT" 2>/dev/null || shasum -a 256 "$OUT"
ls -lah "$OUT"
tar -tzf "$OUT" | head -50
echo "CC_INCLUDED=$CC_INCLUDED"
