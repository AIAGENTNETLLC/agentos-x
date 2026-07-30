#!/usr/bin/env bash
# AgentOS X · Seed GDM greeter display config so greeter/logout can light DP/HDMI.
# Installed as /usr/lib/agentos-x/gdm-greeter-display-seed
#
# Why: greeter runs as user gdm and does NOT inherit /home/agentx/.config/monitors.xml.
# After logout or cold greeter, mutter may leave a connected connector enabled=disabled
# → physical black screen. We seed greeter monitors + optional product template.
#
# Hang-safe: never `cat` DRM `modes` sysfs (can block under nouveau). Only `status`.

set -euo pipefail

PRODUCT_TEMPLATE="${AGENTOS_GREETER_MONITORS_TEMPLATE:-/usr/share/agentos-x/desktop-base/gdm/monitors-greeter.xml}"
USER_MONITORS="${AGENTOS_USER_MONITORS:-/home/agentx/.config/monitors.xml}"

# ── pure helpers (defined before argv so --self-test works) ───────────

# Return first DRM connector name with status=connected (e.g. DP-2).
first_connected_connector() {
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
      return 0
    fi
  done
  return 1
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

generate_monitors_xml() {
  local connector="$1"
  cat <<EOF
<monitors version="2">
  <configuration>
    <logicalmonitor>
      <x>0</x>
      <y>0</y>
      <scale>1</scale>
      <primary>yes</primary>
      <monitor>
        <monitorspec>
          <connector>${connector}</connector>
          <vendor>???</vendor>
          <product>Unknown</product>
          <serial>0</serial>
        </monitorspec>
        <mode>
          <width>1920</width>
          <height>1080</height>
          <rate>60.000</rate>
        </mode>
      </monitor>
    </logicalmonitor>
  </configuration>
  <configuration>
    <logicalmonitor>
      <x>0</x>
      <y>0</y>
      <scale>1</scale>
      <primary>yes</primary>
      <monitor>
        <monitorspec>
          <connector>${connector}</connector>
          <vendor>???</vendor>
          <product>Unknown</product>
          <serial>0</serial>
        </monitorspec>
        <mode>
          <width>2560</width>
          <height>1440</height>
          <rate>60.000</rate>
        </mode>
      </monitor>
    </logicalmonitor>
  </configuration>
  <configuration>
    <logicalmonitor>
      <x>0</x>
      <y>0</y>
      <scale>1</scale>
      <primary>yes</primary>
      <monitor>
        <monitorspec>
          <connector>${connector}</connector>
          <vendor>???</vendor>
          <product>Unknown</product>
          <serial>0</serial>
        </monitorspec>
        <mode>
          <width>3440</width>
          <height>1440</height>
          <rate>60.000</rate>
        </mode>
      </monitor>
    </logicalmonitor>
  </configuration>
</monitors>
EOF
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
  local td ok_xml bad_xml
  td="$(mktemp -d)"
  ok_xml="$td/ok.xml"
  bad_xml="$td/bad.xml"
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
  if ! monitors_xml_looks_sane "$ok_xml"; then
    echo "FAIL sane 1920x1080 should pass"; fail=1
  fi
  if monitors_xml_looks_sane "$bad_xml"; then
    echo "FAIL 1368x768 should be rejected"; fail=1
  fi
  local xml
  xml="$(generate_monitors_xml DP-2)"
  echo "$xml" | grep -q '<connector>DP-2</connector>' || { echo "FAIL generate connector"; fail=1; }
  echo "$xml" | grep -q '<width>1920</width>' || { echo "FAIL generate 1080p"; fail=1; }
  echo "$xml" | grep -q '<width>3440</width>' || { echo "FAIL generate ultrawide"; fail=1; }
  # strip logic unit check
  local stripped
  stripped="$(printf '%s' 'card0-DP-2' | sed -E 's/^card[0-9]+-//')"
  [ "$stripped" = "DP-2" ] || { echo "FAIL connector strip got $stripped"; fail=1; }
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

pick_source() {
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

if [ -f "$GDM_MON" ] && [ "$FORCE" -eq 0 ]; then
  if monitors_xml_looks_sane "$GDM_MON"; then
    echo "gdm-greeter-display-seed: keep existing $GDM_MON"
    chown -R "${OWNER}:${OWNER}" "$GDM_CFG" 2>/dev/null || true
    exit 0
  fi
  echo "gdm-greeter-display-seed: existing greeter monitors looks unsafe; replacing"
fi

SRC_FILE=""
if SRC_FILE="$(pick_source)"; then
  install -m 644 "$SRC_FILE" "$GDM_MON"
  echo "gdm-greeter-display-seed: installed from $SRC_FILE → $GDM_MON"
else
  CONN="$(first_connected_connector || true)"
  if [ -z "${CONN:-}" ]; then
    CONN="DP-2"
    echo "gdm-greeter-display-seed: no connected DRM status; default connector $CONN"
  else
    echo "gdm-greeter-display-seed: connected connector $CONN"
  fi
  generate_monitors_xml "$CONN" >"$GDM_MON"
  chmod 644 "$GDM_MON"
  echo "gdm-greeter-display-seed: generated multi-mode template → $GDM_MON"
fi

chown -R "${OWNER}:${OWNER}" "$GDM_CFG" 2>/dev/null || true
exit 0
