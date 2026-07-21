#!/bin/sh
# system-notify UI — subscribe agentx notify bus (Spec 2026-07-20 §6)
set -e
ROOT="$(CDPATH= cd -- "$(dirname "$0")" && pwd)"
DEST="${AGENTOS_UI_NOTIFY_DIR:-/usr/share/agentos-x/ui/system-notify}"
echo "system-notify 1.0.0 (toast + center; no CDN probe)"

if [ "$(id -u)" -eq 0 ]; then
  mkdir -p "$DEST/bin" /etc/xdg/autostart /usr/local/bin
  install -m 0755 "$ROOT/bin/agentos-system-notify" "$DEST/bin/agentos-system-notify"
  ln -sfn "$DEST/bin/agentos-system-notify" /usr/local/bin/agentos-system-notify
  if [ -f "$ROOT/templates/agentos-system-notify.desktop" ]; then
    install -m 0644 "$ROOT/templates/agentos-system-notify.desktop" \
      /usr/share/applications/agentos-system-notify.desktop
    install -m 0644 "$ROOT/templates/agentos-system-notify-autostart.desktop" \
      /etc/xdg/autostart/agentos-system-notify.desktop 2>/dev/null || true
  fi
  install -m 0644 "$ROOT/AGPK_MANIFEST.json" "$DEST/" 2>/dev/null || true
  install -m 0644 "$ROOT/ADAPTATION.md" "$DEST/" 2>/dev/null || true
  echo "installed → $DEST"
fi
echo "system-notify OK"
