#!/usr/bin/env bash
# Install AgentOS desktop-base SOURCE overlays into rootfs or live system.
# Uses dpkg-divert for files we replace so upgrades do not silently restore stock.
set -euo pipefail

SELF="$(cd "$(dirname "$0")" && pwd)"
SRC="$(cd "$SELF/.." && pwd)"
ROOTFS="${ROOTFS:-}"

R() {
  # path in target
  if [ -n "$ROOTFS" ]; then echo "$ROOTFS$1"; else echo "$1"; fi
}

run_in_target() {
  if [ -n "$ROOTFS" ] && [ -d "$ROOTFS" ]; then
    chroot "$ROOTFS" "$@"
  else
    "$@"
  fi
}

if [ -n "$ROOTFS" ] && [ ! -d "$ROOTFS" ]; then
  echo "apply-source-overlays: bad ROOTFS=$ROOTFS" >&2
  exit 1
fi

if [ -z "$ROOTFS" ] && [ "$(id -u)" -ne 0 ]; then
  echo "apply-source-overlays: need root or ROOTFS=" >&2
  exit 1
fi

echo "=== apply-source-overlays (AgentOS desktop-base SOURCE) ==="
echo "  SRC=$SRC ROOTFS=${ROOTFS:-/}"

divert_and_install() {
  # divert_and_install <target-abs-path> <source-file>
  local target="$1" source="$2"
  local tpath
  tpath="$(R "$target")"
  [ -f "$source" ] || { echo "  SKIP missing source $source"; return 0; }
  mkdir -p "$(dirname "$tpath")"
  if [ -n "$ROOTFS" ]; then
    # divert inside chroot if dpkg available and file existed from package
    if [ -e "$tpath" ] || chroot "$ROOTFS" test -e "$target" 2>/dev/null; then
      chroot "$ROOTFS" dpkg-divert --local --rename --add "$target" 2>/dev/null || true
    fi
  else
    if [ -e "$target" ]; then
      dpkg-divert --local --rename --add "$target" 2>/dev/null || true
    fi
  fi
  install -m 644 "$source" "$tpath"
  echo "  INSTALLED $target  (from $(basename "$source"))"
}

# ── 1) GNOME Shell AgentOS theme (source CSS) ─────────────────────────
THEME_DST="/usr/share/gnome-shell/theme/AgentOS"
mkdir -p "$(R "$THEME_DST")"
install -m 644 "$SRC/gnome-shell/theme/AgentOS/gnome-shell.css" \
  "$(R "$THEME_DST/gnome-shell.css")"
install -m 644 "$SRC/gnome-shell/theme/AgentOS/gnome-shell-high-contrast.css" \
  "$(R "$THEME_DST/gnome-shell-high-contrast.css")" 2>/dev/null || true
# Also install as default user theme path helper
mkdir -p "$(R /usr/share/agentos-x/desktop-base/gnome-shell-theme)"
cp -a "$SRC/gnome-shell/theme/AgentOS/." "$(R /usr/share/agentos-x/desktop-base/gnome-shell-theme/)"
echo "  OK gnome-shell theme AgentOS CSS source"

# ── 2) GDM source ────────────────────────────────────────────────────
mkdir -p "$(R /etc/gdm3)" "$(R /etc/gdm3/Init)" \
  "$(R /etc/dconf/db/gdm.d)" \
  "$(R /usr/share/agentos-x/desktop-base/gdm)" \
  "$(R /usr/lib/agentos-x)" \
  "$(R /etc/systemd/system/gdm.service.d)"
if [ -f "$SRC/gdm/custom.conf" ]; then
  divert_and_install /etc/gdm3/custom.conf "$SRC/gdm/custom.conf"
fi
install -m 644 "$SRC/gdm/greeter.dconf-defaults" \
  "$(R /etc/dconf/db/gdm.d/90-agentos-greeter)"
install -m 644 "$SRC/gdm/agentos-gdm.css" \
  "$(R /usr/share/agentos-x/desktop-base/gdm/agentos-gdm.css)"
# Greeter display seed: multi-mode monitors template + hang-safe seed script
if [ -f "$SRC/gdm/monitors-greeter.xml" ]; then
  install -m 644 "$SRC/gdm/monitors-greeter.xml" \
    "$(R /usr/share/agentos-x/desktop-base/gdm/monitors-greeter.xml)"
  echo "  OK gdm monitors-greeter.xml template"
fi
if [ -f "$SRC/scripts/gdm-greeter-display-seed.sh" ]; then
  install -m 755 "$SRC/scripts/gdm-greeter-display-seed.sh" \
    "$(R /usr/lib/agentos-x/gdm-greeter-display-seed)"
  echo "  OK /usr/lib/agentos-x/gdm-greeter-display-seed"
else
  echo "  ERR missing gdm-greeter-display-seed.sh" >&2
  exit 1
fi
# X11 greeter Init: xrandr --auto before paint (logout/cold greeter light-up)
if [ -f "$SRC/gdm/Init-Default" ]; then
  install -m 755 "$SRC/gdm/Init-Default" "$(R /etc/gdm3/Init/Default)"
  echo "  OK /etc/gdm3/Init/Default (xrandr --auto + seed)"
fi
# PostSession: re-seed greeter monitors after soft logout (X -noreset skips Init)
# + TimedLogin paint window so greeter is not pure-black before desktop returns.
if [ -f "$SRC/gdm/PostSession-Default" ]; then
  mkdir -p "$(R /etc/gdm3/PostSession)"
  install -m 755 "$SRC/gdm/PostSession-Default" "$(R /etc/gdm3/PostSession/Default)"
  echo "  OK /etc/gdm3/PostSession/Default (connector-match reseed + timed paint)"
fi
# PreSession: restore AutomaticLogin after TimedLogin paint hands off to session
if [ -f "$SRC/gdm/PreSession-Default" ]; then
  mkdir -p "$(R /etc/gdm3/PreSession)"
  install -m 755 "$SRC/gdm/PreSession-Default" "$(R /etc/gdm3/PreSession/Default)"
  echo "  OK /etc/gdm3/PreSession/Default (restore AutomaticLogin)"
fi
# ── greeter GPU probe stub (black login / logo never paints) ──
if [ -f "$SRC/scripts/install-greeter-accel-stub.sh" ]; then
  ROOTFS="${ROOTFS:-}" bash "$SRC/scripts/install-greeter-accel-stub.sh"
  echo "  OK greeter check-accelerated hang-safe stub"
fi
# gdm.service drop-in: seed greeter monitors before every greeter start
if [ -f "$SRC/systemd/gdm-10-agentos-display-seed.conf" ]; then
  install -m 644 "$SRC/systemd/gdm-10-agentos-display-seed.conf" \
    "$(R /etc/systemd/system/gdm.service.d/10-agentos-display-seed.conf)"
  echo "  OK gdm.service.d/10-agentos-display-seed.conf"
fi
# Note: full greeter CSS in gresource requires gdm rebuild; dconf greeter + CSS archive are source truth for next gresource step
# greeter software-GL env (nouveau black greeter / dma_fence)
if [ -f "$SRC/gdm/gdm-environment.d-00-agentos-soft-gl.conf" ]; then
  mkdir -p "$(R /var/lib/gdm3/.config/environment.d)" "$(R /etc/gdm3)"
  install -m 644 "$SRC/gdm/gdm-environment.d-00-agentos-soft-gl.conf"     "$(R /var/lib/gdm3/.config/environment.d/00-agentos-soft-gl.conf)"
  chown -R gdm:gdm "$(R /var/lib/gdm3/.config)" 2>/dev/null || true
  echo "  OK gdm environment.d soft-GL (greeter llvmpipe)"
fi
# Xorg modesetting: user session must keep DRI2/glamor (no AccelMethod none).
# greeter soft-GL is ONLY via gdm environment.d above — not global xorg.
if [ -f "$SRC/xorg.conf.d/20-agentos-modesetting-stable.conf" ]; then
  mkdir -p "$(R /etc/X11/xorg.conf.d)"
  install -m 644 "$SRC/xorg.conf.d/20-agentos-modesetting-stable.conf" \
    "$(R /etc/X11/xorg.conf.d/20-agentos-modesetting-stable.conf)"
  if grep -E '^[[:space:]]*Option[[:space:]]+"AccelMethod"[[:space:]]+"none"' \
      "$(R /etc/X11/xorg.conf.d/20-agentos-modesetting-stable.conf)" >/dev/null 2>&1; then
    echo "  ERR xorg still has Option AccelMethod none (forces llvmpipe for all egui)" >&2
    exit 1
  fi
  echo "  OK xorg modesetting glamor/DRI (user HW GL; greeter soft-GL=gdm env only)"
fi
echo "  OK gdm source overlays (greeter display seed + Xorg greeter policy)"

# ── 3) Session source ────────────────────────────────────────────────
mkdir -p "$(R /usr/share/gnome-session/sessions)" \
  "$(R /usr/share/wayland-sessions)" \
  "$(R /usr/share/xsessions)" \
  "$(R /usr/local/bin)"
# Session wrapper: pure LANGUAGE chain before gnome-shell (kills GDM zh_CN:en_US:en)
_SESSION_LAUNCH=""
for _cand in \
  "$SRC/scripts/agentos-desktop-session.sh" \
  "$SRC/../agentos-desktop-session.sh" \
  "$(cd "$SRC/../.." 2>/dev/null && pwd)/agentos-desktop-session.sh" \
  "$(cd "$SELF/../../.." 2>/dev/null && pwd)/agentos-desktop-session.sh"
do
  if [ -f "$_cand" ]; then
    _SESSION_LAUNCH="$_cand"
    break
  fi
done
if [ -n "$_SESSION_LAUNCH" ]; then
  install -m 755 "$_SESSION_LAUNCH" "$(R /usr/local/bin/agentos-desktop-session)"
  echo "  OK agentos-desktop-session (pure locale chain)"
else
  echo "  WARN missing agentos-desktop-session.sh" >&2
fi
install -m 644 "$SRC/session/agentos-x.session" \
  "$(R /usr/share/gnome-session/sessions/agentos-x.session)"
install -m 644 "$SRC/session/agentos-x.desktop" \
  "$(R /usr/share/wayland-sessions/agentos-x.desktop)"
install -m 644 "$SRC/session/agentos-x-xorg.desktop" \
  "$(R /usr/share/xsessions/agentos-x.desktop)"
# systemd user drop-in: pull Shell + settings-daemons for session name agentos-x
# (ubuntu.session ships gnome-session@ubuntu.target.d; product session must mirror)
_SESSION_DROPIN_DIR="$(R /usr/lib/systemd/user/gnome-session@agentos-x.target.d)"
mkdir -p "$_SESSION_DROPIN_DIR"
if [ -f "$SRC/session/gnome-session@agentos-x.target.d/agentos.session.conf" ]; then
  install -m 644 "$SRC/session/gnome-session@agentos-x.target.d/agentos.session.conf" \
    "$_SESSION_DROPIN_DIR/agentos.session.conf"
  echo "  OK gnome-session@agentos-x.target.d (Requires=org.gnome.Shell.target)"
else
  echo "  ERR missing session systemd drop-in agentos.session.conf" >&2
  exit 1
fi
# Shell session modes (agentos-gnome-shell Conflicts gnome-shell-common and historically
# omitted /usr/share/gnome-shell/modes → GNOME_SHELL_SESSION_MODE=* paints black UI)
_MODES_DST="$(R /usr/share/gnome-shell/modes)"
mkdir -p "$_MODES_DST"
if [ -d "$SRC/session/modes" ]; then
  install -m 644 "$SRC/session/modes/agentos.json" "$_MODES_DST/agentos.json"
  install -m 644 "$SRC/session/modes/ubuntu.json" "$_MODES_DST/ubuntu.json"
  echo "  OK gnome-shell modes (agentos.json + ubuntu.json)"
else
  echo "  ERR missing src/session/modes/*.json" >&2
  exit 1
fi
# Default AccountsService / GDM session preference for product user agentx
mkdir -p "$(R /var/lib/AccountsService/users)" 2>/dev/null || true
if [ -f "$SRC/accountsservice/agentx" ]; then
  install -m 644 "$SRC/accountsservice/agentx" "$(R /var/lib/AccountsService/users/agentx)"
  echo "  OK AccountsService users/agentx → Session=agentos-x"
else
  # fallback inline pin (must not leave ubuntu session)
  cat >"$(R /var/lib/AccountsService/users/agentx)" <<'ASEOF'
[User]
Session=agentos-x
XSession=agentos-x
SystemAccount=false
ASEOF
  echo "  OK AccountsService users/agentx (inline fallback)"
fi
# skel hint for future users
mkdir -p "$(R /etc/skel/.config)"
echo "  OK session source agentos-x"

# ── 3b) NetworkManager: ethernet managed + default wired (DHCP) ───────
# package-set only pulls NM packages; without conf/profile, settings wired UI breaks.
_NM_SRC="$SRC/network-manager"
if [ -d "$_NM_SRC" ]; then
  mkdir -p "$(R /etc/NetworkManager/conf.d)" "$(R /etc/NetworkManager/system-connections)"
  if [ -f "$_NM_SRC/10-globally-managed-devices.conf" ]; then
    # Own stock path (Ubuntu may ship unmanaged eth-only policy)
    divert_and_install /etc/NetworkManager/conf.d/10-globally-managed-devices.conf \
      "$_NM_SRC/10-globally-managed-devices.conf"
    echo "  OK NM conf: 10-globally-managed-devices (ethernet managed)"
  else
    echo "  ERR missing 10-globally-managed-devices.conf" >&2
    exit 1
  fi
  if [ -f "$_NM_SRC/AgentOS-Wired.nmconnection" ]; then
    # NM requires 0600 or it ignores system-connections files
    install -m 600 "$_NM_SRC/AgentOS-Wired.nmconnection" \
      "$(R /etc/NetworkManager/system-connections/AgentOS-Wired.nmconnection)"
    echo "  OK NM default wired profile AgentOS-Wired (DHCP autoconnect)"
  else
    echo "  ERR missing AgentOS-Wired.nmconnection" >&2
    exit 1
  fi
else
  echo "  ERR missing src/network-manager/" >&2
  exit 1
fi

# ── 3c) polkit: seat users may control NetworkManager / Wi‑Fi + locale ─
_POLKIT_SRC="$SRC/polkit"
mkdir -p "$(R /etc/polkit-1/rules.d)"
if [ -f "$_POLKIT_SRC/50-agentos-network.rules" ]; then
  install -m 644 "$_POLKIT_SRC/50-agentos-network.rules" \
    "$(R /etc/polkit-1/rules.d/50-agentos-network.rules)"
  echo "  OK polkit 50-agentos-network (NM/Wi‑Fi for netdev/sudo seat)"
else
  echo "  WARN missing polkit/50-agentos-network.rules" >&2
fi
if [ -f "$_POLKIT_SRC/50-agentos-locale.rules" ]; then
  install -m 644 "$_POLKIT_SRC/50-agentos-locale.rules" \
    "$(R /etc/polkit-1/rules.d/50-agentos-locale.rules)"
  echo "  OK polkit 50-agentos-locale (language switch for sudo/netdev)"
else
  echo "  WARN missing polkit/50-agentos-locale.rules" >&2
fi

# ── 3d) xrdb timeout wrap — language soft-logout must re-enter session ─
# Without this, Xsession can hang forever on xrdb and top bar never follows.
if [ -f "$SRC/scripts/install-xrdb-timeout-wrap.sh" ]; then
  export ROOTFS="${ROOTFS:-}"
  bash "$SRC/scripts/install-xrdb-timeout-wrap.sh"
else
  echo "  WARN missing install-xrdb-timeout-wrap.sh" >&2
fi

# ── 3e) GDM greeter theme gresource — logo CSS must be inside gresource ─
if [ -f "$SRC/scripts/install-gdm-theme-agentos.sh" ]; then
  export ROOTFS="${ROOTFS:-}"
  bash "$SRC/scripts/install-gdm-theme-agentos.sh" || \
    echo "  WARN install-gdm-theme-agentos failed (greeter CSS may stay stock)" >&2
else
  echo "  WARN missing install-gdm-theme-agentos.sh" >&2
fi

# ── 3f) Session shell gresource — quick settings polish / panel ─
if [ -f "$SRC/scripts/install-shell-theme-agentos.sh" ]; then
  export ROOTFS="${ROOTFS:-}"
  bash "$SRC/scripts/install-shell-theme-agentos.sh" || \
    echo "  WARN install-shell-theme-agentos failed (quick toggles may stay stock)" >&2
else
  echo "  WARN missing install-shell-theme-agentos.sh" >&2
fi

# ── 4) gschema overrides (source) ─────────────────────────────────────
mkdir -p "$(R /usr/share/glib-2.0/schemas)"
install -m 644 "$SRC/schemas/90_agentos-desktop.gschema.override" \
  "$(R /usr/share/glib-2.0/schemas/90_agentos-desktop.gschema.override)"
if run_in_target glib-compile-schemas /usr/share/glib-2.0/schemas 2>/dev/null; then
  echo "  OK glib-compile-schemas"
else
  echo "  WARN glib-compile-schemas failed (schemas still installed)" >&2
fi

# ── 4b) logind：禁空闲自动 suspend（与 gschema power nothing 双保险）──────
if [ -f "$SRC/systemd/logind-10-agentos-power.conf" ]; then
  mkdir -p "$(R /etc/systemd/logind.conf.d)"
  install -m 644 "$SRC/systemd/logind-10-agentos-power.conf" \
    "$(R /etc/systemd/logind.conf.d/10-agentos-power.conf)"
  echo "  OK logind 10-agentos-power.conf (IdleAction=ignore)"
else
  echo "  WARN missing src/systemd/logind-10-agentos-power.conf" >&2
fi

# ── 5) dconf greeter update ───────────────────────────────────────────
if run_in_target dconf update 2>/dev/null; then
  echo "  OK dconf update"
else
  echo "  WARN dconf update skipped" >&2
fi

# ── 6) 材料包/依赖面自主品牌化（os-release · session · docs · login logo）──
if [ -f "$SRC/scripts/apply-material-rebrand.sh" ]; then
  export ROOTFS="${ROOTFS:-}"
  bash "$SRC/scripts/apply-material-rebrand.sh"
  echo "  OK material rebrand (identity + login + hide Ubuntu product surface)"
elif [ -f "$SRC/scripts/apply-login-brand.sh" ]; then
  export ROOTFS="${ROOTFS:-}"
  bash "$SRC/scripts/apply-login-brand.sh"
  echo "  OK login brand only (WARN: full material rebrand script missing)"
else
  echo "  ERR missing apply-material-rebrand / apply-login-brand" >&2
  exit 1
fi

# ── 7) Source provenance stamp ────────────────────────────────────────
mkdir -p "$(R /etc/agentx)" "$(R /usr/share/agentos-x/desktop-base)"
{
  echo "source_overlays=1"
  echo "gnome_shell_theme=AgentOS"
  echo "session=agentos-x"
  echo "gdm_overlay=1"
  echo "gdm_greeter_display_seed=1"
  echo "gdm_wayland_enable=false"
  echo "gschema_override=90_agentos-desktop"
  echo "logind_power=10-agentos-power"
  echo "sleep_inactive_default=nothing"
  echo "applied_at=$(date -u +%Y-%m-%dT%H:%M:%SZ)"
  echo "src_tree=deploy/desktop-image/desktop-base/src"
} >"$(R /etc/agentx/desktop-base.source.manifest)"

# copy patch notes for audit
mkdir -p "$(R /usr/share/agentos-x/desktop-base/patches)"
cp -a "$SRC/patches/." "$(R /usr/share/agentos-x/desktop-base/patches/)" 2>/dev/null || true
cp -a "$SRC/README.md" "$(R /usr/share/agentos-x/desktop-base/SRC_README.md)" 2>/dev/null || true

echo "=== apply-source-overlays: done ==="
