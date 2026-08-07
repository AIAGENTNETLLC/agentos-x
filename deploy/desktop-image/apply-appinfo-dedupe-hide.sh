#!/bin/bash
# =============================================================================
# apply-appinfo-dedupe-hide.sh — 活动/应用网格 AppInfo 去重隐藏（N3）
# =============================================================================
# 根因：活动概览读全量可见 .desktop；ICON_MAP.dedupe_hide 未落地 → 语言/Fcitx/
# stock 设置/多路径入口刷屏。favorites 干净 ≠ 活动干净。
#
# 用法（root · chroot 或装盘后）：
#   bash apply-appinfo-dedupe-hide.sh
#   ROOTFS=/path/to/rootfs bash apply-appinfo-dedupe-hide.sh
#
# 策略：在 $ROOTFS/usr/local/share/applications 写 dpkg-safe 覆盖（NoDisplay）
# =============================================================================
set -euo pipefail

ROOTFS="${ROOTFS:-}"
if [ -n "$ROOTFS" ]; then
  APP_LOCAL="$ROOTFS/usr/local/share/applications"
  APP_SHARE="$ROOTFS/usr/share/applications"
else
  if [ "$(id -u)" -ne 0 ]; then
    echo "ERR: need root when ROOTFS unset" >&2
    exit 1
  fi
  APP_LOCAL=/usr/local/share/applications
  APP_SHARE=/usr/share/applications
fi

mkdir -p "$APP_LOCAL"

# From ICON_MAP.dedupe_hide_desktop_ids + N3 取证（语言/Fcitx 多入口）
HIDE_IDS=(
  org.gnome.Settings.desktop
  gnome-control-center.desktop
  gnome-language-selector.desktop
  software-properties-gtk.desktop
  software-properties-drivers.desktop
  software-properties-livepatch.desktop
  update-manager.desktop
  org.gnome.Software.desktop
  snap-store_ubuntu-software.desktop
  gnome-session-properties.desktop
  nm-connection-editor.desktop
  org.freedesktop.IBus.Setup.desktop
  fcitx5-configtool.desktop
  org.fcitx.Fcitx5.desktop
  org.fcitx.fcitx5-migrator.desktop
  org.fcitx.fcitx5-config-qt.desktop
  org.fcitx.fcitx5-qt5-gui-wrapper.desktop
  org.fcitx.fcitx5-qt6-gui-wrapper.desktop
  fcitx5-wayland-launcher.desktop
  im-config.desktop
  agentnet-im.desktop
  forgejo-agentos.desktop
  net.agentnet.Talk.desktop
  org.gnome.Nautilus.desktop
  org.gnome.Terminal.desktop
)

hide_one() {
  local base="$1"
  local out="$APP_LOCAL/$base"
  cat >"$out" <<EOF
[Desktop Entry]
Type=Application
Name=Hidden by AgentOS AppInfo dedupe
NoDisplay=true
Hidden=true
Exec=true
EOF
  echo "  hide $base"
}

for id in "${HIDE_IDS[@]}"; do
  hide_one "$id"
done

# Product Settings: ensure stock path also hidden if present under share (override above wins for Gio)
# Force agentos-system-update Icon product name (not settings)
for upd in \
  "$APP_SHARE/agentos-system-update.desktop" \
  "$APP_LOCAL/agentos-system-update.desktop"
do
  if [ -f "$upd" ]; then
    if grep -q '^Icon=' "$upd" 2>/dev/null; then
      # Linux bake = GNU sed; mac dry-run needs -i ''
      if sed --version >/dev/null 2>&1; then
        sed -i 's|^Icon=.*|Icon=agentos-system-update|' "$upd" || true
      else
        sed -i '' 's|^Icon=.*|Icon=agentos-system-update|' "$upd" || true
      fi
    else
      echo 'Icon=agentos-system-update' >>"$upd"
    fi
    echo "  icon-fix $upd"
  fi
done

# Remove duplicate product desktop from local if identical path pollution
# Keep product agentos-settings only under share; local copy if wrong Icon → fix or remove
if [ -f "$APP_LOCAL/agentos-settings.desktop" ] && [ -f "$APP_SHARE/agentos-settings.desktop" ]; then
  # Prefer share product; drop local twin to avoid dual XDG resolution edge cases
  rm -f "$APP_LOCAL/agentos-settings.desktop"
  echo "  rm dual $APP_LOCAL/agentos-settings.desktop"
fi
if [ -f "$APP_LOCAL/agentos-system-update.desktop" ] && [ -f "$APP_SHARE/agentos-system-update.desktop" ]; then
  rm -f "$APP_LOCAL/agentos-system-update.desktop"
  echo "  rm dual $APP_LOCAL/agentos-system-update.desktop"
fi

if command -v update-desktop-database >/dev/null 2>&1; then
  if [ -n "$ROOTFS" ]; then
    # host-side when not chroot: skip or chroot
    true
  else
    update-desktop-database "$APP_LOCAL" "$APP_SHARE" 2>/dev/null || true
  fi
fi

echo "OK apply-appinfo-dedupe-hide (N3)"
