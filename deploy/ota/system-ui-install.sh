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

# ── OS base penetrate FIRST (security + desktop-base) ─────────────────
# DECISION 2026-07-20: OTA must not skip base layer
BASE_APPLY=""
for cand in \
  "$HERE/../base/apply.sh" \
  "$(pwd)/base/apply.sh" \
  "$HERE/base/apply.sh" \
  "$(pwd)/../base/apply.sh"
do
  if [ -f "$cand" ]; then BASE_APPLY="$cand"; break; fi
done
if [ -n "$BASE_APPLY" ]; then
  echo "system-ui-install: base-apply FIRST → $BASE_APPLY"
  bash "$BASE_APPLY" desktop
else
  echo "system-ui-install: ERR base/apply.sh missing — OTA must penetrate OS base" >&2
  exit 1
fi

# Product shell must exist before UI (install-all-ui hard assert).
# Desktop bake installs agentos-mutter/gnome-shell in [2b]; runtime OTA expects them on disk.
# Never auto-skip unless operator explicitly sets AGENTOS_UI_SKIP_SHELL_ASSERT=1 (dev only).
if [ "${AGENTOS_UI_SKIP_SHELL_ASSERT:-0}" != "1" ]; then
  if ! dpkg-query -W -f='${Status}' agentos-mutter 2>/dev/null | grep -q 'install ok installed' \
    && ! [ -f /usr/share/agentos-x/shell-stack/product ]; then
    echo "system-ui-install: ERR agentos-mutter not installed — refuse UI on stock shell" >&2
    echo "  install agentos-shell-stack debs before system-ui / install-all-ui" >&2
    exit 2
  fi
  if ! dpkg-query -W -f='${Status}' agentos-gnome-shell 2>/dev/null | grep -q 'install ok installed' \
    && ! [ -f /usr/share/agentos-x/shell-stack/product-shell ]; then
    echo "system-ui-install: ERR agentos-gnome-shell not installed — refuse UI on stock shell" >&2
    exit 2
  fi
fi

# ── tip 纵向 B：先 CC 落 /opt，再 install-all-ui 叠层（禁旧 payload 最后盖掉 tip UI）──
# kent 2026-07-21：OTA = tip 完整合入，不是选层标签。
CC_ROOT=""
for cand in \
  "$HERE/../control-center" \
  "$(pwd)/control-center" \
  "$HERE/control-center" \
  "$(pwd)/../control-center"
do
  if [ -x "$cand/opt/agentos-control-center/bin/agentos-control-center" ] \
    || [ -f "$cand/install.sh" ]; then
    CC_ROOT="$cand"
    break
  fi
done
if [ -n "$CC_ROOT" ]; then
  echo "system-ui-install: control-center FIRST ROOT=$CC_ROOT"
  if [ -x "$CC_ROOT/install.sh" ]; then
    bash "$CC_ROOT/install.sh"
  elif [ -x "$HERE/../control-center/install.sh" ]; then
    bash "$HERE/../control-center/install.sh"
  else
    mkdir -p /opt
    rsync -a --delete "$CC_ROOT/opt/agentos-control-center/" /opt/agentos-control-center/
    if [ -d "$CC_ROOT/usr/local/bin" ]; then
      install -m 755 "$CC_ROOT/usr/local/bin/"* /usr/local/bin/ 2>/dev/null || true
    fi
  fi
else
  echo "system-ui-install: WARN no control-center in package (U4 may FAIL)" >&2
fi

echo "system-ui-install: install-all-ui AFTER control-center (tip UI on final /opt)"
bash "$UI_ROOT/scripts/install-all-ui.sh"

# Web assets (firstboot/ops only). FORBIDDEN as product Talk/IM/LLM UI:
#   agentx.html · talk.html · WebKit→18086  (DECISION 2026-07-19)
# LLM = agentos-llm-config AGPK UI · Talk/IM = native agentnet-im-app.
WEB_SRC=""
for cand in \
  "$HERE/web" \
  "$HERE/../web" \
  "$(pwd)/web" \
  "$(pwd)/system-ui/web"
do
  if [ -d "$cand" ]; then
    WEB_SRC="$cand"
    break
  fi
done
if [ -n "$WEB_SRC" ]; then
  mkdir -p /usr/share/agentos-x/web /opt/agentx/web /opt/agentos-x/web
  # Allow non-product pages only
  for f in index.html firstboot.html; do
    if [ -f "$WEB_SRC/$f" ]; then
      install -m 644 "$WEB_SRC/$f" "/usr/share/agentos-x/web/$f"
      install -m 644 "$WEB_SRC/$f" "/opt/agentx/web/$f" 2>/dev/null || true
    fi
  done
  # Explicitly strip product HTML shells (even if older OTA left them)
  for bad in agentx.html talk.html; do
    for root in /usr/share/agentos-x/web /opt/agentx/web /opt/agentos-x/web; do
      if [ -f "$root/$bad" ]; then
        mv -f "$root/$bad" "$root/${bad}.forbidden-by-agentos" 2>/dev/null \
          || rm -f "$root/$bad" 2>/dev/null || true
      fi
    done
  done
  echo "system-ui-install: web ops pages only · product HTML Talk/AgentX shells stripped"
fi

# Re-assert shell ban after web/control-center (install-all runs shell first)
if [ -f "$UI_ROOT/components/ui/shell-chrome-gnome/install.sh" ]; then
  echo "system-ui-install: re-run shell-chrome ban HTML + native launchers"
  sh "$UI_ROOT/components/ui/shell-chrome-gnome/install.sh" || true
fi
# LLM preinstall must stay last among UI so desktop + dock pin land
if [ -f "$UI_ROOT/components/ui/agentx-llm-config/install.sh" ]; then
  sh "$UI_ROOT/components/ui/agentx-llm-config/install.sh" || true
fi
if [ -f "$UI_ROOT/components/ui/dock-agentos/install.sh" ]; then
  sh "$UI_ROOT/components/ui/dock-agentos/install.sh" || true
fi
if [ -f "$UI_ROOT/components/ui/app-entry-kit/install.sh" ]; then
  sh "$UI_ROOT/components/ui/app-entry-kit/install.sh" || true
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

# privileged-settings (network/ssh/hostname verbs; bake NOPASSWD target)
# v2.2: ota-apply verb REMOVED — OTA goes via agentos-updated D-Bus only.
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

# ── tip 纵向合入（productize / locale / IM / system-update 双路径 · 硬门禁）──
TIP_V=""
for cand in \
  "$HERE/../tip-vertical/install.sh" \
  "$(pwd)/tip-vertical/install.sh" \
  "$HERE/tip-vertical-install.sh" \
  "$(cd "$(dirname "$0")" && pwd)/tip-vertical-install.sh"
do
  if [ -f "$cand" ]; then TIP_V="$cand"; break; fi
done
if [ -n "$TIP_V" ]; then
  echo "system-ui-install: tip-vertical → $TIP_V"
  bash "$TIP_V" || {
    echo "system-ui-install: ERR tip-vertical-install failed — refuse Completed" >&2
    exit 1
  }
else
  echo "system-ui-install: ERR tip-vertical-install.sh missing in package — tip full vertical required" >&2
  exit 1
fi

# Stamp versions — 单源：AGENTOS_OTA_VERSION → 包根 META.json.version → 不写死假版本
# 禁止默认 1.3.x：升到 N+1 时默认 N 会盖错戳（U2 FAIL）
mkdir -p /etc/agentx /opt/agentx
_VER="${AGENTOS_OTA_VERSION:-}"
if [ -z "$_VER" ]; then
  for mf in \
    "$HERE/../META.json" \
    "$HERE/META.json" \
    "$(pwd)/META.json" \
    "$(pwd)/../META.json" \
    "$HERE/../system-ui/../META.json"
  do
    if [ -f "$mf" ]; then
      _VER=$(python3 -c 'import json,sys;print(json.load(open(sys.argv[1])).get("version") or "")' "$mf" 2>/dev/null || true)
      [ -n "$_VER" ] && break
    fi
  done
fi
if [ -n "$_VER" ]; then
  printf '%s\n' "$_VER" >/opt/agentx/runtime.version
  printf '%s\n' "$_VER" >/opt/agentx/version
else
  echo "system-ui-install: WARN no version (set AGENTOS_OTA_VERSION or META.json) — leave stamps to UpgradeExecutor" >&2
  _VER="(unset)"
fi

rev=unknown
for rf in \
  "$HERE/SOURCES_REV.txt" \
  "$HERE/../system-ui/SOURCES_REV.txt" \
  "$(pwd)/system-ui/SOURCES_REV.txt" \
  "$(pwd)/SOURCES_REV.txt" \
  "$UI_ROOT/../SOURCES_REV.txt"
do
  if [ -f "$rf" ]; then
    rev=$(tr -d ' \n' <"$rf")
    break
  fi
done
if [ -f "$UI_ROOT/.git/HEAD" ] && [ "$rev" = "unknown" ]; then
  rev=$(git -C "$UI_ROOT" rev-parse --short HEAD 2>/dev/null || echo unknown)
fi
echo "agentos-ui-sources=${rev}" >/etc/agentx/ui-ota.version
if [ -x /opt/agentos-control-center/bin/agentos-control-center ]; then
  sha256sum /opt/agentos-control-center/bin/agentos-control-center \
    | awk '{print $1}' >/etc/agentx/control-center.sha256 || true
fi
echo "system-ui-install: done version=$_VER sources=$rev"
