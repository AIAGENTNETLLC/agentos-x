#!/bin/sh
# User-session Chinese input — product path fcitx5 (SPEC 桌面输入).
# Prefer agentos-ensure-ime; ibus/libpinyin only as fallback if fcitx missing.
set -eu
if [ -x /usr/local/bin/agentos-ensure-ime ]; then
  /usr/local/bin/agentos-ensure-ime
  echo "lang-zh-CN apply-user done (ensure-ime)"
  exit 0
fi
if ! command -v gsettings >/dev/null 2>&1; then
  echo "NOTE: gsettings missing — skip IME apply"
  exit 0
fi
if command -v fcitx5 >/dev/null 2>&1 || command -v fcitx >/dev/null 2>&1; then
  gsettings set org.gnome.desktop.input-sources sources "[('xkb', 'us')]" 2>/dev/null \
    && echo "OK input-sources xkb (Chinese via fcitx5 Super/Ctrl+Space)" \
    || echo "SKIP input-sources"
  gsettings set org.gnome.desktop.interface gtk-im-module 'fcitx' 2>/dev/null || true
  gsettings set org.gnome.desktop.wm.keybindings switch-input-source "['XF86Keyboard']" 2>/dev/null || true
elif command -v ibus-daemon >/dev/null 2>&1; then
  gsettings set org.gnome.desktop.input-sources sources "[('xkb', 'us'), ('ibus', 'libpinyin')]" 2>/dev/null \
    && echo "OK input-sources libpinyin (ibus fallback)" \
    || echo "SKIP input-sources"
  gsettings set org.gnome.desktop.interface gtk-im-module 'ibus' 2>/dev/null || true
fi
gsettings set org.gnome.desktop.interface document-font-name 'Noto Sans CJK SC 11' 2>/dev/null || true
echo "lang-zh-CN apply-user done"
