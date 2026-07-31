#!/bin/sh
# AgentOS X session launcher — forces pure locale chain for gnome-shell.
#
# GDM/AccountsService injects LANGUAGE=zh_CN:en_US:en for zh accounts (Ubuntu
# fallback list). That mid-chain en_US makes the top bar show hybrid
# "7月31日 Friday" and confuses Settings i18n. Settings writes the product
# truth to ~/.config/environment.d/00-agentos-locale.conf + localectl; this
# wrapper applies that truth *before* gnome-session starts the shell.
set -eu

load_kv_file() {
  # $1 = path of KEY=value lines (no export required in file)
  f="$1"
  [ -f "$f" ] || return 0
  # shellcheck disable=SC2163
  while IFS= read -r line || [ -n "$line" ]; do
    case "$line" in
      ''|\#*) continue ;;
      *=*)
        key=${line%%=*}
        val=${line#*=}
        # only locale-ish keys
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

# 2) user product projection (Settings language switch writes this)
if [ -n "${HOME:-}" ]; then
  load_kv_file "$HOME/.config/environment.d/00-agentos-locale.conf"
fi

# 3) Normalize LANGUAGE chain (product pure)
#    zh: never leave en_US in the middle (GDM default)
#    en: keep simple en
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
    ;;
  en_US*|en_GB*|en_AU*|en_CA*|en.*)
    # Prefer full en_US.UTF-8 when already set; otherwise default US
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
    # If LANG empty, fall back to conf defaults already loaded
    :
    ;;
esac

# Also sanitize if GDM already set a hybrid LANGUAGE despite LANG=zh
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

export GNOME_SHELL_SESSION_MODE="${GNOME_SHELL_SESSION_MODE:-agentos}"

# ── GL: never inherit greeter soft-GL into user session ──
# gdm environment.d sets LIBGL_ALWAYS_SOFTWARE for greeter only; if any path
# leaks into agentx session, egui shells peg a core on llvmpipe.
unset LIBGL_ALWAYS_SOFTWARE 2>/dev/null || true
unset GALLIUM_DRIVER 2>/dev/null || true
unset MESA_LOADER_DRIVER_OVERRIDE 2>/dev/null || true
unset LIBGL_ALWAYS_INDIRECT 2>/dev/null || true

# ── IME factory = fcitx5；ibus 仅紧急回落 ──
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

# IME ensure AFTER session bus is up — never block login (was hanging gdm).
if [ -x /usr/local/bin/agentos-ensure-ime ]; then
  (
    sleep 3
    /usr/local/bin/agentos-ensure-ime >/tmp/agentos-ensure-ime.log 2>&1 || true
  ) &
fi

exec /usr/bin/gnome-session --session=agentos-x "$@"
