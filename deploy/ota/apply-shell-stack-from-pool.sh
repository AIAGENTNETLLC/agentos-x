#!/usr/bin/env bash
# Replace Ubuntu mutter/gnome-shell with agentos-* debs from OTA/bake pool (product path).
# Called from base-apply (desktop) after base-security. No --force-depends for gdm.
set -euo pipefail

POOL="${AGENTOS_SHELL_POOL_DIR:-${BASE_SECURITY_POOL_DIR:-}}"
if [ -z "$POOL" ] || [ ! -d "$POOL" ]; then
  echo "apply-shell-stack: ERR pool dir missing" >&2
  exit 1
fi

MUT=$(ls "$POOL"/agentos-mutter_*.deb 2>/dev/null | sort -V | tail -1 || true)
GS=$(ls "$POOL"/agentos-gnome-shell_*.deb 2>/dev/null | sort -V | tail -1 || true)

if [ -z "${MUT:-}" ] || [ -z "${GS:-}" ]; then
  if [ "${AGENTOS_SHELL_STACK_MODE:-product}" = "bootstrap" ]; then
    echo "apply-shell-stack: bootstrap mode · skip agentos debs" >&2
    exit 0
  fi
  echo "apply-shell-stack: ERR missing agentos-mutter/gnome-shell debs in $POOL (product replace)" >&2
  exit 1
fi

if [ "$(id -u)" -ne 0 ]; then
  echo "apply-shell-stack: need root" >&2
  exit 1
fi

export DEBIAN_FRONTEND=noninteractive
echo "apply-shell-stack: MUT=$(basename "$MUT") GS=$(basename "$GS")"

# Prefer agentos Provides over reinstalling Ubuntu compositor/shell
cat >/etc/apt/preferences.d/99-agentos-shell-stack.pref <<'PREF'
Package: gnome-shell gnome-shell-common mutter mutter-common mutter-common-bin libmutter-14-0 libmutter-14-dev libmutter-test-14 mutter-14-tests gir1.2-mutter-14
Pin: release *
Pin-Priority: -1
PREF

apt-get remove -y --purge \
  mutter libmutter-14-0 libmutter-14-dev libmutter-test-14 \
  mutter-common mutter-common-bin mutter-14-tests gir1.2-mutter-14 \
  gnome-shell gnome-shell-common 2>/dev/null || true

dpkg -i "$MUT" "$GS"
apt-get -f install -y || true

# gdm/session must resolve WITHOUT force-depends
apt-get install -y --no-install-recommends gdm3 ubuntu-session 2>/dev/null || \
  apt-get install -y --no-install-recommends gdm3 || true

# extensions (optional best-effort)
apt-get install -y --no-install-recommends \
  gnome-shell-extension-appindicator \
  gnome-shell-extension-desktop-icons-ng \
  gnome-shell-extension-ubuntu-dock \
  gnome-shell-extension-ubuntu-tiling-assistant 2>/dev/null || true

dpkg -l agentos-mutter agentos-gnome-shell | grep -q '^ii' || {
  echo "apply-shell-stack: ERR agentos packages not ii" >&2
  exit 1
}
if dpkg -l gnome-shell 2>/dev/null | grep -q '^ii'; then
  echo "apply-shell-stack: ERR Ubuntu gnome-shell still ii" >&2
  exit 1
fi
if dpkg -l mutter 2>/dev/null | grep -q '^ii'; then
  echo "apply-shell-stack: ERR Ubuntu mutter still ii" >&2
  exit 1
fi

mkdir -p /etc/agentx
{
  echo "shell_stack=agentos"
  echo "mutter_deb=$(basename "$MUT")"
  echo "gnome_shell_deb=$(basename "$GS")"
  echo "applied_at=$(date -u +%Y-%m-%dT%H:%M:%SZ)"
} >/etc/agentx/shell-stack.replaced

# Login brand: must not leave Ubuntu logo on greeter (same deliverable as shell replace)
BRAND=""
for cand in \
  /usr/share/agentos-x/desktop-base/src/scripts/apply-login-brand.sh \
  "$(dirname "$0")/../desktop-image/desktop-base/src/scripts/apply-login-brand.sh" \
  /opt/agentos-ota-stage/base/desktop-base/src/scripts/apply-login-brand.sh
do
  [ -f "$cand" ] && BRAND="$cand" && break
done
# staged next to desktop-base in OTA package
if [ -z "$BRAND" ]; then
  for cand in \
    "$POOL/../desktop-base/src/scripts/apply-login-brand.sh" \
    "$(cd "$(dirname "$0")" && pwd)/desktop-base/src/scripts/apply-login-brand.sh"
  do
    [ -f "$cand" ] && BRAND="$cand" && break
  done
fi
if [ -n "$BRAND" ]; then
  bash "$BRAND" || echo "apply-shell-stack: WARN login brand failed" >&2
else
  echo "apply-shell-stack: WARN apply-login-brand.sh not found — greeter may still show Ubuntu" >&2
fi

echo "apply-shell-stack: OK (product replace)"
exit 0
