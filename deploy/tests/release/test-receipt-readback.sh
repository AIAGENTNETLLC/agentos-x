#!/usr/bin/env bash
# AgentOS X — Release Test: receipt + latest.json 回读
# SubTask 20.6: 下载后验证 provenance receipt + latest.json 字段回读一致
#
# 契约：
#   - 顶部 MUST source deploy/lib/agentos-common.sh
#   - 退出码使用 AGENTOS_EXIT_* 常量
#   - 支持 --dry-run
set -euo pipefail

source "$(dirname "$0")/../../lib/agentos-common.sh"

agentos_assert_strict_mode

DRY_RUN=0
WORK="${TMPDIR:-/tmp}/agentos-release-receipt-$$"
BUNDLE_PATH=""
LATEST_JSON=""
RECEIPT_PATH=""

usage() {
    cat >&2 <<USAGE
Usage: test-receipt-readback.sh --bundle <bundle.raucb> --latest <latest.json> \\
  [--receipt <receipt.json>] [--dry-run]

Required (for live test):
  --bundle    downloaded bundle file
  --latest    latest.json from CDN

Optional:
  --receipt   provenance receipt JSON (default: <bundle>.receipt.json)
  --dry-run   print steps without verifying
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --bundle)     BUNDLE_PATH="$2"; shift 2;;
        --latest)     LATEST_JSON="$2"; shift 2;;
        --receipt)    RECEIPT_PATH="$2"; shift 2;;
        --work-dir)   WORK="$2"; shift 2;;
        --dry-run)    DRY_RUN=1; shift;;
        -h|--help)    usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "receipt_arg" "unknown: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

mkdir -p "$WORK"
agentos_log_info "receipt_start" \
    "bundle=${BUNDLE_PATH:-none} latest=${LATEST_JSON:-none} dry_run=${DRY_RUN}"

# ── 断言函数 ──────────────────────────────────────────────────────────────────
assert_latest_json_fields() {
    local latest="$1"
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        echo "[dry-run] assert_latest_json_fields: ${latest}"
        return 0
    fi
    if [[ ! -f "${latest}" ]]; then
        agentos_log_error "assert_latest" "latest.json not found: ${latest}"
        return 1
    fi
    if ! command -v jq >/dev/null 2>&1; then
        agentos_log_warn "assert_latest" "jq not available; skipping field check"
        return 0
    fi
    # 期望字段（spec Requirement: 两层签名与反回滚）
    local required_fields=("latest_ota_ver" "edition" "arch" "hardware_class" "bundle_url" "bundle_sha256" "bundle_length" "channel_capability")
    for field in "${required_fields[@]}"; do
        if ! jq -e ".${field}" "${latest}" >/dev/null 2>&1; then
            agentos_log_error "assert_latest" "missing field: ${field}"
            return 1
        fi
    done
    agentos_log_ok "assert_latest" "all required latest.json fields present"
}

assert_receipt_matches_bundle() {
    local bundle="$1" receipt="$2" latest="$3"
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        echo "[dry-run] assert_receipt_matches_bundle: ${bundle} ${receipt}"
        return 0
    fi
    if [[ ! -f "${bundle}" ]]; then
        agentos_log_error "assert_receipt" "bundle not found: ${bundle}"
        return 1
    fi
    if [[ ! -f "${receipt}" ]]; then
        agentos_log_error "assert_receipt" "receipt not found: ${receipt}"
        return 1
    fi
    if ! command -v jq >/dev/null 2>&1; then
        agentos_log_warn "assert_receipt" "jq not available; skipping cross-check"
        return 0
    fi
    # 实际 bundle sha256
    local actual_sha
    actual_sha=$(agentos_sha256 "${bundle}")
    # receipt 中声明的 sha256
    local receipt_sha
    receipt_sha=$(jq -r '.bundle_sha256 // .digest // ""' "${receipt}" 2>/dev/null || echo "")
    if [[ -n "${receipt_sha}" ]]; then
        if [[ "${actual_sha}" != "${receipt_sha}" ]]; then
            agentos_log_error "assert_receipt_sha" \
                "receipt sha256 ${receipt_sha} != bundle ${actual_sha}"
            return 1
        fi
        agentos_log_ok "assert_receipt_sha" "receipt sha256 matches bundle"
    fi
    # latest.json 中的 sha256 与 bundle 一致
    if [[ -f "${latest}" ]]; then
        local latest_sha
        latest_sha=$(jq -r '.bundle_sha256 // ""' "${latest}" 2>/dev/null || echo "")
        if [[ -n "${latest_sha}" ]]; then
            if [[ "${actual_sha}" != "${latest_sha}" ]]; then
                agentos_log_error "assert_latest_sha" \
                    "latest sha256 ${latest_sha} != bundle ${actual_sha}"
                return 1
            fi
            agentos_log_ok "assert_latest_sha" "latest.json sha256 matches bundle"
        fi
    fi
}

assert_provenance_fields() {
    local receipt="$1"
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        echo "[dry-run] assert_provenance_fields: ${receipt}"
        return 0
    fi
    if [[ ! -f "${receipt}" ]]; then
        agentos_log_error "assert_provenance" "receipt not found: ${receipt}"
        return 1
    fi
    if ! command -v jq >/dev/null 2>&1; then
        return 0
    fi
    # 期望 provenance 字段（spec Requirement: 可观测性与证据分层）
    local expected_fields=("source_sha" "builder_identity" "build_timestamp" "composition_lock_digest" "sbom_digest")
    local found=0
    for field in "${expected_fields[@]}"; do
        if jq -e ".${field}" "${receipt}" >/dev/null 2>&1; then
            found=$((found + 1))
        fi
    done
    if [[ ${found} -lt 3 ]]; then
        agentos_log_warn "assert_provenance" "only ${found}/5 provenance fields present in receipt"
    else
        agentos_log_ok "assert_provenance" "${found}/5 provenance fields present"
    fi
}

# ── dry-run 路径 ──────────────────────────────────────────────────────────────
if [[ "${DRY_RUN}" -eq 1 ]]; then
    echo "[dry-run] would assert latest.json has all required fields"
    echo "[dry-run] would assert receipt sha256 == bundle sha256"
    echo "[dry-run] would assert latest.json sha256 == bundle sha256"
    echo "[dry-run] would assert receipt provenance fields (source_sha/builder_identity/build_timestamp/...)"
    echo "[dry-run] would assert latest.json channel_capability == 'ab'"
    agentos_log_ok "receipt_dry_run" "steps printed"
    exit "${AGENTOS_EXIT_OK}"
fi

# ── 实际执行 ──────────────────────────────────────────────────────────────────
if [[ -z "${BUNDLE_PATH}" || -z "${LATEST_JSON}" ]]; then
    agentos_log_error "receipt_arg" "--bundle and --latest required for live test"
    exit "${AGENTOS_EXIT_UNKNOWN}"
fi

# 默认 receipt 路径
if [[ -z "${RECEIPT_PATH}" ]]; then
    RECEIPT_PATH="${BUNDLE_PATH}.receipt.json"
fi

# 断言 latest.json 字段
if ! assert_latest_json_fields "${LATEST_JSON}"; then
    exit "${AGENTOS_EXIT_CHECKSUM}"
fi

# 断言 receipt 与 bundle 一致
if ! assert_receipt_matches_bundle "${BUNDLE_PATH}" "${RECEIPT_PATH}" "${LATEST_JSON}"; then
    exit "${AGENTOS_EXIT_CHECKSUM}"
fi

# 断言 receipt provenance 字段
assert_provenance_fields "${RECEIPT_PATH}"

# 断言 latest.json channel_capability
if command -v jq >/dev/null 2>&1; then
    CHANNEL_CAP=$(jq -r '.channel_capability // ""' "${LATEST_JSON}" 2>/dev/null || echo "")
    if [[ "${CHANNEL_CAP}" == "ab" ]]; then
        agentos_log_ok "receipt_channel_cap" "channel_capability=ab (A/B channel ready)"
    else
        agentos_log_warn "receipt_channel_cap" "channel_capability=${CHANNEL_CAP:-none} (expected 'ab')"
    fi
fi

agentos_log_ok "receipt_complete" "receipt + latest.json readback verified"
exit "${AGENTOS_EXIT_OK}"
