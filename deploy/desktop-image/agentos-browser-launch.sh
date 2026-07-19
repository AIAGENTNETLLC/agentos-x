#!/usr/bin/env bash
# AgentOS X Desktop browser launcher — only real browser binaries.
# Reject Ubuntu chromium-browser snap transitional stubs (look executable, only print snap install).
set -euo pipefail

URL="${1:-https://www.aiagentnet.cloud/}"

# Returns 0 if path is a usable GUI browser (not snap stub).
is_real_browser() {
  local b="$1"
  [[ -n "$b" ]] || return 1
  [[ -x "$b" || -L "$b" ]] || { command -v "$b" >/dev/null 2>&1 || return 1; }
  local resolved
  resolved=$(command -v "$b" 2>/dev/null || echo "$b")
  [[ -e "$resolved" ]] || return 1

  # Snap transitional packages: tiny shell that only tells you to snap install
  if head -n 20 "$resolved" 2>/dev/null | grep -qE "requires the chromium snap|snap install chromium|chromium snap"; then
    return 1
  fi
  # Missing snap binary
  if [[ "$resolved" == /snap/bin/* ]] && [[ ! -x "$resolved" ]]; then
    return 1
  fi
  # gnome-www-browser / x-www-browser often point at the same stub
  if head -n 5 "$resolved" 2>/dev/null | grep -qE "chromium-browser|snap install"; then
    # follow if symlink
    :
  fi
  # Prefer not exec'ing pure snap redirectors
  if grep -q "snap install chromium" "$resolved" 2>/dev/null; then
    return 1
  fi
  return 0
}

try_exec() {
  local b="$1"
  [[ -z "$b" ]] && return 1
  if is_real_browser "$b"; then
    if [[ -x "$b" ]]; then
      exec "$b" "$URL"
    fi
    if command -v "$b" >/dev/null 2>&1; then
      exec "$b" "$URL"
    fi
  fi
  return 1
}

# Prefer real debs / installed apps — NEVER snap transitional chromium-browser first
CANDIDATES=(
  "${AGENTOS_BROWSER:-}"
  /usr/bin/epiphany
  /usr/bin/epiphany-browser
  /usr/bin/firefox
  /usr/bin/firefox-esr
  /usr/lib/firefox/firefox
  /usr/bin/google-chrome-stable
  /usr/bin/google-chrome
  /usr/bin/chromium
  /snap/bin/chromium
  /snap/bin/firefox
  # last: chromium-browser only if not the snap stub (is_real_browser filters)
  /usr/bin/chromium-browser
)

for b in "${CANDIDATES[@]}"; do
  try_exec "$b" || true
done

for name in epiphany epiphany-browser firefox firefox-esr chromium google-chrome-stable google-chrome; do
  try_exec "$name" || true
done

MSG="未找到可用浏览器（仅有 Ubuntu chromium snap 空壳不算已装）。
请安装：sudo apt install epiphany-browser
或从 AGPK 市场安装完整浏览器 runtime。"
echo "ERR: $MSG" >&2
if command -v zenity >/dev/null 2>&1; then
  zenity --error --width=420 --text="$MSG" 2>/dev/null || true
elif command -v notify-send >/dev/null 2>&1; then
  notify-send "浏览器" "未找到可用浏览器（snap 空壳无效）" 2>/dev/null || true
fi
exit 127
