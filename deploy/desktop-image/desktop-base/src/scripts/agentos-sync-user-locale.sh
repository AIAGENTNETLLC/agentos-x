#!/bin/sh
# Align user locale projection with **system product truth**.
#
# Product write path = Settings set_system_locale → localectl + environment.d
# + Accounts + gsettings region.
#
# NEVER re-apply a stale gsettings region over a newer environment.d that already
# matches /etc/locale.conf (that caused: re-login Settings still Chinese after
# EN switch, or env.d flipped back to EN after ZH re-login).
#
# This autostart only:
#   1) strips conflicting ~/.pam_environment locale lines (DELETE, do not rewrite)
#   2) if environment.d disagrees with /etc/locale.conf, rewrite env.d from system
#   3) fixes hybrid LANGUAGE=zh_CN:en_US:en mid-chains to product pure chains
set -eu

CONF_DIR="${HOME}/.config/environment.d"
mkdir -p "$CONF_DIR" "${HOME}/.config/agentos-x"
OUT="$CONF_DIR/00-agentos-locale.conf"

# ── 1) Kill pam_environment locale force (DEFAULT= overrides environment.d) ──
if [ -f "${HOME}/.pam_environment" ]; then
  tmp=$(mktemp)
  # drop LANG/LANGUAGE/LC_* lines entirely
  grep -vE '^(LANG|LANGUAGE|LC_)' "${HOME}/.pam_environment" >"$tmp" 2>/dev/null || true
  if [ ! -s "$tmp" ]; then
    rm -f "${HOME}/.pam_environment" "$tmp"
  else
    mv "$tmp" "${HOME}/.pam_environment"
  fi
fi

pick_from() {
  t="$1"
  lang=""
  language=""
  case "$t" in
    en_US*|en_GB*|en_AU*|en_CA*|en.*)
      lang=en_US.UTF-8; language=en ;;
    zh_CN*|zh_SG*|zh_Hans*)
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

# ── 2) System locale is product truth (localectl /etc/locale.conf) ──
sys_lang=""
if [ -f /etc/locale.conf ]; then
  sys_lang=$(grep '^LANG=' /etc/locale.conf | head -1 | cut -d= -f2- | tr -d '"' || true)
fi
if [ -z "$sys_lang" ] && [ -f /etc/default/locale ]; then
  sys_lang=$(grep '^LANG=' /etc/default/locale | head -1 | cut -d= -f2- | tr -d '"' || true)
fi
if [ -z "$sys_lang" ] && command -v localectl >/dev/null 2>&1; then
  sys_lang=$(localectl status 2>/dev/null | awk -F= '/System Locale: LANG=/{print $2; exit}' | awk '{print $1}')
  [ -z "$sys_lang" ] && sys_lang=$(localectl status 2>/dev/null | awk -F= '/LANG=/{print $2; exit}' | awk '{print $1}')
fi

lang=""
language=""
if [ -n "$sys_lang" ]; then
  pick_from "$sys_lang"
fi

# Fallback: session LANG only if system empty
if [ -z "$lang" ] && [ -n "${LANG:-}" ]; then
  pick_from "$LANG"
fi
[ -n "$lang" ] || exit 0

cur=""
cur_lang=""
[ -f "$OUT" ] && cur=$(grep '^LANG=' "$OUT" | head -1 | cut -d= -f2- || true)
[ -f "$OUT" ] && cur_lang=$(grep '^LANGUAGE=' "$OUT" | head -1 | cut -d= -f2- || true)

need=0
[ "$cur" != "$lang" ] && need=1
[ "$cur_lang" != "$language" ] && need=1
# Hybrid mid-chain always fixed
case "${cur_lang:-}" in
  *en_US*)
    case "$lang" in zh_*) need=1 ;; esac
    case "$lang" in en_*)
      [ "$cur_lang" != "en" ] && need=1
      ;;
    esac
    ;;
esac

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
echo "agentos-sync-user-locale: wrote $OUT from system ($lang / LANGUAGE=$language)"
