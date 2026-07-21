#!/bin/sh
# Sources install: re-apply AgentOS desktop-base adapt if scripts staged
set -e
ROOT="$(CDPATH= cd -- "$(dirname "$0")" && pwd)"

# Prefer OTA-staged or bake-installed scripts (monorepo + REPO_NAV paths)
for cand in \
  /usr/share/agentos-x/desktop-base/adapt-agentos-desktop-base.sh \
  "$ROOT/../../../../agentos-x/deploy/desktop-image/desktop-base/adapt-agentos-desktop-base.sh" \
  "$ROOT/../../../agentos-x/deploy/desktop-image/desktop-base/adapt-agentos-desktop-base.sh" \
  /opt/agentos-ota-stage/base/desktop-base/adapt-agentos-desktop-base.sh
do
  if [ -f "$cand" ]; then
    if [ "$(id -u)" -eq 0 ]; then
      bash "$cand"
      # product shell replace if pool debs staged next to adapt
      SHELL_POOL="$(dirname "$cand")/../pool"
      APPLY_SHELL="$(dirname "$cand")/../apply-shell-stack-from-pool.sh"
      if [ -f "$APPLY_SHELL" ] && ls "$SHELL_POOL"/agentos-mutter_*.deb >/dev/null 2>&1; then
        BASE_SECURITY_POOL_DIR="$SHELL_POOL" bash "$APPLY_SHELL" || true
      fi
    else
      echo "desktop-base-os: need root to adapt (found $cand)" >&2
      exit 1
    fi
    echo "desktop-base-os: adapt via $cand"
    exit 0
  fi
done

# Minimal: ensure product stamps if adapt script not on disk yet
if [ "$(id -u)" -eq 0 ]; then
  mkdir -p /etc/agentx /usr/share/agentos-x/desktop-base
  if [ ! -f /etc/agentx/desktop-base.manifest ]; then
    printf 'manufactured=1\nnote=sources-install-minimal\n' >/etc/agentx/desktop-base.manifest
    echo "desktop-base-1" >/etc/agentx/desktop-base.version
  fi
  if [ ! -f /etc/agentos-release ]; then
    printf 'NAME="AgentOS X"\nID=agentos\nAGENTOS_EDITION=desktop\n' >/etc/agentos-release
  fi
  cp -a "$ROOT/README.md" /usr/share/agentos-x/desktop-base/README.md 2>/dev/null || true
  echo "desktop-base-os: minimal stamps OK"
else
  echo "desktop-base-os: skip (not root)" >&2
fi
