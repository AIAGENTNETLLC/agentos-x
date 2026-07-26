#!/bin/sh
# Install all AgentOS UI meta-lib components from this tree (root).
# Usage: sudo bash scripts/install-all-ui.sh
# Does not run CDN OTA. System update remains signed OTA only.
# Hard gate: product shell stack must already be installed (not stock Ubuntu shell alone).
# Component install failure = hard fail (AGENTOS_UI_SOFT=1 only for emergency soft).
set -eu
ROOT="$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)"
UI="$ROOT/components/ui"
if [ "$(id -u)" -ne 0 ]; then
  echo "install-all-ui: need root" >&2
  exit 1
fi
echo "install-all-ui from $UI"

# ── Assert product shell (agentos-mutter + agentos-gnome-shell) ─────────────
assert_pkg() {
  name="$1"
  if command -v dpkg-query >/dev/null 2>&1; then
    if dpkg-query -W -f='${Status}' "$name" 2>/dev/null | grep -q 'install ok installed'; then
      echo "  OK shell pkg: $name"
      return 0
    fi
  fi
  for stamp in \
    /usr/share/agentos-x/shell-stack/product \
    /usr/share/agentos-x/shell-stack/product-shell \
    /usr/share/agentos-x/shell-stack/"$name"
  do
    if [ -f "$stamp" ]; then
      echo "  OK shell stamp: $stamp"
      return 0
    fi
  done
  return 1
}
if [ "${AGENTOS_UI_SKIP_SHELL_ASSERT:-0}" = "1" ]; then
  echo "WARN: AGENTOS_UI_SKIP_SHELL_ASSERT=1 — skipping mutter/gnome-shell assert (dev only)"
else
  miss=0
  assert_pkg agentos-mutter || { echo "FAIL: agentos-mutter not installed (product shell required before UI)" >&2; miss=1; }
  assert_pkg agentos-gnome-shell || { echo "FAIL: agentos-gnome-shell not installed (product shell required before UI)" >&2; miss=1; }
  if [ "$miss" -ne 0 ]; then
    echo "install-all-ui: refuse install on stock bootstrap shell. Install agentos-shell-stack debs first." >&2
    echo "  pack: vendor/agentos-shell-stack/scripts/pack-agentos-shell-stack.sh" >&2
    echo "  apply: deploy/ota/apply-shell-stack-from-pool.sh" >&2
    exit 2
  fi
fi

# Order: shell-chrome last. settings-panel-system-ota RETIRED v2.2
# (system update → deploy/ota/system-update-entry + UpdateManager D-Bus).
ORDER="
theme-yaru-agentos
wallpaper-agentos
window-chrome-gtk
settings-shell
system-notify
files-nautilus
terminal-gnome
icon-kit
app-entry-kit
applications-browser
software-manager
agentx-llm-config
dock-agentos
shell-chrome-gnome
"

SOFT="${AGENTOS_UI_SOFT:-0}"
fail=0
for c in $ORDER; do
  inst="$UI/$c/install.sh"
  if [ ! -f "$inst" ]; then
    echo "FAIL $c: missing install.sh (ORDER required)" >&2
    fail=1
    if [ "$SOFT" != "1" ]; then
      exit 3
    fi
    continue
  fi
  echo "=== $c ==="
  chmod +x "$inst" 2>/dev/null || true
  if sh "$inst"; then
    echo "  OK $c"
  else
    echo "FAIL $c install failed (exit non-zero)" >&2
    fail=1
    if [ "$SOFT" != "1" ]; then
      exit 4
    fi
    echo "WARN $c soft-continued (AGENTOS_UI_SOFT=1)" >&2
  fi
done

# Final assert: product HTML Talk shells must not remain openable
for bad in \
  /opt/agentx/web/agentx.html \
  /opt/agentx/web/talk.html \
  /usr/share/agentos-x/web/agentx.html \
  /usr/share/agentos-x/web/talk.html
do
  if [ -f "$bad" ]; then
    mv -f "$bad" "${bad}.forbidden-by-agentos" 2>/dev/null || rm -f "$bad" 2>/dev/null || true
    echo "install-all-ui: stripped $bad"
  fi
done

if [ "$fail" -ne 0 ]; then
  echo "install-all-ui: COMPLETED WITH FAILURES (soft mode)" >&2
  exit 5
fi
echo "install-all-ui done (all ORDER components hard-pass)"
echo "Optional user session: agentos-apply-system-ui  or  bash $ROOT/scripts/apply-system-ui-desktop.sh"
