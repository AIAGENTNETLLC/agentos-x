#!/bin/sh
# Apply AgentOS wallpapers for current user session.
# ensure — set dual picture-uri if missing or still on stock desktop defaults
# force  — always set AgentOS dual wallpapers
set -e
HERE="$(CDPATH= cd -- "$(dirname "$0")" && pwd)"
BG_DIR="${AGENTOS_WALLPAPER_DIR:-/usr/share/backgrounds/agentos}"
DARK="$BG_DIR/agentos-default.svg"
LIGHT="$BG_DIR/agentos-light.svg"
# Dev tree fallback
if [ ! -f "$DARK" ] && [ -f "$HERE/assets/agentos-default.svg" ]; then
  DARK="$HERE/assets/agentos-default.svg"
fi
if [ ! -f "$LIGHT" ] && [ -f "$HERE/assets/agentos-light.svg" ]; then
  LIGHT="$HERE/assets/agentos-light.svg"
fi

mode="${1:-ensure}"

if ! command -v gsettings >/dev/null 2>&1; then
  echo "NOTE: gsettings missing — wallpaper apply skipped"
  exit 0
fi

if [ ! -f "$DARK" ]; then
  echo "WARN: no dark wallpaper at $DARK"
  exit 0
fi
[ -f "$LIGHT" ] || LIGHT="$DARK"

uri_dark="file://$DARK"
uri_light="file://$LIGHT"

should_set=0
case "$mode" in
  force|reset|install) should_set=1 ;;
  ensure|*)
    # 用户已改过外观 → 永不覆盖（与 productize appearance stamp 对齐）
    if [ -f "${HOME}/.config/agentos-x/appearance-defaults.applied" ] \
      && [ "${AGENTOS_FORCE_APPEARANCE:-0}" != "1" ]; then
      echo "OK wallpaper ensure skip (user appearance stamp)"
      should_set=0
    else
      cur=$(gsettings get org.gnome.desktop.background picture-uri 2>/dev/null || echo "")
      curd=$(gsettings get org.gnome.desktop.background picture-uri-dark 2>/dev/null || echo "")
      case "$cur$curd" in
        *agentos*) should_set=0; echo "OK wallpaper already AgentOS (ensure)" ;;
        *ubuntu*|*warty*|*noble*|*gnome-default*|"''"|*file:///usr/share/backgrounds/gnome*)
          should_set=1 ;;
        *file:///home/*|*file:///var/home/*|*file:///media/*|*file:///mnt/*)
          # 用户自选路径 — 保留
          should_set=0; echo "OK wallpaper custom user path kept" ;;
        *)
          # 其它未知但非空 URI — 视为用户/管理员已设，ensure 不盖
          if [ -n "$cur" ] && [ "$cur" != "''" ]; then
            should_set=0; echo "OK wallpaper existing non-stock kept: $cur"
          else
            should_set=1
          fi
          ;;
      esac
      if [ -z "$curd" ] || [ "$curd" = "''" ]; then
        if [ "$should_set" -eq 0 ] && [ -n "$cur" ] && [ "$cur" != "''" ]; then
          : # keep
        else
          should_set=1
        fi
      fi
    fi
    ;;
esac

if [ "$should_set" -eq 1 ]; then
  gsettings set org.gnome.desktop.background picture-uri "$uri_light" 2>/dev/null \
    && echo "OK picture-uri=$uri_light" || echo "SKIP picture-uri"
  gsettings set org.gnome.desktop.background picture-uri-dark "$uri_dark" 2>/dev/null \
    && echo "OK picture-uri-dark=$uri_dark" || echo "SKIP picture-uri-dark"
  gsettings set org.gnome.desktop.background picture-options 'zoom' 2>/dev/null || true
  gsettings set org.gnome.desktop.background primary-color '#0C0B0A' 2>/dev/null || true
  gsettings set org.gnome.desktop.background secondary-color '#24272C' 2>/dev/null || true
  gsettings set org.gnome.desktop.screensaver picture-uri "$uri_dark" 2>/dev/null || true
  gsettings set org.gnome.desktop.screensaver picture-options 'zoom' 2>/dev/null || true
  echo "wallpaper-agentos apply ($mode) done"
else
  echo "wallpaper-agentos apply skipped (custom wallpaper kept; use: apply.sh force)"
fi
