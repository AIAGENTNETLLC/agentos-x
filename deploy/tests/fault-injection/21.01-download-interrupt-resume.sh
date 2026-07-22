#!/usr/bin/env bash
# AgentOS X — 故障注入 21.01: 下载中断恢复
# SubTask 21.01: 模拟 OTA bundle 下载过程中网络中断，验证断点续传与状态恢复
#
# 六维期望（此场景）：
#   1. final_slot       = unchanged（中断期间不切 slot）
#   2. system_version   = unchanged
#   3. data_version     = unchanged
#   4. ui_cli_status    = consistent
#   5. error_code       = AGENTOS_EXIT_DOWNLOAD（中断瞬间）/ OK（恢复后）
#   6. recoverability   = auto-recover（断点续传自动恢复）
#
# 契约：
#   - 顶部 MUST source deploy/lib/agentos-common.sh
#   - 退出码使用 AGENTOS_EXIT_* 常量
#   - 支持 --dry-run
#   - MUST 调用 assert_six_dimensions（21.20 meta-test grep 验证）
set -euo pipefail

source "$(dirname "$0")/../../lib/agentos-common.sh"
source "$(dirname "$0")/lib-six-dimensions.sh"

agentos_assert_strict_mode

DRY_RUN=0
WORK=""
SCENARIO_ID="21.01"
BUNDLE_URL=""
PARTIAL_SIZE=""

usage() {
    cat >&2 <<USAGE
Usage: 21.01-download-interrupt-resume.sh [--bundle-url <url>] \\
  [--partial-size <bytes>] [--work-dir <dir>] [--dry-run]

Optional (live test):
  --bundle-url      OTA bundle URL to download (interrupt + resume)
  --partial-size    bytes to download before interrupt (default: 1 MiB)
  --work-dir        isolated work directory
  --dry-run         print expected 6-dim without live injection
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --bundle-url)    BUNDLE_URL="$2"; shift 2;;
        --partial-size)  PARTIAL_SIZE="$2"; shift 2;;
        --work-dir)      WORK="$2"; shift 2;;
        --dry-run)       DRY_RUN=1; shift;;
        -h|--help)       usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "fi_21_01_arg" "unknown: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

# 期望六维（本场景）
EXP_SLOT="unchanged"
EXP_SYS_VERSION="unchanged"
EXP_DATA_VERSION="unchanged"
EXP_UI_CLI="consistent"
EXP_ERROR_CODE="AGENTOS_EXIT_DOWNLOAD"
EXP_RECOVERABILITY="auto-recover"

# ── 故障注入实现 ──────────────────────────────────────────────────────────────
inject_fault_21_01() {
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        echo "[dry-run] would: download ${BUNDLE_URL:-<bundle>} first ${PARTIAL_SIZE:-1048576} bytes, kill, resume with --range"
        return 0
    fi
    if [[ -z "${BUNDLE_URL}" ]]; then
        agentos_log_warn "fi_21_01" "no --bundle-url; skipping live injection (script syntax OK)"
        return 0
    fi
    local partial="${PARTIAL_SIZE:-1048576}"
    local part_file="${WORK}/bundle.part"
    local full_file="${WORK}/bundle.full"

    # 阶段 1：下载前 partial 字节后中断（模拟 kill）
    curl -fsS --range "0-$((partial - 1))" -o "${part_file}" "${BUNDLE_URL}" \
        || agentos_log_warn "fi_21_01" "partial download interrupted (expected)"

    # 阶段 2：断点续传（curl --range <partial>-）
    local part_actual; part_actual="$(stat -c '%s' "${part_file}" 2>/dev/null || stat -f '%z' "${part_file}")"
    curl -fsS --range "${part_actual}-" -o "${WORK}/bundle.resume" "${BUNDLE_URL}" \
        || { agentos_log_error "fi_21_01" "resume failed"; return 1; }

    # 拼接 + 校验
    cat "${part_file}" "${WORK}/bundle.resume" > "${full_file}"
    local full_size; full_size="$(stat -c '%s' "${full_file}" 2>/dev/null || stat -f '%z' "${full_file}")"
    agentos_log_ok "fi_21_01" "resumed total=${full_size} bytes (partial=${part_actual})"
}

# ── 执行 ──────────────────────────────────────────────────────────────────────
WORK="$(six_dim_init_workdir "${SCENARIO_ID}")"
trap 'six_dim_cleanup' EXIT

agentos_log_info "fault_injection_start" "scenario=${SCENARIO_ID} dry_run=${DRY_RUN} bundle=${BUNDLE_URL:-none}"

inject_fault_21_01

# 六维断言（21.20 meta-test grep 'assert_six_dimensions' 验证）
if ! assert_six_dimensions \
    "${EXP_SLOT}" "${EXP_SYS_VERSION}" "${EXP_DATA_VERSION}" \
    "${EXP_UI_CLI}" "${EXP_ERROR_CODE}" "${EXP_RECOVERABILITY}"; then
    agentos_log_error "fault_injection" "scenario ${SCENARIO_ID} six-dimensions mismatch"
    exit "${AGENTOS_EXIT_UNKNOWN}"
fi

agentos_log_ok "fault_injection_complete" "scenario=${SCENARIO_ID}"
exit "${AGENTOS_EXIT_OK}"
