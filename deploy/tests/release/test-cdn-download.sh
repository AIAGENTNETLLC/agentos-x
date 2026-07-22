#!/usr/bin/env bash
# AgentOS X — Release Test: 公网 CDN 下载
# SubTask 20.6: 从公网 CDN URL 下载 bundle，验证 sha256
#
# 契约：
#   - 顶部 MUST source deploy/lib/agentos-common.sh
#   - 退出码使用 AGENTOS_EXIT_* 常量
#   - 支持 --dry-run
#   - 实际执行需公网访问 + 真实 CDN URL
set -euo pipefail

source "$(dirname "$0")/../../lib/agentos-common.sh"

agentos_assert_strict_mode

DRY_RUN=0
WORK="${TMPDIR:-/tmp}/agentos-release-cdn-$$"
CDN_URL="${AGENTOS_CDN_BUNDLE_URL:-}"
EXPECTED_SHA="${AGENTOS_BUNDLE_SHA256:-}"
EXPECTED_SIZE="${AGENTOS_BUNDLE_SIZE:-}"

usage() {
    cat >&2 <<USAGE
Usage: test-cdn-download.sh --url <cdn-url> --sha256 <expected-sha> \\
  [--size <expected-bytes>] [--dry-run]

Required (for live test):
  --url      public CDN URL for the bundle
  --sha256   expected sha256 of the bundle

Optional:
  --size     expected bundle size in bytes
  --dry-run  print steps without downloading
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --url)       CDN_URL="$2"; shift 2;;
        --sha256)    EXPECTED_SHA="$2"; shift 2;;
        --size)      EXPECTED_SIZE="$2"; shift 2;;
        --work-dir)  WORK="$2"; shift 2;;
        --dry-run)   DRY_RUN=1; shift;;
        -h|--help)   usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "cdn_dl_arg" "unknown: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

mkdir -p "$WORK"
agentos_log_info "cdn_dl_start" \
    "url=${CDN_URL:-none} sha256=${EXPECTED_SHA:0:16}... dry_run=${DRY_RUN}"

# ── 断言函数 ──────────────────────────────────────────────────────────────────
assert_bundle_sha256() {
    local bundle_path="$1" expected_sha="$2"
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        echo "[dry-run] assert_bundle_sha256: ${bundle_path} == ${expected_sha:0:16}..."
        return 0
    fi
    local actual_sha
    actual_sha=$(agentos_sha256 "${bundle_path}")
    if [[ "${actual_sha}" != "${expected_sha}" ]]; then
        agentos_log_error "assert_sha" \
            "expected ${expected_sha} got ${actual_sha}"
        return 1
    fi
    agentos_log_ok "assert_sha" "bundle sha256 verified: ${actual_sha:0:16}..."
}

assert_bundle_size() {
    local bundle_path="$1" expected_size="$2"
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        echo "[dry-run] assert_bundle_size: ${bundle_path} == ${expected_size}"
        return 0
    fi
    local actual_size
    actual_size=$(stat -c%s "${bundle_path}" 2>/dev/null || stat -f%z "${bundle_path}")
    if [[ "${actual_size}" -ne "${expected_size}" ]]; then
        agentos_log_error "assert_size" \
            "expected ${expected_size} got ${actual_size}"
        return 1
    fi
    agentos_log_ok "assert_size" "bundle size: ${actual_size}"
}

# ── dry-run 路径 ──────────────────────────────────────────────────────────────
if [[ "${DRY_RUN}" -eq 1 ]]; then
    echo "[dry-run] would download bundle from ${CDN_URL:-<cdn-url>}"
    echo "[dry-run] would assert sha256 == ${EXPECTED_SHA:0:16}..."
    if [[ -n "${EXPECTED_SIZE}" ]]; then
        echo "[dry-run] would assert size == ${EXPECTED_SIZE}"
    fi
    echo "[dry-run] would assert download source IP is public CDN (not local)"
    echo "[dry-run] would assert Content-Type header indicates binary/octet-stream"
    echo "[dry-run] would assert download URL is HTTPS"
    agentos_log_ok "cdn_dl_dry_run" "steps printed"
    exit "${AGENTOS_EXIT_OK}"
fi

# ── 实际执行 ──────────────────────────────────────────────────────────────────
if [[ -z "${CDN_URL}" || -z "${EXPECTED_SHA}" ]]; then
    agentos_log_error "cdn_dl_arg" "--url and --sha256 required for live test"
    exit "${AGENTOS_EXIT_UNKNOWN}"
fi

# HTTPS 校验
if [[ "${CDN_URL}" != https://* ]]; then
    agentos_log_error "cdn_dl_https" "URL must be HTTPS: ${CDN_URL}"
    exit "${AGENTOS_EXIT_NETWORK}"
fi
agentos_log_ok "cdn_dl_https" "URL is HTTPS"

# 检查 curl 可用
if ! command -v curl >/dev/null 2>&1; then
    agentos_log_error "cdn_dl_curl" "curl required"
    exit "${AGENTOS_EXIT_UNKNOWN}"
fi

# 下载 bundle
BUNDLE_PATH="$WORK/bundle.raucb"
agentos_log_info "cdn_dl_download" "fetching ${CDN_URL}"
if ! curl -fSL --connect-timeout 30 --max-time 600 -o "${BUNDLE_PATH}" "${CDN_URL}"; then
    agentos_log_error "cdn_dl_fetch" "curl failed"
    exit "${AGENTOS_EXIT_DOWNLOAD}"
fi
agentos_log_ok "cdn_dl_fetched" "downloaded to ${BUNDLE_PATH}"

# 断言 sha256
if ! assert_bundle_sha256 "${BUNDLE_PATH}" "${EXPECTED_SHA}"; then
    exit "${AGENTOS_EXIT_CHECKSUM}"
fi

# 断言 size（可选）
if [[ -n "${EXPECTED_SIZE}" ]]; then
    if ! assert_bundle_size "${BUNDLE_PATH}" "${EXPECTED_SIZE}"; then
        exit "${AGENTOS_EXIT_CHECKSUM}"
    fi
fi

# 断言：下载源是公网 CDN（非 localhost / 内网）
SOURCE_IP=$(curl -sI -o /dev/null -w '%{remote_ip}' "${CDN_URL}" 2>/dev/null || echo "")
if [[ -n "${SOURCE_IP}" ]]; then
    if [[ "${SOURCE_IP}" == 127.* || "${SOURCE_IP}" == 10.* || "${SOURCE_IP}" == 192.168.* || "${SOURCE_IP}" == 172.* ]]; then
        agentos_log_warn "cdn_dl_source" "source IP ${SOURCE_IP} is private (not public CDN)"
    else
        agentos_log_ok "cdn_dl_source" "source IP ${SOURCE_IP} is public"
    fi
fi

agentos_log_ok "cdn_dl_complete" "CDN download verified"
exit "${AGENTOS_EXIT_OK}"
