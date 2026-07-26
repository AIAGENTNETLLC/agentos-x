#!/usr/bin/env bash
# AgentOS X · 发版门禁 · latest.json sha256 与 tar 实算一致
#
# 在 CDN 上传 / latest.json 切换之前跑。fail-closed：
#   - latest.json 缺字段 → FAIL
#   - bundle 文件不存在 → FAIL
#   - 实算 sha256 != latest.json 的 bundle_sha256 → FAIL
#   - 实算 size   != latest.json 的 bundle_length → FAIL
#
# 跟 test-receipt-readback.sh 的区别：
#   - test-receipt-readback 是发版后回读测试（用户视角，从 CDN 拉）
#   - 本脚本是发版前本地门禁（builder 视角，tar 还没上 CDN）
#
# 用法：
#   gate-release-latest-sha.sh --bundle /path/agentos-base-0.1.0.tar.gz \
#                              --latest /path/latest.json
set -euo pipefail

SCRIPT_NAME="$(basename "$0")"
BUNDLE=""
LATEST=""

usage() {
  cat >&2 <<USAGE
Usage: $SCRIPT_NAME --bundle <path/to/artifact.tar.gz> --latest <path/to/latest.json>

Verify (fail-closed):
  1. latest.json exists and has required fields (latest_ota_ver, bundle_url, bundle_sha256, bundle_length)
  2. bundle file exists
  3. sha256sum(bundle) == latest.json .bundle_sha256
  4. stat -c%s(bundle)  == latest.json .bundle_length
USAGE
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --bundle) BUNDLE="$2"; shift 2 ;;
    --latest) LATEST="$2"; shift 2 ;;
    -h|--help) usage; exit 0 ;;
    *) echo "[$SCRIPT_NAME] ERR: unknown arg: $1" >&2; usage; exit 2 ;;
  esac
done

[[ -n "$BUNDLE" ]] || { echo "[$SCRIPT_NAME] ERR: --bundle required" >&2; usage; exit 2; }
[[ -n "$LATEST" ]] || { echo "[$SCRIPT_NAME] ERR: --latest required" >&2; usage; exit 2; }

log()  { echo "[$SCRIPT_NAME] $*"; }
fail() { echo "[$SCRIPT_NAME] FAIL: $*" >&2; exit 1; }

command -v python3 >/dev/null 2>&1 || fail "python3 required"

# ── 1) latest.json 字段齐全 ────────────────────────────────────────
[[ -f "$LATEST" ]] || fail "latest.json not found: $LATEST"
for field in latest_ota_ver bundle_url bundle_sha256 bundle_length; do
  python3 - "$LATEST" "$field" <<'PY' || fail "latest.json missing field: $field"
import json, sys
doc = json.load(open(sys.argv[1]))
if sys.argv[2] not in doc:
    sys.exit(1)
PY
done
log "OK latest.json fields present"

# ── 2) bundle 存在 ─────────────────────────────────────────────────
[[ -f "$BUNDLE" ]] || fail "bundle not found: $BUNDLE"

# ── 3) sha256 一致 ─────────────────────────────────────────────────
if command -v sha256sum >/dev/null 2>&1; then
  ACTUAL_SHA="$(sha256sum "$BUNDLE" | awk '{print $1}')"
elif command -v shasum >/dev/null 2>&1; then
  ACTUAL_SHA="$(shasum -a 256 "$BUNDLE" | awk '{print $1}')"
else
  fail "no sha256sum/shasum on this host"
fi

EXPECTED_SHA="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["bundle_sha256"])' "$LATEST")"
[[ -n "$EXPECTED_SHA" ]] || fail "latest.json .bundle_sha256 empty"

if [[ "$ACTUAL_SHA" != "$EXPECTED_SHA" ]]; then
  fail "sha256 mismatch: latest.json=$EXPECTED_SHA  actual=$ACTUAL_SHA"
fi
log "OK sha256 match: $ACTUAL_SHA"

# ── 4) bundle_length 一致 ──────────────────────────────────────────
if [[ "$(uname)" == "Darwin" ]]; then
  ACTUAL_LEN="$(stat -f%z "$BUNDLE")"
else
  ACTUAL_LEN="$(stat -c%s "$BUNDLE")"
fi
EXPECTED_LEN="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["bundle_length"])' "$LATEST")"

if [[ "$ACTUAL_LEN" != "$EXPECTED_LEN" ]]; then
  fail "bundle_length mismatch: latest.json=$EXPECTED_LEN  actual=$ACTUAL_LEN"
fi
log "OK bundle_length match: $ACTUAL_LEN bytes"

# ── 5) bundle_url 文件名跟 bundle 一致（warning only）───────────────
BUNDLE_BASENAME="$(basename "$BUNDLE")"
URL_BASENAME="$(python3 -c 'import json,sys,os; print(os.path.basename(json.load(open(sys.argv[1]))["bundle_url"]))' "$LATEST")"
if [[ "$BUNDLE_BASENAME" != "$URL_BASENAME" ]]; then
  log "WARN bundle_url basename ($URL_BASENAME) != local bundle basename ($BUNDLE_BASENAME)"
fi

log "PASS: latest.json sha256/length match local bundle"
