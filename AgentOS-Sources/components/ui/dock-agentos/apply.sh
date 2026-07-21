#!/bin/sh
# Apply dock favorites + dash-to-dock defaults (user session).
set -e
HERE="$(cd "$(dirname "$0")" && pwd)"
# prefer installed tree
if [ -d /usr/share/agentos-x/ui/dock-agentos/defaults ]; then
  BASE=/usr/share/agentos-x/ui/dock-agentos
else
  BASE="$HERE"
fi
FAV="$BASE/defaults/favorites.json"
INI="$BASE/defaults/gsettings.ini"

if ! command -v gsettings >/dev/null 2>&1; then
  echo "NOTE: gsettings missing — dock apply skipped"
  exit 0
fi

mode="${1:-ensure}"
STAMP="${HOME}/.config/agentos-x/dock-defaults.applied"
if [ "$mode" = "ensure" ] && [ -f "$STAMP" ] && [ "${AGENTOS_FORCE_APPEARANCE:-0}" != "1" ]; then
  echo "dock-agentos: skip favorites/dock keys (user stamp $STAMP)"
  echo "dock-agentos apply done (ensure skip)"
  exit 0
fi

if [ -f "$FAV" ] && command -v python3 >/dev/null 2>&1; then
  python3 - "$FAV" <<'PY' || echo "NOTE: favorite-apps not writable in this session (may need desktop user dbus)"
import json, subprocess, sys
from pathlib import Path
fav = json.loads(Path(sys.argv[1]).read_text())
apps = fav.get("favorite_apps") or []
inner = ", ".join(f"'{a}'" for a in apps)
r = subprocess.run(["gsettings", "set", "org.gnome.shell", "favorite-apps", f"[{inner}]"], capture_output=True, text=True)
if r.returncode != 0:
    cur = subprocess.run(["gsettings", "get", "org.gnome.shell", "favorite-apps"], capture_output=True, text=True)
    print("favorites set rc=", r.returncode, "stderr=", (r.stderr or "").strip()[:120])
    print("favorites current=", (cur.stdout or "").strip())
    sys.exit(0)
print("favorites ok", apps)
PY
fi

if [ -f "$INI" ]; then
  schema=""
  while IFS= read -r line || [ -n "$line" ]; do
    case "$line" in ""|\#*) continue ;; \[*\]) schema=$(printf '%s' "$line" | sed 's/^\[//;s/\]$//'); continue ;; esac
    key=$(printf '%s' "$line" | cut -d= -f1)
    val=$(printf '%s' "$line" | cut -d= -f2-)
    [ -n "$schema" ] && [ -n "$key" ] || continue
    gsettings set "$schema" "$key" "$val" 2>/dev/null && echo "OK $schema $key" || echo "SKIP $schema $key"
  done < "$INI"
fi
mkdir -p "${HOME}/.config/agentos-x"
if [ ! -f "$STAMP" ]; then
  date -Iseconds >"$STAMP" 2>/dev/null || touch "$STAMP"
fi
echo "dock-agentos apply done"
