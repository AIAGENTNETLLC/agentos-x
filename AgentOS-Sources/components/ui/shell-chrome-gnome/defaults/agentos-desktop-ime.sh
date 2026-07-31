# AgentOS X Desktop · 系统层输入法环境（会话级）
# 归属：shell-chrome-gnome
# GNOME 产品路径：ibus + libpinyin（与 gnome-session 默认 IM 同轨，可提交）。
# fcitx5 仅当 AGENTOS_IME=fcitx 或仅有 fcitx 时使用。
# shellcheck shell=sh

if [ -n "${AGENTOS_IME_SKIP:-}" ]; then
  return 0 2>/dev/null || exit 0
fi

im=ibus
# Prefer *running* daemon
if pgrep -x ibus-daemon >/dev/null 2>&1; then
  im=ibus
elif pgrep -x fcitx5 >/dev/null 2>&1 || pgrep -x fcitx >/dev/null 2>&1; then
  im=fcitx
elif [ "${AGENTOS_IME:-}" = "fcitx" ] || [ "${AGENTOS_IME:-}" = "fcitx5" ]; then
  im=fcitx
elif command -v ibus-daemon >/dev/null 2>&1; then
  im=ibus
elif command -v fcitx5 >/dev/null 2>&1 || command -v fcitx >/dev/null 2>&1; then
  im=fcitx
fi

# Force when AGENTOS_IME_FORCE=1 or mismatch would leave dead fcitx env
if [ "${AGENTOS_IME_FORCE:-0}" = "1" ]; then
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
# Switch Chinese: Super+Space (ibus libpinyin) · optional Ctrl+Space if fcitx
