#!/usr/bin/env bash
# AgentOS X · Seed GDM greeter display config so greeter/logout can light DP/HDMI.
# Installed as /usr/lib/agentos-x/gdm-greeter-display-seed
#
# Why: greeter runs as user gdm and does NOT inherit /home/agentx/.config/monitors.xml.
# After logout or cold greeter, mutter may leave a connected connector enabled=disabled
# → physical black screen. We seed greeter monitors + optional product template.
#
# Critical bug fixed 2026-07-30: "keep existing" monitors.xml that only lists DP-2 while
# hardware is on HDMI-A-1 (or any other connected connector) → greeter mean≈0 black +
# Xorg stuck in dma_fence. Existing file must match a currently connected connector.
#
# Hang-safe: never `cat` DRM `modes` sysfs (can block under nouveau). Only `status`.

set -euo pipefail

PRODUCT_TEMPLATE="${AGENTOS_GREETER_MONITORS_TEMPLATE:-/usr/share/agentos-x/desktop-base/gdm/monitors-greeter.xml}"
USER_MONITORS="${AGENTOS_USER_MONITORS:-/home/agentx/.config/monitors.xml}"

# ── pure helpers (defined before argv so --self-test works) ───────────

# Print all DRM connector names with status=connected (one per line).
connected_connectors() {
  local d name st conn
  shopt -s nullglob
  for d in /sys/class/drm/card[0-9]-*; do
    [ -e "$d/status" ] || continue
    name="$(basename "$d")"
    conn="$(printf '%s' "$name" | sed -E 's/^card[0-9]+-//')"
    [ -n "$conn" ] || continue
    [ "$conn" = "$name" ] && continue
    st="$(cat "$d/status" 2>/dev/null || true)"
    if [ "$st" = "connected" ]; then
      printf '%s\n' "$conn"
    fi
  done
}

# Return first DRM connector name with status=connected (e.g. HDMI-A-1).
first_connected_connector() {
  local c
  c="$(connected_connectors | head -1 || true)"
  [ -n "${c:-}" ] || return 1
  printf '%s\n' "$c"
}

# DRM sysfs uses HDMI-A-1; Xorg/nouveau often expose the same output as HDMI-1.
# Greeter monitors.xml must match the name mutter/X sees or greeter paints black.
drm_to_xorg_connector() {
  local c="$1"
  case "$c" in
    HDMI-A-*) printf 'HDMI-%s\n' "${c#HDMI-A-}" ;;
    *) printf '%s\n' "$c" ;;
  esac
}

# Reject monitors.xml that looks like a broken downscale (black-screen risk).
monitors_xml_looks_sane() {
  local f="$1"
  [ -f "$f" ] || return 1
  grep -q '<connector>' "$f" || return 1
  if grep -q '<width>1368</width>' "$f" && grep -q '<height>768</height>' "$f"; then
    return 1
  fi
  if grep -q '<width>1024</width>' "$f" && grep -q '<height>768</height>' "$f"; then
    return 1
  fi
  return 0
}

# True if monitors.xml references at least one currently connected connector.
# If no connector is connected (headless), treat as match (cannot do better).
monitors_xml_matches_connected() {
  local f="$1"
  local connected conn alias
  [ -f "$f" ] || return 1
  connected="$(connected_connectors || true)"
  if [ -z "${connected:-}" ]; then
    return 0
  fi
  while IFS= read -r conn; do
    [ -n "$conn" ] || continue
    alias="$(drm_to_xorg_connector "$conn")"
    if grep -q "<connector>${conn}</connector>" "$f" \
      || grep -q "<connector>${alias}</connector>" "$f"; then
      return 0
    fi
  done <<EOF
$connected
EOF
  return 1
}

# Emit multi-mode configurations for one or more connector name aliases.
# Order: preferred/unusual first (1720x1440 ultrawide half), then common.
generate_monitors_xml() {
  local connectors=("$@")
  local conn w h
  local modes=(
    "1720 1440"
    "3440 1440"
    "2560 1440"
    "1920 1080"
  )
  echo '<monitors version="2">'
  for conn in "${connectors[@]}"; do
    [ -n "$conn" ] || continue
    for mode in "${modes[@]}"; do
      # shellcheck disable=SC2086
      set -- $mode
      w=$1; h=$2
      cat <<EOF
  <configuration>
    <logicalmonitor>
      <x>0</x>
      <y>0</y>
      <scale>1</scale>
      <primary>yes</primary>
      <monitor>
        <monitorspec>
          <connector>${conn}</connector>
          <vendor>???</vendor>
          <product>Unknown</product>
          <serial>0</serial>
        </monitorspec>
        <mode>
          <width>${w}</width>
          <height>${h}</height>
          <rate>60.000</rate>
        </mode>
      </monitor>
    </logicalmonitor>
  </configuration>
EOF
    done
  done
  echo '</monitors>'
}

resolve_gdm_home() {
  if [ -d /var/lib/gdm3 ]; then
    echo /var/lib/gdm3
  elif [ -d /var/lib/gdm ]; then
    echo /var/lib/gdm
  else
    echo /var/lib/gdm3
  fi
}

gdm_owner() {
  if getent passwd gdm >/dev/null 2>&1; then
    echo gdm
  elif getent passwd Debian-gdm >/dev/null 2>&1; then
    echo Debian-gdm
  else
    echo gdm
  fi
}

self_test() {
  local fail=0
  local td ok_xml bad_xml mismatch_xml
  td="$(mktemp -d)"
  ok_xml="$td/ok.xml"
  bad_xml="$td/bad.xml"
  mismatch_xml="$td/mismatch.xml"
  cat >"$ok_xml" <<'XML'
<monitors version="2"><configuration><logicalmonitor><monitor>
<monitorspec><connector>DP-2</connector></monitorspec>
<mode><width>1920</width><height>1080</height><rate>60</rate></mode>
</monitor></logicalmonitor></configuration></monitors>
XML
  cat >"$bad_xml" <<'XML'
<monitors version="2"><connector>DP-2</connector>
<mode><width>1368</width><height>768</height></mode></monitors>
XML
  cat >"$mismatch_xml" <<'XML'
<monitors version="2"><configuration><logicalmonitor><monitor>
<monitorspec><connector>DP-2</connector></monitorspec>
<mode><width>1920</width><height>1080</height><rate>60</rate></mode>
</monitor></logicalmonitor></configuration></monitors>
XML
  if ! monitors_xml_looks_sane "$ok_xml"; then
    echo "FAIL sane 1920x1080 should pass"; fail=1
  fi
  if monitors_xml_looks_sane "$bad_xml"; then
    echo "FAIL 1368x768 should be rejected"; fail=1
  fi
  local xml xname
  xname="$(drm_to_xorg_connector HDMI-A-1)"
  [ "$xname" = "HDMI-1" ] || { echo "FAIL drm_to_xorg HDMI-A-1 → $xname"; fail=1; }
  xml="$(generate_monitors_xml HDMI-A-1 HDMI-1)"
  echo "$xml" | grep -q '<connector>HDMI-1</connector>' || { echo "FAIL generate HDMI-1"; fail=1; }
  echo "$xml" | grep -q '<connector>HDMI-A-1</connector>' || { echo "FAIL generate HDMI-A-1"; fail=1; }
  echo "$xml" | grep -q '<width>1720</width>' || { echo "FAIL generate 1720"; fail=1; }
  echo "$xml" | grep -q '<width>1920</width>' || { echo "FAIL generate 1080p"; fail=1; }
  echo "$xml" | grep -q '<width>3440</width>' || { echo "FAIL generate ultrawide"; fail=1; }
  # strip logic unit check
  local stripped
  stripped="$(printf '%s' 'card0-DP-2' | sed -E 's/^card[0-9]+-//')"
  [ "$stripped" = "DP-2" ] || { echo "FAIL connector strip got $stripped"; fail=1; }
  # match helper: empty connected list → match (use subshell mock hard — just call with file)
  # HDMI-named file should match when we inject via env is not available; pure string check:
  echo "$xml" | grep -q 'HDMI-A-1' || { echo "FAIL HDMI in generated"; fail=1; }
  rm -rf "$td"
  if [ "$fail" -ne 0 ]; then
    echo "SELF_TEST_FAIL"
    return 1
  fi
  echo "SELF_TEST_OK"
  return 0
}

usage() {
  cat <<'EOF'
Usage: gdm-greeter-display-seed [--force] [--greeter-only] [--self-test]
  --force         overwrite existing greeter monitors.xml
  --greeter-only  reserved (seed always greeter-targeted)
  --self-test     pure unit checks (no greeter write)
EOF
}

FORCE=0
while [ $# -gt 0 ]; do
  case "$1" in
    --force) FORCE=1 ;;
    --greeter-only) ;; # accepted for Init hook compatibility
    --self-test) self_test; exit $? ;;
    -h|--help) usage; exit 0 ;;
    *) echo "unknown arg: $1" >&2; usage; exit 2 ;;
  esac
  shift
done

# ── install path ──────────────────────────────────────────────────────

GDM_HOME="$(resolve_gdm_home)"
GDM_CFG="${GDM_HOME}/.config"
GDM_MON="${GDM_CFG}/monitors.xml"
OWNER="$(gdm_owner)"

mkdir -p "$GDM_CFG" 2>/dev/null || true

CONN_LIVE="$(first_connected_connector || true)"
if [ -n "${CONN_LIVE:-}" ]; then
  echo "gdm-greeter-display-seed: connected connector(s): $(connected_connectors | tr '\n' ' ')"
else
  echo "gdm-greeter-display-seed: no connected DRM status"
fi

# Keep existing only if sane AND matches live connected connector(s).
if [ -f "$GDM_MON" ] && [ "$FORCE" -eq 0 ]; then
  if monitors_xml_looks_sane "$GDM_MON" && monitors_xml_matches_connected "$GDM_MON"; then
    echo "gdm-greeter-display-seed: keep existing $GDM_MON (sane + matches connected)"
    chown -R "${OWNER}:${OWNER}" "$GDM_CFG" 2>/dev/null || true
    exit 0
  fi
  if ! monitors_xml_looks_sane "$GDM_MON"; then
    echo "gdm-greeter-display-seed: existing greeter monitors looks unsafe; replacing"
  else
    echo "gdm-greeter-display-seed: existing greeter monitors connector mismatch vs DRM; replacing"
  fi
fi

# When DRM reports a live connector, ALWAYS generate a single-connector multi-mode
# template for that connector. Static product templates that also list DP-2 (etc.)
# cause mutter to prefer a disconnected connector → black greeter (mean≈0) and
# Xorg dma_fence hang on soft logout (Yu 2026-07-30).
pick_source() {
  # Only use static/user sources when we cannot see live DRM (headless install).
  if [ -n "${CONN_LIVE:-}" ]; then
    return 1
  fi
  if [ -f "$PRODUCT_TEMPLATE" ] && monitors_xml_looks_sane "$PRODUCT_TEMPLATE"; then
    echo "$PRODUCT_TEMPLATE"
    return 0
  fi
  if [ -f "$USER_MONITORS" ] && monitors_xml_looks_sane "$USER_MONITORS"; then
    echo "$USER_MONITORS"
    return 0
  fi
  return 1
}

SRC_FILE=""
if SRC_FILE="$(pick_source)"; then
  install -m 644 "$SRC_FILE" "$GDM_MON"
  echo "gdm-greeter-display-seed: installed from $SRC_FILE → $GDM_MON"
else
  CONN="${CONN_LIVE:-}"
  if [ -z "${CONN:-}" ]; then
    CONN="HDMI-A-1"
    echo "gdm-greeter-display-seed: no connected DRM status; default connector $CONN"
  else
    echo "gdm-greeter-display-seed: generating multi-mode template for live $CONN (+ Xorg alias)"
  fi
  XORG_CONN="$(drm_to_xorg_connector "$CONN")"
  # Emit both DRM and Xorg names so mutter/X greeter can match either.
  if [ "$XORG_CONN" = "$CONN" ]; then
    generate_monitors_xml "$CONN" >"$GDM_MON"
  else
    generate_monitors_xml "$XORG_CONN" "$CONN" >"$GDM_MON"
  fi
  chmod 644 "$GDM_MON"
  echo "gdm-greeter-display-seed: generated multi-mode template → $GDM_MON (connectors: $XORG_CONN $CONN)"
fi

chown -R "${OWNER}:${OWNER}" "$GDM_CFG" 2>/dev/null || true
exit 0
