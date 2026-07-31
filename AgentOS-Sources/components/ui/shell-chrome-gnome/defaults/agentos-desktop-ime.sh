# AgentOS X Desktop · 系统层输入法环境（会话级）
# 归属：shell-chrome-gnome
# 产品（kent 2026-08-01）：出厂只认 fcitx5；ibus 仅紧急回落（无 fcitx 或 AGENTOS_IME=ibus）。
# shellcheck shell=sh

if [ -n "${AGENTOS_IME_SKIP:-}" ]; then
  return 0 2>/dev/null || exit 0
fi

im=fcitx
# Explicit override first
if [ "${AGENTOS_IME:-}" = "ibus" ]; then
  im=ibus
elif [ "${AGENTOS_IME:-}" = "fcitx" ] || [ "${AGENTOS_IME:-}" = "fcitx5" ]; then
  im=fcitx
# Prefer *running* factory daemon (fcitx) before emergency ibus
elif pgrep -x fcitx5 >/dev/null 2>&1 || pgrep -x fcitx >/dev/null 2>&1; then
  im=fcitx
elif pgrep -x ibus-daemon >/dev/null 2>&1; then
  im=ibus
elif command -v fcitx5 >/dev/null 2>&1 || command -v fcitx >/dev/null 2>&1; then
  im=fcitx
elif command -v ibus-daemon >/dev/null 2>&1; then
  im=ibus
fi

# Force when AGENTOS_IME_FORCE=1 or mismatch would leave dead IM env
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
# Factory Chinese switch: Super+Space | Ctrl+Space (fcitx)
