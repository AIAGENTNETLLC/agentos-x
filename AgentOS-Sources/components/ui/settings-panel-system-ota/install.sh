#!/bin/sh
# settings-panel-system-ota 0.5.0
# Sole human entry: standalone agentos-system-update (Check + Apply).
# CC embedded panel may be missing until control-center L1 rebuild.
set -e
ROOT="$(CDPATH= cd -- "$(dirname "$0")" && pwd)"
DEST="${AGENTOS_UI_OTA_HELPER_DIR:-/usr/local/lib/agentos/ui/settings-panel-system-ota}"
echo "settings-panel-system-ota 0.5.0: standalone System Update UI + helpers"

mkdir -p "$DEST/bin" "$DEST/templates" "$DEST/overlay" "$DEST/systemd" "$DEST"
install -m 0755 "$ROOT/bin/ota-i18n.sh" "$DEST/bin/ota-i18n.sh"
install -m 0755 "$ROOT/bin/ota-progress-lib.sh" "$DEST/bin/ota-progress-lib.sh"
install -m 0755 "$ROOT/bin/ota-status.sh" "$DEST/bin/ota-status.sh"
install -m 0755 "$ROOT/bin/ota-check.sh" "$DEST/bin/ota-check.sh"
install -m 0755 "$ROOT/bin/ota-apply.sh" "$DEST/bin/ota-apply.sh"
install -m 0755 "$ROOT/bin/ota-discover.sh" "$DEST/bin/ota-discover.sh"
install -m 0755 "$ROOT/bin/hide-system-panel-ota-group.sh" "$DEST/bin/hide-system-panel-ota-group.sh"
if [ -f "$ROOT/bin/agentos-system-update" ]; then
  install -m 0755 "$ROOT/bin/agentos-system-update" "$DEST/bin/agentos-system-update"
  install -m 0755 "$ROOT/bin/agentos-system-update" /usr/local/bin/agentos-system-update
  echo "OK: agentos-system-update (Check + Apply standalone UI)"
fi
if [ -d "$ROOT/systemd" ]; then
  install -m 0644 "$ROOT/systemd/agentos-ota-discover.service" "$DEST/systemd/agentos-ota-discover.service" 2>/dev/null || true
  install -m 0644 "$ROOT/systemd/agentos-ota-discover.timer" "$DEST/systemd/agentos-ota-discover.timer" 2>/dev/null || true
fi
install -m 0644 "$ROOT/state-machine.json" "$DEST/state-machine.json"
install -m 0644 "$ROOT/ui-wire.json" "$DEST/ui-wire.json"
install -m 0644 "$ROOT/contract.json" "$DEST/contract.json"
install -m 0644 "$ROOT/copy-catalog.json" "$DEST/copy-catalog.json"
install -m 0644 "$ROOT/AGPK_MANIFEST.json" "$DEST/AGPK_MANIFEST.json" 2>/dev/null || true

# Bake / rebuild truth for control-center System page (no dual OTA UI)
if [ -f "$ROOT/overlay/cc-system-panel.ui" ]; then
  install -m 0644 "$ROOT/overlay/cc-system-panel.ui" "$DEST/overlay/cc-system-panel.ui"
  echo "OK: overlay cc-system-panel.ui → $DEST/overlay (rebuild CC from this)"
fi

if [ -f "$ROOT/templates/agentos-system-update.desktop" ]; then
  for apps in /usr/share/applications /usr/local/share/applications; do
    mkdir -p "$apps" 2>/dev/null || true
    install -m 0644 "$ROOT/templates/agentos-system-update.desktop" \
      "$apps/agentos-system-update.desktop" 2>/dev/null || true
  done
  echo "OK: agentos-system-update.desktop (visible Check/Apply app)"
fi

if [ -f "$ROOT/templates/gnome-agentos-panel.desktop" ]; then
  install -m 0644 "$ROOT/templates/gnome-agentos-panel.desktop" "$DEST/templates/gnome-agentos-panel.desktop"
  # Install into ALL candidate dirs (do not break after first)
  for apps in \
    /opt/agentos-control-center/share/applications \
    /usr/local/share/applications \
    /usr/share/applications
  do
    if [ -d "$apps" ] || mkdir -p "$apps" 2>/dev/null; then
      install -m 0644 "$ROOT/templates/gnome-agentos-panel.desktop" "$apps/gnome-agentos-panel.desktop"
      # Standalone UI (not empty CC agentos panel). Visible + Check/Apply.
      sed -i \
        -e 's|X-GNOME-SystemSettings|X-GNOME-PersonalizationSettings|g' \
        -e 's|^Categories=.*|Categories=GNOME;GTK;Settings;DesktopSettings;X-GNOME-Settings-Panel;X-GNOME-PersonalizationSettings;|' \
        -e 's|^Exec=.*|Exec=agentos-system-update|' \
        -e 's|^TryExec=.*|TryExec=agentos-system-update|' \
        -e 's|^NoDisplay=.*|NoDisplay=false|' \
        -e 's|^Name\[zh_CN\]=.*|Name[zh_CN]=系统更新|' \
        -e 's|^Name=.*|Name=System Update|' \
        "$apps/gnome-agentos-panel.desktop" 2>/dev/null || true
      # ensure TryExec line exists
      grep -q '^TryExec=' "$apps/gnome-agentos-panel.desktop" 2>/dev/null \
        || echo "TryExec=agentos-system-update" >> "$apps/gnome-agentos-panel.desktop"
      echo "OK: gnome-agentos-panel.desktop → $apps (Exec=agentos-system-update)"
    fi
  done
fi
if [ -f "$ROOT/templates/cc-agentos-panel.ui.template" ]; then
  install -m 0644 "$ROOT/templates/cc-agentos-panel.ui.template" "$DEST/templates/cc-agentos-panel.ui.template"
fi

mkdir -p /usr/local/bin /usr/local/lib/agentos-x
ln -sfn "$DEST/bin/ota-status.sh" /usr/local/bin/agentos-ota-status
ln -sfn "$DEST/bin/ota-check.sh" /usr/local/bin/agentos-ota-check
ln -sfn "$DEST/bin/ota-apply.sh" /usr/local/bin/agentos-ota-apply
ln -sfn "$DEST/bin/ota-discover.sh" /usr/local/bin/agentos-ota-discover
# T11: user systemd units (enable best-effort when user session tools available)
if [ -d "$DEST/systemd" ] && [ -n "${SUDO_USER:-}" ]; then
  _uhome=$(getent passwd "${SUDO_USER}" 2>/dev/null | cut -d: -f6 || true)
  if [ -n "$_uhome" ]; then
    mkdir -p "$_uhome/.config/systemd/user"
    install -m 0644 "$DEST/systemd/agentos-ota-discover.service" \
      "$_uhome/.config/systemd/user/agentos-ota-discover.service" 2>/dev/null || true
    install -m 0644 "$DEST/systemd/agentos-ota-discover.timer" \
      "$_uhome/.config/systemd/user/agentos-ota-discover.timer" 2>/dev/null || true
    chown -R "${SUDO_USER}:" "$_uhome/.config/systemd/user" 2>/dev/null || true
    echo "OK: user timer units staged for ${SUDO_USER} (systemctl --user enable --now agentos-ota-discover.timer)"
  fi
fi
# Durable hide helper for OTA post-apply / ops
install -m 0755 "$ROOT/bin/hide-system-panel-ota-group.sh" \
  /usr/local/lib/agentos-x/hide-system-panel-ota-group.sh
ln -sfn /usr/local/lib/agentos-x/hide-system-panel-ota-group.sh \
  /usr/local/bin/agentos-hide-system-panel-ota 2>/dev/null || true

# Heal progress file left by prior root OTA (sticky /tmp trap)
PROGRESS="${AGENTOS_OTA_PROGRESS:-/tmp/agentos-ota-progress.json}"
if [ -e "$PROGRESS" ]; then
  if [ "$(id -u)" -eq 0 ]; then
    rm -f "$PROGRESS" 2>/dev/null || true
    printf '%s\n' '{"phase":"idle","message":"ready","percent":0}' >"$PROGRESS"
    chmod 666 "$PROGRESS" 2>/dev/null || true
    if [ -n "${SUDO_USER:-}" ]; then chown "${SUDO_USER}:" "$PROGRESS" 2>/dev/null || true; fi
    echo "OK: healed $PROGRESS permissions"
  elif command -v sudo >/dev/null 2>&1 && sudo -n true 2>/dev/null; then
    sudo -n rm -f "$PROGRESS" 2>/dev/null || true
    printf '%s\n' '{"phase":"idle","message":"ready","percent":0}' >"$PROGRESS" 2>/dev/null || true
    chmod a+rw "$PROGRESS" 2>/dev/null || true
    echo "OK: healed $PROGRESS via sudo -n"
  fi
fi

command -v update-desktop-database >/dev/null \
  && update-desktop-database /usr/share/applications /usr/local/share/applications \
       /opt/agentos-control-center/share/applications 2>/dev/null || true

if [ -f /usr/share/applications/gnome-agentos-panel.desktop ] \
  || [ -f /opt/agentos-control-center/share/applications/gnome-agentos-panel.desktop ]; then
  echo "OK: gnome-agentos-panel.desktop present (系统更新)"
else
  echo "NOTE: install AgentOS desktop image / OTA overlay for panel binary"
fi

# Converge: hide System page residual check/upgrade (sole entry = agentos panel)
# 0.4.8: must use ROOT (package dir); never an undefined path var.
if [ "$(id -u)" -eq 0 ]; then
  if [ -f "$ROOT/bin/hide-system-panel-ota-group.sh" ]; then
    echo "=== hide System hub OTA residual ==="
    sh "$ROOT/bin/hide-system-panel-ota-group.sh" || \
      echo "WARN: hide-system-panel-ota-group failed (non-fatal; rebuild CC from overlay)"
  fi
else
  echo "non-root: skip hide-system-panel-ota-group (run as root on OTA apply)"
fi

echo "OK: helpers+catalog+hide 0.4.8 in $DEST"
echo "    sole entry: Settings → 系统更新 (agentos)"
echo "    System hub OTA buttons: hidden / overlay"
