#!/usr/bin/env bash
# AgentOS Desktop Base manufacture entry — bake [2b] / OTA re-apply
# FORBIDDEN: apt install ubuntu-desktop-minimal | ubuntu-desktop as product path
# W3: shell stack product mode installs agentos-* debs from DEB_DIR (not Ubuntu mutter/gnome-shell)
set -euo pipefail

SELF="$(cd "$(dirname "$0")" && pwd)"
ROOTFS="${ROOTFS:?ROOTFS required for bake install}"
PKG_LIST="${AGENTOS_DESKTOP_BASE_PKG_LIST:-$SELF/package-set.list}"
ALLOW_META="${AGENTOS_ALLOW_UBUNTU_DESKTOP_META:-0}"
# shell stack env
# shellcheck source=/dev/null
[ -f "$SELF/agentos-shell-stack.env" ] && . "$SELF/agentos-shell-stack.env"
# A+C apt cache paths (data disk)
# shellcheck source=/dev/null
[ -f "$SELF/apt-cache-env.sh" ] && . "$SELF/apt-cache-env.sh"
SHELL_MODE="${AGENTOS_SHELL_STACK_MODE:-product}"
DEB_DIR="${AGENTOS_SHELL_STACK_DEB_DIR:-/srv/agentnet-data/dev/debs/agentos-shell-stack}"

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
echo "  SHELL_MODE=$SHELL_MODE"
echo "  APT_ARCHIVES=${AGENTOS_APT_ARCHIVES:-"(unset)"}"
echo "  APT_OFFLINE_POOL=${AGENTOS_APT_OFFLINE_POOL:-"(unset)"}"
echo "  APT_OFFLINE=${AGENTOS_APT_OFFLINE:-0} CLEAN_ARCHIVES=${AGENTOS_APT_CLEAN_ARCHIVES:-0}"
echo "  APT_MIRROR=${AGENTOS_APT_MIRROR:-"(default tuna)"} DIRECT=${AGENTOS_APT_DIRECT:-1}"
# 国内源下载走直连：清宿主代理，避免 net-engine 劫持清华/阿里云镜像
agentos_apt_force_direct_env 2>/dev/null || true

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

# ── A+C: persistent apt archives + offline pool hardlink ─────────────────
_agentos_apt_umount() {
  if [ -n "${ROOTFS:-}" ] && mountpoint -q "$ROOTFS/var/cache/apt/archives" 2>/dev/null; then
    umount "$ROOTFS/var/cache/apt/archives" 2>/dev/null || umount -l "$ROOTFS/var/cache/apt/archives" 2>/dev/null || true
  fi
}
trap '_agentos_apt_umount' EXIT

if [ -n "${AGENTOS_APT_ARCHIVES:-}" ]; then
  mkdir -p "$AGENTOS_APT_ARCHIVES/partial" "${AGENTOS_APT_OFFLINE_POOL:-/srv/agentnet-data/dev/caches/apt/offline-pool}"
  mkdir -p "$ROOTFS/var/cache/apt/archives/partial"
  # C → A: hardlink pool debs into archives (skip existing)
  if [ -d "${AGENTOS_APT_OFFLINE_POOL:-}" ]; then
    n_seed=0
    shopt -s nullglob
    for deb in "$AGENTOS_APT_OFFLINE_POOL"/*.deb; do
      base="$(basename "$deb")"
      dest="$AGENTOS_APT_ARCHIVES/$base"
      if [ ! -e "$dest" ]; then
        if ln "$deb" "$dest" 2>/dev/null || cp -a "$deb" "$dest" 2>/dev/null; then
          n_seed=$((n_seed + 1))
        fi
      fi
    done
    shopt -u nullglob
    echo "  [apt A+C] seeded $n_seed debs from offline-pool → archives"
  fi
  # A: bind host archives into chroot
  if ! mountpoint -q "$ROOTFS/var/cache/apt/archives" 2>/dev/null; then
    mount --bind "$AGENTOS_APT_ARCHIVES" "$ROOTFS/var/cache/apt/archives"
    echo "  [apt A+C] bind $AGENTOS_APT_ARCHIVES → \$ROOTFS/var/cache/apt/archives"
  fi
  arch_n=$(find "$AGENTOS_APT_ARCHIVES" -maxdepth 1 -name '*.deb' 2>/dev/null | wc -l | tr -d ' ')
  echo "  [apt A+C] archives ready: ${arch_n} .deb"
else
  echo "  [apt A+C] WARN: AGENTOS_APT_ARCHIVES unset — no persistent cache"
fi

# Build package line from list — filter agentos-* for separate dpkg path
PKGS=()
AGENTOS_PKGS=()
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
    agentos-mutter|agentos-gnome-shell|agentos-desktop-identity)
      if [ "$SHELL_MODE" = "product" ]; then
        AGENTOS_PKGS+=("$line")
      else
        echo "WARN: list has $line but SHELL_MODE=$SHELL_MODE — skip agentos pin" >&2
      fi
      ;;
    mutter|gnome-shell|gnome-shell-common)
      if [ "$SHELL_MODE" = "product" ]; then
        echo "ERR: product mode forbids Ubuntu shell package in list: $line" >&2
        exit 1
      fi
      PKGS+=("$line")
      ;;
    *)
      PKGS+=("$line")
      ;;
  esac
done <"$PKG_LIST"

[ "${#PKGS[@]}" -gt 0 ] || { echo "ERR: empty apt package set after filter" >&2; exit 1; }

# Product shell + identity: stage debs into rootfs for dpkg
if [ "$SHELL_MODE" = "product" ]; then
  echo "  agentos product pkgs: ${AGENTOS_PKGS[*]}"
  case " ${AGENTOS_PKGS[*]} " in
    *" agentos-mutter "*|*" agentos-gnome-shell "*) ;;
    *)
      # need both
      ;;
  esac
  echo "${AGENTOS_PKGS[*]}" | grep -q 'agentos-mutter' || { echo "ERR: need agentos-mutter in package-set" >&2; exit 1; }
  echo "${AGENTOS_PKGS[*]}" | grep -q 'agentos-gnome-shell' || { echo "ERR: need agentos-gnome-shell in package-set" >&2; exit 1; }
  MUT_DEB=$(ls "$DEB_DIR"/agentos-mutter_*+agentos.*.deb 2>/dev/null | sort -V | tail -1 || true)
  GS_DEB=$(ls "$DEB_DIR"/agentos-gnome-shell_*+agentos.*.deb 2>/dev/null | sort -V | tail -1 || true)
  ID_DEB=$(ls "$DEB_DIR"/agentos-desktop-identity_*.deb 2>/dev/null | sort -V | tail -1 || true)
  if [ -z "${MUT_DEB:-}" ] || [ -z "${GS_DEB:-}" ]; then
    echo "ERR: product mode missing agentos debs in $DEB_DIR" >&2
    echo "     build with vendor/agentos-shell-stack/scripts/pack-agentos-shell-stack.sh on Yu" >&2
    exit 1
  fi
  # 最小 +agentos.N（与 preflight P4 / pack AGENTOS_SHELL_STACK_REV 对齐 · 默认 5）
  AGENTOS_SHELL_MIN_REV="${AGENTOS_SHELL_MIN_REV:-5}"
  _ax_shell_rev() { printf '%s' "$(basename "$1")" | sed -n 's/.*+agentos\.\([0-9][0-9]*\).*/\1/p' | head -1; }
  _mr=$(_ax_shell_rev "$MUT_DEB")
  _gr=$(_ax_shell_rev "$GS_DEB")
  if [ -z "${_mr:-}" ] || [ "$_mr" -lt "$AGENTOS_SHELL_MIN_REV" ]; then
    echo "ERR: agentos-mutter rev +agentos.${_mr:-?} < min +agentos.$AGENTOS_SHELL_MIN_REV ($(basename "$MUT_DEB"))" >&2
    exit 1
  fi
  if [ -z "${_gr:-}" ] || [ "$_gr" -lt "$AGENTOS_SHELL_MIN_REV" ]; then
    echo "ERR: agentos-gnome-shell rev +agentos.${_gr:-?} < min +agentos.$AGENTOS_SHELL_MIN_REV ($(basename "$GS_DEB"))" >&2
    exit 1
  fi
  echo "  shell rev gate: mutter=+agentos.$_mr gnome-shell=+agentos.$_gr (min=$AGENTOS_SHELL_MIN_REV)"
  mkdir -p "$ROOTFS/var/cache/agentos-shell-stack"
  cp -a "$MUT_DEB" "$GS_DEB" "$ROOTFS/var/cache/agentos-shell-stack/"
  echo "  staged shell debs: $(basename "$MUT_DEB") $(basename "$GS_DEB")"
  if echo "${AGENTOS_PKGS[*]}" | grep -q 'agentos-desktop-identity'; then
    if [ -z "${ID_DEB:-}" ]; then
      echo "ERR: package-set lists agentos-desktop-identity but deb missing in $DEB_DIR" >&2
      exit 1
    fi
    cp -a "$ID_DEB" "$ROOTFS/var/cache/agentos-shell-stack/"
    echo "  staged identity: $(basename "$ID_DEB")"
  fi
fi

# Install inside chroot — never call ubuntu-desktop-minimal; never product-fallback to Ubuntu mutter/shell
# APT_OFFLINE / CLEAN_ARCHIVES / DIRECT injected from host env (A+C)
_APT_OFFLINE="${AGENTOS_APT_OFFLINE:-0}"
_APT_CLEAN="${AGENTOS_APT_CLEAN_ARCHIVES:-0}"
_APT_DIRECT="${AGENTOS_APT_DIRECT:-1}"
chroot "$ROOTFS" /bin/bash -eux -c '
  export DEBIAN_FRONTEND=noninteractive
  # Host bake may export TMPDIR under /srv/... — that path does not exist in chroot
  unset TMPDIR TEMP TMP || true
  export TMPDIR=/tmp TEMP=/tmp TMP=/tmp
  mkdir -p /tmp
  SHELL_MODE="'"$SHELL_MODE"'"
  APT_OFFLINE="'"$_APT_OFFLINE"'"
  APT_CLEAN="'"$_APT_CLEAN"'"
  APT_DIRECT="'"$_APT_DIRECT"'"
  # 清 chroot 代理 env（sudo -E / 宿主 net-engine 可能注入）
  unset http_proxy https_proxy HTTP_PROXY HTTPS_PROXY ALL_PROXY all_proxy ftp_proxy FTP_PROXY || true
  export http_proxy= https_proxy= HTTP_PROXY= HTTPS_PROXY= ALL_PROXY= all_proxy=
  printf "Acquire::Retries \"6\";\nAPT::Keep-Downloaded-Packages \"true\";\n" >/etc/apt/apt.conf.d/80-agentos-apt-cache
  if [ "$APT_OFFLINE" = "1" ]; then
    # C-only: refuse network fetch; all debs must already be in /var/cache/apt/archives
    printf "Acquire::http::AllowRedirect \"false\";\nAcquire::https::AllowRedirect \"false\";\n" >/etc/apt/apt.conf.d/81-agentos-offline
    printf "Acquire::http::Proxy \"http://127.0.0.1:9\";\nAcquire::https::Proxy \"http://127.0.0.1:9\";\n" >>/etc/apt/apt.conf.d/81-agentos-offline
    rm -f /etc/apt/apt.conf.d/82-agentos-direct
    echo "[desktop-base] APT_OFFLINE=1 — using archives only (no network)"
  elif [ "$APT_DIRECT" = "1" ]; then
    # ONLINE + 国内源：强制直连，不走代理（宇 tuna/aliyun 直连更快）
    printf "Acquire::http::Proxy \"DIRECT\";\nAcquire::https::Proxy \"DIRECT\";\nAcquire::ftp::Proxy \"DIRECT\";\n" >/etc/apt/apt.conf.d/82-agentos-direct
    echo "[desktop-base] APT_DIRECT=1 — CN mirror via direct (no proxy)"
  fi
  apt-get update || {
    if [ "$APT_OFFLINE" = "1" ]; then
      echo "[desktop-base][WARN] apt-get update failed in offline mode — continuing with cached indexes/debs" >&2
    else
      echo "[desktop-base][ERR] apt-get update failed" >&2
      exit 1
    fi
  }
  # Prefer local debs: --no-download when offline (archives bind must hold full deps)
  APT_OFFLINE_OPTS=""
  if [ "$APT_OFFLINE" = "1" ]; then
    APT_OFFLINE_OPTS="--no-download"
  fi
  # shellcheck disable=SC2086
  apt-get install -y --no-install-recommends $APT_OFFLINE_OPTS systemd libpam-systemd dbus-user-session sudo || true

  if [ "$SHELL_MODE" = "product" ]; then
    # Pin so apt will not pull Ubuntu mutter/gnome-shell over Provides
    cat >/etc/apt/preferences.d/99-agentos-shell-stack.pref <<'\''PREF'\''
Package: gnome-shell gnome-shell-common mutter mutter-common mutter-common-bin libmutter-14-0 libmutter-14-dev libmutter-test-14 mutter-14-tests gir1.2-mutter-14
Pin: release *
Pin-Priority: -1
PREF
    apt-get remove -y --purge \
      mutter libmutter-14-0 libmutter-14-dev libmutter-test-14 \
      mutter-common mutter-common-bin mutter-14-tests gir1.2-mutter-14 \
      gnome-shell gnome-shell-common 2>/dev/null || true
    # Hard-install runtime Depends of fat agentos debs BEFORE dpkg -i
    # (agentos.5+: full shell/mutter shared libs + GIR; see pack-agentos-shell-stack.sh)
    echo "[desktop-base] pre-install shell runtime deps (complete)"
    # shellcheck disable=SC2086
    apt-get install -y --no-install-recommends $APT_OFFLINE_OPTS \
      libglib2.0-0t64 libgtk-3-0t64 libgtk-4-1 libwayland-server0 libwayland-client0 \
      libx11-6 libxext6 libxi6 libxkbcommon0 libxkbcommon-x11-0 libxkbfile1 \
      libice6 libsm6 libxt6 libxmu6 \
      libgraphene-1.0-0 libjson-glib-1.0-0 libgjs0g gir1.2-glib-2.0 libgirepository-1.0-1 \
      libeis1 libei1 libdisplay-info1 libinput10 libstartup-notification0 libxcb-res0 \
      libudev1 libgbm1 libdrm2 libgles2 libcairo2 libpango-1.0-0 libpangocairo-1.0-0 \
      libpipewire-0.3-0t64 libpulse0 libpulse-mainloop-glib0 libsecret-1-0 \
      libpolkit-agent-1-0 libpolkit-gobject-1-0 libnm0 libgcr-4-4 \
      gir1.2-gtk-4.0 gir1.2-adw-1 gir1.2-accountsservice-1.0 gir1.2-gdm-1.0 \
      gir1.2-gnomedesktop-4.0 gir1.2-polkit-1.0 gir1.2-upowerglib-1.0 \
      gir1.2-nm-1.0 gir1.2-nma4-1.0 gir1.2-soup-3.0 gir1.2-webkit-6.0 \
      gir1.2-gcr-4 gir1.2-gdesktopenums-3.0 gir1.2-gdkpixbuf-2.0 gir1.2-pango-1.0 \
      gir1.2-atk-1.0 gir1.2-atspi-2.0 gir1.2-ibus-1.0 gir1.2-gstreamer-1.0 \
      gir1.2-graphene-1.0 gir1.2-rsvg-2.0 gir1.2-geoclue-2.0 gir1.2-gnomebg-4.0 \
      gir1.2-gnomebluetooth-3.0 gir1.2-gweather-4.0 gir1.2-freedesktop \
      gsettings-desktop-schemas gstreamer1.0-pipewire gnome-settings-daemon \
      libecal-2.0-3 libedataserver-1.2-27t64 libgnome-autoar-0-0 libgnome-desktop-4-2t64 \
      libical3t64 libglib2.0-bin python3 dconf-gsettings-backend || {
        echo "[desktop-base][ERR] shell runtime deps install failed (network/mirror?)" >&2
        exit 1
      }
    # Unpack local fat debs (config may fail until -f install), then fix
    echo "[desktop-base] dpkg agentos shell debs + apt -f"
    # fail-closed: do not swallow dpkg -i (half-installed shell = black desktop)
    if ! dpkg -i /var/cache/agentos-shell-stack/agentos-mutter_*.deb \
            /var/cache/agentos-shell-stack/agentos-gnome-shell_*.deb; then
      echo "[desktop-base][WARN] dpkg -i shell debs returned non-zero — apt -f then re-assert" >&2
    fi
    apt-get -y -f install || {
      echo "[desktop-base][ERR] apt -f install failed after shell debs" >&2
      exit 1
    }
    dpkg --configure -a || {
      echo "[desktop-base][ERR] dpkg --configure -a failed after shell debs" >&2
      exit 1
    }
    dpkg -l agentos-mutter agentos-gnome-shell | grep -q '^ii' || {
      echo "[desktop-base][ERR] agentos shell packages not configured (ii)" >&2
      dpkg -l agentos-mutter agentos-gnome-shell || true
      exit 1
    }
    # SESSION_MATRIX：shell Provides 就位后立刻装 gdm3/session（package-set 在后面，
    # 旧逻辑在 package-set 之前断言 gdm3 → 必 FAIL，桌面整盘废）
    echo "[desktop-base] install gdm3 + session after agentos shell Provides"
    # shellcheck disable=SC2086
    apt-get install -y --no-install-recommends $APT_OFFLINE_OPTS \
      gdm3 gnome-session ubuntu-session accountsservice libpam-gnome-keyring \
      || {
        echo "[desktop-base][ERR] gdm3/session install failed after agentos shell" >&2
        apt-cache policy gdm3 gnome-session 2>/dev/null | head -40 || true
        dpkg -l agentos-gnome-shell 2>/dev/null || true
        exit 1
      }
    if ! dpkg -l gdm3 2>/dev/null | grep -q '^ii'; then
      echo "[desktop-base][ERR] gdm3 not ii after shell+Provides — desktop cannot start" >&2
      dpkg -l gdm3 gnome-session ubuntu-session 2>/dev/null || true
      exit 1
    fi
    echo "[desktop-base] gdm3 ii OK after agentos shell Provides"
    # Note: this block runs inside chroot bash -c '\''...'\'' — never use nested single quotes
    if [ -x /usr/bin/gnome-shell ] && command -v ldd >/dev/null 2>&1; then
      # one more pull for common X11 leftover deps then re-check
      # shellcheck disable=SC2086
      apt-get install -y --no-install-recommends $APT_OFFLINE_OPTS libice6 libsm6 libxt6 libxmu6 libx11-xcb1 2>/dev/null || true
      if ldd /usr/bin/gnome-shell 2>/dev/null | grep -q "not found"; then
        echo "[desktop-base][ERR] gnome-shell ldd still missing after shell debs + apt -f:" >&2
        ldd /usr/bin/gnome-shell 2>/dev/null | grep "not found" >&2 || true
        exit 1
      fi
      echo "[desktop-base] gnome-shell ldd OK after shell install"
    fi
    if ls /var/cache/agentos-shell-stack/agentos-desktop-identity_*.deb >/dev/null 2>&1; then
      dpkg -i /var/cache/agentos-shell-stack/agentos-desktop-identity_*.deb || true
      apt-get -y -f install || true
      if [ -x /usr/share/agentos-x/desktop-base/src/scripts/apply-material-rebrand.sh ]; then
        bash /usr/share/agentos-x/desktop-base/src/scripts/apply-material-rebrand.sh || true
      fi
    fi
  fi

  # shellcheck disable=SC2086
  apt-get install -y --no-install-recommends $APT_OFFLINE_OPTS '"${PKGS[*]}"' || {
    echo "[desktop-base][ERR] package-set install failed — refuse silent meta fallback" >&2
    echo "[desktop-base] hint: on host run seed-desktop-apt-pool.sh (A+C cache) then rebake" >&2
    exit 1
  }

  # locale
  sed -i "s/^# *zh_CN.UTF-8 UTF-8/zh_CN.UTF-8 UTF-8/" /etc/locale.gen || true
  sed -i "s/^# *en_US.UTF-8 UTF-8/en_US.UTF-8 UTF-8/" /etc/locale.gen || true
  locale-gen zh_CN.UTF-8 en_US.UTF-8 || locale-gen
  printf "LANG=zh_CN.UTF-8\n" >/etc/default/locale
  update-locale LANG=zh_CN.UTF-8 || true

  # browser soft (no snap firefox required)
  # shellcheck disable=SC2086
  apt-get install -y --no-install-recommends $APT_OFFLINE_OPTS epiphany-browser chromium-browser chromium 2>/dev/null || true
  if ! command -v epiphany >/dev/null 2>&1 \
     && ! command -v epiphany-browser >/dev/null 2>&1 \
     && ! command -v chromium-browser >/dev/null 2>&1 \
     && ! command -v chromium >/dev/null 2>&1; then
    echo "[desktop-base][WARN] no browser from apt; product path = AGPK" >&2
  fi

  # shellcheck disable=SC2086
  apt-get install -y --no-install-recommends $APT_OFFLINE_OPTS tar ntfs-3g || true
  # A: keep archives by default (persistent bind). Only drop package indexes from rootfs.
  if [ "$APT_CLEAN" = "1" ]; then
    apt-get clean
  fi
  rm -rf /var/lib/apt/lists/*
'

# Hard ban: meta packages
if chroot "$ROOTFS" dpkg -l ubuntu-desktop-minimal 2>/dev/null | grep -q '^ii'; then
  if [ "$ALLOW_META" != "1" ]; then
    echo "ERR: ubuntu-desktop-minimal is installed — forbidden" >&2
    exit 1
  fi
fi

# Product: Ubuntu compositor/shell must not be ii owners
if [ "$SHELL_MODE" = "product" ]; then
  if chroot "$ROOTFS" dpkg -l gnome-shell 2>/dev/null | grep -q '^ii'; then
    echo "ERR: Ubuntu gnome-shell still ii in product mode" >&2
    exit 1
  fi
  if chroot "$ROOTFS" dpkg -l mutter 2>/dev/null | grep -q '^ii'; then
    echo "ERR: Ubuntu mutter still ii in product mode" >&2
    exit 1
  fi
  chroot "$ROOTFS" dpkg -l agentos-mutter agentos-gnome-shell | grep -q '^ii' \
    || { echo "ERR: agentos shell packages not ii" >&2; exit 1; }
fi

# Write package manifest from list (L0-02)
mkdir -p "$ROOTFS/etc/agentx"
{
  echo "# installed package-set snapshot"
  echo "shell_mode=$SHELL_MODE"
  echo "generated_at=$(date -u +%Y-%m-%dT%H:%M:%SZ)"
  grep -v '^\s*#' "$PKG_LIST" | sed '/^\s*$/d'
} >"$ROOTFS/etc/agentx/desktop-base.package-set.installed"

# Adapt immediately (same step — not deferred)
export ROOTFS
bash "$SELF/adapt-agentos-desktop-base.sh"
bash "$SELF/assert-desktop-base.sh"

echo "=== [desktop-base] manufacture OK ==="
