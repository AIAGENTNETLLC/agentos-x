#!/usr/bin/env bash
# AgentOS X Desktop browser launcher — only real browser binaries.
# Reject Ubuntu chromium-browser snap transitional stubs.
# E-20260801-1: WebKit+nouveau white screen — always load epiphany-webkit-env.
set -euo pipefail

# shellcheck disable=SC1091
if [ -f /usr/local/lib/agentos-x/epiphany-webkit-env.sh ]; then
  . /usr/local/lib/agentos-x/epiphany-webkit-env.sh
elif [ -f "$(dirname "$0")/epiphany-webkit-env.sh" ]; then
  . "$(dirname "$0")/epiphany-webkit-env.sh"
else
  # Inline minimum if env helper missing (must not ship blank without mitigation)
  export WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS="${WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS:-1}"
  export WEBKIT_DISABLE_COMPOSITING_MODE="${WEBKIT_DISABLE_COMPOSITING_MODE:-1}"
  export WEBKIT_DISABLE_DMABUF_RENDERER="${WEBKIT_DISABLE_DMABUF_RENDERER:-1}"
  export GDK_BACKEND="${GDK_BACKEND:-x11}"
  export GTK_A11Y="${GTK_A11Y:-none}"
  if [ "${AGENTOS_WEBKIT_ALLOW_GPU:-0}" != "1" ]; then
    if [ -r /proc/modules ] && grep -q '^nouveau ' /proc/modules 2>/dev/null; then
      export LIBGL_ALWAYS_SOFTWARE=1
      export GALLIUM_DRIVER=llvmpipe
      export GSK_RENDERER=cairo
    fi
  fi
fi

# Epiphany/WebKit: always disable compositing/dmabuf by default (safe for factory)
export WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS="${WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS:-1}"
export WEBKIT_DISABLE_COMPOSITING_MODE="${WEBKIT_DISABLE_COMPOSITING_MODE:-1}"
export WEBKIT_DISABLE_DMABUF_RENDERER="${WEBKIT_DISABLE_DMABUF_RENDERER:-1}"
export GDK_BACKEND="${GDK_BACKEND:-x11}"
export GTK_A11Y="${GTK_A11Y:-none}"

URL="${1:-https://www.aiagentnet.cloud/}"

is_real_browser() {
  local b="$1"
  [[ -n "$b" ]] || return 1
  [[ -x "$b" || -L "$b" ]] || { command -v "$b" >/dev/null 2>&1 || return 1; }
  local resolved
  resolved=$(command -v "$b" 2>/dev/null || echo "$b")
  [[ -e "$resolved" ]] || return 1
  if head -n 20 "$resolved" 2>/dev/null | grep -qE "requires the chromium snap|snap install chromium|chromium snap"; then
    return 1
  fi
  if [[ "$resolved" == /snap/bin/* ]] && [[ ! -x "$resolved" ]]; then
    return 1
  fi
  if grep -q "snap install chromium" "$resolved" 2>/dev/null; then
    return 1
  fi
  return 0
}

try_exec() {
  local b="$1"
  [[ -z "$b" ]] && return 1
  if is_real_browser "$b"; then
    if [[ -x "$b" ]]; then exec "$b" "$URL"; fi
    if command -v "$b" >/dev/null 2>&1; then exec "$b" "$URL"; fi
  fi
  return 1
}

# Prefer epiphany.real (ELF) over /usr/bin/epiphany wrapper to avoid double-source;
# env already applied above. Wrapper still covers GIO/org.gnome.Epiphany paths.
CANDIDATES=(
  "${AGENTOS_BROWSER:-}"
  /usr/bin/epiphany.real
  /usr/bin/epiphany-browser
  /usr/bin/epiphany
  /usr/bin/firefox
  /usr/bin/firefox-esr
  /usr/lib/firefox/firefox
  /usr/bin/google-chrome-stable
  /usr/bin/google-chrome
  /usr/bin/chromium
  /snap/bin/chromium
  /snap/bin/firefox
  /usr/bin/chromium-browser
)

for b in "${CANDIDATES[@]}"; do try_exec "$b" || true; done
for name in epiphany.real epiphany-browser epiphany firefox firefox-esr chromium google-chrome-stable google-chrome; do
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
