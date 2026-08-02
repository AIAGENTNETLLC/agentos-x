#!/usr/bin/env bash
# Build agentx-runtime OTA tarball = agentx + system-ui (AgentOS-Sources) + control-center + web + browser.
# UI handoff §〇: 一体齐套 — 禁止只打元库不打定版设置壳.
# Usage:
#   VERSION=1.3.4 BUILD=… AGENTX_BINARY=… CONTROL_CENTER_PAYLOAD=… OUT=… bash build_runtime_ui_ota.sh
set -euo pipefail

SELF="$(cd "$(dirname "$0")" && pwd)"
VERSION="${VERSION:-1.3.4}"
BUILD="${BUILD:-2026071914}"
# Sources 真源（2026-07-21 · 并入 agentos-x · 无独立仓）：
#   本机: …/agentos-x/AgentOS-Sources（或 symlink AgentOS X/AgentOS-Sources）
#   宇:   /srv/agentnet-data/src/agentos-x/AgentOS-Sources
#   旧独立路径仅兼容 fallback
if [ -z "${AGENTOS_SOURCES:-}" ]; then
  for _src in \
    "$(cd "$SELF/../.." && pwd)/AgentOS-Sources" \
    "/Users/kentlee/project/AgentOS X/agentos-x/AgentOS-Sources" \
    "/Users/kentlee/project/AgentOS X/AgentOS-Sources" \
    "/srv/agentnet-data/src/agentos-x/AgentOS-Sources" \
    "/srv/agentnet-data/src/AgentOS-Sources"
  do
    if [ -d "$_src/components/ui" ]; then
      AGENTOS_SOURCES="$_src"
      break
    fi
  done
fi
if [ -z "${AGENTOS_SOURCES:-}" ] || [ ! -d "$AGENTOS_SOURCES/components/ui" ]; then
  echo "ERR: AgentOS-Sources UI missing at ${AGENTOS_SOURCES:-<unset>}" >&2
  echo "  expected in-tree: …/agentos-x/AgentOS-Sources" >&2
  echo "  or Yu:            /srv/agentnet-data/src/agentos-x/AgentOS-Sources" >&2
  echo "  or override:      AGENTOS_SOURCES=/path bash $0" >&2
  exit 1
fi
echo "  AGENTOS_SOURCES=$AGENTOS_SOURCES"
MONOREPO_WEB="${MONOREPO_WEB:-}"
AGENTX_WEB_DIR="${AGENTX_WEB_DIR:-$SELF/../../apps/agentx-api/src/web}"
BROWSER_LAUNCH="${BROWSER_LAUNCH:-$SELF/../desktop-image/agentos-browser-launch.sh}"
AGENTX_BINARY="${AGENTX_BINARY:-}"
# agentx-api (LLM multi-profile UI depends on /api/v1/ax/llm/*)
AGENTX_API_BINARY="${AGENTX_API_BINARY:-}"
# control-center: tar.gz of layout control-center/{opt/agentos-control-center,usr/local/bin,META.json}
# or a directory with that layout
CONTROL_CENTER_PAYLOAD="${CONTROL_CENTER_PAYLOAD:-}"
REQUIRE_CONTROL_CENTER="${REQUIRE_CONTROL_CENTER:-1}"
# HTML Talk shell forbidden: stub ok (DECISION 2026-07-19)
ALLOW_FORBIDDEN_HTML_STUB="${ALLOW_FORBIDDEN_HTML_STUB:-1}"
OUT="${OUT:-$(pwd)/agentx-${VERSION}.tar.gz}"
STAGE="$(mktemp -d "${TMPDIR:-/tmp}/agentos-runtime-ota.XXXXXX")"
cleanup() { rm -rf "$STAGE"; }
trap cleanup EXIT

mkdir -p "$STAGE/bin" "$STAGE/web" "$STAGE/system-ui/AgentOS-Sources" "$STAGE/config" "$STAGE/control-center"

# --- AgentOS-Sources UI tree（in-tree · tip = agentos-x commit · 无独立 Sources SHA）---
_AX_GIT_FOR_TIP=""
if [ -d "$AGENTOS_SOURCES/../.git" ] || [ -f "$AGENTOS_SOURCES/../.git" ]; then
  _AX_GIT_FOR_TIP="$(cd "$AGENTOS_SOURCES/.." && pwd)"
elif [ -d "$SELF/../../.git" ] || [ -f "$SELF/../../.git" ]; then
  _AX_GIT_FOR_TIP="$(cd "$SELF/../.." && pwd)"
fi
if [ -n "$_AX_GIT_FOR_TIP" ] && command -v git >/dev/null 2>&1; then
  (cd "$_AX_GIT_FOR_TIP" && git rev-parse --short HEAD) | tee "$STAGE/system-ui/SOURCES_REV.txt" || true
  (cd "$_AX_GIT_FOR_TIP" && git rev-parse HEAD) >"$STAGE/system-ui/SOURCES_REV_FULL.txt" || true
  echo "agentos-x" >"$STAGE/system-ui/SOURCES_TIP_REPO.txt"
  echo "in-tree AgentOS-Sources (no independent git)" >"$STAGE/system-ui/SOURCES_LAYOUT.txt"
elif [ -d "$AGENTOS_SOURCES/.git" ]; then
  # legacy only
  (cd "$AGENTOS_SOURCES" && git rev-parse --short HEAD) | tee "$STAGE/system-ui/SOURCES_REV.txt" || true
  (cd "$AGENTOS_SOURCES" && git rev-parse HEAD) >"$STAGE/system-ui/SOURCES_REV_FULL.txt" || true
  echo "legacy-independent-sources" >"$STAGE/system-ui/SOURCES_TIP_REPO.txt"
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
# --- base penetrate (security pins + desktop-base adapt) · NOT empty stub ---
# DECISION 2026-07-20: OTA must penetrate OS base; forbid base/apply.sh = system-ui-only
mkdir -p "$STAGE/base/pool" "$STAGE/base/desktop-base"
BASE_SEC="$SELF/../base-security"
if [ ! -d "$BASE_SEC" ]; then
  echo "ERR: base-security dir missing at $BASE_SEC" >&2
  exit 1
fi
install -m 755 "$BASE_SEC/apply-base-security.sh" "$STAGE/base/apply-base-security.sh"
install -m 644 "$BASE_SEC/package-pins.json" "$STAGE/base/package-pins.json"
# 方案 B：package-pins.env 已废弃（v2.2）；版本号由 sync-pins-from-archive.sh 生成到 json 里
# 若 bake runner 忘了跑 sync，这里能拦住陈旧 json
if [ -f "$BASE_SEC/package-pins.env" ]; then
  echo "ERR: legacy package-pins.env still present (removed in v2.2 plan-B; run sync-pins-from-archive.sh)" >&2
  exit 1
fi
# offline pool if present (bake/OTA offline)
if [ -d "$BASE_SEC/pool" ]; then
  rsync -a "$BASE_SEC/pool/" "$STAGE/base/pool/" 2>/dev/null || true
fi
# Replacement wave: stage agentos shell-stack debs + apply helper into base/
# v2.2 fix: only stage the TIP version (sort -V | tail -1) — staging every deb
# in the pool causes apply-side dpkg thrash if anything globs pool/*.
SHELL_DEB_DIR="${AGENTOS_SHELL_STACK_DEB_DIR:-/srv/agentnet-data/dev/debs/agentos-shell-stack}"
SHELL_STAGED=0
if [ -d "$SHELL_DEB_DIR" ]; then
  MUT_DEB=$(ls "$SHELL_DEB_DIR"/agentos-mutter_*.deb 2>/dev/null | sort -V | tail -1 || true)
  GS_DEB=$(ls "$SHELL_DEB_DIR"/agentos-gnome-shell_*.deb 2>/dev/null | sort -V | tail -1 || true)
  for deb in $MUT_DEB $GS_DEB; do
    [ -f "$deb" ] || continue
    cp -a "$deb" "$STAGE/base/pool/"
    SHELL_STAGED=$((SHELL_STAGED + 1))
  done
  if [ "$SHELL_STAGED" -gt 0 ]; then
    echo "  staged TIP shell-stack debs only: $(basename ${MUT_DEB:-none}) + $(basename ${GS_DEB:-none})"
  fi
fi
install -m 755 "$SELF/apply-shell-stack-from-pool.sh" "$STAGE/base/apply-shell-stack-from-pool.sh"
if [ "$SHELL_STAGED" -gt 0 ]; then
  echo "OK: staged $SHELL_STAGED agentos shell-stack debs into base/pool"
else
  echo "WARN: no agentos shell-stack debs in $SHELL_DEB_DIR" >&2
fi
# desktop-base manufacture/adapt scripts (same as bake [2b])
DB_SRC="$SELF/../desktop-image/desktop-base"
if [ ! -d "$DB_SRC" ]; then
  echo "ERR: desktop-base missing at $DB_SRC" >&2
  exit 1
fi
rsync -a --delete \
  --exclude '.git' \
  "$DB_SRC/" "$STAGE/base/desktop-base/"
# product disable ubuntu update surface helper for adapt
if [ -f "$SELF/../desktop-image/agentos-disable-ubuntu-update-surface.sh" ]; then
  install -m 755 "$SELF/../desktop-image/agentos-disable-ubuntu-update-surface.sh" \
    "$STAGE/base/desktop-base/agentos-disable-ubuntu-update-surface.sh"
fi
install -m 755 "$SELF/base-apply.sh" "$STAGE/base/apply.sh"
# GATE: pins must not be empty common/desktop for penetrate claim
python3 - "$STAGE/base/package-pins.json" <<'PY'
import json, sys
p = json.load(open(sys.argv[1]))
pkgs = p.get("packages") or {}
n = len(pkgs.get("common") or []) + len(pkgs.get("desktop") or [])
if n < 1:
    print("ERR: base package-pins empty — refuse empty base OTA", file=sys.stderr)
    sys.exit(1)
print(f"OK: base pins packages count={n} version={p.get('version')}")
PY
# Product replace default: REQUIRE shell debs (set REQUIRE_SHELL_POOL=0 only for bootstrap OTA)
REQUIRE_SHELL_POOL="${REQUIRE_SHELL_POOL:-1}"
if [ "$REQUIRE_SHELL_POOL" = "1" ]; then
  ls "$STAGE/base/pool"/agentos-mutter_*.deb >/dev/null 2>&1 \
    && ls "$STAGE/base/pool"/agentos-gnome-shell_*.deb >/dev/null 2>&1 \
    || { echo "ERR: product OTA requires agentos shell debs in base/pool (pack on Yu first)" >&2; exit 1; }
  echo "OK: REQUIRE_SHELL_POOL=1 satisfied"
fi
echo "OK: base penetrate staged (base-security + desktop-base + shell pool)"

# --- control-center 定版设置壳（UI 交接 §3 必含 · 替换波次双轨）---
CC_INCLUDED=0
# Auto-discover payload if unset (Yu conventional paths)
if [ -z "${CONTROL_CENTER_PAYLOAD:-}" ]; then
  for _cc in \
    "/srv/agentnet-data/ws/agentos-cc-build/control-center-L1-payload.tar.gz" \
    "/srv/agentnet-data/dev/payloads/control-center-L1-payload.tar.gz" \
    "$SELF/../../vendor/agentos-control-center/dist/control-center-L1-payload.tar.gz"
  do
    if [ -f "$_cc" ]; then
      CONTROL_CENTER_PAYLOAD="$_cc"
      echo "  CONTROL_CENTER_PAYLOAD auto=$_cc"
      break
    fi
  done
fi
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

# --- web HTML (forbidden Talk shell = stub only) ---
if [ -n "$MONOREPO_WEB" ] && [ -f "$MONOREPO_WEB/agentx.html" ]; then
  cp -a "$MONOREPO_WEB/." "$STAGE/web/"
elif [ -f "$AGENTX_WEB_DIR/agentx.html" ]; then
  cp -a "$AGENTX_WEB_DIR/." "$STAGE/web/"
elif [ "$ALLOW_FORBIDDEN_HTML_STUB" = "1" ]; then
  cat >"$STAGE/web/agentx.html" <<'HTML'
<!DOCTYPE html><html lang="zh-CN"><head><meta charset="UTF-8"/><title>Forbidden · HTML Talk shell</title></head>
<body style="font-family:system-ui;background:#1D1D1F;color:#F5F5F7;display:flex;align-items:center;justify-content:center;min-height:100vh;margin:0">
<div style="max-width:420px;border:1px solid #EF6F2C;border-radius:14px;padding:24px;background:#24272C">
<h1 style="color:#EF6F2C;font-size:18px">禁止 HTML Talk 壳</h1>
<p style="color:#A1A1A6;font-size:14px">agentx.html 不是产品 UI。模型配置 → agentos-llm-config · IM → agentnet-im</p>
</div></body></html>
HTML
  echo "WARN: staged forbidden HTML stub (not product UI)"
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

# --- agentx-api (LLM multi-profile /api/v1/ax/llm/*) ---
API_INCLUDED=0
if [ -n "$AGENTX_API_BINARY" ] && [ -x "$AGENTX_API_BINARY" ]; then
  install -m 755 "$AGENTX_API_BINARY" "$STAGE/bin/agentx-api"
  API_INCLUDED=1
elif [ -x /usr/local/bin/agentx-api ]; then
  install -m 755 /usr/local/bin/agentx-api "$STAGE/bin/agentx-api"
  API_INCLUDED=1
elif [ -x /usr/bin/agentx-api ]; then
  install -m 755 /usr/bin/agentx-api "$STAGE/bin/agentx-api"
  API_INCLUDED=1
else
  echo "WARN: no agentx-api binary — LLM UI may 404 until API upgraded" >&2
fi

# ── tip 纵向 B：productize / locale / IM / system-update 对齐（与 ISO bake 同源）──
# 目标：OTA = tip 完整合入（底层 OS → UI），不是选层标签。
AX_ROOT="$(cd "$SELF/../.." && pwd)"
DESK_IMG="$SELF/../desktop-image"
mkdir -p "$STAGE/tip-vertical/bin" "$STAGE/tip-vertical/usr/bin" \
  "$STAGE/tip-vertical/share/applications" "$STAGE/tip-vertical/xdg/autostart"
install -m 755 "$SELF/tip-vertical-install.sh" "$STAGE/tip-vertical/install.sh"
# also on system-ui for discovery
install -m 755 "$SELF/tip-vertical-install.sh" "$STAGE/system-ui/tip-vertical-install.sh" 2>/dev/null || true

PROD_SH="$DESK_IMG/agentos-desktop-productize.sh"
LOC_SH="$DESK_IMG/agentos-sync-user-locale.sh"
[ -f "$LOC_SH" ] || LOC_SH="$DESK_IMG/desktop-base/src/scripts/agentos-sync-user-locale.sh"
if [ ! -f "$PROD_SH" ]; then
  echo "ERR: tip vertical requires $PROD_SH" >&2
  exit 1
fi
if [ ! -f "$LOC_SH" ]; then
  echo "ERR: tip vertical requires sync-locale script" >&2
  exit 1
fi
install -m 755 "$PROD_SH" "$STAGE/tip-vertical/bin/agentos-desktop-productize"
install -m 755 "$LOC_SH" "$STAGE/tip-vertical/bin/agentos-sync-user-locale"
install -m 755 "$PROD_SH" "$STAGE/tip-vertical/agentos-desktop-productize.sh"
install -m 755 "$LOC_SH" "$STAGE/tip-vertical/agentos-sync-user-locale.sh"
# system-update entry (v2.2: deploy/ota/system-update-entry — not settings-panel-system-ota)
SU_ENTRY="$SELF/system-update-entry"
SU_DESK="$SU_ENTRY/agentos-system-update.desktop"
SU_BIN="$SU_ENTRY/agentos-system-update"
SU_PANEL="$SU_ENTRY/gnome-agentos-panel.desktop"
if [ ! -f "$SU_DESK" ] || [ ! -f "$SU_BIN" ]; then
  echo "ERR: system-update-entry missing under $SU_ENTRY" >&2
  exit 1
fi
install -m 644 "$SU_DESK" "$STAGE/tip-vertical/share/applications/agentos-system-update.desktop"
install -m 755 "$SU_BIN" "$STAGE/tip-vertical/bin/agentos-system-update"
if [ -f "$SU_PANEL" ]; then
  install -m 644 "$SU_PANEL" "$STAGE/tip-vertical/share/applications/gnome-agentos-panel.desktop"
fi
echo "OK: tip-vertical system-update-entry staged"
# Legacy L1 panel bridge (agentos-ota-check/apply/status → agentos-updated D-Bus)
BRIDGE_SRC="$SELF/legacy-panel-bridge"
if [ -d "$BRIDGE_SRC" ] && [ -f "$BRIDGE_SRC/agentos_ota_bridge.py" ]; then
  mkdir -p "$STAGE/tip-vertical/legacy-panel-bridge"
  cp -a "$BRIDGE_SRC/." "$STAGE/tip-vertical/legacy-panel-bridge/"
  chmod +x "$STAGE/tip-vertical/legacy-panel-bridge/"*.sh \
    "$STAGE/tip-vertical/legacy-panel-bridge/"*.py 2>/dev/null || true
  echo "OK: tip-vertical legacy-panel-bridge staged"
else
  echo "ERR: missing $BRIDGE_SRC (required — L1 CC needs agentos-ota-* helpers)" >&2
  exit 1
fi
# IM binary (required for tip full vertical) — provenance fail-closed (operator Bearer)
IM_INCLUDED=0
IM_BIN="${AGENTNET_IM_APP_BIN:-${IM_DESKTOP_APP_BINARY:-}}"
if [ -z "$IM_BIN" ] || [ ! -x "$IM_BIN" ]; then
  for _im in \
    "/srv/agentnet-data/src/project/产品线/IM产品/代码/clients/linux-desktop/target/release/agentnet-im-app" \
    "/srv/agentnet-data/dev/caches/cargo-target/im-linux-desktop/release/agentnet-im-app" \
    "/srv/agentnet-data/dev/target/full/agentnet-im-app" \
    "/srv/agentnet-data/ws/agentos-x/target/release/agentnet-im-app" \
    "/srv/agentnet-data/ws/agent-build/im-linux-desktop-target/release/agentnet-im-app" \
    "$AX_ROOT/../desktop-preinstall/usr/bin/agentnet-im-app" \
    "$SELF/../desktop-preinstall/usr/bin/agentnet-im-app"
  do
    if [ -x "$_im" ]; then IM_BIN="$_im"; break; fi
  done
fi
_IM_ASSERT="$SELF/../gates/assert-im-desktop-binary.sh"
if [ -n "${IM_BIN:-}" ] && [ -x "$IM_BIN" ]; then
  if [ -f "$_IM_ASSERT" ]; then
    if ! bash "$_IM_ASSERT" "$IM_BIN"; then
      echo "ERR: IM binary provenance FAIL (stale preinstall or pre-operator-bearer) — rebuild monorepo tip IM" >&2
      exit 1
    fi
  else
    echo "ERR: missing $_IM_ASSERT" >&2
    exit 1
  fi
  install -m 755 "$IM_BIN" "$STAGE/tip-vertical/usr/bin/agentnet-im-app"
  install -m 755 "$IM_BIN" "$STAGE/tip-vertical/bin/agentnet-im-app"
  IM_INCLUDED=1
  echo "OK: tip-vertical IM binary staged ($(stat -c%s "$IM_BIN" 2>/dev/null || echo ?)) path=$IM_BIN"
else
  echo "ERR: tip full vertical requires agentnet-im-app (set AGENTNET_IM_APP_BIN=)" >&2
  exit 1
fi

# 在打包前把 tip settings-shell 叠进 staged control-center（/opt 树与 tip 对齐）
if [ "$CC_INCLUDED" = "1" ] && [ -x "$STAGE/control-center/opt/agentos-control-center/bin/agentos-control-center" ]; then
  export AGENTOS_CONTROL_CENTER_PREFIX="$STAGE/control-center/opt/agentos-control-center"
  export AGENTOS_UI_REGISTRY_DIR="$STAGE/control-center/opt/agentos-control-center/share/agentos-x/ui/settings-shell"
  mkdir -p "$AGENTOS_UI_REGISTRY_DIR" \
    "$STAGE/control-center/opt/agentos-control-center/share/applications"
  if [ -f "$AGENTOS_SOURCES/components/ui/settings-shell/install.sh" ]; then
    # install.sh expects live paths under PREFIX; run with DEST-like prefix only if script supports —
    # settings-shell uses CC_PREFIX for applications; run in subshell with PATH
    (
      set +e
      # copy overlays into staged share
      if [ -d "$AGENTOS_SOURCES/components/ui/settings-shell/i18n/zh_CN" ]; then
        for f in "$AGENTOS_SOURCES"/components/ui/settings-shell/i18n/zh_CN/*.desktop; do
          [ -f "$f" ] || continue
          base=$(basename "$f")
          tgt="$STAGE/control-center/opt/agentos-control-center/share/applications/$base"
          if [ ! -f "$tgt" ]; then
            install -m 644 "$f" "$tgt"
          fi
        done
      fi
      if [ -f "$SU_DESK" ]; then
        install -m 644 "$SU_DESK" \
          "$STAGE/control-center/opt/agentos-control-center/share/applications/agentos-system-update.desktop"
      fi
      if [ -f "$SU_BIN" ]; then
        install -m 755 "$SU_BIN" \
          "$STAGE/control-center/opt/agentos-control-center/bin/agentos-system-update"
      fi
      if [ -f "$SU_PANEL" ]; then
        install -m 644 "$SU_PANEL" \
          "$STAGE/control-center/opt/agentos-control-center/share/applications/gnome-agentos-panel.desktop"
      fi
    )
    echo "OK: tip overlay applied into staged control-center (/opt tree)"
  fi
fi

# ── native AgentOS Settings (2026-07-30 · product path, not Ubuntu CC) ──
SETTINGS_LAUNCHER_DIR="$DESK_IMG/settings-launcher"
SETTINGS_ELF="${AGENTOS_SETTINGS_BIN:-}"
if [ -z "$SETTINGS_ELF" ] || [ ! -x "$SETTINGS_ELF" ]; then
  for _cand in \
    "/srv/agentnet-data/dev/target/full/agentos-settings" \
    "/srv/agentnet-data/dev/caches/cargo-target/agentos-settings/release/agentos-settings" \
    "$AX_ROOT/target/release/agentos-settings" \
    "${CARGO_TARGET_DIR:-}/release/agentos-settings"
  do
    [ -n "$_cand" ] && [ -x "$_cand" ] || continue
    SETTINGS_ELF="$_cand"
    break
  done
fi
if [ -z "$SETTINGS_ELF" ] || [ ! -x "$SETTINGS_ELF" ]; then
  echo "ERR: native agentos-settings ELF missing — build on Yu:" >&2
  echo "  cargo build --release -p agentos-settings" >&2
  echo "  export AGENTOS_SETTINGS_BIN=…/agentos-settings" >&2
  exit 1
fi
if [ ! -x "$SETTINGS_LAUNCHER_DIR/install-settings-launcher.sh" ] \
  || [ ! -f "$SETTINGS_LAUNCHER_DIR/agentos-settings" ]; then
  echo "ERR: settings-launcher missing under $SETTINGS_LAUNCHER_DIR" >&2
  exit 1
fi
mkdir -p "$STAGE/settings-launcher" "$STAGE/tip-vertical/settings" \
  "$STAGE/tip-vertical/usr/local/lib/agentos-x"
# launcher tree for DESTDIR install on apply
rsync -a "$SETTINGS_LAUNCHER_DIR/" "$STAGE/settings-launcher/"
install -m 755 "$SETTINGS_ELF" "$STAGE/settings-launcher/agentos-settings-bin"
# tip-vertical/settings/agentos-settings MUST be the shell wrapper (not ELF).
# Older packs put ELF here → install-settings-launcher.sh greps for no-CC message FAIL.
install -m 755 "$SETTINGS_LAUNCHER_DIR/agentos-settings" \
  "$STAGE/tip-vertical/settings/agentos-settings"
install -m 755 "$SETTINGS_LAUNCHER_DIR/agentos-settings" \
  "$STAGE/tip-vertical/settings/agentos-settings-launcher"
install -m 755 "$SETTINGS_ELF" "$STAGE/tip-vertical/settings/agentos-settings-bin"
install -m 755 "$SETTINGS_LAUNCHER_DIR/install-settings-launcher.sh" \
  "$STAGE/tip-vertical/settings/install-settings-launcher.sh"
# bin/agentos-settings in package root is shell wrapper; ELF only as *-bin / lib path
install -m 755 "$SETTINGS_LAUNCHER_DIR/agentos-settings" "$STAGE/bin/agentos-settings"
# also under tip-vertical for install script discovery
mkdir -p "$STAGE/tip-vertical/bin"
install -m 755 "$SETTINGS_ELF" "$STAGE/tip-vertical/bin/agentos-settings-bin"
SETTINGS_INCLUDED=1
echo "OK: native agentos-settings staged ELF=$(stat -c%s "$SETTINGS_ELF" 2>/dev/null || echo ?) launcher=shell path=$SETTINGS_ELF"

# pack-time gate: required tip-vertical materials
for req in \
  "$STAGE/tip-vertical/install.sh" \
  "$STAGE/tip-vertical/bin/agentos-desktop-productize" \
  "$STAGE/tip-vertical/bin/agentos-sync-user-locale" \
  "$STAGE/tip-vertical/usr/bin/agentnet-im-app" \
  "$STAGE/tip-vertical/bin/agentos-system-update" \
  "$STAGE/tip-vertical/share/applications/agentos-system-update.desktop" \
  "$STAGE/settings-launcher/install-settings-launcher.sh" \
  "$STAGE/bin/agentos-settings" \
  "$STAGE/tip-vertical/settings/agentos-settings"
do
  if [ ! -e "$req" ]; then
    echo "ERR: tip-vertical pack gate missing $req" >&2
    exit 1
  fi
done
echo "OK: tip-vertical pack gate PASS (productize+locale+IM+system-update-entry+native-settings)"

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
  "kind": "tip-full-vertical",
  "ota_goal": "B-tip-complete-vertical",
  "sources_tip": "agentos-x@${SOURCES_TIP_SHORT}",
  "sources_sha_full": "${SOURCES_TIP_FULL}",
  "control_center_included": ${CC_INCLUDED},
  "control_center_sha256": "${CC_SHA}",
  "agentx_api_included": ${API_INCLUDED},
  "im_binary_included": ${IM_INCLUDED},
  "agentos_settings_included": ${SETTINGS_INCLUDED:-0},
  "tip_vertical": ["productize", "sync-locale", "im-preinstall", "system-update-dual-path", "settings-shell-post-cc", "native-agentos-settings"],
  "includes": ["bin/agentx", "bin/agentx-api", "bin/agentos-settings", "settings-launcher", "system-ui", "control-center", "tip-vertical", "base", "web", "browser-launch"],
  "notes": "OTA tip full vertical + native AgentOS Settings (not Ubuntu CC product path)"
}
EOF

mkdir -p "$(dirname "$OUT")"
tar -C "$STAGE" -czf "$OUT" .
echo "STAGED $OUT"
sha256sum "$OUT" 2>/dev/null || shasum -a 256 "$OUT"
ls -lah "$OUT"
tar -tzf "$OUT" | head -50
echo "CC_INCLUDED=$CC_INCLUDED"
