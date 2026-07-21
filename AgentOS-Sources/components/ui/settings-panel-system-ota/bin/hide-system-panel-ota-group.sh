#!/bin/sh
# Hide residual OTA group on Settings → 系统 (check / 立即升级).
# Sole human entry = sidebar「系统更新」(agentos panel).
# Strategy:
#   1) If binary already has visible=False (overlay bake) → OK
#   2) Else same-length gresource UI patch inside control-center ELF
# Prefer next OTA rebuild using overlay/cc-system-panel.ui (all visible=False).
set -eu
BIN="${AGENTOS_CC_BIN:-/opt/agentos-control-center/bin/agentos-control-center}"
if [ "$(id -u)" -ne 0 ]; then
  echo "hide-system-panel-ota-group: need root" >&2
  exit 1
fi
if [ ! -x "$BIN" ]; then
  echo "hide-system-panel-ota-group: skip (no $BIN)"
  exit 0
fi
if ! command -v gresource >/dev/null 2>&1 || ! command -v python3 >/dev/null 2>&1; then
  echo "hide-system-panel-ota-group: skip (need gresource+python3)"
  exit 0
fi

export AGENTOS_CC_BIN="$BIN"
python3 - <<'PY'
import hashlib
import os
import re
import subprocess
import sys
from pathlib import Path

bin_path = Path(os.environ["AGENTOS_CC_BIN"])
res = "/org/gnome/control-center/system/cc-system-panel.ui"
try:
    ui = subprocess.check_output(["gresource", "extract", str(bin_path), res])
except subprocess.CalledProcessError as e:
    print(f"skip: cannot extract {res}: {e}")
    sys.exit(0)

orig = ui
text = ui.decode("utf-8", errors="replace")

def already_hidden(t: str) -> bool:
    # group missing, or group marked invisible
    if 'id="agentos_ota_group"' not in t:
        return True
    m = re.search(
        r'id="agentos_ota_group"[^>]*>\s*<property name="visible">False</property>',
        t,
        re.S,
    )
    return m is not None

if already_hidden(text):
    print("OK: System panel OTA group already hidden (or absent)")
    sys.exit(0)

if 'id="agentos_ota_group"' not in text:
    print("OK: no agentos_ota_group in system panel")
    sys.exit(0)

# Insert visible=False right after open tag of group + widgets
replacements = [
    (
        'id="agentos_ota_group">',
        'id="agentos_ota_group"><property name="visible">False</property>',
    ),
    (
        'id="agentos_ota_status_row">',
        'id="agentos_ota_status_row"><property name="visible">False</property>',
    ),
    (
        'id="agentos_ota_check_button">',
        'id="agentos_ota_check_button"><property name="visible">False</property>',
    ),
    (
        'id="agentos_ota_apply_button">',
        'id="agentos_ota_apply_button"><property name="visible">False</property>',
    ),
]

new_text = text
for needle, insert in replacements:
    if needle in new_text and insert not in new_text:
        new_text = new_text.replace(needle, insert, 1)

new = new_text.encode("utf-8")
if len(new) == len(orig) and new != orig:
    pass  # perfect
elif len(new) > len(orig):
    # Trim filler from title/description properties to reclaim bytes
    over = len(new) - len(orig)
    # Prefer shortening the (now-hidden) group title
    def shrink_once(s: str, n: int) -> str:
        # remove n UTF-8-safe chars from first matching property
        for prop in ("title", "subtitle", "description"):
            pat = re.compile(
                rf'(<property name="{prop}"[^>]*>)([^<]*)(</property>)',
                re.S,
            )

            def repl(m: re.Match) -> str:
                nonlocal n
                if n <= 0:
                    return m.group(0)
                body = m.group(2)
                b = body.encode("utf-8")
                if len(b) <= n:
                    n -= len(b)
                    return m.group(1) + m.group(3)
                # drop trailing bytes
                cut = b[: max(0, len(b) - n)]
                # avoid partial multibyte
                while cut and (cut[-1] & 0xC0) == 0x80:
                    cut = cut[:-1]
                n = 0
                return m.group(1) + cut.decode("utf-8", "ignore") + m.group(3)

            s2, c = pat.subn(repl, s, count=1)
            if c:
                return s2
        # last resort: strip spaces
        return s.replace(" ", "", n)

    guard = 0
    while len(new) > len(orig) and guard < 64:
        need = len(new) - len(orig)
        new_text = shrink_once(new_text, need)
        new = new_text.encode("utf-8")
        guard += 1
elif len(new) < len(orig):
    pad = len(orig) - len(new)
    # pad before closing interface
    marker = b"</interface>"
    if marker in new:
        new = new.replace(marker, b" " * pad + marker, 1)
    else:
        new = new + b" " * pad

if len(new) != len(orig):
    print(
        f"WARN: length mismatch after patch ({len(new)}!={len(orig)}); "
        "rebuild control-center with overlay/cc-system-panel.ui"
    )
    sys.exit(0)

data = bin_path.read_bytes()
if orig not in data:
    print(
        "WARN: UI blob not found as contiguous bytes in ELF "
        "(compressed or layout changed); rebuild control-center from overlay"
    )
    sys.exit(0)

bak = Path(str(bin_path) + ".bak-pre-hide-ota")
if not bak.exists():
    bak.write_bytes(data)
    print(f"backup → {bak}")

out = data.replace(orig, new, 1)
tmp = Path("/tmp/agentos-cc-hide-ota.bin")
tmp.write_bytes(out)
print("patched", hashlib.sha256(out).hexdigest()[:16])
sys.exit(0)
PY
rc=$?
if [ -f /tmp/agentos-cc-hide-ota.bin ]; then
  install -m 755 /tmp/agentos-cc-hide-ota.bin "$BIN"
  rm -f /tmp/agentos-cc-hide-ota.bin
  echo "OK: hid System-panel OTA group on $BIN"
  echo "    sole human entry = Settings sidebar「系统更新」(agentos)"
fi
exit 0
