#!/bin/sh
# Survey panel desktop Name + gettext domains (run on AgentOS Desktop host)
set -eu
CC_APP="${AGENTOS_CC_APPLICATIONS:-/opt/agentos-control-center/share/applications}"
CC_LOCALE="${AGENTOS_CC_LOCALE:-/opt/agentos-control-center/share/locale}"
echo "applications=$CC_APP"
n=0; zh=0
for p in "$CC_APP"/gnome-*-panel.desktop; do
  [ -f "$p" ] || continue
  n=$((n+1))
  if grep -q '^Name\[zh_CN\]=' "$p"; then zh=$((zh+1)); fi
  printf '%s | %s | %s\n' "$(basename "$p")" "$(grep -m1 '^Name=' "$p" || true)" "$(grep -m1 '^Name\[zh_CN\]=' "$p" || true)"
done
echo "panels=$n with_Name_zh_CN=$zh"
echo "locale_zh_CN_LC_MESSAGES:"
ls "$CC_LOCALE/zh_CN/LC_MESSAGES" 2>/dev/null || echo "(missing)"
