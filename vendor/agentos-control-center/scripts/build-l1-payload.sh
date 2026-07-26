#!/usr/bin/env bash
# Build true L1 agentos-control-center (meson) and stage OTA control-center payload.
# Run on 宇 host (or any Linux with GCC 46 deps). Does NOT install to live /opt.
#
# Usage:
#   bash scripts/build-l1-payload.sh
# Env:
#   WORK_ROOT  default /srv/agentnet-data/ws/agentos-cc-build
#   UPSTREAM   default $WORK_ROOT/gnome-control-center-46.0.1
#   OUT_PAYLOAD default $WORK_ROOT/control-center-L1-payload.tar.gz
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
WORK_ROOT="${WORK_ROOT:-/srv/agentnet-data/ws/agentos-cc-build}"
UPSTREAM="${UPSTREAM:-$WORK_ROOT/gnome-control-center-46.0.1}"
SRC="$WORK_ROOT/agentos-control-center-src"
BUILD="$WORK_ROOT/build-l1"
STAGE="$WORK_ROOT/stage-l1"
OUT_PAYLOAD="${OUT_PAYLOAD:-$WORK_ROOT/control-center-L1-payload.tar.gz}"
PREFIX="/opt/agentos-control-center"
TIP="$(git -C "$ROOT" rev-parse HEAD 2>/dev/null || echo unknown)"
SHORT="$(git -C "$ROOT" rev-parse --short HEAD 2>/dev/null || echo unknown)"

if [ ! -f "$UPSTREAM/meson.build" ]; then
  echo "ERR: upstream missing at $UPSTREAM — run fetch-upstream-46.0.1.sh first" >&2
  exit 1
fi

echo "==> clean source tree from upstream"
rm -rf "$SRC" "$BUILD" "$STAGE"
mkdir -p "$WORK_ROOT"
rsync -a --delete \
  --exclude build --exclude .git \
  "$UPSTREAM/" "$SRC/"

echo "==> apply AgentOS overlay"
bash "$ROOT/scripts/apply-agentos-overlay.sh" "$SRC"

# Fix desktop categories (must be X-GNOME-PersonalizationSettings for top-level sidebar)
DESK="$SRC/panels/agentos/gnome-agentos-panel.desktop"
if [ -f "$DESK" ]; then
  sed -i \
    -e 's/^Categories=.*/Categories=GNOME;GTK;Settings;DesktopSettings;X-GNOME-Settings-Panel;X-GNOME-PersonalizationSettings;/' \
    -e 's|^Exec=.*|Exec=agentos-control-center agentos|' \
    "$DESK"
fi
# meson expects .desktop.in for i18n merge in other panels; agentos install_data uses plain desktop — OK

echo "==> register agentos in panels/meson.build"
if ! grep -q "'agentos'" "$SRC/panels/meson.build"; then
  # insert after multitasking in panels array
  python3 - <<'PY' "$SRC/panels/meson.build"
import sys
from pathlib import Path
p = Path(sys.argv[1])
t = p.read_text()
if "'agentos'" in t:
    raise SystemExit(0)
old = "  'multitasking',\n"
new = "  'multitasking',\n  'agentos',\n"
if old not in t:
    raise SystemExit("cannot find multitasking entry in panels/meson.build")
p.write_text(t.replace(old, new, 1))
print("panels/meson.build: agentos added")
PY
fi

echo "==> register agentos in shell/cc-panel-loader.c"
python3 - <<'PY' "$SRC/shell/cc-panel-loader.c"
import sys
from pathlib import Path
p = Path(sys.argv[1])
t = p.read_text()
if "cc_agentos_panel_get_type" in t:
    print("loader already has agentos")
    raise SystemExit(0)
# extern declaration
needle = "extern GType cc_applications_panel_get_type (void);"
insert = "extern GType cc_agentos_panel_get_type (void);\n" + needle
if needle not in t:
    raise SystemExit("extern block not found")
t = t.replace(needle, insert, 1)
# PANEL_TYPE entry at start of default_panels
needle2 = '  PANEL_TYPE("applications",     cc_applications_panel_get_type,         NULL),'
insert2 = '  PANEL_TYPE("agentos",          cc_agentos_panel_get_type,              NULL),\n' + needle2
if needle2 not in t:
    raise SystemExit("PANEL_TYPE applications not found")
t = t.replace(needle2, insert2, 1)
p.write_text(t)
print("cc-panel-loader.c: agentos registered")
PY

echo "==> rename shell binary → agentos-control-center"
python3 - <<'PY' "$SRC/shell/meson.build"
import sys
from pathlib import Path
p = Path(sys.argv[1])
t = p.read_text()
# executable( meson.project_name(), … ) → agentos-control-center
t2 = t.replace(
    "executable(\n  meson.project_name(),",
    "executable(\n  'agentos-control-center',",
    1,
)
if t2 == t:
    # alternate formatting
    t2 = t.replace("executable(\n  meson.project_name()", "executable(\n  'agentos-control-center'", 1)
if t2 == t:
    raise SystemExit("failed to rename executable in shell/meson.build")
p.write_text(t2)
print("shell/meson.build: binary name agentos-control-center")
PY

echo "==> panel_order: put agentos near top (sidebar 系统更新 visible)"
python3 - <<'PY' "$SRC/shell/cc-panel-list.c"
import sys
from pathlib import Path
p = Path(sys.argv[1])
t = p.read_text()
if '"agentos"' in t and "panel_order" in t:
    # already patched?
    if '  "agentos",\n' in t.split("panel_order")[1][:800]:
        print("panel_order already has agentos")
        raise SystemExit(0)
needle = '''static const gchar * const panel_order[] = {
  /* Main page */
  "wifi",
  "network",
  "wwan",
  "mobile-broadband",
  "bluetooth",

  "separator",
'''
insert = '''static const gchar * const panel_order[] = {
  /* Main page */
  "wifi",
  "network",
  "wwan",
  "mobile-broadband",
  "bluetooth",

  "agentos",  /* AgentOS System Update — top-level, never fold into system hub */

  "separator",
'''
if needle not in t:
    raise SystemExit("panel_order block not found")
p.write_text(t.replace(needle, insert, 1))
print("cc-panel-list.c: agentos in panel_order")
PY

# DO NOT rewrite cc-system-panel.c — the shell-helper OTA embed caused button
# failures (widgets missing from .ui template → NULL → silent no-response).
# OTA UI lives in the separate cc-agentos-panel.c (D-Bus, no shell spawn).
# The system panel stays as the original GNOME 46 system panel.
echo "==> keep panels/system/cc-system-panel.c as upstream (OTA = cc-agentos-panel only)"
# Legacy embed block (cc-system-panel.c shell-helper OTA) REMOVED in v2.2 — do not re-add.

# Ensure agentos meson also appends panels_list like others (harmless if unused)
if ! grep -q 'panels_list' "$SRC/panels/agentos/meson.build"; then
  sed -i "1a panels_list += cappletname" "$SRC/panels/agentos/meson.build" || true
fi

echo "==> meson setup (prefix=$PREFIX)"
mkdir -p "$BUILD"
cd "$BUILD"
# privileged_group=sudo on Ubuntu; disable snap/tests for simpler deps
meson setup "$SRC" \
  --prefix="$PREFIX" \
  -Dprivileged_group=sudo \
  -Dsnap=false \
  -Dtests=false \
  -Dmalcontent=false \
  -Ddocumentation=false \
  2>&1 | tail -40

echo "==> ninja"
ninja -C "$BUILD" 2>&1 | tail -50

echo "==> DESTDIR install (NOT live /opt)"
rm -rf "$STAGE"
mkdir -p "$STAGE"
DESTDIR="$STAGE" ninja -C "$BUILD" install 2>&1 | tail -30

BIN="$STAGE$PREFIX/bin/agentos-control-center"
if [ ! -x "$BIN" ]; then
  # fallback if binary landed as gnome-control-center
  if [ -x "$STAGE$PREFIX/bin/gnome-control-center" ]; then
    mkdir -p "$(dirname "$BIN")"
    mv "$STAGE$PREFIX/bin/gnome-control-center" "$BIN"
  else
    echo "ERR: binary missing after install" >&2
    find "$STAGE$PREFIX" -type f -name '*control-center*' | head
    exit 1
  fi
fi

SHA=$(sha256sum "$BIN" | awk '{print $1}')
echo "B7 binary sha256=$SHA"

# stage payload layout control-center/{opt,META,usr}
PAY="$WORK_ROOT/payload-layout"
rm -rf "$PAY"
mkdir -p "$PAY/control-center/opt" "$PAY/control-center/usr/local/bin"
rsync -a "$STAGE$PREFIX/" "$PAY/control-center/opt/agentos-control-center/"
# wrappers
cat >"$PAY/control-center/usr/local/bin/agentos-control-center" <<'W'
#!/bin/bash
export XDG_DATA_DIRS="/opt/agentos-control-center/share:${XDG_DATA_DIRS:-/usr/local/share:/usr/share}"
exec /opt/agentos-control-center/bin/agentos-control-center "$@"
W
cat >"$PAY/control-center/usr/local/bin/agentos-settings" <<'W'
#!/bin/bash
export XDG_DATA_DIRS="/opt/agentos-control-center/share:${XDG_DATA_DIRS:-/usr/local/share:/usr/share}"
exec /opt/agentos-control-center/bin/agentos-control-center "$@"
W
chmod 755 "$PAY/control-center/usr/local/bin/"*

python3 - <<PY
import json, pathlib
meta = {
  "product": "agentos-control-center",
  "sha256": "$SHA",
  "install_prefix": "$PREFIX",
  "binary": "$PREFIX/bin/agentos-control-center",
  "u4_claim": "L1_meson_rebuild",
  "b7s": {
    "repo": "agentos-x",
    "path": "vendor/agentos-control-center",
    "tip": "$TIP",
    "tip_short": "$SHORT",
    "upstream": "gnome-control-center-46.0.1",
    "status": "full-meson-elf-rebuild"
  },
  "notes": "L1 meson rebuild: vendor overlay + independent agentos panel (D-Bus). System panel kept upstream (no shell-helper embed). No web console."
}
pathlib.Path("$PAY/control-center/META.json").write_text(json.dumps(meta, indent=2, ensure_ascii=False) + "\n")
print(meta)
PY

tar -C "$PAY" -czf "$OUT_PAYLOAD" control-center
echo "OUT_PAYLOAD=$OUT_PAYLOAD"
sha256sum "$OUT_PAYLOAD"
echo "B7=$SHA"
echo "BUILD_L1_OK"
