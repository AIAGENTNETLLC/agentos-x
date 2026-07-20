#!/usr/bin/env bash
# =============================================================================
# 不重编 binary · 只给已有 fat deb 补全 Depends（+agentos.N → N+1 或指定 REV）
# 事故 2026-07-20：pack 时 Depends 过瘦 → 装盘后 gnome-shell ldd 缺库。
# =============================================================================
set -euo pipefail

OUT="${AGENTOS_SHELL_STACK_OUT:-/srv/agentnet-data/dev/debs/agentos-shell-stack}"
REV="${AGENTOS_SHELL_STACK_REV:-7}"

MUTTER_RUNTIME_DEPENDS="libc6,libglib2.0-0t64,libgtk-3-0t64,libwayland-server0,libwayland-client0,libx11-6,libxext6,libxi6,libxkbcommon0,libxkbcommon-x11-0,libxkbfile1,libgraphene-1.0-0,libjson-glib-1.0-0,libeis1,libei1,libdisplay-info1,libinput10,libudev1,libgbm1,libdrm2,libgles2,libcairo2,libpango-1.0-0,libpangocairo-1.0-0,libgudev-1.0-0,libwacom9,libcanberra0,libpipewire-0.3-0t64,libsystemd0,libcolord2,liblcms2-2,libxfixes3,libxrandr2,libxcomposite1,libxdamage1,libxcursor1,libxinerama1,libstartup-notification0,libxcb1,libxcb-randr0,libxcb-res0,libxcb-xfixes0,libx11-xcb1,libatk1.0-0t64,libatk-bridge2.0-0t64"

GNOME_SHELL_RUNTIME_DEPENDS="agentos-mutter,libc6,libglib2.0-0t64,libgtk-4-1,libgjs0g,gir1.2-glib-2.0,gir1.2-gtk-4.0,gir1.2-adw-1,gir1.2-accountsservice-1.0,gir1.2-atk-1.0,gir1.2-atspi-2.0,gir1.2-gcr-4,gir1.2-gdesktopenums-3.0,gir1.2-gdkpixbuf-2.0,gir1.2-gdm-1.0,gir1.2-geoclue-2.0,gir1.2-gnomebg-4.0,gir1.2-gnomebluetooth-3.0,gir1.2-gnomedesktop-4.0,gir1.2-graphene-1.0,gir1.2-gstreamer-1.0,gir1.2-gweather-4.0,gir1.2-freedesktop,gir1.2-ibus-1.0,gir1.2-nm-1.0,gir1.2-nma4-1.0,gir1.2-pango-1.0,gir1.2-polkit-1.0,gir1.2-rsvg-2.0,gir1.2-soup-3.0,gir1.2-upowerglib-1.0,gir1.2-webkit-6.0,gnome-settings-daemon,gsettings-desktop-schemas,gstreamer1.0-pipewire,libglib2.0-bin,python3,dconf-gsettings-backend,libatk-bridge2.0-0t64,libatk1.0-0t64,libcairo2,libecal-2.0-3,libedataserver-1.2-27t64,libgcr-4-4,libgdk-pixbuf-2.0-0,libgirepository-1.0-1,libgles2,libgnome-autoar-0-0,libgnome-desktop-4-2t64,libgraphene-1.0-0,libical3t64,libjson-glib-1.0-0,libnm0,libpango-1.0-0,libpipewire-0.3-0t64,libpolkit-agent-1-0,libpolkit-gobject-1-0,libpulse-mainloop-glib0,libpulse0,libsecret-1-0,libsystemd0,libx11-6,libxfixes3,libeis1,libei1,libdisplay-info1,libinput10,libstartup-notification0,libxcb-res0,libxkbfile1,libxkbcommon0,libxkbcommon-x11-0,libice6,libsm6,libxt6"

repack_one() {
  local old="$1" new_depends="$2"
  [ -f "$old" ] || { echo "missing $old" >&2; return 1; }
  local base ver name arch newver work
  name=$(dpkg-deb -f "$old" Package)
  ver=$(dpkg-deb -f "$old" Version)
  arch=$(dpkg-deb -f "$old" Architecture)
  # bump +agentos.N → REV
  if [[ "$ver" == *+agentos.* ]]; then
    newver="${ver%%+agentos*}+agentos.${REV}"
  else
    newver="${ver}+agentos.${REV}"
  fi
  work=$(mktemp -d)
  dpkg-deb -R "$old" "$work"
  # rewrite control Version + Depends; keep Conflicts/Replaces/Provides
  local conf repl prov desc maint sect prio
  conf=$(dpkg-deb -f "$old" Conflicts || true)
  repl=$(dpkg-deb -f "$old" Replaces || true)
  prov=$(dpkg-deb -f "$old" Provides || true)
  # rewrite Provides versions to match newver
  if [ -n "$prov" ]; then
    prov=$(echo "$prov" | sed -E "s/\(= [^)]+\)/(= ${newver//\//\\/})/g")
  fi
  maint=$(dpkg-deb -f "$old" Maintainer)
  sect=$(dpkg-deb -f "$old" Section)
  prio=$(dpkg-deb -f "$old" Priority)
  desc=$(dpkg-deb -f "$old" Description | head -1)
  cat >"$work/DEBIAN/control" <<EOF
Package: $name
Version: $newver
Section: ${sect:-gnome}
Priority: ${prio:-optional}
Architecture: $arch
Maintainer: ${maint:-AgentNet <dev@aiagentnet.cloud>}
Depends: $new_depends
Conflicts: $conf
Replaces: ${repl:-$conf}
Provides: $prov
Description: $desc
 AgentOS X product package. Depends repaired $(date -u +%Y-%m-%d) (shell runtime complete).
EOF
  # update postinst ldd warn if gnome-shell
  if [ "$name" = "agentos-gnome-shell" ]; then
    cat >"$work/DEBIAN/postinst" <<'EOF'
#!/bin/sh
set -e
if [ "$1" = configure ]; then
  if command -v glib-compile-schemas >/dev/null 2>&1; then
    glib-compile-schemas /usr/share/glib-2.0/schemas 2>/dev/null || true
  fi
  # WARN only — hard gate is assert-desktop-base after full package-set
  if [ -x /usr/bin/gnome-shell ] && command -v ldd >/dev/null 2>&1; then
    if ldd /usr/bin/gnome-shell 2>/dev/null | grep -q 'not found'; then
      echo "agentos-gnome-shell postinst: WARN ldd missing (expect apt -f / package-set):" >&2
      ldd /usr/bin/gnome-shell 2>/dev/null | grep 'not found' >&2 || true
    fi
  fi
fi
exit 0
EOF
    chmod 755 "$work/DEBIAN/postinst"
  fi
  local out="$OUT/${name}_${newver}_${arch}.deb"
  dpkg-deb --build "$work" "$out"
  rm -rf "$work"
  echo "OK $out"
  dpkg-deb -I "$out" | grep -E 'Package:|Version:|Depends:'
}

mkdir -p "$OUT"
MUT=$(ls -1 "$OUT"/agentos-mutter_*+agentos.*.deb 2>/dev/null | sort -V | tail -1 || true)
GS=$(ls -1 "$OUT"/agentos-gnome-shell_*+agentos.*.deb 2>/dev/null | sort -V | tail -1 || true)
[ -n "$MUT" ] || { echo "no agentos-mutter deb in $OUT" >&2; exit 1; }
[ -n "$GS" ] || { echo "no agentos-gnome-shell deb in $OUT" >&2; exit 1; }

echo "repack Depends only → +agentos.$REV"
repack_one "$MUT" "$MUTTER_RUNTIME_DEPENDS"
repack_one "$GS" "$GNOME_SHELL_RUNTIME_DEPENDS"
ls -lh "$OUT"/agentos-mutter_*+agentos.${REV}_*.deb "$OUT"/agentos-gnome-shell_*+agentos.${REV}_*.deb
echo "REPACK_DEPENDS_OK"
