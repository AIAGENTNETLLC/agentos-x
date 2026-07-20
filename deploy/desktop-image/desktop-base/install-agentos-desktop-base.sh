#!/usr/bin/env bash
# AgentOS Desktop Base manufacture entry — bake [2b] / OTA re-apply
# FORBIDDEN: apt install ubuntu-desktop-minimal | ubuntu-desktop as product path
set -euo pipefail

SELF="$(cd "$(dirname "$0")" && pwd)"
ROOTFS="${ROOTFS:?ROOTFS required for bake install}"
PKG_LIST="${AGENTOS_DESKTOP_BASE_PKG_LIST:-$SELF/package-set.list}"
ALLOW_META="${AGENTOS_ALLOW_UBUNTU_DESKTOP_META:-0}"

[ -d "$ROOTFS" ] || { echo "ERR: ROOTFS not dir: $ROOTFS" >&2; exit 1; }
[ -f "$PKG_LIST" ] || { echo "ERR: missing package list $PKG_LIST" >&2; exit 1; }

if [ "$ALLOW_META" != "1" ]; then
  if grep -Eiq '^\s*(ubuntu-desktop-minimal|ubuntu-desktop)\s*$' "$PKG_LIST"; then
    echo "ERR: package-set.list contains forbidden meta package name" >&2
    exit 1
  fi
fi

echo "=== [desktop-base] install explicit package set (no ubuntu-desktop meta) ==="
echo "  ROOTFS=$ROOTFS"
echo "  PKG_LIST=$PKG_LIST"

# policy-rc.d already expected from bake; ensure present
if [ ! -x "$ROOTFS/usr/sbin/policy-rc.d" ]; then
  cat >"$ROOTFS/usr/sbin/policy-rc.d" <<'POLICYEOF'
#!/bin/sh
exit 101
POLICYEOF
  chmod 755 "$ROOTFS/usr/sbin/policy-rc.d"
fi

# mounts
for m in proc sys dev dev/pts; do
  mkdir -p "$ROOTFS/$m"
  mountpoint -q "$ROOTFS/$m" 2>/dev/null || mount --bind "/$m" "$ROOTFS/$m" 2>/dev/null || true
done

# Build package line from list
PKGS=()
while IFS= read -r line || [ -n "$line" ]; do
  line="${line%%#*}"
  line="$(echo "$line" | tr -d '\r' | sed 's/^[[:space:]]*//;s/[[:space:]]*$//')"
  [ -z "$line" ] && continue
  case "$line" in
    ubuntu-desktop|ubuntu-desktop-minimal)
      if [ "$ALLOW_META" != "1" ]; then
        echo "ERR: forbidden meta package in list: $line" >&2
        exit 1
      fi
      ;;
  esac
  PKGS+=("$line")
done <"$PKG_LIST"

[ "${#PKGS[@]}" -gt 0 ] || { echo "ERR: empty package set" >&2; exit 1; }

# Install inside chroot — never call ubuntu-desktop-minimal
chroot "$ROOTFS" /bin/bash -eux -c '
  export DEBIAN_FRONTEND=noninteractive
  printf "Acquire::Retries \"6\";\n" >/etc/apt/apt.conf.d/80-retries
  apt-get update
  # logind first
  apt-get install -y --no-install-recommends systemd libpam-systemd dbus-user-session sudo || true
  # shell-expanded package list from host
  apt-get install -y --no-install-recommends '"${PKGS[*]}"' || {
    echo "[desktop-base][WARN] full set failed · retry core subset" >&2
    apt-get install -y --no-install-recommends \
      gdm3 gnome-shell gnome-session gnome-terminal nautilus \
      gnome-control-center gnome-settings-daemon \
      fonts-noto-core fonts-noto-cjk locales \
      network-manager network-manager-gnome \
      pipewire pipewire-pulse wireplumber \
      xdg-utils desktop-file-utils libnotify-bin \
      fcitx5 fcitx5-chinese-addons \
      zenity sudo passwd login ca-certificates || true
  }
  # locale
  sed -i "s/^# *zh_CN.UTF-8 UTF-8/zh_CN.UTF-8 UTF-8/" /etc/locale.gen || true
  sed -i "s/^# *en_US.UTF-8 UTF-8/en_US.UTF-8 UTF-8/" /etc/locale.gen || true
  locale-gen zh_CN.UTF-8 en_US.UTF-8 || locale-gen
  printf "LANG=zh_CN.UTF-8\n" >/etc/default/locale
  update-locale LANG=zh_CN.UTF-8 || true
  # browser soft
  apt-get install -y --no-install-recommends firefox epiphany-browser chromium-browser chromium 2>/dev/null || true
  if ! command -v firefox >/dev/null 2>&1 \
     && ! command -v firefox-esr >/dev/null 2>&1 \
     && ! command -v chromium-browser >/dev/null 2>&1 \
     && ! command -v chromium >/dev/null 2>&1 \
     && ! command -v epiphany >/dev/null 2>&1 \
     && ! command -v epiphany-browser >/dev/null 2>&1; then
    echo "[desktop-base][WARN] no browser from apt; product path = AGPK" >&2
  fi
  # base tools for later pins
  apt-get install -y --no-install-recommends tar ntfs-3g || true
  apt-get clean
  rm -rf /var/lib/apt/lists/*
'

# Hard ban: if someone reintroduced meta install via hook, detect
if chroot "$ROOTFS" dpkg -l ubuntu-desktop-minimal 2>/dev/null | grep -q '^ii'; then
  if [ "$ALLOW_META" != "1" ]; then
    echo "ERR: ubuntu-desktop-minimal is installed — forbidden for AgentOS desktop base manufacture" >&2
    echo "     Remove meta package path; use package-set.list only." >&2
    exit 1
  fi
fi

# Adapt immediately (same step — not deferred)
export ROOTFS
bash "$SELF/adapt-agentos-desktop-base.sh"
bash "$SELF/assert-desktop-base.sh"

echo "=== [desktop-base] manufacture OK ==="
