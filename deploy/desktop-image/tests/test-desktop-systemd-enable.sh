#!/usr/bin/env bash
# Unit tests for assert-desktop-systemd-enable.sh (no root, stub rootfs)
set -euo pipefail
SELF="$(cd "$(dirname "$0")" && pwd)"
ASSERT="$SELF/../assert-desktop-systemd-enable.sh"
[ -x "$ASSERT" ] || chmod +x "$ASSERT"
[ -f "$ASSERT" ] || { echo "missing $ASSERT" >&2; exit 1; }

WORK="${TMPDIR:-/tmp}/agentos-systemd-assert-test-$$"
cleanup() { rm -rf "$WORK"; }
trap cleanup EXIT
rm -rf "$WORK"
mkdir -p "$WORK/root" \
  "$WORK/root/etc/systemd/system" \
  "$WORK/root/lib/systemd/system" \
  "$WORK/root/etc/systemd/system/multi-user.target.wants" \
  "$WORK/root/etc/systemd/system/graphical.target.wants"

for u in NetworkManager.service agentx-daemon.service agentx-api.service multi-user.target graphical.target; do
  cat >"$WORK/root/lib/systemd/system/$u" <<EOF
[Unit]
Description=stub $u
[Service]
Type=oneshot
ExecStart=/bin/true
[Install]
WantedBy=multi-user.target
EOF
done
cat >"$WORK/root/lib/systemd/system/gdm.service" <<'EOF'
[Unit]
Description=GDM
[Service]
Type=simple
ExecStart=/bin/true
[Install]
WantedBy=graphical.target
EOF
cp "$WORK/root/lib/systemd/system/agentx-daemon.service" "$WORK/root/etc/systemd/system/"
cp "$WORK/root/lib/systemd/system/agentx-api.service" "$WORK/root/etc/systemd/system/"

pass=0
fail=0
check() {
  local name="$1" ec_expect="$2"
  shift 2
  set +e
  "$@" >/dev/null 2>&1
  local ec=$?
  set -e
  if [ "$ec" -eq "$ec_expect" ]; then
    echo "PASS $name (exit $ec)"
    pass=$((pass + 1))
  else
    echo "FAIL $name (exit $ec want $ec_expect)" >&2
    fail=$((fail + 1))
  fi
}

check "assert fails without wants" 1 env ROOTFS="$WORK/root" bash "$ASSERT" assert
check "enable+assert succeeds" 0 env ROOTFS="$WORK/root" bash "$ASSERT" enable
# break daemon wants
rm -f "$WORK/root/etc/systemd/system/multi-user.target.wants/agentx-daemon.service"
check "assert fails when agentx-daemon wants missing" 1 env ROOTFS="$WORK/root" bash "$ASSERT" assert

# shell rev gate (same sed as preflight / desktop-base)
_shell_rev_of() { printf '%s' "$1" | sed -n 's/.*+agentos\.\([0-9][0-9]*\).*/\1/p' | head -1; }
MIN=5
r=$(_shell_rev_of "agentos-mutter_x+agentos.4.deb")
[ "$r" = "4" ] && [ "$r" -lt "$MIN" ] && echo "PASS weak rev.4 rejected" && pass=$((pass+1)) || { echo FAIL rev4; fail=$((fail+1)); }
r=$(_shell_rev_of "agentos-gnome-shell_x+agentos.5.deb")
[ "$r" = "5" ] && [ "$r" -ge "$MIN" ] && echo "PASS rev.5 accepted" && pass=$((pass+1)) || { echo FAIL rev5; fail=$((fail+1)); }

# mksquashfs only -e boot (command lines, ignore comments)
BUILD="$SELF/../build-desktop-iso.sh"
mk_cmd=$(grep -E '^\s*(sudo )?mksquashfs' -A3 "$BUILD" | tr '\n' ' ')
echo "mksquashfs_cmd_fragment: $mk_cmd"
if printf '%s' "$mk_cmd" | grep -q -- '-e boot' \
  && ! printf '%s' "$mk_cmd" | grep -Eq -- '-e proc|-e sys|-e dev|-e run'; then
  echo "PASS mksquashfs only -e boot"
  pass=$((pass + 1))
else
  echo "FAIL mksquashfs excludes" >&2
  fail=$((fail + 1))
fi

# required enables not soft-skipped (agentx-api excluded — web console removed)
if ! grep -E 'systemctl enable (NetworkManager|agentx-daemon)\.service \|\| true' "$BUILD" \
  && ! grep -E 'enable gdm\.service 2>/dev/null \|\| systemctl enable gdm3\.service 2>/dev/null \|\| true' "$BUILD"; then
  echo "PASS no required enable soft-skip"
  pass=$((pass + 1))
else
  echo "FAIL soft-skip still present" >&2
  fail=$((fail + 1))
fi

# install-to-disk wires assert
INST="$SELF/../install-to-disk.sh"
if grep -q 'assert-desktop-systemd-enable' "$INST"; then
  echo "PASS install-to-disk wires systemd assert"
  pass=$((pass + 1))
else
  echo "FAIL install-to-disk missing assert" >&2
  fail=$((fail + 1))
fi

# receipt after self-check + flock + partial
BUILD="$SELF/../build-desktop-iso.sh"
sc=$(grep -n '自检（禁止 COSMIC' "$BUILD" | head -1 | cut -d: -f1)
rc=$(grep -n 'ISO_RECEIPT_PASS' "$BUILD" | head -1 | cut -d: -f1)
if [ -n "$sc" ] && [ -n "$rc" ] && [ "$sc" -lt "$rc" ]; then
  echo "PASS self-check line $sc before receipt line $rc"
  pass=$((pass + 1))
else
  echo "FAIL receipt order sc=$sc rc=$rc" >&2
  fail=$((fail + 1))
fi
if grep -q 'flock -n' "$BUILD" && grep -q '\.partial' "$BUILD"; then
  echo "PASS flock + partial promote"
  pass=$((pass + 1))
else
  echo "FAIL missing flock/partial" >&2
  fail=$((fail + 1))
fi
if grep -q 'self-check failed — discard partial' "$BUILD"; then
  echo "PASS self-check fail discards partial/receipt"
  pass=$((pass + 1))
else
  echo "FAIL self-check fail does not discard" >&2
  fail=$((fail + 1))
fi

# data-disk workspace + shared apt cache are mandatory acceleration paths
if grep -q 'WORK_DIR="${WORK_DIR:-/srv/agentnet-data/iso-bake/work/desktop}"' "$BUILD" \
  && grep -q 'ISO_OUT:-/srv/agentnet-data/iso-bake/out/agentos-x-desktop.iso' "$BUILD"; then
  echo "PASS data-disk workspace defaults"
  pass=$((pass + 1))
else
  echo "FAIL Desktop workspace defaults are not on data disk" >&2
  fail=$((fail + 1))
fi
if grep -q -- '--cache-dir="$AGENTOS_APT_ARCHIVES"' "$BUILD"; then
  echo "PASS Desktop debootstrap shared cache-dir"
  pass=$((pass + 1))
else
  echo "FAIL Desktop debootstrap missing shared cache-dir" >&2
  fail=$((fail + 1))
fi
PREFLIGHT="$SELF/../../gates/preflight-desktop-iso-bake.sh"
if grep -q 'shared apt A+C pool ready' "$PREFLIGHT" \
  && grep -q 'shared apt A+C pool empty' "$PREFLIGHT"; then
  echo "PASS preflight enforces seeded A+C pool"
  pass=$((pass + 1))
else
  echo "FAIL preflight missing A+C seed gate" >&2
  fail=$((fail + 1))
fi

echo "SUMMARY pass=$pass fail=$fail"
[ "$fail" -eq 0 ]
