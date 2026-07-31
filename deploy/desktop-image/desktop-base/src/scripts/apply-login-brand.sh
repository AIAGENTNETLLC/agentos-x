#!/usr/bin/env bash
# Replace vendor login logos with AgentOS brand (greeter + pixmaps + plymouth text logo).
# Product path: never leave stock Ubuntu logo; never land opaque charcoal-field mark.
set -euo pipefail
SELF="$(cd "$(dirname "$0")" && pwd)"
SRC="$(cd "$SELF/.." && pwd)"
ROOTFS="${ROOTFS:-}"
R() { if [ -n "$ROOTFS" ]; then echo "${ROOTFS}$1"; else echo "$1"; fi; }

# Transparent only — solid field mark-flat from monorepo derived/ = product FAIL.
is_opaque_flat_path() {
  case "$1" in
    */brand/derived/mark-flat-*.png) return 0 ;;
    */derived/mark-flat-*.png) return 0 ;;
    *) return 1 ;;
  esac
}

MARK512=""
MARK_GREETER=""
for cand in \
  "$SRC/brand/mark-clear-512.png" \
  "$SRC/brand/mark-flat-512.png" \
  "/Users/kentlee/project/brand/derived/transparent/mark-clear-512.png" \
  "/srv/agentnet-data/src/project/brand/derived/transparent/mark-clear-512.png"
do
  [ -f "$cand" ] || continue
  if is_opaque_flat_path "$cand"; then
    echo "apply-login-brand: skip opaque $cand" >&2
    continue
  fi
  MARK512="$cand"
  break
done
# Greeter on #141416 / #0C0B0A: **brand mint** full-color knot only.
# Prefer brand pack mint (proper AA). Do NOT prefer a stale hard-threshold
# mark-greeter-256 that looks like missing color blocks / dirty fringe.
for cand in \
  "$SRC/brand/mark-clear-mint-256.png" \
  "/Users/kentlee/project/brand/derived/transparent/mark-clear-mint-256.png" \
  "/srv/agentnet-data/src/project/brand/derived/transparent/mark-clear-mint-256.png" \
  "$SRC/brand/mark-greeter-256.png" \
  "$SRC/brand/mark-clear-white-256.png" \
  "/Users/kentlee/project/brand/derived/transparent/mark-clear-white-256.png" \
  "/Users/kentlee/project/brand/derived/transparent/mark-clear-white-512.png" \
  "/srv/agentnet-data/src/project/brand/derived/transparent/mark-clear-white-256.png" \
  "$SRC/brand/mark-clear-512.png" \
  "$MARK512"
do
  [ -n "$cand" ] && [ -f "$cand" ] || continue
  if is_opaque_flat_path "$cand"; then
    continue
  fi
  MARK_GREETER="$cand"
  break
done
if [ -z "$MARK512" ]; then
  echo "apply-login-brand: ERR no transparent AgentOS mark (need desktop-base/brand mark-clear-* or brand/derived/transparent/)" >&2
  exit 1
fi
if [ -z "$MARK_GREETER" ]; then
  MARK_GREETER="$MARK512"
fi

mkdir -p "$(R /usr/share/agentos-x/desktop-base/brand)" \
  "$(R /usr/share/images/vendor-logos)" \
  "$(R /usr/share/pixmaps)" \
  "$(R /usr/share/plymouth)" \
  "$(R /etc/dconf/db/gdm.d)" \
  "$(R /etc/dconf/profile)"

install -m 644 "$MARK512" "$(R /usr/share/agentos-x/desktop-base/brand/mark-flat-512.png)"
install -m 644 "$MARK512" "$(R /usr/share/agentos-x/desktop-base/brand/mark-clear-512.png)"
# Always rebuild greeter marks from Brand Pack mint (LANCZOS AA) — never ship
# hard-threshold "dog-chewed" mark-greeter-* leftovers.
if [ -x "$SELF/build-greeter-brand-from-pack.py" ] || [ -f "$SELF/build-greeter-brand-from-pack.py" ]; then
  if command -v python3 >/dev/null 2>&1; then
    python3 "$SELF/build-greeter-brand-from-pack.py" --src "$SRC/brand" --out "$SRC/brand" \
      || echo "apply-login-brand: WARN stage rebuild failed; using existing brand marks" >&2
  fi
fi
# Prefer freshly built greeter mark (pack-derived) over earlier MARK_GREETER pick.
if [ -f "$SRC/brand/mark-greeter-256.png" ]; then
  MARK_GREETER="$SRC/brand/mark-greeter-256.png"
fi
install -m 644 "$MARK_GREETER" "$(R /usr/share/agentos-x/desktop-base/brand/mark-greeter-256.png)"
# Full-height stage PNGs: GNOME pins logo-bin to dialog bottom in JS; greeter CSS
# paints brand from #lockDialogGroup using these (logo baked ABOVE mid user row).
for stage in mark-greeter-stage-1080.png mark-greeter-stage-1200.png \
             mark-greeter-stage-1440.png mark-greeter-stage-2160.png \
             mark-greeter-opaque-160.png mark-clear-mint-256.png mark-clear-mint-512.png; do
  if [ -f "$SRC/brand/$stage" ]; then
    install -m 644 "$SRC/brand/$stage" "$(R /usr/share/agentos-x/desktop-base/brand/$stage)"
  fi
done
# smaller variants (transparent only)
for s in 64 128 256; do
  if [ -f "$SRC/brand/mark-clear-${s}.png" ]; then
    install -m 644 "$SRC/brand/mark-clear-${s}.png" "$(R /usr/share/agentos-x/desktop-base/brand/mark-flat-${s}.png)"
  elif [ -f "$SRC/brand/mark-flat-${s}.png" ]; then
    install -m 644 "$SRC/brand/mark-flat-${s}.png" "$(R /usr/share/agentos-x/desktop-base/brand/mark-flat-${s}.png)"
  elif [ -f "/Users/kentlee/project/brand/derived/transparent/mark-clear-${s}.png" ]; then
    install -m 644 "/Users/kentlee/project/brand/derived/transparent/mark-clear-${s}.png" \
      "$(R /usr/share/agentos-x/desktop-base/brand/mark-flat-${s}.png)"
  else
    install -m 644 "$MARK512" "$(R /usr/share/agentos-x/desktop-base/brand/mark-flat-${s}.png)"
  fi
done

LOGO64="$(R /usr/share/agentos-x/desktop-base/brand/mark-flat-64.png)"
LOGO512="$(R /usr/share/agentos-x/desktop-base/brand/mark-flat-512.png)"
LOGO_GREETER="$(R /usr/share/agentos-x/desktop-base/brand/mark-greeter-256.png)"

cat >"$(R /etc/dconf/db/gdm.d/90-agentos-greeter)" <<EOF
[org/gnome/desktop/interface]
color-scheme='prefer-dark'
gtk-theme='Yaru-dark'
icon-theme='Yaru'
font-name='Cantarell 11'
# Top-center clock: mature lock screens prefer calm time chrome, not a dense CJK
# full-date parade. Weekday + time reads cleaner than "7月31日 星期五 11:55".
clock-format='24h'
clock-show-seconds=false
clock-show-weekday=true
clock-show-date=false

# Brand canvas (COLOR_SYSTEM canvas-near-black)
[org/gnome/desktop/background]
picture-options='none'
primary-color='#0C0B0A'
secondary-color='#0C0B0A'
color-shading-type='solid'

[org/gnome/login-screen]
logo='/usr/share/agentos-x/desktop-base/brand/mark-greeter-256.png'
disable-user-list=false
# Wordmark is baked into stage lockup — banner off to avoid double title clutter
banner-message-enable=false
banner-message-text=''
# Always show account list (avoid empty black shell after logout)
disable-restart-buttons=false
EOF

mkdir -p "$(R /etc/dconf/profile)" "$(R /etc/dconf/db/gdm.d/locks)"
cat >"$(R /etc/dconf/profile/gdm)" <<'EOF'
user-db:user
system-db:gdm
EOF

cat >"$(R /etc/dconf/db/gdm.d/locks/00-agentos-logo)" <<'EOF'
/org/gnome/login-screen/logo
/org/gnome/login-screen/banner-message-enable
/org/gnome/login-screen/banner-message-text
EOF

GREETER_DEF="$(R /usr/share/gdm/greeter-dconf-defaults)"
if [ -f "$GREETER_DEF" ] && [ ! -f "${GREETER_DEF}.ubuntu-bak" ]; then
  cp -a "$GREETER_DEF" "${GREETER_DEF}.ubuntu-bak" 2>/dev/null || true
fi
if [ -f "$GREETER_DEF" ] && ! file "$GREETER_DEF" 2>/dev/null | grep -qi 'GVariant\|data'; then
  rm -f "$GREETER_DEF"
fi

replace_logo() {
  local path="$1"
  local dest
  dest="$(R "$path")"
  mkdir -p "$(dirname "$dest")"
  if [ -e "$dest" ] || [ -L "$dest" ]; then
    if [ ! -e "${dest}.ubuntu-bak" ] && [ ! -L "${dest}.ubuntu-bak" ]; then
      cp -a "$dest" "${dest}.ubuntu-bak" 2>/dev/null || true
    fi
  fi
  install -m 644 "$LOGO512" "$dest"
}

replace_logo /usr/share/pixmaps/ubuntu-logo.png
replace_logo /usr/share/pixmaps/ubuntu-logo.svg
replace_logo /usr/share/pixmaps/ubuntu-logo-text.png
replace_logo /usr/share/pixmaps/ubuntu-logo-text-dark.png
replace_logo /usr/share/plymouth/ubuntu-logo.png
replace_logo /usr/share/images/vendor-logos/logo.png
replace_logo /usr/share/images/vendor-logos/logo-text.png
replace_logo /usr/share/images/vendor-logos/logo-text-version-64.png
replace_logo /usr/share/images/vendor-logos/logo-text-version-128.png
install -m 644 "$LOGO512" "$(R /usr/share/images/vendor-logos/agentos-logo.png)"
install -m 644 "$LOGO64" "$(R /usr/share/images/vendor-logos/logo-text-version-64.png)"

if [ -f "$(R /etc/gdm3/greeter.dconf-defaults)" ]; then
  if ! grep -q "agentos-x/desktop-base/brand" "$(R /etc/gdm3/greeter.dconf-defaults)" 2>/dev/null; then
    {
      echo ""
      echo "# AgentOS login brand"
      echo "[org/gnome/login-screen]"
      echo "logo='/usr/share/agentos-x/desktop-base/brand/mark-greeter-256.png'"
      echo "banner-message-enable=true"
      echo "banner-message-text='AgentOS X'"
    } >>"$(R /etc/gdm3/greeter.dconf-defaults)"
  fi
fi

if [ -n "$ROOTFS" ] && [ -d "$ROOTFS" ]; then
  chroot "$ROOTFS" dconf update 2>/dev/null \
    || chroot "$ROOTFS" /usr/bin/dconf update 2>/dev/null \
    || echo "apply-login-brand: WARN dconf update in chroot failed" >&2
  chroot "$ROOTFS" glib-compile-schemas /usr/share/glib-2.0/schemas 2>/dev/null || true
else
  dconf update 2>/dev/null || true
  glib-compile-schemas /usr/share/glib-2.0/schemas 2>/dev/null || true
fi

echo "apply-login-brand: OK mark=$MARK512 greeter=$MARK_GREETER"
