#!/usr/bin/env bash
# Inject AgentOS gnome-shell.css (quick settings / volume slider polish) into
# the theme gresource blobs GNOME Shell actually maps at runtime.
#
# Live agentos session (lsof) uses:
#   /usr/share/gnome-shell/gnome-shell-theme.gresource
# NOT the Yaru path. Yaru pack is still maintained for tools/gdm dual-use.
set -euo pipefail

ROOTFS="${ROOTFS:-}"
R() { if [ -n "$ROOTFS" ]; then echo "$ROOTFS$1"; else echo "$1"; fi; }

SELF="$(cd "$(dirname "$0")" && pwd)"
SRC="$(cd "$SELF/.." && pwd)"
CSS_SRC="$SRC/gnome-shell/theme/AgentOS/gnome-shell.css"
[ -f "$CSS_SRC" ] || { echo "install-shell-theme-agentos: missing $CSS_SRC" >&2; exit 1; }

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

# Rebuild one gresource from BASE path → OUT file, with session (+ optional greeter) inject.
build_from_base() {
  local base="$1"
  local out_gresource="$2"
  local with_greeter="${3:-0}"
  local work
  work="$(mktemp -d /tmp/agentos-shell-gres.XXXXXX)"
  # shellcheck disable=SC2064
  trap "rm -rf '$work'" RETURN

  if [ ! -f "$base" ]; then
    echo "  WARN missing base gresource $base" >&2
    return 1
  fi

  mapfile -t RES < <(gresource list "$base" 2>/dev/null || true)
  if [ "${#RES[@]}" -eq 0 ]; then
    echo "  WARN empty gresource list: $base" >&2
    return 1
  fi

  mkdir -p "$work/files"
  for path in "${RES[@]}"; do
    rel="${path#/org/gnome/shell/theme/}"
    mkdir -p "$work/files/$(dirname "$rel")"
    gresource extract "$base" "$path" >"$work/files/$rel" 2>/dev/null || true
  done

  while IFS= read -r -d '' f; do
    case "$f" in
      *.css) inject_css "$f" ;;
    esac
  done < <(find "$work/files" -type f -name '*.css' -print0)

  if [ "$with_greeter" = "1" ]; then
    # Recolor stock Yaru coral focus (#ef8661) → mint before append overrides
    while IFS= read -r -d '' f; do
      sed -i \
        -e 's/#ef8661/#3DF59A/gi' \
        -e 's/#e84f19/#3DF59A/gi' \
        -e 's/#d34615/#3DF59A/gi' \
        -e 's/#E95420/#3DF59A/gi' \
        -e 's/#c01c28/#3DF59A/gi' \
        "$f" 2>/dev/null || true
    done < <(find "$work/files" -type f \( -name 'gdm.css' -o -name 'gdm-*.css' \) -print0)
    while IFS= read -r -d '' f; do
      basef="$(basename "$f")"
      case "$basef" in
        gdm.css|gdm-*.css) inject_greeter_css "$f" ;;
      esac
    done < <(find "$work/files" -type f -name 'gdm*.css' -print0)
  fi

  (
    cd "$work/files"
    {
      echo '<?xml version="1.0" encoding="UTF-8"?>'
      echo '<gresources>'
      echo '  <gresource prefix="/org/gnome/shell/theme">'
      find . -type f | sed 's|^\./||' | sort | while read -r f; do
        echo "    <file>$f</file>"
      done
      echo '  </gresource>'
      echo '</gresources>'
    } >"$work/theme.xml"
    glib-compile-resources --sourcedir="$work/files" "$work/theme.xml" \
      --target="$work/out.gresource"
  )
  install -m 644 "$work/out.gresource" "$out_gresource"
  rm -rf "$work"
  trap - RETURN
}

OUT="$(R /usr/share/gnome-shell/theme/AgentOS)"
mkdir -p "$OUT"
install -m 644 "$CSS_SRC" "$OUT/gnome-shell.css"

# --- Pass A: Yaru + AgentOS (gdm-theme alternative, greeter stage) ---
YARU="$(R /usr/share/gnome-shell/theme/Yaru/gnome-shell-theme.gresource)"
if [ -f "$YARU" ]; then
  # Prefer pristine Yaru if we previously overwrote it — recover from .ubuntu-bak sibling if present
  YARU_BASE="$YARU"
  if [ -f "${YARU}.ubuntu-bak" ]; then
    YARU_BASE="${YARU}.ubuntu-bak"
  fi
  if [ ! -f "${YARU}.ubuntu-bak" ] && [ -f "$YARU" ]; then
    # backup current only if not already a bak
    cp -a "$YARU" "${YARU}.ubuntu-bak" 2>/dev/null || true
    YARU_BASE="${YARU}.ubuntu-bak"
  fi
  build_from_base "$YARU_BASE" "$OUT/gnome-shell-theme.gresource" 1
  install -m 644 "$OUT/gnome-shell-theme.gresource" "$YARU"
  if [ -z "$ROOTFS" ]; then
    update-alternatives --install /usr/share/gnome-shell/gdm-theme.gresource \
      gdm-theme.gresource \
      /usr/share/gnome-shell/theme/AgentOS/gnome-shell-theme.gresource \
      50 2>/dev/null || true
    update-alternatives --set gdm-theme.gresource \
      /usr/share/gnome-shell/theme/AgentOS/gnome-shell-theme.gresource 2>/dev/null || true
  fi
  echo "  OK Yaru+AgentOS gresource (gdm-theme alternative + greeter stage)"
fi

# --- Pass B: default session gresource (what agentos gnome-shell lsof maps) ---
DEFAULT="$(R /usr/share/gnome-shell/gnome-shell-theme.gresource)"
DEFAULT_BAK="$(R /usr/share/gnome-shell/gnome-shell-theme.gresource.ubuntu-bak)"
if [ "${AGENTOS_REPLACE_SHELL_GRESOURCE:-1}" = "1" ] && [ -f "$DEFAULT" -o -f "$DEFAULT_BAK" ]; then
  if [ ! -f "$DEFAULT_BAK" ] && [ -f "$DEFAULT" ]; then
    # Only backup if current still looks like stock (has gnome-shell-dark.css path)
    if gresource list "$DEFAULT" 2>/dev/null | grep -q '/org/gnome/shell/theme/gnome-shell-dark.css'; then
      cp -a "$DEFAULT" "$DEFAULT_BAK"
    fi
  fi
  BASE_DEF="$DEFAULT_BAK"
  if [ ! -f "$BASE_DEF" ]; then
    # try recover stock structure from current
    if gresource list "$DEFAULT" 2>/dev/null | grep -q '/org/gnome/shell/theme/gnome-shell-dark.css'; then
      BASE_DEF="$DEFAULT"
    else
      echo "  WARN default gresource has wrong layout and no .ubuntu-bak — skip live inject" >&2
      BASE_DEF=""
    fi
  fi
  if [ -n "$BASE_DEF" ]; then
    build_from_base "$BASE_DEF" "$DEFAULT" 0
    if gresource extract "$DEFAULT" /org/gnome/shell/theme/gnome-shell-dark.css 2>/dev/null \
      | grep -qE 'barlevel-height: 1[46]px|#3DF59A'; then
      echo "  OK live session gresource /usr/share/gnome-shell/gnome-shell-theme.gresource (volume mint travel)"
    else
      if gresource extract "$DEFAULT" /org/gnome/shell/theme/gnome-shell.css 2>/dev/null \
        | grep -qE 'barlevel-height: 1[46]px|#3DF59A'; then
        echo "  OK live session gresource (gnome-shell.css has volume mint travel)"
      else
        echo "  WARN live session gresource inject — volume mint travel CSS not found in dark/css" >&2
      fi
    fi
  fi
else
  echo "  OK AgentOS loose CSS at $OUT (AGENTOS_REPLACE_SHELL_GRESOURCE=0 or no default gresource)"
fi

# Product autostart: AgentX ready notification (readable summary, not AgentOS+time glue)
HINT_SRC="$SRC/autostart/agentos-agentx-hint.desktop"
if [ -f "$HINT_SRC" ]; then
  install -d "$(R /etc/xdg/autostart)"
  install -m 644 "$HINT_SRC" "$(R /etc/xdg/autostart/agentos-agentx-hint.desktop)"
  echo "  OK agentos-agentx-hint.desktop (product notify summary)"
fi

# IM Talk local-agent status projection (every customer; no secrets)
PROJ_IM="$SRC/scripts/project-im-agent-status.sh"
if [ -f "$PROJ_IM" ]; then
  install -d "$(R /usr/local/bin)"
  install -m 0755 "$PROJ_IM" "$(R /usr/local/bin/project-im-agent-status)"
  echo "  OK project-im-agent-status (IM Talk agent-status.json)"
fi

# Desktop top-bar leading control (extension) — same install wave as shell theme
if [ -x "$SELF/install-panel-leading.sh" ]; then
  "$SELF/install-panel-leading.sh" || echo "  WARN install-panel-leading failed" >&2
elif [ -f "$SELF/install-panel-leading.sh" ]; then
  bash "$SELF/install-panel-leading.sh" || echo "  WARN install-panel-leading failed" >&2
fi
