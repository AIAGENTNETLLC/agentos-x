#!/usr/bin/env bash
# Inject AgentOS greeter CSS (mint logo, no box-shadow) into gdm-theme.gresource.
# Loose agentos-gdm.css under /usr/share is NOT loaded by GDM — Yaru gresource is.
set -euo pipefail

ROOTFS="${ROOTFS:-}"
R() { if [ -n "$ROOTFS" ]; then echo "$ROOTFS$1"; else echo "$1"; fi; }

SELF="$(cd "$(dirname "$0")" && pwd)"
SRC="$(cd "$SELF/.." && pwd)"
CSS_SRC="$SRC/gdm/agentos-gdm.css"
[ -f "$CSS_SRC" ] || { echo "install-gdm-theme-agentos: missing $CSS_SRC" >&2; exit 1; }

YARU_GRES="$(R /usr/share/gnome-shell/theme/Yaru/gnome-shell-theme.gresource)"
if [ ! -f "$YARU_GRES" ]; then
  echo "  WARN no Yaru gdm gresource at $YARU_GRES — skip" >&2
  exit 0
fi

WORKDIR="$(mktemp -d /tmp/agentos-gdm-theme.XXXXXX)"
cleanup() { rm -rf "$WORKDIR"; }
trap cleanup EXIT

# Extract every resource path
mapfile -t RES < <(gresource list "$YARU_GRES" 2>/dev/null || true)
if [ "${#RES[@]}" -eq 0 ]; then
  echo "  WARN gresource list empty" >&2
  exit 0
fi

XML="$WORKDIR/gnome-shell-theme.gresource.xml"
{
  echo '<?xml version="1.0" encoding="UTF-8"?>'
  echo '<gresources>'
  echo '  <gresource prefix="/org/gnome/shell/theme">'
  for path in "${RES[@]}"; do
    # path like /org/gnome/shell/theme/gdm.css
    rel="${path#/org/gnome/shell/theme/}"
    outdir="$WORKDIR/org/gnome/shell/theme/$(dirname "$rel")"
    mkdir -p "$outdir"
    gresource extract "$YARU_GRES" "$path" >"$WORKDIR/org/gnome/shell/theme/$rel" 2>/dev/null || true
    # gresource.xml uses path relative to prefix parent
    echo "    <file>$rel</file>"
  done
  echo '  </gresource>'
  echo '</gresources>'
} >"$XML"

GDM_CSS="$WORKDIR/org/gnome/shell/theme/gdm.css"
if [ ! -f "$GDM_CSS" ]; then
  echo "  WARN extracted gdm.css missing" >&2
  exit 0
fi

# 🔴 Yaru paints login user selection as:
#   box-shadow: inset 0 0 0 2px #ef8661 !important;
# with triple-class specificity. Later AgentOS rules still lose if cascade
# order / theme path differs. Rewrite stock coral/orange tokens to brand mint
# in the greeter stylesheet itself so live GDM cannot paint orange rings.
recolor_greeter_stock_orange() {
  local f="$1"
  [ -f "$f" ] || return 0
  # Yaru / GNOME coral family — base + hover/active/insensitive shades that
  # still painted calendar-today and default buttons after partial recolor.
  # Map all to mint / mint-pressed so top-bar menus never flash Ubuntu orange.
  sed -i \
    -e 's/#ef8661/#3DF59A/gi' \
    -e 's/#ef845f/#3DF59A/gi' \
    -e 's/#e84f19/#3DF59A/gi' \
    -e 's/#e64c17/#2BC87A/gi' \
    -e 's/#e54c17/#2BC87A/gi' \
    -e 's/#e95c2a/#2BC87A/gi' \
    -e 's/#ea5d2c/#2BC87A/gi' \
    -e 's/#eb6030/#2BC87A/gi' \
    -e 's/#ec6b3e/#2BC87A/gi' \
    -e 's/#d34615/#2BC87A/gi' \
    -e 's/#c54113/#1A6B4A/gi' \
    -e 's/#E95420/#3DF59A/gi' \
    -e 's/#c01c28/#1A6B4A/gi' \
    -e 's/#c7162b/#1A6B4A/gi' \
    -e 's/#de1930/#1A6B4A/gi' \
    -e 's/#e7243b/#1A6B4A/gi' \
    -e 's/#e82d43/#1A6B4A/gi' \
    -e 's/#8d2f0e/#1A6B4A/gi' \
    -e 's/#481807/#0C3D2A/gi' \
    "$f"
}

recolor_greeter_stock_orange "$GDM_CSS"
# also recolor any other CSS that may load in greeter theme blob
while IFS= read -r -d '' f; do
  recolor_greeter_stock_orange "$f"
done < <(find "$WORKDIR/org/gnome/shell/theme" -type f -name '*.css' -print0 2>/dev/null || true)

# Always re-inject current AgentOS rules (strip prior block first — one-shot
# append left stale Inter-font / shadow rules after CSS updates).
if grep -q 'BEGIN AgentOS greeter overrides' "$GDM_CSS" 2>/dev/null; then
  # Portable strip: keep lines before BEGIN marker
  awk '
    /BEGIN AgentOS greeter overrides/ { skip=1; next }
    /END AgentOS greeter overrides/ { skip=0; next }
    !skip { print }
  ' "$GDM_CSS" >"${GDM_CSS}.tmp" && mv "${GDM_CSS}.tmp" "$GDM_CSS"
fi
{
  echo ""
  echo "/* ==== BEGIN AgentOS greeter overrides (install-gdm-theme-agentos) ==== */"
  cat "$CSS_SRC"
  echo "/* ==== END AgentOS greeter overrides ==== */"
} >>"$GDM_CSS"

# Also install loose copies for session theme / docs
mkdir -p "$(R /usr/share/gnome-shell/theme/AgentOS)" \
  "$(R /usr/share/agentos-x/desktop-base/gdm)"
install -m 644 "$CSS_SRC" "$(R /usr/share/gnome-shell/theme/AgentOS/gdm.css)"
install -m 644 "$CSS_SRC" "$(R /usr/share/gnome-shell/theme/AgentOS/agentos-gdm.css)"
install -m 644 "$CSS_SRC" "$(R /usr/share/agentos-x/desktop-base/gdm/agentos-gdm.css)"

OUT_DIR="$(R /usr/share/gnome-shell/theme/AgentOS)"
mkdir -p "$OUT_DIR"
# Compile from WORKDIR (files under org/gnome/shell/theme/)
(
  cd "$WORKDIR"
  # xml lists <file>gdm.css</file> relative to prefix — glib expects files next to xml under prefix path
  # Rebuild xml with correct structure for glib-compile-resources
  cat >gnome-shell-theme.gresource.xml <<'EOF'
<?xml version="1.0" encoding="UTF-8"?>
<gresources>
  <gresource prefix="/org/gnome/shell/theme">
EOF
  (
    cd org/gnome/shell/theme
    find . -type f | sed 's|^\./||' | sort | while read -r f; do
      echo "    <file>$f</file>"
    done
  ) >>gnome-shell-theme.gresource.xml
  echo '  </gresource>' >>gnome-shell-theme.gresource.xml
  echo '</gresources>' >>gnome-shell-theme.gresource.xml

  # Files must be under the directory containing the xml for relative paths —
  # put xml inside org/gnome/shell/theme parent and use --sourcedir
  glib-compile-resources \
    --sourcedir=org/gnome/shell/theme \
    --target=gnome-shell-theme.gresource \
    gnome-shell-theme.gresource.xml
)

install -m 644 "$WORKDIR/gnome-shell-theme.gresource" \
  "$OUT_DIR/gnome-shell-theme.gresource"

# Prefer AgentOS gresource for GDM greeter
if [ -z "$ROOTFS" ]; then
  update-alternatives --install /usr/share/gnome-shell/gdm-theme.gresource \
    gdm-theme.gresource \
    /usr/share/gnome-shell/theme/AgentOS/gnome-shell-theme.gresource \
    50 2>/dev/null || true
  update-alternatives --set gdm-theme.gresource \
    /usr/share/gnome-shell/theme/AgentOS/gnome-shell-theme.gresource 2>/dev/null || true
else
  # chroot alternatives when possible
  chroot "$ROOTFS" update-alternatives --install /usr/share/gnome-shell/gdm-theme.gresource \
    gdm-theme.gresource \
    /usr/share/gnome-shell/theme/AgentOS/gnome-shell-theme.gresource \
    50 2>/dev/null || true
fi

# Verify greeter stage + logo-bin collapse present in active gresource.
# Do not match generic "box-shadow: none" (stock/session CSS also has it).
ACTIVE="$(readlink -f "$(R /usr/share/gnome-shell/gdm-theme.gresource)" 2>/dev/null || true)"
VERIFY_CSS="$WORKDIR/verify-gdm.css"
if [ -n "$ACTIVE" ] && [ -f "$ACTIVE" ] \
  && gresource extract "$ACTIVE" /org/gnome/shell/theme/gdm.css >"$VERIFY_CSS" 2>/dev/null; then
  if grep -q 'mark-greeter-stage' "$VERIFY_CSS" \
    && grep -q 'login-dialog-logo-bin' "$VERIFY_CSS" \
    && grep -q 'BEGIN AgentOS greeter overrides' "$VERIFY_CSS"; then
    echo "  OK gdm-theme.gresource AgentOS greeter stage+logo-bin active=$ACTIVE"
  else
    echo "  WARN gdm-theme active but AgentOS greeter stage rules not found in gdm.css (active=$ACTIVE)" >&2
  fi
else
  echo "  OK built $OUT_DIR/gnome-shell-theme.gresource (alternatives may need live set)"
fi
