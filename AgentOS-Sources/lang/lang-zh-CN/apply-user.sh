#!/bin/sh
# User-session Chinese input defaults (ibus pinyin). Safe if schemas missing.
set -eu
if ! command -v gsettings >/dev/null 2>&1; then
  echo "NOTE: gsettings missing — skip ibus apply"
  exit 0
fi
# IBus as input source
gsettings set org.gnome.desktop.input-sources sources "[('xkb', 'us'), ('ibus', 'libpinyin')]" 2>/dev/null \
  && echo "OK input-sources libpinyin" \
  || echo "SKIP input-sources"
gsettings set org.gnome.desktop.interface gtk-im-module 'ibus' 2>/dev/null || true
# Fonts already from theme-yaru-agentos; reinforce CJK document font if empty
gsettings set org.gnome.desktop.interface document-font-name 'Noto Sans CJK SC 11' 2>/dev/null || true
echo "lang-zh-CN apply-user done"
