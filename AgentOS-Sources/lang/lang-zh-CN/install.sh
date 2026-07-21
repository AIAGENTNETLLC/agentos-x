#!/usr/bin/env bash
# AgentOS X · 简体中文语言包 0.2.0
#   sudo ./install.sh
#   sudo ./install.sh --set-default
#   AGENTOS_LANG_HEAVY=1 sudo ./install.sh   # locales-all + extra fonts
set -euo pipefail
ROOT="$(cd "$(dirname "$0")" && pwd)"
SET_DEFAULT=0
for arg in "$@"; do
  case "$arg" in
    --set-default) SET_DEFAULT=1 ;;
    -h|--help) echo "Usage: $0 [--set-default]"; exit 0 ;;
  esac
done
if [[ "$(id -u)" -ne 0 ]]; then
  echo "re-run as root (sudo)" >&2
  exec sudo -E "$0" "$@"
fi

echo "lang-zh-CN 0.2.0 (baseline Ubuntu 24.04)"
export DEBIAN_FRONTEND=noninteractive

mapfile -t PKGS < <(grep -vE '^\s*(#|$)' "$ROOT/packages.list" | sed 's/#.*//')
if [[ "${AGENTOS_LANG_HEAVY:-0}" == "1" ]]; then
  PKGS+=(locales-all fonts-noto-cjk-extra fonts-wqy-zenhei ibus-gtk4 language-selector-common)
fi

apt-get update -y
apt-get install -y --no-install-recommends "${PKGS[@]}"

if command -v locale-gen >/dev/null 2>&1; then
  locale-gen zh_CN.UTF-8 || true
fi

# Fix broken LC_CTYPE=UTF-8 style configs when setting default
if [[ "$SET_DEFAULT" -eq 1 ]]; then
  if command -v update-locale >/dev/null 2>&1; then
    update-locale LANG=zh_CN.UTF-8 LANGUAGE=zh_CN:zh:en LC_CTYPE=zh_CN.UTF-8
    echo "OK: default locale → zh_CN.UTF-8"
  fi
  if [[ -f /etc/default/locale ]]; then
    # neutralize invalid LC_CTYPE=UTF-8
    sed -i 's/^LC_CTYPE=UTF-8$/LC_CTYPE=zh_CN.UTF-8/' /etc/default/locale 2>/dev/null || true
  fi
fi

# Soft-link gnome-control-center mo into AgentOS fork LOCALEDIR if present
MO_SRC="/usr/share/locale-langpack/zh_CN/LC_MESSAGES/gnome-control-center-2.0.mo"
MO_DST_DIR="/opt/agentos-control-center/share/locale/zh_CN/LC_MESSAGES"
if [[ -f "$MO_SRC" && -d /opt/agentos-control-center/share ]]; then
  mkdir -p "$MO_DST_DIR"
  install -m 644 "$MO_SRC" "$MO_DST_DIR/gnome-control-center-2.0.mo"
  echo "OK: g-c-c zh_CN .mo → AgentOS LOCALEDIR"
fi

# Install path for settings-shell overlays if UI meta pack already on disk
if [[ -x /usr/share/agentos-x/ui/settings-shell/../settings-shell/install.sh ]]; then
  :
fi
# Prefer packing layout from AgentOS-Sources if mounted
for cand in \
  "$ROOT/../../components/ui/settings-shell/install.sh" \
  /Users/kentlee/github-company/AgentOS-Sources/components/ui/settings-shell/install.sh
do
  if [[ -x "$cand" ]]; then
    echo "NOTE: run settings-shell install for panel Name[zh_CN] overlays: $cand"
    break
  fi
done

DEST=/usr/share/agentos-x/lang/zh-CN
mkdir -p "$DEST"
install -m 644 "$ROOT/AGPK_MANIFEST.json" "$DEST/AGPK_MANIFEST.json"
install -m 644 "$ROOT/packages.list" "$DEST/packages.list"
install -m 644 "$ROOT/locale.conf.example" "$DEST/locale.conf.example" 2>/dev/null || true
[[ -f "$ROOT/apply-user.sh" ]] && install -m 755 "$ROOT/apply-user.sh" "$DEST/apply-user.sh"


# Session locale for GNOME (so gettext + Name[zh_CN] take effect)
for uhome in /home/*; do
  [ -d "$uhome" ] || continue
  user=$(basename "$uhome")
  id "$user" >/dev/null 2>&1 || continue
  confdir="$uhome/.config/environment.d"
  mkdir -p "$confdir"
  cat > "$confdir/00-agentos-locale.conf" <<EOF
LANG=zh_CN.UTF-8
LANGUAGE=zh_CN:zh:en
LC_MESSAGES=zh_CN.UTF-8
LC_CTYPE=zh_CN.UTF-8
EOF
  chown -R "$user:$user" "$uhome/.config/environment.d" 2>/dev/null || true
done
# system default
if [[ -f /etc/default/locale ]]; then
  cat > /etc/default/locale <<EOF
LANG=zh_CN.UTF-8
LANGUAGE=zh_CN:zh:en
LC_CTYPE=zh_CN.UTF-8
LC_MESSAGES=zh_CN.UTF-8
EOF
fi

echo "OK: lang-zh-CN 0.2.0 installed (${#PKGS[@]} apt packages)"
echo "User session: $DEST/apply-user.sh  (ibus pinyin defaults)"
