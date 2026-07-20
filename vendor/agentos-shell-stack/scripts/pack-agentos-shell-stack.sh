#!/usr/bin/env bash
# Build product fat debs: agentos-mutter + agentos-gnome-shell
# Must run on 宇 data disk as root (or sudo).
# Closes install gaps: Conflicts/Replaces ALL Ubuntu packages that own the same files.
set -euo pipefail

OUT="${AGENTOS_SHELL_STACK_OUT:-/srv/agentnet-data/dev/debs/agentos-shell-stack}"
WORK="${AGENTOS_SHELL_STACK_WORK:-$OUT/work}"
JOBS="${JOBS:-$(nproc 2>/dev/null || echo 8)}"
SUITE="${SUITE:-noble}"
# Packaging revision suffix: +agentos.N (bump when control/Provides/product patches change)
# 5: fix incomplete Depends (2026-07-20 · shell ldd missing libeis/libinput/… after install)
AGENTOS_REV="${AGENTOS_SHELL_STACK_REV:-5}"

MUTTER_CONFLICTS="mutter,libmutter-14-0,libmutter-14-dev,libmutter-test-14,mutter-common,mutter-common-bin,mutter-14-tests,gir1.2-mutter-14"
GNOME_SHELL_CONFLICTS="gnome-shell,gnome-shell-common"

# Runtime Depends must cover ldd of fat binaries (shlibs alone was incomplete in early packs).
# agentos-mutter Provides libmutter-14-0; do NOT also Depend on Ubuntu libmutter-14-0.
MUTTER_RUNTIME_DEPENDS="libc6,libglib2.0-0t64,libgtk-3-0t64,libwayland-server0,libwayland-client0,libx11-6,libxext6,libxi6,libxkbcommon0,libxkbcommon-x11-0,libxkbfile1,libgraphene-1.0-0,libjson-glib-1.0-0,libeis1,libei1,libdisplay-info1,libinput10,libudev1,libgbm1,libdrm2,libgles2,libcairo2,libpango-1.0-0,libpangocairo-1.0-0,libgudev-1.0-0,libwacom9,libcanberra0,libpipewire-0.3-0t64,libsystemd0,libcolord2,liblcms2-2,libxfixes3,libxrandr2,libxcomposite1,libxdamage1,libxcursor1,libxinerama1,libstartup-notification0,libxcb1,libxcb-randr0,libxcb-res0,libxcb-xfixes0,libx11-xcb1,libatk1.0-0t64,libatk-bridge2.0-0t64,libice6,libsm6,libxt6"

# Align with Ubuntu gnome-shell 46 Depends (noble), substitute agentos-mutter for libmutter-14-0 / gir1.2-mutter-14.
# Include libxkbfile1 + libxkbcommon-x11-0 (bake fail 2026-07-20T22: postinst ldd after .5).
GNOME_SHELL_RUNTIME_DEPENDS="agentos-mutter,libc6,libglib2.0-0t64,libgtk-4-1,libgjs0g,gir1.2-glib-2.0,gir1.2-gtk-4.0,gir1.2-adw-1,gir1.2-accountsservice-1.0,gir1.2-atk-1.0,gir1.2-atspi-2.0,gir1.2-gcr-4,gir1.2-gdesktopenums-3.0,gir1.2-gdkpixbuf-2.0,gir1.2-gdm-1.0,gir1.2-geoclue-2.0,gir1.2-gnomebg-4.0,gir1.2-gnomebluetooth-3.0,gir1.2-gnomedesktop-4.0,gir1.2-graphene-1.0,gir1.2-gstreamer-1.0,gir1.2-gweather-4.0,gir1.2-freedesktop,gir1.2-ibus-1.0,gir1.2-nm-1.0,gir1.2-nma4-1.0,gir1.2-pango-1.0,gir1.2-polkit-1.0,gir1.2-rsvg-2.0,gir1.2-soup-3.0,gir1.2-upowerglib-1.0,gir1.2-webkit-6.0,gnome-settings-daemon,gsettings-desktop-schemas,gstreamer1.0-pipewire,libglib2.0-bin,python3,dconf-gsettings-backend,libatk-bridge2.0-0t64,libatk1.0-0t64,libcairo2,libecal-2.0-3,libedataserver-1.2-27t64,libgcr-4-4,libgdk-pixbuf-2.0-0,libgirepository-1.0-1,libgles2,libgnome-autoar-0-0,libgnome-desktop-4-2t64,libgraphene-1.0-0,libical3t64,libjson-glib-1.0-0,libnm0,libpango-1.0-0,libpipewire-0.3-0t64,libpolkit-agent-1-0,libpolkit-gobject-1-0,libpulse-mainloop-glib0,libpulse0,libsecret-1-0,libsystemd0,libx11-6,libxfixes3,libeis1,libei1,libdisplay-info1,libinput10,libstartup-notification0,libxcb-res0,libxkbfile1,libxkbcommon0,libxkbcommon-x11-0,libice6,libsm6,libxt6"

mkdir -p "$OUT" "$WORK"
cd "$WORK"

log() { echo "[agentos-shell-stack] $*"; }

need_src() {
  local name="$1" glob="$2"
  if ls -d $glob 1>/dev/null 2>&1; then
    return 0
  fi
  log "apt-get source $name"
  apt-get source -y "$name"
}

apply_agentos_patch_mutter() {
  local src
  src=$(ls -d mutter-*/ | head -1)
  # Product identity: version string suffix in meson project if present
  if [ -f "$src/meson.build" ] && ! grep -q 'agentos' "$src/meson.build"; then
    # tag README in source tree for provenance
    printf '\n# AgentOS X product rebuild (agentos-mutter)\n' >>"$src/README.md"
  fi
  # stamp file installed with package
  mkdir -p "$src/data"
  cat >"$src/data/agentos-mutter-product" <<'EOF'
product=agentos-mutter
decision=DECISION_AgentOS_X_自建mutter与gnome-shell包_2026-07-20
EOF
  # install stamp via meson if data/meson.build exists — else copy in pack stage
  echo "$src"
}

apply_agentos_patch_gnome_shell() {
  local src
  src=$(ls -d gnome-shell-*/ | head -1)
  printf '\n# AgentOS X product rebuild (agentos-gnome-shell)\n' >>"$src/README.md"
  # JS product banner in sessionMode if file exists
  if [ -f "$src/js/ui/sessionMode.js" ] && ! grep -q 'AgentOS' "$src/js/ui/sessionMode.js"; then
    # prepend comment only — keep behavior; real mode hooks later
    sed -i '1s|^|// AgentOS product build: agentos-gnome-shell\n|' "$src/js/ui/sessionMode.js"
  fi
  echo "$src"
}

build_meson() {
  local src="$1"
  (
    cd "$src"
    if [ ! -d build ]; then
      meson setup build --prefix=/usr --buildtype=release -Dtests=false
    fi
    ninja -C build -j"$JOBS"
    rm -rf destdir
    DESTDIR="$PWD/destdir" ninja -C build install
  )
}

# Build versioned Provides list: "name (= ver), name2 (= ver)"
# Required so reverse-deps like gdm3 (Depends: gnome-shell (>= 3.37.90)) resolve.
versioned_provides() {
  local ver="$1"
  shift
  local first=1 p
  for p in "$@"; do
    if [ "$first" -eq 1 ]; then
      printf '%s (= %s)' "$p" "$ver"
      first=0
    else
      printf ', %s (= %s)' "$p" "$ver"
    fi
  done
  printf '\n'
}

# Merge dpkg-shlibdeps (if available) with hard runtime list — never ship thin Depends again.
merge_depends() {
  local base="$1" destdir="$2"
  local auto="" elfs=() f
  while IFS= read -r -d '' f; do
    if head -c 4 "$f" 2>/dev/null | grep -q $'\x7fELF'; then
      elfs+=("$f")
    fi
  done < <(find "$destdir" -type f \( -perm -111 -o -name '*.so*' \) -print0 2>/dev/null)
  if [ "${#elfs[@]}" -gt 0 ] && command -v dpkg-shlibdeps >/dev/null 2>&1; then
    local args=()
    for f in "${elfs[@]}"; do
      args+=(-e "$f")
    done
    # -O prints shlibs:Depends=...
    auto=$(
      (
        cd "$destdir"
        # ignore missing symbols noise; still emit what we can
        dpkg-shlibdeps -O --ignore-missing-info "${args[@]}" 2>/dev/null || true
      ) | sed -n 's/^shlibs:Depends=//p' | head -1
    )
  fi
  if [ -n "$auto" ]; then
    printf '%s,%s\n' "$base" "$auto" | tr ',' '\n' | sed 's/^[[:space:]]*//;s/[[:space:]]*$//' | grep -v '^$' | sort -u | paste -sd, -
  else
    printf '%s\n' "$base"
  fi
}

pack_deb() {
  local name="$1" version="$2" conflicts="$3" provides="$4" depends="$5" destdir="$6" desc="$7"
  local pkgdir="$OUT/pkg-$name"
  rm -rf "$pkgdir"
  mkdir -p "$pkgdir/DEBIAN"
  cp -a "$destdir"/* "$pkgdir"/
  # product stamp
  mkdir -p "$pkgdir/usr/share/doc/$name"
  printf '%s\n' "$desc" >"$pkgdir/usr/share/doc/$name/README.AgentOS"
  depends=$(merge_depends "$depends" "$destdir")
  # provides already versioned by caller (versioned_provides)
  cat >"$pkgdir/DEBIAN/control" <<EOF
Package: $name
Version: $version
Section: gnome
Priority: optional
Architecture: amd64
Maintainer: AgentNet <dev@aiagentnet.cloud>
Depends: $depends
Conflicts: $conflicts
Replaces: $conflicts
Provides: $provides
Description: $desc
 AgentOS X self-built package. Long-term product does not follow Ubuntu
 deb names for compositor/shell. Built on Yu from forked upstream sources.
 Versioned Provides so gdm3/ubuntu-session (Depends: gnome-shell (>= …)) resolve.
 Full runtime Depends required (accident 2026-07-20: thin Depends → shell ldd fail after install).
EOF
  # postinst: compile schemas if present
  cat >"$pkgdir/DEBIAN/postinst" <<'EOF'
#!/bin/sh
set -e
if [ "$1" = configure ]; then
  if command -v glib-compile-schemas >/dev/null 2>&1; then
    glib-compile-schemas /usr/share/glib-2.0/schemas 2>/dev/null || true
  fi
  # Never exit 1 on ldd here — configure-time deps may still be resolved by apt -f.
  # Hard gate: assert-desktop-base after full package-set (accident: postinst exit blocked bake).
  if [ -x /usr/bin/gnome-shell ] && command -v ldd >/dev/null 2>&1; then
    if ldd /usr/bin/gnome-shell 2>/dev/null | grep -q 'not found'; then
      echo "agentos-gnome-shell postinst: WARN ldd missing (apt -f / package-set should fix):" >&2
      ldd /usr/bin/gnome-shell 2>/dev/null | grep 'not found' >&2 || true
    fi
  fi
fi
exit 0
EOF
  chmod 755 "$pkgdir/DEBIAN/postinst"
  dpkg-deb --build "$pkgdir" "$OUT/${name}_${version}_amd64.deb"
  log "built $OUT/${name}_${version}_amd64.deb"
  log "  Provides: $provides"
  log "  Depends: $depends"
}

# --- mutter ---
need_src mutter 'mutter-*/'
MUT_SRC=$(apply_agentos_patch_mutter)
log "building $MUT_SRC"
build_meson "$MUT_SRC"
# install product stamp into destdir
mkdir -p "$MUT_SRC/destdir/usr/share/agentos-x/shell-stack"
echo "agentos-mutter" >"$MUT_SRC/destdir/usr/share/agentos-x/shell-stack/product"
MUT_VER="46.2-1ubuntu0.24.04.16+agentos.${AGENTOS_REV}"
if [ -f "$MUT_SRC/debian/changelog" ]; then
  U=$(cd "$MUT_SRC" && dpkg-parsechangelog -S Version 2>/dev/null || true)
  # strip any prior +agentos.* then append once
  U="${U%%+agentos*}"
  [ -n "$U" ] && MUT_VER="${U}+agentos.${AGENTOS_REV}"
fi
MUT_PROVIDES=$(versioned_provides "$MUT_VER" mutter libmutter-14-0 mutter-common mutter-common-bin)
pack_deb "agentos-mutter" "$MUT_VER" "$MUTTER_CONFLICTS" \
  "$MUT_PROVIDES" \
  "$MUTTER_RUNTIME_DEPENDS" \
  "$MUT_SRC/destdir" \
  "AgentOS compositor (fork of mutter)"

# Install our mutter into the build host BEFORE gnome-shell meson (product raw material).
# Never leave gnome-shell linking against random half-removed Ubuntu libmutter mid-build.
MUT_DEB="$OUT/agentos-mutter_${MUT_VER}_amd64.deb"
if [ -f "$MUT_DEB" ] && [ "$(id -u)" -eq 0 ]; then
  log "installing $MUT_DEB as build raw material for gnome-shell"
  dpkg -i "$MUT_DEB" || true
  ldconfig 2>/dev/null || true
else
  log "WARN: could not dpkg -i agentos-mutter for build host (need root); gnome-shell build may fail"
fi

# --- gnome-shell ---
need_src gnome-shell 'gnome-shell-*/'
GS_SRC=$(apply_agentos_patch_gnome_shell)
log "building $GS_SRC"
build_meson "$GS_SRC"
mkdir -p "$GS_SRC/destdir/usr/share/agentos-x/shell-stack"
echo "agentos-gnome-shell" >"$GS_SRC/destdir/usr/share/agentos-x/shell-stack/product-shell"
GS_VER="46.0-0ubuntu6~24.04.14+agentos.${AGENTOS_REV}"
if [ -f "$GS_SRC/debian/changelog" ]; then
  U=$(cd "$GS_SRC" && dpkg-parsechangelog -S Version 2>/dev/null || true)
  U="${U%%+agentos*}"
  [ -n "$U" ] && GS_VER="${U}+agentos.${AGENTOS_REV}"
fi
# Versioned Provides: satisfies gdm3 Depends: gnome-shell (>= 3.37.90)
GS_PROVIDES=$(versioned_provides "$GS_VER" gnome-shell gnome-shell-common)
pack_deb "agentos-gnome-shell" "$GS_VER" "$GNOME_SHELL_CONFLICTS" \
  "$GS_PROVIDES" \
  "$GNOME_SHELL_RUNTIME_DEPENDS" \
  "$GS_SRC/destdir" \
  "AgentOS desktop shell (fork of gnome-shell)"

# install helper for product replace
cat >"$OUT/install-agentos-shell-stack.sh" <<'EOF'
#!/usr/bin/env bash
# Install agentos-mutter + agentos-gnome-shell replacing Ubuntu packages cleanly.
# Requires versioned Provides on agentos-gnome-shell so gdm3 apt-resolves without force.
set -euo pipefail
DIR="$(cd "$(dirname "$0")" && pwd)"
export DEBIAN_FRONTEND=noninteractive
MUT=$(ls "$DIR"/agentos-mutter_*+agentos.*.deb 2>/dev/null | sort -V | tail -1)
GS=$(ls "$DIR"/agentos-gnome-shell_*+agentos.*.deb 2>/dev/null | sort -V | tail -1)
[ -n "$MUT" ] && [ -n "$GS" ] || { echo "missing agentos debs in $DIR"; exit 1; }
echo "Installing $MUT + $GS"
# Prefer agentos Provides over reinstalling Ubuntu gnome-shell/mutter
cat >/etc/apt/preferences.d/99-agentos-shell-stack.pref <<'PREF'
Package: gnome-shell gnome-shell-common mutter mutter-common mutter-common-bin libmutter-14-0 libmutter-14-dev libmutter-test-14 mutter-14-tests gir1.2-mutter-14
Pin: release *
Pin-Priority: -1
PREF
apt-get remove -y --purge \
  mutter libmutter-14-0 libmutter-14-dev libmutter-test-14 \
  mutter-common mutter-common-bin mutter-14-tests gir1.2-mutter-14 \
  gnome-shell gnome-shell-common \
  2>/dev/null || true
dpkg -i "$MUT" "$GS"
apt-get -f install -y || true
# gdm3 / session should resolve via versioned Provides: gnome-shell (= …)
apt-get install -y --no-install-recommends \
  gdm3 ubuntu-session \
  gnome-shell-extension-appindicator \
  gnome-shell-extension-desktop-icons-ng \
  gnome-shell-extension-ubuntu-dock \
  gnome-shell-extension-ubuntu-tiling-assistant
systemctl enable gdm3 2>/dev/null || true
dpkg -l agentos-mutter agentos-gnome-shell gdm3 ubuntu-session
# show Provides satisfied
apt-cache show agentos-gnome-shell 2>/dev/null | grep -E '^Provides:' || dpkg-deb -I "$GS" | grep Provides
echo "install-agentos-shell-stack: done"
EOF
chmod 755 "$OUT/install-agentos-shell-stack.sh"

{
  echo "# agentos shell stack build $(date -u -Iseconds)"
  ls -lh "$OUT"/agentos-*.deb
  sha256sum "$OUT"/agentos-*.deb
  echo "MUTTER_CONFLICTS=$MUTTER_CONFLICTS"
  echo "GNOME_SHELL_CONFLICTS=$GNOME_SHELL_CONFLICTS"
} | tee "$OUT/BUILD_RECORD.md"

log "ALL OK → $OUT"
