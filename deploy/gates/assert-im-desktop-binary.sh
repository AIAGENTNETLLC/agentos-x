#!/usr/bin/env bash
# =============================================================================
# assert-im-desktop-binary.sh — Desktop IM 产品二进制同源硬闸（fail-closed）
# =============================================================================
# 事故（2026-07-20→30）：preinstall 旧 ELF（md5 36a8a37c…）反复进 ISO；
# monorepo 已修 operator_session_token Bearer（32827014f / 295c1df98），
# 门禁只查「Linux ELF 存在」→ 登录成功仍停在登录页 · PREFLIGHT 假绿。
#
# 用法:
#   bash deploy/gates/assert-im-desktop-binary.sh /path/to/agentnet-im-app
#   bash deploy/gates/assert-im-desktop-binary.sh --print-meta /path/to/agentnet-im-app
#
# 通过条件（缺一 FAIL）:
#   1) 可执行 + Linux ELF（拒 Mach-O）
#   2) 非已知毒包指纹（见 KNOWN_STALE_MD5）
#   3) 能力指纹：含 32827014f 起 operator-bearer 标记（has_bearer）
#   4) 若路径落在 desktop-preinstall/：必须有旁路 .SOURCE 且 sha256 一致
#
# 禁止: IM_ALLOW_STALE_BINARY=1 绕过（生产 bake 拒绝该变量）
# =============================================================================
set -euo pipefail

PRINT_META=0
if [ "${1:-}" = "--print-meta" ]; then
  PRINT_META=1
  shift
fi

BIN="${1:-}"
if [ -z "$BIN" ] || [ ! -e "$BIN" ]; then
  echo "ERR: IM binary missing: ${BIN:-<empty>}" >&2
  echo "  rebuild on Yu (data disk):" >&2
  echo "    source /etc/profile.d/agentnet-dev.sh" >&2
  echo "    cd /srv/agentnet-data/src/project/产品线/IM产品/代码/clients/linux-desktop" >&2
  echo "    cargo build --release -p im-desktop-app" >&2
  echo "    export IM_DESKTOP_APP_BINARY=\$PWD/target/release/agentnet-im-app" >&2
  exit 1
fi

if [ ! -x "$BIN" ]; then
  echo "ERR: IM binary not executable: $BIN" >&2
  exit 1
fi

if [ "${IM_ALLOW_STALE_BINARY:-}" = "1" ]; then
  echo "ERR: IM_ALLOW_STALE_BINARY=1 is forbidden for bake/preflight (no stale IM)" >&2
  exit 1
fi

# 2026-07-20 13:23 pre-32827014f preinstall · empty access_token only · login wall stuck
KNOWN_STALE_MD5="36a8a37ce43c84b5a1baaa17d28af793"

_md5=""
if command -v md5sum >/dev/null 2>&1; then
  _md5=$(md5sum "$BIN" | awk '{print $1}')
elif command -v md5 >/dev/null 2>&1; then
  _md5=$(md5 -q "$BIN" 2>/dev/null || md5 -r "$BIN" | awk '{print $1}')
fi

_sha256=""
if command -v sha256sum >/dev/null 2>&1; then
  _sha256=$(sha256sum "$BIN" | awk '{print $1}')
elif command -v shasum >/dev/null 2>&1; then
  _sha256=$(shasum -a 256 "$BIN" | awk '{print $1}')
fi

if command -v file >/dev/null 2>&1; then
  _ft=$(file -b "$BIN" 2>/dev/null || true)
  if echo "$_ft" | grep -qi 'Mach-O'; then
    echo "ERR: IM binary is Mach-O (macOS): $BIN — rebuild Linux x86_64 on Yu" >&2
    exit 1
  fi
  if ! echo "$_ft" | grep -qiE 'ELF|executable'; then
    echo "ERR: IM binary not a Linux ELF: $BIN ($_ft)" >&2
    exit 1
  fi
fi

if [ -n "$_md5" ] && [ "$_md5" = "$KNOWN_STALE_MD5" ]; then
  echo "ERR: IM binary is KNOWN-STALE preinstall (md5=$KNOWN_STALE_MD5)" >&2
  echo "  root cause: pre-32827014f client only accepts non-empty access_token;" >&2
  echo "  production returns access_token=\"\" + operator_session_token → login wall stuck." >&2
  echo "  rebuild monorepo tip (≥32827014f / 295c1df98) and re-stage." >&2
  exit 1
fi

# Capability fingerprint (release LTO may strip serde key has_bearer — do NOT require it).
# monorepo ≥295c1df98 embeds these Chinese error strings on the empty-bearer login path.
if ! grep -aFq '登录响应无可用凭证' "$BIN" 2>/dev/null \
  && ! grep -aFq '登录成功但服务端未下发可用凭证' "$BIN" 2>/dev/null; then
  echo "ERR: IM binary lacks operator-bearer login fix fingerprint" >&2
  echo "  path: $BIN" >&2
  echo "  expected monorepo ≥295c1df98 (empty access_token + operator_session_token path)." >&2
  echo "  markers: 登录响应无可用凭证 / 登录成功但服务端未下发可用凭证" >&2
  exit 1
fi
# Secondary: merge_preserving_secrets (32827014f+) survives in many builds
if ! grep -aFq 'merge_preserving' "$BIN" 2>/dev/null; then
  echo "WARN: IM binary missing merge_preserving (refresh may drop operator token)" >&2
fi

# preinstall stage requires SOURCE sidecar (no anonymous frozen blobs)
_src=""
if echo "$BIN" | grep -q 'desktop-preinstall'; then
  if [ -f "${BIN}.SOURCE" ]; then
    _src="${BIN}.SOURCE"
  elif [ -f "$(dirname "$BIN")/agentnet-im-app.SOURCE" ]; then
    _src="$(dirname "$BIN")/agentnet-im-app.SOURCE"
  else
    echo "ERR: preinstall IM binary has no .SOURCE sidecar: $BIN" >&2
    echo "  write agentnet-im-app.SOURCE with sha256=… monorepo_git_sha=… built_utc=…" >&2
    echo "  or export IM_DESKTOP_APP_BINARY to monorepo tip release build (preferred)." >&2
    exit 1
  fi
  _src_sha=$(grep -E '^sha256=' "$_src" | head -1 | cut -d= -f2- | tr -d '[:space:]' || true)
  if [ -z "$_src_sha" ]; then
    echo "ERR: $_src missing sha256= field" >&2
    exit 1
  fi
  if [ -z "$_sha256" ]; then
    echo "ERR: cannot hash IM binary to verify SOURCE" >&2
    exit 1
  fi
  if [ "$_src_sha" != "$_sha256" ]; then
    echo "ERR: IM preinstall SOURCE sha256 mismatch" >&2
    echo "  SOURCE: $_src_sha" >&2
    echo "  binary: $_sha256" >&2
    exit 1
  fi
  _src_mono=$(grep -E '^monorepo_git_sha=' "$_src" | head -1 | cut -d= -f2- | tr -d '[:space:]' || true)
  if [ -z "$_src_mono" ] || [ "$_src_mono" = "unknown" ]; then
    echo "ERR: $_src must set monorepo_git_sha= (non-empty, not unknown)" >&2
    exit 1
  fi
fi

echo "OK: IM desktop binary provenance PASS"
echo "  path=$BIN"
[ -n "$_md5" ] && echo "  md5=$_md5"
[ -n "$_sha256" ] && echo "  sha256=$_sha256"
[ -n "${_src:-}" ] && echo "  source_sidecar=$_src"
[ -n "${_src_mono:-}" ] && echo "  monorepo_git_sha=$_src_mono"

if [ "$PRINT_META" = "1" ]; then
  echo "IM_APP_PATH=$BIN"
  echo "IM_APP_MD5=${_md5:-}"
  echo "IM_APP_SHA256=${_sha256:-}"
  echo "IM_APP_MONOREPO_SHA=${_src_mono:-}"
  echo "IM_APP_SOURCE=${_src:-}"
fi

exit 0
