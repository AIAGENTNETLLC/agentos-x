#!/bin/sh
# AgentOS X session launcher — forces pure locale chain for gnome-shell.
#
# Product truth order (later wins):
#   1) system /etc/locale.conf + /etc/default/locale
#   2) user ~/.config/environment.d/00-agentos-locale.conf  (Settings writes this)
#   3) normalize LANGUAGE chain (never leave hybrid zh_CN:en_US:en)
#
# GDM/AccountsService alone is NOT enough: if Accounts=zh while environment.d=en
# (or the reverse), re-login Settings and top bar disagree. This wrapper always
# re-applies environment.d for the desktop user before gnome-session starts.
set -eu

load_kv_file() {
  f="$1"
  [ -f "$f" ] || return 0
  # shellcheck disable=SC2163
  while IFS= read -r line || [ -n "$line" ]; do
    case "$line" in
      ''|\#*) continue ;;
      *=*)
        key=${line%%=*}
        val=${line#*=}
        case "$key" in
          LANG|LANGUAGE|LC_*) export "$key=$val" ;;
        esac
        ;;
    esac
  done <"$f"
}

# 1) system locale
load_kv_file /etc/locale.conf
load_kv_file /etc/default/locale

# 2) user product projection — try HOME then appliance user (GDM may leave HOME empty briefly)
if [ -n "${HOME:-}" ]; then
  load_kv_file "$HOME/.config/environment.d/00-agentos-locale.conf"
fi
# Always also try agentx (AgentOS Desktop appliance default)
load_kv_file /home/agentx/.config/environment.d/00-agentos-locale.conf

# 3) Normalize LANGUAGE chain (product pure)
case "${LANG:-}" in
  zh_CN*|zh_SG*|zh_Hans*)
    export LANG=zh_CN.UTF-8
    export LANGUAGE=zh_CN:zh:en
    export LC_MESSAGES=zh_CN.UTF-8
    export LC_CTYPE=zh_CN.UTF-8
    export LC_TIME=zh_CN.UTF-8
    export LC_NUMERIC=zh_CN.UTF-8
    export LC_MONETARY=zh_CN.UTF-8
    ;;
  zh_TW*|zh_HK*|zh_Hant*)
    export LANG="${LANG%%.*}.UTF-8"
    export LANGUAGE=zh_TW:zh:en
    export LC_MESSAGES="${LANG}"
    export LC_CTYPE="${LANG}"
    export LC_TIME="${LANG}"
    ;;
  en_US*|en_GB*|en_AU*|en_CA*|en.*)
    case "${LANG}" in
      en_*.UTF-8|en_*.utf8) : ;;
      *) export LANG=en_US.UTF-8 ;;
    esac
    export LANGUAGE=en
    export LC_MESSAGES="${LANG}"
    export LC_CTYPE="${LANG}"
    export LC_TIME="${LANG}"
    export LC_NUMERIC="${LANG}"
    export LC_MONETARY="${LANG}"
    ;;
  *)
    :
    ;;
esac

# Kill hybrid LANGUAGE mid-chains that GDM injects (zh_CN:en_US:en → Fri/中文 mix)
case "${LANGUAGE:-}" in
  *en_US*)
    case "${LANG:-}" in
      zh_CN*|zh_SG*|zh_Hans*)
        export LANGUAGE=zh_CN:zh:en
        ;;
      zh_TW*|zh_HK*)
        export LANGUAGE=zh_TW:zh:en
        ;;
      en*)
        export LANGUAGE=en
        ;;
    esac
    ;;
esac

# Debug breadcrumb (session start — not a secret)
{
  echo "agentos-desktop-session LANG=${LANG:-} LANGUAGE=${LANGUAGE:-} LC_TIME=${LC_TIME:-} HOME=${HOME:-}"
} >>/tmp/agentos-session-locale.log 2>/dev/null || true

export GNOME_SHELL_SESSION_MODE="${GNOME_SHELL_SESSION_MODE:-agentos}"

# GL: never inherit greeter soft-GL (llvmpipe) into user egui shells
unset LIBGL_ALWAYS_SOFTWARE 2>/dev/null || true
unset GALLIUM_DRIVER 2>/dev/null || true
unset MESA_LOADER_DRIVER_OVERRIDE 2>/dev/null || true
unset LIBGL_ALWAYS_INDIRECT 2>/dev/null || true

# IME factory = fcitx5；ibus 仅紧急回落（无 fcitx 或 AGENTOS_IME=ibus）
# ensure-ime 稍后单后端收口；此处只 seed 会话 env，避免空模块
if [ -z "${AGENTOS_IME_SKIP:-}" ]; then
  if [ "${AGENTOS_IME:-}" = "ibus" ] && command -v ibus-daemon >/dev/null 2>&1; then
    export GTK_IM_MODULE=ibus QT_IM_MODULE=ibus SDL_IM_MODULE=ibus
    export XMODIFIERS=@im=ibus AGENTOS_IME_BACKEND=ibus
  elif command -v fcitx5 >/dev/null 2>&1 || command -v fcitx >/dev/null 2>&1 \
    || pgrep -x fcitx5 >/dev/null 2>&1; then
    export GTK_IM_MODULE=fcitx QT_IM_MODULE=fcitx SDL_IM_MODULE=fcitx
    export XMODIFIERS=@im=fcitx AGENTOS_IME_BACKEND=fcitx
  elif command -v ibus-daemon >/dev/null 2>&1 || pgrep -x ibus-daemon >/dev/null 2>&1; then
    export GTK_IM_MODULE=ibus QT_IM_MODULE=ibus SDL_IM_MODULE=ibus
    export XMODIFIERS=@im=ibus AGENTOS_IME_BACKEND=ibus
  fi
fi
# IME ensure AFTER session bus is up — never block login
if [ -x /usr/local/bin/agentos-ensure-ime ]; then
  (
    sleep 3
    /usr/local/bin/agentos-ensure-ime >/tmp/agentos-ensure-ime.log 2>&1 || true
  ) &
fi

exec /usr/bin/gnome-session --session=agentos-x "$@"
