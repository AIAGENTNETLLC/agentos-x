#!/usr/bin/env bash
# AgentOS X Desktop browser launcher — always pick a real browser binary.
# Used by agentos-browser.desktop dock entry.
set -euo pipefail

URL="${1:-https://www.aiagentnet.cloud/}"

CANDIDATES=(
  "${AGENTOS_BROWSER:-}"
  /usr/bin/firefox
  /usr/bin/firefox-esr
  /usr/lib/firefox/firefox
  /snap/bin/firefox
  /usr/bin/chromium-browser
  /usr/bin/chromium
  /snap/bin/chromium
  /usr/bin/google-chrome-stable
  /usr/bin/google-chrome
  /usr/bin/epiphany
  /usr/bin/epiphany-browser
  /usr/bin/gnome-www-browser
  /usr/bin/x-www-browser
)

for b in "${CANDIDATES[@]}"; do
  [[ -z "$b" ]] && continue
  if [[ -x "$b" ]]; then
    exec "$b" "$URL"
  fi
  if command -v "$b" >/dev/null 2>&1; then
    exec "$b" "$URL"
  fi
done

# PATH search last
for name in firefox firefox-esr chromium-browser chromium epiphany epiphany-browser; do
  if command -v "$name" >/dev/null 2>&1; then
    exec "$name" "$URL"
  fi
done

if command -v xdg-open >/dev/null 2>&1; then
  exec xdg-open "$URL"
fi

echo "ERR: no browser installed (firefox/chromium/epiphany). Re-bake Desktop ISO with browser packages." >&2
zenity --error --text="未安装浏览器。请重新烤盘或 apt install firefox。" 2>/dev/null || true
exit 127
