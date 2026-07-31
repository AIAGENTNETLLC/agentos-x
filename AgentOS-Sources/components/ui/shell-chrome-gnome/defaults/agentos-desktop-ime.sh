# AgentOS X Desktop · 系统层输入法环境（会话级）
# 归属：shell-chrome-gnome / Desktop 烤盘 IME
# SPEC: delivery/SPEC_AgentOS_X_驱动闭环与桌面输入_2026-07-15.md
# 产品路径：fcitx5（中文拼音）为主；无 fcitx5 时回落 ibus。
# 禁止：各应用私自伪造一套 IME 叙事；应用只消费本环境。
# shellcheck shell=sh

if [ -n "${AGENTOS_IME_SKIP:-}" ]; then
  return 0 2>/dev/null || exit 0
fi

# Prefer *running* daemon first so env never points at a missing backend.
im=""
if pgrep -x fcitx5 >/dev/null 2>&1 || pgrep -x fcitx >/dev/null 2>&1; then
  im=fcitx
elif pgrep -x ibus-daemon >/dev/null 2>&1; then
  im=ibus
elif command -v fcitx5 >/dev/null 2>&1 || command -v fcitx >/dev/null 2>&1; then
  # SPEC product path: fcitx5 is installed → claim it (autostart must start daemon).
  im=fcitx
elif command -v ibus-daemon >/dev/null 2>&1; then
  im=ibus
else
  im=ibus
fi

# Product forces these when unset *or* when previous mismatch left dead fcitx env
# without a daemon. AGENTOS_IME_FORCE=1 rewrites always (ensure-ime uses this).
if [ "${AGENTOS_IME_FORCE:-0}" = "1" ] || [ -z "${GTK_IM_MODULE:-}" ] \
  || { [ "${GTK_IM_MODULE:-}" = "fcitx" ] && ! pgrep -x fcitx5 >/dev/null 2>&1 \
       && ! pgrep -x fcitx >/dev/null 2>&1 && [ "$im" = "ibus" ]; }; then
  export XMODIFIERS="@im=${im}"
  export GTK_IM_MODULE="$im"
  export QT_IM_MODULE="$im"
  export SDL_IM_MODULE="$im"
else
  export XMODIFIERS="${XMODIFIERS:-@im=${im}}"
  export GTK_IM_MODULE="${GTK_IM_MODULE:-$im}"
  export QT_IM_MODULE="${QT_IM_MODULE:-$im}"
  export SDL_IM_MODULE="${SDL_IM_MODULE:-$im}"
fi

export AGENTOS_IME_BACKEND="$im"
# Product switch keys (human):
#   fcitx5: Super+Space 或 Ctrl+Space 切换中/英
#   ibus 回落: Super+Space（GNOME input-sources）
