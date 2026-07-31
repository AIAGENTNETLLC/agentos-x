#!/usr/bin/env bash
# Install AgentOS desktop top-bar leading control (GNOME Shell extension).
# Desktop session only — not greeter.
set -euo pipefail

ROOTFS="${ROOTFS:-}"
R() { if [ -n "$ROOTFS" ]; then echo "$ROOTFS$1"; else echo "$1"; fi; }

SELF="$(cd "$(dirname "$0")" && pwd)"
SRC="$(cd "$SELF/.." && pwd)"
EXT_SRC="$SRC/gnome-shell/extensions/agentos-panel-leading@agentnet.ink"
UUID="agentos-panel-leading@agentnet.ink"
EXT_DST="$(R /usr/share/gnome-shell/extensions/$UUID)"

if [ ! -d "$EXT_SRC" ]; then
  echo "install-panel-leading: missing $EXT_SRC" >&2
  exit 1
fi

mkdir -p "$EXT_DST"
install -m 644 "$EXT_SRC/metadata.json" "$EXT_DST/metadata.json"
install -m 644 "$EXT_SRC/extension.js" "$EXT_DST/extension.js"
install -m 644 "$EXT_SRC/stylesheet.css" "$EXT_DST/stylesheet.css"
echo "  OK installed $EXT_DST"

# Enable for live agentx if session bus available (non-fatal)
enable_for_user() {
  local user="$1"
  local uid bus cur next
  uid="$(id -u "$user" 2>/dev/null)" || return 0
  bus="unix:path=/run/user/${uid}/bus"
  [ -S "/run/user/${uid}/bus" ] || return 0
  sudo -u "$user" env DBUS_SESSION_BUS_ADDRESS="$bus" XDG_RUNTIME_DIR="/run/user/${uid}" \
    gnome-extensions enable "$UUID" 2>/dev/null && {
      echo "  OK gnome-extensions enable $UUID ($user)"
      return 0
    }
  cur="$(sudo -u "$user" env DBUS_SESSION_BUS_ADDRESS="$bus" XDG_RUNTIME_DIR="/run/user/${uid}" \
    gsettings get org.gnome.shell enabled-extensions 2>/dev/null || echo "@as []")"
  next="$(UUID="$UUID" CUR="$cur" python3 - <<'PY'
import ast, os, re
raw=os.environ.get("CUR","").strip()
uid=os.environ["UUID"]
try:
    arr=list(ast.literal_eval(raw))
except Exception:
    arr=[]
if uid not in arr:
    arr.append(uid)
print("[" + ", ".join("'" + x + "'" for x in arr) + "]")
PY
)"
  sudo -u "$user" env DBUS_SESSION_BUS_ADDRESS="$bus" XDG_RUNTIME_DIR="/run/user/${uid}" \
    gsettings set org.gnome.shell enabled-extensions "$next" 2>/dev/null || true
  echo "  OK gsettings enable attempt $UUID ($user)"
}

if [ -z "$ROOTFS" ]; then
  enable_for_user agentx || true
fi
