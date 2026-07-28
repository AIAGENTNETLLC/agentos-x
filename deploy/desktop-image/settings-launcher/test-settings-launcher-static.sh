#!/usr/bin/env bash
# Static + install-path tests for official Settings launcher (real shipped files).
# Run from agentos-x tip: bash deploy/desktop-image/settings-launcher/test-settings-launcher-static.sh
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
# settings-launcher → desktop-image → deploy → agentos-x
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
grep -q gnome-control-center-stock "$L" || fail "no stock fallback"
grep -q _ensure_gnome_desktop "$L" || fail "no gnome force"
grep -qE '_run_stock|_xdg_without_fork_share' "$L" || fail "no stock XDG strip"
grep -q 'CcDisplayPanel' "$L" || fail "no embedded-panel ELF probe (GNOME46)"
grep -q 'cc_display_panel' "$L" || fail "no cc_display_panel probe"
grep -q 'cc_agentos_panel\|CcAgentosPanel' "$L" || fail "no agentos system-update panel probe"
grep -q '系统更新' "$L" || fail "launcher must document 系统更新/fork-only"
if awk '
  /^[[:space:]]*#/ {next}
  /^[[:space:]]*$/ {next}
  /^_run_fork|^_run_stock|^_ensure|^_fork|^_xdg/ {in_fn=1}
  /^}/ {in_fn=0}
  !in_fn && /^export XDG_DATA_DIRS=.*agentos-control-center/ { bad=1 }
  END { exit bad ? 0 : 1 }
' "$L"; then
  fail "global fork XDG_DATA_DIRS export"
fi
pass "no global fork XDG"

# Drive real shipped helper by extracting and executing _xdg_without_fork_share
eval "$(sed -n '/^_xdg_without_fork_share()/,/^}/p' "$L")"
export XDG_DATA_DIRS="/opt/agentos-control-center/share:/usr/local/share:/usr/share"
got="$(_xdg_without_fork_share)"
case "$got" in
  *agentos-control-center*) fail "strip left fork share: $got" ;;
esac
[ "$got" = "/usr/local/share:/usr/share" ] || fail "unexpected strip result: $got"
pass "xdg strip drives shipped function"

# Real install script into temp DESTDIR
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
bash "$HERE/install-settings-launcher.sh" "$tmp"
test -x "$tmp/usr/local/bin/agentos-settings" || fail "install missing agentos-settings"
grep -q _run_stock "$tmp/usr/local/bin/agentos-settings" || fail "installed launcher missing _run_stock"
# thin aliases must not re-poison
if grep -q 'export XDG_DATA_DIRS' "$tmp/usr/local/bin/agentos-control-center" 2>/dev/null; then
  fail "alias agentos-control-center still exports XDG"
fi
if grep -q 'export XDG_DATA_DIRS' "$tmp/usr/local/bin/gnome-control-center" 2>/dev/null; then
  fail "alias gnome-control-center still exports XDG"
fi
pass "install-settings-launcher DESTDIR"

echo "ALL_PASS settings-launcher-static"
