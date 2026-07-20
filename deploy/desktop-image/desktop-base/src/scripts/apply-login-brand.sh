#!/usr/bin/env bash
# Replace Ubuntu/vendor login logos with AgentOS brand (greeter + pixmaps + plymouth text logo).
# Product path: never leave Ubuntu logo on password screen.
set -euo pipefail
SELF="$(cd "$(dirname "$0")" && pwd)"
SRC="$(cd "$SELF/.." && pwd)"
ROOTFS="${ROOTFS:-}"
R() { if [ -n "$ROOTFS" ]; then echo "${ROOTFS}$1"; else echo "$1"; fi; }

MARK512=""
for cand in \
  "$SRC/brand/mark-flat-512.png" \
  "$SRC/brand/mark-flat-256.png" \
  "/Users/kentlee/project/brand/derived/mark-flat-512.png" \
  "/Users/kentlee/project/brand/assets/mark-flat-512.png"
do
  [ -f "$cand" ] && MARK512="$cand" && break
done
if [ -z "$MARK512" ]; then
  echo "apply-login-brand: ERR no AgentOS mark asset" >&2
  exit 1
fi

mkdir -p "$(R /usr/share/agentos-x/desktop-base/brand)" \
  "$(R /usr/share/images/vendor-logos)" \
  "$(R /usr/share/pixmaps)" \
  "$(R /usr/share/plymouth)" \
  "$(R /etc/dconf/db/gdm.d)" \
  "$(R /etc/dconf/profile)"

install -m 644 "$MARK512" "$(R /usr/share/agentos-x/desktop-base/brand/mark-flat-512.png)"
# smaller variants
for s in 64 128 256; do
  if [ -f "$SRC/brand/mark-flat-${s}.png" ]; then
    install -m 644 "$SRC/brand/mark-flat-${s}.png" "$(R /usr/share/agentos-x/desktop-base/brand/mark-flat-${s}.png)"
  else
    install -m 644 "$MARK512" "$(R /usr/share/agentos-x/desktop-base/brand/mark-flat-${s}.png)"
  fi
done

LOGO64="$(R /usr/share/agentos-x/desktop-base/brand/mark-flat-64.png)"
LOGO512="$(R /usr/share/agentos-x/desktop-base/brand/mark-flat-512.png)"

# dconf greeter (source of truth for org.gnome.login-screen logo)
cat >"$(R /etc/dconf/db/gdm.d/90-agentos-greeter)" <<EOF
[org/gnome/desktop/interface]
color-scheme='prefer-dark'
gtk-theme='Yaru-dark'
icon-theme='Yaru'
font-name='Noto Sans CJK SC 11'

[org/gnome/desktop/background]
picture-options='none'
primary-color='#0C0B0A'
secondary-color='#0C0B0A'
color-shading-type='solid'

[org/gnome/login-screen]
logo='/usr/share/agentos-x/desktop-base/brand/mark-flat-512.png'
disable-user-list=false
banner-message-enable=true
banner-message-text='AgentOS X'
EOF

# gdm dconf profile — system-db:gdm MUST be last (highest priority).
# Ubuntu default puts file-db greeter-dconf-defaults last → overrides AgentOS logo.
mkdir -p "$(R /etc/dconf/profile)"
cat >"$(R /etc/dconf/profile/gdm)" <<'EOF'
user-db:user
file-db:/usr/share/gdm/greeter-dconf-defaults
system-db:gdm
EOF

# Also rewrite stock greeter-dconf-defaults so any reader of that file sees AgentOS
GREETER_DEF="$(R /usr/share/gdm/greeter-dconf-defaults)"
if [ -f "$GREETER_DEF" ] || [ -d "$(dirname "$GREETER_DEF")" ]; then
  if [ -f "$GREETER_DEF" ] && [ ! -f "${GREETER_DEF}.ubuntu-bak" ]; then
    cp -a "$GREETER_DEF" "${GREETER_DEF}.ubuntu-bak" 2>/dev/null || true
  fi
  cat >"$GREETER_DEF" <<'EOF'
# AgentOS X greeter defaults (replaces Ubuntu stock)
[org/gnome/login-screen]
logo='/usr/share/agentos-x/desktop-base/brand/mark-flat-512.png'
banner-message-enable=true
banner-message-text='AgentOS X'

[org/gnome/desktop/interface]
color-scheme='prefer-dark'
gtk-theme='Yaru-dark'
icon-theme='Yaru'

[org/gnome/desktop/background]
picture-options='none'
primary-color='#0C0B0A'
secondary-color='#0C0B0A'
EOF
fi

# Replace well-known Ubuntu / vendor logo paths (divert style overwrite for product)
replace_logo() {
  local path="$1"
  local dest
  dest="$(R "$path")"
  mkdir -p "$(dirname "$dest")"
  if [ -e "$dest" ] || [ -L "$dest" ]; then
    # keep one backup if not already agentos
    if [ ! -e "${dest}.ubuntu-bak" ] && [ ! -L "${dest}.ubuntu-bak" ]; then
      cp -a "$dest" "${dest}.ubuntu-bak" 2>/dev/null || true
    fi
  fi
  install -m 644 "$LOGO512" "$dest"
}

# Common paths GDM / plymouth / pixmaps use
replace_logo /usr/share/pixmaps/ubuntu-logo.png
replace_logo /usr/share/pixmaps/ubuntu-logo.svg
replace_logo /usr/share/pixmaps/ubuntu-logo-text.png
replace_logo /usr/share/pixmaps/ubuntu-logo-text-dark.png
replace_logo /usr/share/plymouth/ubuntu-logo.png
replace_logo /usr/share/images/vendor-logos/logo.png
replace_logo /usr/share/images/vendor-logos/logo-text.png
replace_logo /usr/share/images/vendor-logos/logo-text-version-64.png
replace_logo /usr/share/images/vendor-logos/logo-text-version-128.png
# also place canonical AgentOS name
install -m 644 "$LOGO512" "$(R /usr/share/images/vendor-logos/agentos-logo.png)"
install -m 644 "$LOGO64" "$(R /usr/share/images/vendor-logos/logo-text-version-64.png)"

# stock gdm greeter.dconf-defaults often comments logo= — ensure system copy mentions AgentOS
if [ -f "$(R /etc/gdm3/greeter.dconf-defaults)" ]; then
  if ! grep -q "agentos-x/desktop-base/brand" "$(R /etc/gdm3/greeter.dconf-defaults)" 2>/dev/null; then
    {
      echo ""
      echo "# AgentOS login brand"
      echo "[org/gnome/login-screen]"
      echo "logo='/usr/share/agentos-x/desktop-base/brand/mark-flat-512.png'"
      echo "banner-message-enable=true"
      echo "banner-message-text='AgentOS X'"
    } >>"$(R /etc/gdm3/greeter.dconf-defaults)"
  fi
fi

if [ -z "$ROOTFS" ]; then
  dconf update 2>/dev/null || true
  # force gdm user session pick up
  if command -v glib-compile-schemas >/dev/null 2>&1; then
    glib-compile-schemas /usr/share/glib-2.0/schemas 2>/dev/null || true
  fi
fi

mkdir -p "$(R /etc/agentx)"
echo "login_brand=agentos" >"$(R /etc/agentx/login-brand.version)"
echo "logo=$LOGO512" >>"$(R /etc/agentx/login-brand.version)"
echo "apply-login-brand: OK (AgentOS logo on greeter paths)"
