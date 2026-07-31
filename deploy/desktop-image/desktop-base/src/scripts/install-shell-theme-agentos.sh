#!/usr/bin/env bash
# Inject AgentOS gnome-shell.css (quick settings polish, panel clock) into
# the active session gresource used by GNOME Shell.
# Loose CSS under theme/AgentOS is insufficient when shell loads gresource only.
set -euo pipefail

ROOTFS="${ROOTFS:-}"
R() { if [ -n "$ROOTFS" ]; then echo "$ROOTFS$1"; else echo "$1"; fi; }

SELF="$(cd "$(dirname "$0")" && pwd)"
SRC="$(cd "$SELF/.." && pwd)"
CSS_SRC="$SRC/gnome-shell/theme/AgentOS/gnome-shell.css"
[ -f "$CSS_SRC" ] || { echo "install-shell-theme-agentos: missing $CSS_SRC" >&2; exit 1; }

# Prefer Yaru full theme as base (Ubuntu 24.04 Desktop)
BASE="$(R /usr/share/gnome-shell/theme/Yaru/gnome-shell-theme.gresource)"
if [ ! -f "$BASE" ]; then
  BASE="$(R /usr/share/gnome-shell/gnome-shell-theme.gresource)"
fi
if [ ! -f "$BASE" ]; then
  echo "  WARN no gnome-shell theme gresource — skip session inject" >&2
  exit 0
fi

WORKDIR="$(mktemp -d /tmp/agentos-shell-theme.XXXXXX)"
cleanup() { rm -rf "$WORKDIR"; }
trap cleanup EXIT

mapfile -t RES < <(gresource list "$BASE" 2>/dev/null || true)
if [ "${#RES[@]}" -eq 0 ]; then
  echo "  WARN empty gresource list" >&2
  exit 0
fi

mkdir -p "$WORKDIR/files"
for path in "${RES[@]}"; do
  rel="${path#/org/gnome/shell/theme/}"
  mkdir -p "$WORKDIR/files/$(dirname "$rel")"
  gresource extract "$BASE" "$path" >"$WORKDIR/files/$rel" 2>/dev/null || true
done

inject_css() {
  local f="$1"
  [ -f "$f" ] || return 0
  if grep -q 'BEGIN AgentOS session overrides' "$f" 2>/dev/null; then
    awk '
      /BEGIN AgentOS session overrides/ { skip=1; next }
      /END AgentOS session overrides/ { skip=0; next }
      !skip { print }
    ' "$f" >"${f}.tmp" && mv "${f}.tmp" "$f"
  fi
  {
    echo ""
    echo "/* ==== BEGIN AgentOS session overrides (install-shell-theme-agentos) ==== */"
    cat "$CSS_SRC"
    echo "/* ==== END AgentOS session overrides ==== */"
  } >>"$f"
}

# Greeter CSS must stay inside the same AgentOS gresource that session install
# writes to (gdm-theme.gresource → AgentOS/gnome-shell-theme.gresource).
# install-gdm-theme alone is not enough if this script runs later and overwrites it.
inject_greeter_css() {
  local f="$1"
  local greeter_css="$SRC/gdm/agentos-gdm.css"
  [ -f "$f" ] || return 0
  [ -f "$greeter_css" ] || return 0
  if grep -q 'BEGIN AgentOS greeter overrides' "$f" 2>/dev/null; then
    awk '
      /BEGIN AgentOS greeter overrides/ { skip=1; next }
      /END AgentOS greeter overrides/ { skip=0; next }
      !skip { print }
    ' "$f" >"${f}.tmp" && mv "${f}.tmp" "$f"
  fi
  {
    echo ""
    echo "/* ==== BEGIN AgentOS greeter overrides (install-shell-theme-agentos) ==== */"
    cat "$greeter_css"
    echo "/* ==== END AgentOS greeter overrides ==== */"
  } >>"$f"
}

# Inject into all shell stylesheets that may load at runtime
while IFS= read -r -d '' f; do
  case "$f" in
    *.css) inject_css "$f" ;;
  esac
done < <(find "$WORKDIR/files" -type f -name '*.css' -print0)

# Always re-apply greeter rules into gdm.css (and gdm-*.css if present)
while IFS= read -r -d '' f; do
  base="$(basename "$f")"
  case "$base" in
    gdm.css|gdm-*.css) inject_greeter_css "$f" ;;
  esac
done < <(find "$WORKDIR/files" -type f -name 'gdm*.css' -print0)

# Compile
(
  cd "$WORKDIR/files"
  {
    echo '<?xml version="1.0" encoding="UTF-8"?>'
    echo '<gresources>'
    echo '  <gresource prefix="/org/gnome/shell/theme">'
    find . -type f | sed 's|^\./||' | sort | while read -r f; do
      echo "    <file>$f</file>"
    done
    echo '  </gresource>'
    echo '</gresources>'
  } >"$WORKDIR/theme.xml"
  glib-compile-resources --sourcedir="$WORKDIR/files" "$WORKDIR/theme.xml" \
    --target="$WORKDIR/gnome-shell-theme.gresource"
)

OUT="$(R /usr/share/gnome-shell/theme/AgentOS)"
mkdir -p "$OUT"
install -m 644 "$CSS_SRC" "$OUT/gnome-shell.css"
install -m 644 "$WORKDIR/gnome-shell-theme.gresource" "$OUT/gnome-shell-theme.gresource"

# Point system alternatives / main gresource when AgentOS is product mode
# Keep Yaru original; install AgentOS gresource as gdm-theme style alternative only if modes use it.
if [ -f "$(R /usr/share/gnome-shell/modes/agentos.json)" ]; then
  # agentos mode uses stylesheetName AgentOS/gnome-shell.css — also need gresource for full load
  install -m 644 "$WORKDIR/gnome-shell-theme.gresource" \
    "$(R /usr/share/gnome-shell/theme/AgentOS/gnome-shell-theme.gresource)"
fi

# Replace active session theme gresource carefully: Yaru is default on Ubuntu.
# Install alongside and update /usr/share/gnome-shell/gnome-shell-theme.gresource
# only when product flag is set, else leave Yaru and rely on user-theme / mode.
if [ "${AGENTOS_REPLACE_SHELL_GRESOURCE:-1}" = "1" ]; then
  # Backup once
  if [ ! -f "$(R /usr/share/gnome-shell/gnome-shell-theme.gresource.ubuntu-bak)" ]; then
    cp -a "$(R /usr/share/gnome-shell/gnome-shell-theme.gresource)" \
      "$(R /usr/share/gnome-shell/gnome-shell-theme.gresource.ubuntu-bak)" 2>/dev/null || true
  fi
  # Also append overrides into the thin default gresource path by installing our full pack
  install -m 644 "$WORKDIR/gnome-shell-theme.gresource" \
    "$(R /usr/share/gnome-shell/theme/Yaru/gnome-shell-theme.gresource)"
  # Keep GDM alternative on this same blob so greeter + session rules ship together
  if [ -z "$ROOTFS" ]; then
    update-alternatives --install /usr/share/gnome-shell/gdm-theme.gresource \
      gdm-theme.gresource \
      /usr/share/gnome-shell/theme/AgentOS/gnome-shell-theme.gresource \
      50 2>/dev/null || true
    update-alternatives --set gdm-theme.gresource \
      /usr/share/gnome-shell/theme/AgentOS/gnome-shell-theme.gresource 2>/dev/null || true
  fi
  if gresource extract "$OUT/gnome-shell-theme.gresource" /org/gnome/shell/theme/gdm.css 2>/dev/null \
    | grep -q 'mark-greeter-stage'; then
    echo "  OK session+gdm gresource inject → Yaru + AgentOS (quick settings + greeter stage)"
  else
    echo "  OK session gresource inject → Yaru + AgentOS (quick settings; greeter stage MISSING — check agentos-gdm.css)" >&2
  fi
else
  echo "  OK AgentOS session gresource at $OUT (AGENTOS_REPLACE_SHELL_GRESOURCE=0)"
fi
