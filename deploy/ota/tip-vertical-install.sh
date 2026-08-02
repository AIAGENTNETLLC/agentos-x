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

# ── 3b) native AgentOS Settings product entry (fail-closed · 2026-07-30) ──
_SETTINGS_ELF=""
_SETTINGS_INSTALL=""
# Prefer real ELF paths (never shell wrapper named agentos-settings).
for c in \
  "$TV/bin/agentos-settings-bin" \
  "$TV/settings/agentos-settings-bin" \
  "$PKG_ROOT/settings-launcher/agentos-settings-bin" \
  "$PKG_ROOT/bin/agentos-settings-bin" \
  "$PKG_ROOT/bin/agentos-settings"
do
  [ -x "$c" ] || continue
  # skip shell scripts
  if head -1 "$c" 2>/dev/null | grep -qE 'bash|sh'; then
    continue
  fi
  _SETTINGS_ELF="$c"
  break
done
# Prefer package settings-launcher tree (shell wrapper + install script).
# tip-vertical/settings/agentos-settings may be ELF in older packs — never treat ELF as launcher.
for c in \
  "$PKG_ROOT/settings-launcher/install-settings-launcher.sh" \
  "$TV/settings/install-settings-launcher.sh"
do
  if [ -x "$c" ]; then _SETTINGS_INSTALL="$c"; break; fi
done
if [ -z "$_SETTINGS_ELF" ] || [ ! -x "$_SETTINGS_ELF" ]; then
  echo "tip-vertical: ERR native agentos-settings ELF missing in package" >&2
  exit 1
fi
export AGENTOS_SETTINGS_BIN="$_SETTINGS_ELF"
_install_settings_shell() {
  # Fail-closed honest launcher (never product-path to GNOME CC).
  if [ -f "$PKG_ROOT/settings-launcher/agentos-settings" ] \
    && head -1 "$PKG_ROOT/settings-launcher/agentos-settings" 2>/dev/null | grep -qE 'bash|sh'; then
    install -D -m 755 "$PKG_ROOT/settings-launcher/agentos-settings" /usr/local/bin/agentos-settings
  elif [ -f "$TV/settings/agentos-settings-launcher" ]; then
    install -D -m 755 "$TV/settings/agentos-settings-launcher" /usr/local/bin/agentos-settings
  else
    cat >/usr/local/bin/agentos-settings <<'W'
#!/bin/bash
set -u
for cand in "${AGENTOS_SETTINGS_BIN:-}" /usr/local/lib/agentos-x/agentos-settings /usr/local/bin/agentos-settings-bin; do
  [ -n "$cand" ] && [ -x "$cand" ] || continue
  # skip if candidate is this wrapper
  case "$cand" in /usr/local/bin/agentos-settings) continue ;; esac
  exec "$cand" "$@"
done
echo "agentos-settings: native binary missing (not falling back to GNOME Control Center)" >&2
exit 1
W
    chmod 755 /usr/local/bin/agentos-settings
  fi
  install -D -m 755 "$_SETTINGS_ELF" /usr/local/lib/agentos-x/agentos-settings
  install -D -m 755 "$_SETTINGS_ELF" /usr/local/bin/agentos-settings-bin
}
if [ -n "$_SETTINGS_INSTALL" ] && [ -d "$PKG_ROOT/settings-launcher" ]; then
  # install-settings-launcher.sh requires HERE/agentos-settings to be the shell wrapper
  bash "$PKG_ROOT/settings-launcher/install-settings-launcher.sh" / \
    || { echo "tip-vertical: WARN settings-launcher install failed; using fail-closed shell" >&2; _install_settings_shell; }
else
  _install_settings_shell
fi
if [ ! -x /usr/local/lib/agentos-x/agentos-settings ]; then
  echo "tip-vertical: ERR failed to install native agentos-settings ELF" >&2
  exit 1
fi
if [ ! -x /usr/local/bin/agentos-settings ]; then
  echo "tip-vertical: ERR failed to install agentos-settings launcher" >&2
  exit 1
fi
if grep -qE 'gnome-control-center-stock|_run_stock|opt/agentos-control-center/bin/agentos-control-center' \
  /usr/local/bin/agentos-settings 2>/dev/null; then
  echo "tip-vertical: ERR agentos-settings still points at CC/stock product path" >&2
  exit 1
fi
# desktop entry
mkdir -p /usr/share/applications /usr/local/share/applications
cat >/usr/share/applications/agentos-settings.desktop <<'DESK'
[Desktop Entry]
Name=设置
Name[zh_CN]=设置
Comment=AgentOS Settings (native)
Exec=agentos-settings
Icon=agentos-settings
Terminal=false
Type=Application
Categories=GNOME;GTK;Settings;X-GNOME-Settings-Panel;
StartupNotify=true
DESK
cp -f /usr/share/applications/agentos-settings.desktop \
  /usr/local/share/applications/agentos-settings.desktop 2>/dev/null || true
# 系统更新 → native settings
for d in \
  /usr/share/applications/agentos-system-update.desktop \
  /usr/local/share/applications/agentos-system-update.desktop \
  /opt/agentos-control-center/share/applications/agentos-system-update.desktop
do
  [ -f "$d" ] || continue
  sed -i 's|^Exec=.*|Exec=agentos-settings|' "$d" 2>/dev/null || true
done
echo "tip-vertical: native agentos-settings installed (product Settings path)"

# ── 4) settings-shell 再叠层（必须在 CC rsync 之后）────────────────
if [ -n "$UI_ROOT" ] && [ -f "$UI_ROOT/components/ui/settings-shell/install.sh" ]; then
  echo "tip-vertical: re-run settings-shell on live /opt (post-CC)"
  export AGENTOS_CONTROL_CENTER_PREFIX=/opt/agentos-control-center
  export AGENTOS_SETTINGS_BIN="${AGENTOS_SETTINGS_BIN:-/usr/local/lib/agentos-x/agentos-settings}"
  sh "$UI_ROOT/components/ui/settings-shell/install.sh" || {
    echo "tip-vertical: ERR settings-shell re-install failed" >&2
    exit 1
  }
  # settings-shell must not reintroduce CC product path — re-pin native
  if [ -x "${AGENTOS_SETTINGS_BIN}" ]; then
    install -D -m 755 "$AGENTOS_SETTINGS_BIN" /usr/local/lib/agentos-x/agentos-settings
  fi
  if [ -d "$PKG_ROOT/settings-launcher" ] && [ -x "$PKG_ROOT/settings-launcher/install-settings-launcher.sh" ]; then
    AGENTOS_SETTINGS_BIN="${AGENTOS_SETTINGS_BIN}" \
      bash "$PKG_ROOT/settings-launcher/install-settings-launcher.sh" / || true
  fi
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
need /usr/local/bin/agentos-settings
need /usr/local/lib/agentos-x/agentos-settings
# product launcher must be native-only
if [ -x /usr/local/bin/agentos-settings ]; then
  if grep -qE 'gnome-control-center-stock|_run_stock|opt/agentos-control-center/bin/agentos-control-center' \
    /usr/local/bin/agentos-settings 2>/dev/null; then
    echo "  [FAIL] agentos-settings still CC/stock product path" >&2
    fail=1
  else
    echo "  [OK] agentos-settings native-only product path"
  fi
fi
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
