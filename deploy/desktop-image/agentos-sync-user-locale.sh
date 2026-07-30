#!/bin/sh
# Sync user locale conf with GNOME region / session. Never force zh forever.
set -eu
CONF_DIR="${HOME}/.config/environment.d"
mkdir -p "$CONF_DIR" "${HOME}/.config/agentos-x"
OUT="$CONF_DIR/00-agentos-locale.conf"
if [ -f "${HOME}/.config/agentos-x/locale-locked-zh" ]; then
  exit 0
fi

region=""
if command -v gsettings >/dev/null 2>&1; then
  region=$(gsettings get org.gnome.system.locale region 2>/dev/null | tr -d "'" || true)
fi
sess_lang="${LANG:-}"
lang=""
language=""

pick_from() {
  # $1 = tag like en_US.UTF-8 or en_US or en
  t="$1"
  case "$t" in
    en_US*|en_GB*|en_AU*|en_CA*|en.*)
      lang=en_US.UTF-8; language=en ;;
    zh_CN*|zh_SG*|zh_Hans*|zh.*)
      lang=zh_CN.UTF-8; language=zh_CN:zh:en ;;
    zh_TW*|zh_HK*|zh_Hant*)
      lang=zh_TW.UTF-8; language=zh_TW:zh:en ;;
    ja*|jp*)
      lang=ja_JP.UTF-8; language=ja:en ;;
    *)
      base=$(printf '%s' "$t" | sed 's/\.UTF-8//;s/\.utf8//')
      if [ -n "$base" ] && [ "$base" != "C" ] && [ "$base" != "POSIX" ]; then
        lang="${base}.UTF-8"
        language=$(printf '%s' "$base" | cut -d_ -f1)
      fi
      ;;
  esac
}

if [ -n "$region" ] && [ "$region" != "''" ]; then
  pick_from "$region"
fi
if [ -z "$lang" ] && [ -n "$sess_lang" ]; then
  pick_from "$sess_lang"
fi
# Detect English intent from LANGUAGE=en already in session
if [ -z "$lang" ]; then
  case "${LANGUAGE:-}" in
    en|en:*|en_*) lang=en_US.UTF-8; language=en ;;
  esac
fi
[ -n "$lang" ] || exit 0

cur=""
cur_lang=""
[ -f "$OUT" ] && cur=$(grep '^LANG=' "$OUT" | head -1 | cut -d= -f2- || true)
[ -f "$OUT" ] && cur_lang=$(grep '^LANGUAGE=' "$OUT" | head -1 | cut -d= -f2- || true)
need=0
[ "$cur" != "$lang" ] && need=1
[ "$cur_lang" != "$language" ] && need=1
# Hybrid GDM chain: LANGUAGE=zh_CN:en_US:en must be rewritten to pure product chain
case "${LANGUAGE:-$cur_lang}" in
  *en_US*)
    case "$lang" in zh_*) need=1 ;; esac
    ;;
esac
# Also rewrite if LC_MESSAGES still zh while LANG en (broken hybrid)
if [ -f "$OUT" ] && grep -q 'LC_MESSAGES=zh_CN' "$OUT" 2>/dev/null; then
  case "$lang" in en_*) need=1 ;; esac
fi
[ "$need" = "1" ] || exit 0

cat >"$OUT" <<EOT
LANG=$lang
LANGUAGE=$language
LC_MESSAGES=$lang
LC_CTYPE=$lang
LC_TIME=$lang
LC_NUMERIC=$lang
LC_MONETARY=$lang
EOT
# Clear legacy pam_environment force that overrides environment.d inconsistently
# (including LANGUAGE=zh_CN:en_US:en mid-chain)
if [ -f "${HOME}/.pam_environment" ]; then
  if grep -qE 'zh_CN|en_US|LANGUAGE|LANG|LC_' "${HOME}/.pam_environment" 2>/dev/null; then
    cat >"${HOME}/.pam_environment" <<EOT
LANG DEFAULT=$lang
LANGUAGE DEFAULT=$language
LC_MESSAGES DEFAULT=$lang
LC_TIME DEFAULT=$lang
LC_CTYPE DEFAULT=$lang
EOT
    echo "agentos-sync-user-locale: aligned .pam_environment"
  fi
fi
echo "agentos-sync-user-locale: wrote $OUT ($lang / LANGUAGE=$language)"
