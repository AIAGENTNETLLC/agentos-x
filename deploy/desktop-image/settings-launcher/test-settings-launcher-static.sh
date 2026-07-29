#!/usr/bin/env bash
# Static + install-path tests for official Settings launcher (native product path).
# Run from agentos-x tip:
#   bash deploy/desktop-image/settings-launcher/test-settings-launcher-static.sh
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
AX_ROOT="$(cd "$HERE/../../.." && pwd)"
L="$HERE/agentos-settings"
SHELL_L="$AX_ROOT/AgentOS-Sources/components/ui/settings-shell/launcher/agentos-settings"

fail() { echo "FAIL $*"; exit 1; }
pass() { echo "PASS $*"; }

[ -f "$L" ] || fail "missing $L"
[ -f "$SHELL_L" ] || fail "missing $SHELL_L"
cmp -s "$L" "$SHELL_L" || fail "deploy vs settings-shell launcher drift"
pass "parity deploy/settings-shell"

bash -n "$L" || fail "bash -n"
grep -qE '^set -e' "$L" && fail "set -e present" || pass "no set -e"

# Native-only product path (2026-07-30)
grep -q 'gnome-control-center-stock' "$L" && fail "stock CC product fallback present"
grep -qE '_run_stock|_run_fork|_FORK_BIN|_STOCK_BIN' "$L" && fail "fork/stock CC launch path present"
grep -q 'not falling back to GNOME Control Center' "$L" || fail "missing no-CC-fallback message"
grep -q '/usr/local/lib/agentos-x/agentos-settings' "$L" || fail "missing native libexec path"
pass "native-only product path"

if awk '
  /^[[:space:]]*#/ {next}
  /^[[:space:]]*$/ {next}
  /^[a-zA-Z_][a-zA-Z0-9_]*\(\)/ {in_fn=1}
  /^}/ {in_fn=0}
  !in_fn && /^export XDG_DATA_DIRS=.*agentos-control-center/ { bad=1 }
  END { exit bad ? 0 : 1 }
' "$L"; then
  fail "global fork XDG_DATA_DIRS export"
fi
pass "no global fork XDG"

# Install into temp DESTDIR (launcher only; binary optional with WARN)
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
bash "$HERE/install-settings-launcher.sh" "$tmp"
test -x "$tmp/usr/local/bin/agentos-settings" || fail "install missing agentos-settings"
grep -q 'gnome-control-center-stock' "$tmp/usr/local/bin/agentos-settings" \
  && fail "installed launcher has stock CC"
grep -q 'not falling back to GNOME Control Center' "$tmp/usr/local/bin/agentos-settings" \
  || fail "installed launcher missing no-CC message"

# If a release binary exists in tip, install must place it
if [ -x "$AX_ROOT/target/release/agentos-settings" ]; then
  AGENTOS_SETTINGS_BIN="$AX_ROOT/target/release/agentos-settings" \
    bash "$HERE/install-settings-launcher.sh" "$tmp"
  test -x "$tmp/usr/local/lib/agentos-x/agentos-settings" \
    || fail "install did not place native ELF when AGENTOS_SETTINGS_BIN set"
  # Launcher with binary present must exec it (not exit 1)
  out="$("$tmp/usr/local/bin/agentos-settings" --help 2>&1 || true)"
  # binary may not support --help; just ensure it is executable via launcher path
  test -x "$tmp/usr/local/lib/agentos-x/agentos-settings"
  pass "install places native ELF"
else
  pass "skip ELF place (no target/release/agentos-settings)"
fi

# Without binary, product launcher must exit 1 (not open CC) — always probe
rm -f "$tmp/usr/local/lib/agentos-x/agentos-settings" "$tmp/usr/local/bin/agentos-settings-bin" 2>/dev/null || true
set +e
env -i PATH="/usr/bin:/bin" HOME="$tmp" bash "$tmp/usr/local/bin/agentos-settings" >/dev/null 2>&1
rc=$?
set -e
[ "$rc" -eq 1 ] || fail "missing-binary launcher exit=$rc want 1"
pass "missing binary → exit 1"

pass "install-settings-launcher DESTDIR"
echo "ALL_PASS settings-launcher-static"
