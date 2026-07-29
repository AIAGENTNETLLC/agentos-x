#!/usr/bin/env bash
# AgentOS OTA · tip 纵向合入（OS 产品化 + 入口对齐 · 目标 B）
# 在 control-center 落盘 + install-all-ui 之后执行；禁止再被旧 CC payload 盖掉而不重做。
# kent 2026-07-21：OTA = tip 完整合入（底层→UI），不是选层标签。
set -euo pipefail

if [ "$(id -u)" -ne 0 ]; then
  if command -v sudo >/dev/null 2>&1 && sudo -n true 2>/dev/null; then
    exec sudo -n bash "$0" "$@"
  fi
  echo "tip-vertical-install: need root" >&2
  exit 1
fi

HERE="$(cd "$(dirname "$0")" && pwd)"
PKG_ROOT=""
for cand in \
  "$HERE/.." \
  "$(pwd)" \
  "$(pwd)/.." \
  "$HERE"
do
  if [ -d "$cand/system-ui" ] || [ -d "$cand/tip-vertical" ] || [ -f "$cand/META.json" ]; then
    PKG_ROOT="$cand"
    break
  fi
done
PKG_ROOT="${PKG_ROOT:-$(pwd)}"
TV="${PKG_ROOT}/tip-vertical"
UI_ROOT=""
for cand in \
  "$PKG_ROOT/system-ui/AgentOS-Sources" \
  "$HERE/AgentOS-Sources" \
  "$(pwd)/system-ui/AgentOS-Sources"
do
  if [ -f "$cand/scripts/install-all-ui.sh" ]; then
    UI_ROOT="$cand"
    break
  fi
done

echo "tip-vertical-install: PKG_ROOT=$PKG_ROOT TV=${TV:-none} UI_ROOT=${UI_ROOT:-none}"

# ── 0) legacy panel bridge（L1 CC 仍 spawn agentos-ota-*；禁删 helper 否则「暂时无法更新」）──
BRIDGE_INSTALL=""
for cand in \
  "$TV/legacy-panel-bridge/install-legacy-panel-bridge.sh" \
  "$PKG_ROOT/legacy-panel-bridge/install-legacy-panel-bridge.sh" \
  "$HERE/legacy-panel-bridge/install-legacy-panel-bridge.sh"
do
  if [ -f "$cand" ]; then BRIDGE_INSTALL="$cand"; break; fi
done
if [ -n "$BRIDGE_INSTALL" ]; then
  bash "$BRIDGE_INSTALL" || echo "WARN: legacy panel bridge install failed" >&2
else
  echo "WARN: legacy-panel-bridge install script not in package" >&2
fi

# ── 1) productize + sync-locale（与 ISO bake 同路径）────────────────
if [ -f "$TV/bin/agentos-desktop-productize" ]; then
  install -D -m 755 "$TV/bin/agentos-desktop-productize" /usr/local/bin/agentos-desktop-productize
  echo "tip-vertical: productize → /usr/local/bin/agentos-desktop-productize"
elif [ -f "$TV/agentos-desktop-productize.sh" ]; then
  install -D -m 755 "$TV/agentos-desktop-productize.sh" /usr/local/bin/agentos-desktop-productize
  echo "tip-vertical: productize script → /usr/local/bin"
fi
if [ -f "$TV/bin/agentos-sync-user-locale" ]; then
  install -D -m 755 "$TV/bin/agentos-sync-user-locale" /usr/local/bin/agentos-sync-user-locale
  echo "tip-vertical: sync-locale → /usr/local/bin/agentos-sync-user-locale"
elif [ -f "$TV/agentos-sync-user-locale.sh" ]; then
  install -D -m 755 "$TV/agentos-sync-user-locale.sh" /usr/local/bin/agentos-sync-user-locale
fi
if [ -f "$TV/xdg/autostart/agentos-desktop-productize.desktop" ]; then
  install -D -m 644 "$TV/xdg/autostart/agentos-desktop-productize.desktop" \
    /etc/xdg/autostart/agentos-desktop-productize.desktop
elif [ -x /usr/local/bin/agentos-desktop-productize ]; then
  cat >/etc/xdg/autostart/agentos-desktop-productize.desktop <<'EOF'
[Desktop Entry]
Type=Application
Name=AgentOS Desktop Productize
Exec=/usr/local/bin/agentos-desktop-productize
X-GNOME-Autostart-enabled=true
NoDisplay=true
EOF
fi
if [ -x /usr/local/bin/agentos-sync-user-locale ]; then
  cat >/etc/xdg/autostart/agentos-sync-user-locale.desktop <<'EOF'
[Desktop Entry]
Type=Application
Name=AgentOS Sync User Locale
Exec=/usr/local/bin/agentos-sync-user-locale
X-GNOME-Autostart-enabled=true
NoDisplay=true
EOF
fi

# ── 2) IM 预装二进制（与 ISO 同）──────────────────────────────────
if [ -f "$TV/usr/bin/agentnet-im-app" ] || [ -x "$TV/bin/agentnet-im-app" ]; then
  IM_SRC=""
  for c in "$TV/usr/bin/agentnet-im-app" "$TV/bin/agentnet-im-app"; do
    [ -f "$c" ] && IM_SRC="$c" && break
  done
  if [ -n "$IM_SRC" ]; then
    install -D -m 755 "$IM_SRC" /usr/bin/agentnet-im-app
    echo "tip-vertical: agentnet-im-app → /usr/bin"
  fi
fi
if [ -f "$TV/usr/bin/agentnet-im" ]; then
  install -D -m 755 "$TV/usr/bin/agentnet-im" /usr/bin/agentnet-im
elif [ -x /usr/bin/agentnet-im-app ]; then
  cat >/usr/bin/agentnet-im <<'W'
#!/bin/sh
exec /usr/bin/agentnet-im-app "$@"
W
  chmod 755 /usr/bin/agentnet-im
fi

# ── 3) 系统更新入口（v2.2 system-update-entry · 非 settings-panel-system-ota）──
SU_DESK=""
for c in \
  "$TV/share/applications/agentos-system-update.desktop" \
  "$(dirname "$0")/system-update-entry/agentos-system-update.desktop" \
  "/opt/agentos-control-center/share/applications/agentos-system-update.desktop" \
  "/usr/share/applications/agentos-system-update.desktop"
do
  [ -f "$c" ] && SU_DESK="$c" && break
done
SU_BIN=""
for c in \
  "$TV/bin/agentos-system-update" \
  "$(dirname "$0")/system-update-entry/agentos-system-update" \
  "/usr/local/bin/agentos-system-update" \
  "/opt/agentos-control-center/bin/agentos-system-update"
do
  if [ -f "$c" ]; then SU_BIN="$c"; break; fi
done
SU_PANEL=""
for c in \
  "$TV/share/applications/gnome-agentos-panel.desktop" \
  "$(dirname "$0")/system-update-entry/gnome-agentos-panel.desktop"
do
  [ -f "$c" ] && SU_PANEL="$c" && break
done
if [ -z "$SU_BIN" ] || [ -z "$SU_DESK" ]; then
  echo "tip-vertical: ERR system-update-entry missing (bin+desktop required)" >&2
  exit 1
fi
install -D -m 755 "$SU_BIN" /usr/local/bin/agentos-system-update
mkdir -p /opt/agentos-control-center/bin
install -D -m 755 "$SU_BIN" /opt/agentos-control-center/bin/agentos-system-update 2>/dev/null || true
mkdir -p /usr/share/applications /usr/local/share/applications \
  /opt/agentos-control-center/share/applications
install -m 644 "$SU_DESK" /usr/share/applications/agentos-system-update.desktop
install -m 644 "$SU_DESK" /usr/local/share/applications/agentos-system-update.desktop
install -m 644 "$SU_DESK" /opt/agentos-control-center/share/applications/agentos-system-update.desktop
for d in \
  /usr/share/applications/agentos-system-update.desktop \
  /usr/local/share/applications/agentos-system-update.desktop \
  /opt/agentos-control-center/share/applications/agentos-system-update.desktop
do
  [ -f "$d" ] || continue
  sed -i 's|^Exec=.*|Exec=/usr/local/bin/agentos-system-update|' "$d" 2>/dev/null || true
done
if [ -n "$SU_PANEL" ]; then
  install -m 644 "$SU_PANEL" /usr/share/applications/gnome-agentos-panel.desktop
  install -m 644 "$SU_PANEL" /opt/agentos-control-center/share/applications/gnome-agentos-panel.desktop 2>/dev/null || true
  sed -i 's|^Exec=.*|Exec=agentos-system-update|' \
    /usr/share/applications/gnome-agentos-panel.desktop 2>/dev/null || true
fi
echo "tip-vertical: system-update-entry aligned /opt + /usr/share"

# ── 4) settings-shell 再叠层（必须在 CC rsync 之后）────────────────
if [ -n "$UI_ROOT" ] && [ -f "$UI_ROOT/components/ui/settings-shell/install.sh" ]; then
  echo "tip-vertical: re-run settings-shell on live /opt (post-CC)"
  export AGENTOS_CONTROL_CENTER_PREFIX=/opt/agentos-control-center
  sh "$UI_ROOT/components/ui/settings-shell/install.sh" || {
    echo "tip-vertical: ERR settings-shell re-install failed" >&2
    exit 1
  }
fi

# ── 5) app-entry / talk 入口 ─────────────────────────────────────
if [ -n "$UI_ROOT" ] && [ -f "$UI_ROOT/components/ui/app-entry-kit/install.sh" ]; then
  sh "$UI_ROOT/components/ui/app-entry-kit/install.sh" || true
fi

# ── 6) 硬门禁探针 ───────────────────────────────────────────────
fail=0
need() {
  if [ -e "$1" ] || [ -x "$1" ]; then
    echo "  [OK] $1"
  else
    echo "  [FAIL] missing $1" >&2
    fail=1
  fi
}
need /usr/local/bin/agentos-desktop-productize
need /usr/local/bin/agentos-sync-user-locale
need /usr/bin/agentnet-im-app
need /usr/share/applications/agentos-system-update.desktop
need /opt/agentos-control-center/share/applications/agentos-system-update.desktop
need /opt/agentos-control-center/bin/agentos-control-center
# power panel desktop under /opt
if [ -f /opt/agentos-control-center/share/applications/gnome-power-panel.desktop ]; then
  echo "  [OK] gnome-power-panel.desktop under /opt"
else
  echo "  [FAIL] gnome-power-panel.desktop missing under /opt" >&2
  fail=1
fi
# /opt vs /usr/share system-update Exec align
if [ -f /opt/agentos-control-center/share/applications/agentos-system-update.desktop ] \
  && [ -f /usr/share/applications/agentos-system-update.desktop ]; then
  e1=$(grep '^Exec=' /opt/agentos-control-center/share/applications/agentos-system-update.desktop | head -1)
  e2=$(grep '^Exec=' /usr/share/applications/agentos-system-update.desktop | head -1)
  if [ "$e1" = "$e2" ]; then
    echo "  [OK] system-update Exec aligned ($e1)"
  else
    echo "  [FAIL] system-update Exec diverge: opt=[$e1] share=[$e2]" >&2
    fail=1
  fi
fi

if [ "$fail" -ne 0 ]; then
  echo "tip-vertical-install: ERR gate failed — refuse Completed" >&2
  exit 1
fi
mkdir -p /etc/agentx
echo "tip-vertical-ok $(date -u +%Y-%m-%dT%H:%M:%SZ)" >/etc/agentx/tip-vertical.stamp
echo "tip-vertical-install: done PASS"
exit 0
