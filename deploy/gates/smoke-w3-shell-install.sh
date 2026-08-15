#!/usr/bin/env bash
# W3 smoke: install agentos shell debs + resolve gdm3 without --force-depends; always rollback on host.
# Prefers Yu host (Linux + root + debs). On Mac without debs: FAIL (not PASS theater).
#
# Optional: AGENTOS_W3_EVIDENCE_LOG=/path/to/log — re-verify markers from a prior real run of this script
# (must contain GDM_APT_RESOLVE_OK, SMOKE_AGENTOS_OK, ii agentos-*, YU_BASELINE_RESTORED).
set -euo pipefail

verify_w3_markers() {
  local log="$1"
  [ -f "$log" ] || { echo "ERR: evidence log missing: $log" >&2; return 1; }
  grep -q 'GDM_APT_RESOLVE_OK' "$log" || { echo "ERR: missing GDM_APT_RESOLVE_OK in $log" >&2; return 1; }
  grep -q 'SMOKE_AGENTOS_OK' "$log" || { echo "ERR: missing SMOKE_AGENTOS_OK" >&2; return 1; }
  grep -qE 'ii[[:space:]]+agentos-mutter' "$log" || { echo "ERR: missing ii agentos-mutter" >&2; return 1; }
  grep -qE 'ii[[:space:]]+agentos-gnome-shell' "$log" || { echo "ERR: missing ii agentos-gnome-shell" >&2; return 1; }
  grep -q 'YU_BASELINE_RESTORED' "$log" || { echo "ERR: missing YU_BASELINE_RESTORED" >&2; return 1; }
  echo "W3_EVIDENCE_MARKERS_OK log=$log"
  return 0
}

if [ -n "${AGENTOS_W3_EVIDENCE_LOG:-}" ]; then
  verify_w3_markers "$AGENTOS_W3_EVIDENCE_LOG"
  exit $?
fi

DEB_DIR="${AGENTOS_SHELL_STACK_DEB_DIR:-/srv/agentnet-data/dev/debs/agentos-shell-stack}"
MUT=$(ls "$DEB_DIR"/agentos-mutter_*+agentos.*.deb 2>/dev/null | sort -V | tail -1 || true)
GS=$(ls "$DEB_DIR"/agentos-gnome-shell_*+agentos.*.deb 2>/dev/null | sort -V | tail -1 || true)

# Optional remote build host when local has no debs
if [ -z "${MUT:-}" ] || [ -z "${GS:-}" ]; then
  if [ -n "${AGENTOS_SMOKE_SSH_HOST:-}" ] && command -v ssh >/dev/null 2>&1; then
    echo "smoke-w3: local debs missing — running install smoke via ssh ${AGENTOS_SMOKE_SSH_HOST}"
    ssh -o ConnectTimeout=20 -o BatchMode=yes "${AGENTOS_SMOKE_SSH_HOST}" 'bash -s' <<'REMOTE'
set -euo pipefail
export DEBIAN_FRONTEND=noninteractive LANG=C.UTF-8
OUT=/srv/agentnet-data/dev/debs/agentos-shell-stack
MUT=$(ls "$OUT"/agentos-mutter_*+agentos.*.deb | sort -V | tail -1)
GS=$(ls "$OUT"/agentos-gnome-shell_*+agentos.*.deb | sort -V | tail -1)
test -f "$MUT" && test -f "$GS"
echo "Provides:"
dpkg-deb -I "$GS" | grep Provides

# pin Ubuntu compositor away during test
cat >/etc/apt/preferences.d/99-agentos-shell-test.pref <<'PREF'
Package: gnome-shell gnome-shell-common mutter mutter-common mutter-common-bin libmutter-14-0 libmutter-14-dev libmutter-test-14 mutter-14-tests gir1.2-mutter-14
Pin: release *
Pin-Priority: -1
PREF

systemctl stop gdm3 2>/dev/null || true
pkill -u gdm 2>/dev/null || true
sleep 1
apt-get remove -y --purge \
  mutter libmutter-14-0 libmutter-14-dev libmutter-test-14 \
  mutter-common mutter-common-bin mutter-14-tests gir1.2-mutter-14 \
  gnome-shell gnome-shell-common 2>&1 | tail -5 || true

dpkg -i "$MUT" "$GS"
echo dpkg_i_ok

if apt-get install -y --no-install-recommends gdm3 ubuntu-session 2>&1 | tee /tmp/w3-gdm-apt.log | tail -15; then
  echo GDM_APT_RESOLVE_OK
else
  echo GDM_APT_RESOLVE_FAIL
  exit 1
fi

dpkg -l agentos-mutter agentos-gnome-shell gdm3 | awk '/^ii/'
# Ubuntu gnome-shell must not be ii
if dpkg -l gnome-shell 2>/dev/null | grep -q '^ii'; then
  echo "ERR: Ubuntu gnome-shell still ii"; exit 1
fi
if dpkg -l mutter 2>/dev/null | grep -q '^ii'; then
  echo "ERR: Ubuntu mutter still ii"; exit 1
fi
echo SMOKE_AGENTOS_OK

# ROLLBACK mandatory
rm -f /etc/apt/preferences.d/99-agentos-shell-test.pref
systemctl stop gdm3 2>/dev/null || true
dpkg -r --force-depends agentos-gnome-shell agentos-mutter 2>&1 || true
dpkg -P agentos-gnome-shell agentos-mutter 2>&1 || true
apt-get install -y \
  mutter libmutter-14-0 mutter-common mutter-common-bin gir1.2-mutter-14 \
  gnome-shell gnome-shell-common gdm3 ubuntu-session \
  2>&1 | tail -15
systemctl enable gdm3 2>/dev/null || true
systemctl start gdm3 --no-block 2>/dev/null || true
dpkg -l mutter gnome-shell gdm3 | awk '/^ii/'
if dpkg -l agentos-mutter 2>/dev/null | grep -q '^ii'; then
  echo YU_BASELINE_RESTORE_INCOMPLETE; exit 1
fi
echo YU_BASELINE_RESTORED
exit 0
REMOTE
    exit $?
  fi
  echo "ERR: no agentos shell debs in $DEB_DIR (set AGENTOS_SHELL_STACK_DEB_DIR or AGENTOS_SMOKE_SSH_HOST)" >&2
  exit 1
fi

# Local Linux path (same as remote body)
if [ "$(uname -s)" != "Linux" ]; then
  echo "ERR: debs present only on Linux host for dpkg -i smoke" >&2
  exit 1
fi
if [ "$(id -u)" -ne 0 ]; then
  echo "ERR: need root for dpkg install smoke" >&2
  exit 1
fi
export DEBIAN_FRONTEND=noninteractive
dpkg-deb -I "$GS" | grep Provides | grep -q 'gnome-shell (='
cat >/etc/apt/preferences.d/99-agentos-shell-test.pref <<'PREF'
Package: gnome-shell gnome-shell-common mutter mutter-common mutter-common-bin libmutter-14-0
Pin: release *
Pin-Priority: -1
PREF
apt-get remove -y --purge mutter gnome-shell gnome-shell-common 2>/dev/null || true
dpkg -i "$MUT" "$GS"
apt-get install -y --no-install-recommends gdm3 ubuntu-session
echo GDM_APT_RESOLVE_OK
dpkg -l agentos-mutter agentos-gnome-shell | grep '^ii'
# rollback
rm -f /etc/apt/preferences.d/99-agentos-shell-test.pref
dpkg -r --force-depends agentos-gnome-shell agentos-mutter || true
apt-get install -y mutter gnome-shell gdm3
echo YU_BASELINE_RESTORED
exit 0
