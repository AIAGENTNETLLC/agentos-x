# AgentOS X Desktop · 系统层输入法环境（会话级）
# 归属：shell-chrome-gnome / Desktop 烤盘 IME（fcitx5 主，ibus 回落）
# SPEC: delivery/SPEC_AgentOS_X_驱动闭环与桌面输入_2026-07-15.md
# 禁止：各应用私自伪造一套 IME 叙事；应用只消费本环境。
# shellcheck shell=sh

if [ -n "${AGENTOS_IME_SKIP:-}" ]; then
  return 0 2>/dev/null || exit 0
fi

im=ibus
if command -v fcitx5 >/dev/null 2>&1; then
  im=fcitx
elif command -v fcitx >/dev/null 2>&1; then
  im=fcitx
elif command -v ibus-daemon >/dev/null 2>&1; then
  im=ibus
fi

export XMODIFIERS="${XMODIFIERS:-@im=${im}}"
export GTK_IM_MODULE="${GTK_IM_MODULE:-$im}"
export QT_IM_MODULE="${QT_IM_MODULE:-$im}"
export SDL_IM_MODULE="${SDL_IM_MODULE:-$im}"
