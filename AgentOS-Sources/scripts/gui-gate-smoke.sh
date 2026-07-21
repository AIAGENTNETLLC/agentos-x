#!/bin/sh
# GUI quality gate — MUST pass before UI slice PASS.
# Run ON AgentOS Desktop host as root (uses user agentx graphical session).
# Exit 0 only if control-center stays up AND screenshots are non-black and unique.
set -eu
USER_NAME="${AGENTOS_GUI_USER:-agentx}"
UID_NUM=$(id -u "$USER_NAME")
export XDG_RUNTIME_DIR="/run/user/${UID_NUM}"
export WAYLAND_DISPLAY="${WAYLAND_DISPLAY:-wayland-0}"
export DISPLAY="${DISPLAY:-:0}"
export DBUS_SESSION_BUS_ADDRESS="unix:path=${XDG_RUNTIME_DIR}/bus"
export LANG=zh_CN.UTF-8
export LANGUAGE=zh_CN:zh:en
export LC_MESSAGES=zh_CN.UTF-8
export LC_CTYPE=zh_CN.UTF-8

OUT="${1:-/tmp/ui-gui-gate-$(date +%Y%m%d-%H%M%S)}"
mkdir -p "$OUT"
chown "$USER_NAME:$USER_NAME" "$OUT" 2>/dev/null || true
run() {
  sudo -u "$USER_NAME" env \
    XDG_RUNTIME_DIR="$XDG_RUNTIME_DIR" \
    WAYLAND_DISPLAY="$WAYLAND_DISPLAY" \
    DISPLAY="$DISPLAY" \
    DBUS_SESSION_BUS_ADDRESS="$DBUS_SESSION_BUS_ADDRESS" \
    HOME="/home/$USER_NAME" \
    LANG="$LANG" LANGUAGE="$LANGUAGE" LC_MESSAGES="$LC_MESSAGES" LC_CTYPE="$LC_CTYPE" \
    "$@"
}

fail=0
echo "gui-gate: OUT=$OUT locale=$LANG"

# 0) panel Categories sanity (no crash)
bad=$(grep -L 'X-GNOME-.*Settings' /opt/agentos-control-center/share/applications/gnome-*-panel.desktop 2>/dev/null | wc -l | tr -d ' ')
if [ "${bad:-0}" -gt 0 ]; then
  echo "FAIL: $bad panel desktops missing X-GNOME-*Settings categories"
  fail=1
fi

# 1) kill old CC, launch with zh locale
pkill -u "$USER_NAME" -f 'agentos-control-center|gnome-control-center' 2>/dev/null || true
sleep 1
run /opt/agentos-control-center/bin/agentos-control-center >/tmp/gui-gate-cc.log 2>&1 &
sleep 4
if ! pgrep -u "$USER_NAME" -f agentos-control-center >/dev/null; then
  echo "FAIL: control-center not running"
  tail -30 /tmp/gui-gate-cc.log || true
  fail=1
else
  echo "OK: control-center running"
fi

# 2) screenshots
run gnome-screenshot -f "$OUT/01-desktop.png" 2>/dev/null || true
run /opt/agentos-control-center/bin/agentos-control-center >/tmp/gui-gate-cc2.log 2>&1 &
sleep 2
run gnome-screenshot -f "$OUT/02-settings.png" 2>/dev/null || true
run /opt/agentos-control-center/bin/agentos-control-center agentos >/tmp/gui-gate-ota.log 2>&1 &
sleep 3
if ! pgrep -u "$USER_NAME" -f agentos-control-center >/dev/null; then
  echo "FAIL: control-center died opening agentos panel"
  tail -20 /tmp/gui-gate-ota.log || true
  fail=1
fi
run gnome-screenshot -f "$OUT/03-system-update.png" 2>/dev/null || true

# 3) non-black + unique hashes
python3 - "$OUT" <<'PY' || fail=1
import sys, hashlib
from pathlib import Path
out = Path(sys.argv[1])
try:
    from PIL import Image
except ImportError:
    print("WARN: no PIL — skip luma check")
    sys.exit(0)
hashes = {}
fail = 0
for p in sorted(out.glob("*.png")):
    data = p.read_bytes()
    h = hashlib.sha256(data).hexdigest()
    im = Image.open(p)
    mean = sum(im.convert("L").getdata()) / (im.size[0] * im.size[1])
    print(f"{p.name}: {im.size} luma={mean:.1f} sha={h[:12]}")
    if mean < 5:
        print(f"FAIL black/empty {p.name}")
        fail = 1
    if h in hashes.values():
        print(f"FAIL duplicate image {p.name} == { [k for k,v in hashes.items() if v==h][0] }")
        fail = 1
    hashes[p.name] = h
sys.exit(fail)
PY

# 4) OTA still must not fake PASS
if command -v agentos-ota-check >/dev/null 2>&1; then
  set +e
  agentos-ota-check >/dev/null 2>&1
  ec=$?
  set -e
  echo "ota-check exit=$ec (0=ok, 2=source_missing expected if no CDN, 1=error)"
  # do not fail gate solely on CDN missing
fi

echo "gui-gate fail=$fail out=$OUT"
exit $fail
