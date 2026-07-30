#!/usr/bin/env bash
# Fail if desktop base is stock Ubuntu meta path without AgentOS manufacture evidence.
set -euo pipefail

ROOTFS="${ROOTFS:-}"
P() {
  if [ -n "$ROOTFS" ]; then
    echo "$ROOTFS$1"
  else
    echo "$1"
  fi
}

FAIL=0
fail() { echo "assert-desktop-base FAIL: $*" >&2; FAIL=1; }

# Must have manufacture evidence
[ -f "$(P /etc/agentx/desktop-base.manifest)" ] || fail "missing /etc/agentx/desktop-base.manifest"
[ -f "$(P /etc/agentx/desktop-base.version)" ] || fail "missing /etc/agentx/desktop-base.version"
[ -f "$(P /etc/agentos-release)" ] || fail "missing /etc/agentos-release"
[ -f "$(P /etc/agentx/desktop-base.source.manifest)" ] || fail "missing desktop-base.source.manifest (source overlays)"
[ -f "$(P /usr/share/gnome-session/sessions/agentos-x.session)" ] || fail "missing agentos-x.session source install"
_session_dropin="$(P /usr/lib/systemd/user/gnome-session@agentos-x.target.d/agentos.session.conf)"
if [ ! -f "$_session_dropin" ]; then
  fail "missing gnome-session@agentos-x.target.d/agentos.session.conf (Shell never pulled → blank desktop)"
elif ! grep -q 'Requires=org.gnome.Shell.target' "$_session_dropin"; then
  fail "agentos.session.conf missing Requires=org.gnome.Shell.target"
fi
# modes: fat agentos-gnome-shell replaces gnome-shell-common; without modes/*.json
# GNOME_SHELL_SESSION_MODE=agentos|ubuntu → black compositor stage (2026-07-21 fb capture)
_mode_agentos="$(P /usr/share/gnome-shell/modes/agentos.json)"
_mode_ubuntu="$(P /usr/share/gnome-shell/modes/ubuntu.json)"
[ -f "$_mode_agentos" ] || fail "missing /usr/share/gnome-shell/modes/agentos.json (shell mode → black UI)"
[ -f "$_mode_ubuntu" ] || fail "missing /usr/share/gnome-shell/modes/ubuntu.json (compat for ubuntu.desktop)"
[ -f "$(P /usr/share/gnome-shell/theme/AgentOS/gnome-shell.css)" ] || fail "missing AgentOS gnome-shell.css source"
# stylesheetName must resolve under /usr/share/gnome-shell/theme/ — bare gnome-shell.css
# died after Conflicts gnome-shell-common (no default theme) → black desktop (x.0.3-test field)
for _mf in "$_mode_agentos" "$_mode_ubuntu"; do
  _ss=$(grep -o '"stylesheetName"[[:space:]]*:[[:space:]]*"[^"]*"' "$_mf" 2>/dev/null | head -1 | sed 's/.*"\([^"]*\)"$/\1/')
  if [ -z "$_ss" ]; then
    fail "mode $(basename "$_mf") missing stylesheetName"
    continue
  fi
  if [ ! -f "$(P /usr/share/gnome-shell/theme/$_ss)" ]; then
    fail "mode stylesheet not on disk: /usr/share/gnome-shell/theme/$_ss (from $(basename "$_mf"))"
  fi
  case "$_ss" in
    AgentOS/*) ;;
    *) fail "mode stylesheetName must be AgentOS/* after fat shell (got $_ss) — else black UI" ;;
  esac
done

# NetworkManager: package-set alone is not enough — ethernet must be managed + default wired profile
_nm_conf="$(P /etc/NetworkManager/conf.d/10-globally-managed-devices.conf)"
_nm_wired="$(P /etc/NetworkManager/system-connections/AgentOS-Wired.nmconnection)"
if [ ! -f "$_nm_conf" ]; then
  fail "missing NM 10-globally-managed-devices.conf (ethernet not under NM → settings wired broken)"
elif ! grep -q 'except:type:ethernet' "$_nm_conf"; then
  fail "NM managed-devices conf missing except:type:ethernet"
fi
if [ ! -f "$_nm_wired" ]; then
  fail "missing AgentOS-Wired.nmconnection (no default DHCP wired profile)"
else
  # NM ignores profiles that are world-readable
  _mode=$(stat -c '%a' "$_nm_wired" 2>/dev/null || stat -f '%OLp' "$_nm_wired" 2>/dev/null || echo "")
  if [ -n "$_mode" ] && [ "$_mode" != "600" ] && [ "$_mode" != "0600" ]; then
    fail "AgentOS-Wired.nmconnection mode=$_mode (must be 600)"
  fi
  grep -q 'method=auto' "$_nm_wired" || fail "AgentOS-Wired must use ipv4 method=auto (DHCP default)"
fi
[ -f "$(P /usr/share/glib-2.0/schemas/90_agentos-desktop.gschema.override)" ] || fail "missing gschema override source"
# Power: default nothing = no idle auto-suspend; must match UI shell-chrome gsettings.ini
if [ -f "$(P /usr/share/glib-2.0/schemas/90_agentos-desktop.gschema.override)" ]; then
  grep -q "sleep-inactive-ac-type='nothing'" "$(P /usr/share/glib-2.0/schemas/90_agentos-desktop.gschema.override)" \
    || fail "gschema power: sleep-inactive-ac-type must be nothing (idle no auto-suspend)"
  grep -q "sleep-inactive-battery-type='nothing'" "$(P /usr/share/glib-2.0/schemas/90_agentos-desktop.gschema.override)" \
    || fail "gschema power: sleep-inactive-battery-type must be nothing"
fi
[ -f "$(P /etc/systemd/logind.conf.d/10-agentos-power.conf)" ] \
  || fail "missing logind 10-agentos-power.conf (IdleAction=ignore; OS not steal idle)"
# Settings open path (x.0.1 设置打不开：缺 wrapper / 缺 CC)
if [ -x "$(P /opt/agentos-control-center/bin/agentos-control-center)" ]; then
  [ -x "$(P /usr/local/bin/agentos-settings)" ] \
    || fail "CC present but missing /usr/local/bin/agentos-settings wrapper"
fi
if [ -f "$(P /etc/agentx/desktop-base.manifest)" ]; then
  grep -q 'manufactured=1' "$(P /etc/agentx/desktop-base.manifest)" \
    || fail "manifest not manufactured=1"
  grep -q 'source_overlays=1' "$(P /etc/agentx/desktop-base.manifest)" \
    || fail "manifest missing source_overlays=1"
fi

# os-release product keys
if [ -f "$(P /etc/os-release)" ]; then
  grep -q 'AGENTOS_EDITION=' "$(P /etc/os-release)" \
    || fail "os-release missing AGENTOS_EDITION"
fi

# Update surface should be masked (desktop file override or list)
if [ -d "$(P /usr/local/share/applications)" ] || [ -f "$(P /etc/xdg/autostart/update-notifier.desktop)" ]; then
  :
else
  echo "assert-desktop-base WARN: update surface paths not found (may be pre-adapt)" >&2
fi

# Product shell must resolve dynamic libs (2026-07-20: thin Depends → install boots but shell dead)
_gs="$(P /usr/bin/gnome-shell)"
if [ -x "$_gs" ]; then
  if command -v ldd >/dev/null 2>&1 || [ -x /usr/bin/ldd ]; then
    _miss=$(ldd "$_gs" 2>/dev/null | grep 'not found' || true)
    if [ -n "$_miss" ]; then
      fail "gnome-shell ldd missing libs (agentos-gnome-shell Depends/package-set incomplete):"
      echo "$_miss" >&2
    fi
  fi
else
  fail "missing /usr/bin/gnome-shell (agentos-gnome-shell not installed in rootfs)"
fi

# Greeter light-up (2026-07-30): Xorg greeter needs X server + xrandr under no-install-recommends
_gdm_conf="$(P /etc/gdm3/custom.conf)"
if [ -f "$_gdm_conf" ] && grep -Eiq '^WaylandEnable=false' "$_gdm_conf"; then
  [ -x "$(P /usr/lib/agentos-x/gdm-greeter-display-seed)" ] \
    || fail "WaylandEnable=false but missing /usr/lib/agentos-x/gdm-greeter-display-seed"
  [ -x "$(P /etc/gdm3/Init/Default)" ] \
    || fail "WaylandEnable=false but missing /etc/gdm3/Init/Default"
  [ -f "$(P /etc/systemd/system/gdm.service.d/10-agentos-display-seed.conf)" ] \
    || fail "WaylandEnable=false but missing gdm.service.d/10-agentos-display-seed.conf"
  # X server binary (package xserver-xorg / xserver-xorg-core)
  if [ ! -x "$(P /usr/lib/xorg/Xorg)" ] && [ ! -x "$(P /usr/bin/Xorg)" ]; then
    fail "WaylandEnable=false but Xorg binary missing (need xserver-xorg in package-set; gdm3 Recommends alone insufficient)"
  fi
  # xrandr for Init/Default light-up
  if [ ! -x "$(P /usr/bin/xrandr)" ]; then
    fail "WaylandEnable=false but /usr/bin/xrandr missing (need x11-xserver-utils in package-set)"
  fi
fi

if [ "$FAIL" -ne 0 ]; then
  exit 1
fi
echo "assert-desktop-base: PASS"
