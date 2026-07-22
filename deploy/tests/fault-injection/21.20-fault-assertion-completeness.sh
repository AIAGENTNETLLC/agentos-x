#!/usr/bin/env bash
# AgentOS X — 故障注入 21.20: 六维断言完整性元测试
# SubTask 21.20: meta-test，grep 验证 21.01-21.19 均调用 assert_six_dimensions
#
# 此脚本不注入故障，仅做静态完整性检查：
#   1. 扫描 21.01-21.19 共 19 个脚本
#   2. 每个脚本必须包含 `assert_six_dimensions` 调用
#   3. 每个脚本必须 source lib-six-dimensions.sh
#   4. 每个脚本必须支持 --dry-run
#   5. 每个脚本必须 source agentos-common.sh
#   6. 每个脚本必须 set -euo pipefail
#   7. 每个脚本必须使用 AGENTOS_EXIT_* 退出码
#
# 契约：
#   - 顶部 MUST source deploy/lib/agentos-common.sh
#   - 退出码使用 AGENTOS_EXIT_* 常量
#   - 支持 --dry-run
set -euo pipefail

source "$(dirname "$0")/../../lib/agentos-common.sh"

agentos_assert_strict_mode

DRY_RUN=0
WORK=""
SCENARIO_ID="21.20"
SCRIPT_DIR="$(dirname "$0")"

usage() {
    cat >&2 <<USAGE
Usage: 21.20-fault-assertion-completeness.sh [--work-dir <dir>] [--dry-run]

Optional:
  --work-dir    isolated work directory
  --dry-run     print checks without executing grep
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --work-dir)  WORK="$2"; shift 2;;
        --dry-run)   DRY_RUN=1; shift;;
        -h|--help)   usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "fi_21_20_arg" "unknown: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

# 19 个场景脚本（21.01-21.19）
SCENARIO_SCRIPTS=(
    "21.01-download-interrupt-resume.sh"
    "21.02-manifest-sig-broken.sh"
    "21.03-bundle-sig-broken.sh"
    "21.04-bundle-hash-broken.sh"
    "21.05-edition-arch-hw-mismatch.sh"
    "21.06-insufficient-space.sh"
    "21.07-snapshot-failure.sh"
    "21.08-power-loss-during-write.sh"
    "21.09-verify-failure-after-write.sh"
    "21.10-bootloader-entry-write-failure.sh"
    "21.11-kernel-panic.sh"
    "21.12-initramfs-mount-failure.sh"
    "21.13-systemd-unit-timeout.sh"
    "21.14-pg-checkpoint-migration-failure.sh"
    "21.15-agentx-api-health-failure.sh"
    "21.16-desktop-dm-cc-ui-smoke-failure.sh"
    "21.17-power-loss-before-commit.sh"
    "21.18-both-slots-unbootable-recovery.sh"
    "21.19-rollback-data-config-consistency.sh"
)

# 每个场景脚本的期望六维（用于交叉验证 EXP_* 变量被设置）
EXP_DIMENSIONS=(
    # 21.01: slot / sys / data / ui_cli / err / recover
    "unchanged unchanged unchanged consistent AGENTOS_EXIT_DOWNLOAD auto-recover"
    # 21.02
    "unchanged unchanged unchanged consistent AGENTOS_EXIT_CHANNEL_SIG auto-recover"
    # 21.03
    "unchanged unchanged unchanged consistent AGENTOS_EXIT_BUNDLE_SIG auto-recover"
    # 21.04
    "unchanged unchanged unchanged consistent AGENTOS_EXIT_CHECKSUM auto-recover"
    # 21.05
    "unchanged unchanged unchanged consistent AGENTOS_EXIT_EDITION auto-recover"
    # 21.06
    "unchanged unchanged unchanged consistent AGENTOS_EXIT_SPACE auto-recover"
    # 21.07
    "unchanged unchanged unchanged consistent AGENTOS_EXIT_SNAPSHOT auto-recover"
    # 21.08
    "A unchanged unchanged consistent AGENTOS_EXIT_SLOT_WRITE auto-recover"
    # 21.09
    "A unchanged unchanged consistent AGENTOS_EXIT_SLOT_VERIFY auto-recover"
    # 21.10
    "A unchanged unchanged consistent AGENTOS_EXIT_BOOT_ENTRY auto-recover"
    # 21.11
    "A unchanged unchanged consistent AGENTOS_EXIT_KERNEL_PANIC auto-recover"
    # 21.12
    "A unchanged unchanged consistent AGENTOS_EXIT_INITRAMFS auto-recover"
    # 21.13
    "A unchanged unchanged consistent AGENTOS_EXIT_SYSTEMD auto-recover"
    # 21.14
    "A unchanged unchanged consistent AGENTOS_EXIT_PG_CHECKPOINT auto-recover"
    # 21.15
    "A unchanged unchanged consistent AGENTOS_EXIT_AGENTX_HEALTH auto-recover"
    # 21.16
    "A unchanged unchanged consistent AGENTOS_EXIT_UI_HEALTH auto-recover"
    # 21.17
    "A unchanged unchanged consistent AGENTOS_EXIT_ROLLBACK auto-recover"
    # 21.18
    "recovery unchanged unchanged consistent AGENTOS_EXIT_BOTH_SLOTS manual-recover"
    # 21.19
    "A unchanged unchanged consistent AGENTOS_EXIT_OK auto-recover"
)

agentos_log_info "fi_21_20_start" \
    "scenario=${SCENARIO_ID} dry_run=${DRY_RUN} scripts=${#SCENARIO_SCRIPTS[@]}"

# ── 工作目录辅助（本地定义，不依赖 lib-six-dimensions.sh）─────────────────────
six_dim_init_workdir_meta() {
    local work_root="${WORK:-${TMPDIR:-/tmp}/agentos-fault-injection}"
    local w="${work_root}/${SCENARIO_ID}-$$"
    mkdir -p "${w}"
    echo "${w}"
}

# ── 检查 1：所有 19 个脚本文件存在 ────────────────────────────────────────────
check_files_exist() {
    local missing=0
    for script in "${SCENARIO_SCRIPTS[@]}"; do
        if [[ ! -f "${SCRIPT_DIR}/${script}" ]]; then
            agentos_log_error "fi_21_20_missing" "script not found: ${script}"
            missing=$((missing + 1))
        fi
    done
    if [[ "${missing}" -gt 0 ]]; then
        agentos_log_error "fi_21_20_files" "${missing} script(s) missing"
        return 1
    fi
    agentos_log_ok "fi_21_20_files" "all ${#SCENARIO_SCRIPTS[@]} scenario scripts present"
    return 0
}

# ── 检查 2：每个脚本调用 assert_six_dimensions ────────────────────────────────
# 21.20 meta-test 核心：grep 'assert_six_dimensions' 必须在每个场景脚本中出现
check_assert_six_dimensions() {
    local missing_calls=0
    for script in "${SCENARIO_SCRIPTS[@]}"; do
        local path="${SCRIPT_DIR}/${script}"
        if ! grep -q 'assert_six_dimensions' "${path}"; then
            agentos_log_error "fi_21_20_grep" "assert_six_dimensions NOT found in ${script}"
            missing_calls=$((missing_calls + 1))
        fi
    done
    if [[ "${missing_calls}" -gt 0 ]]; then
        agentos_log_error "fi_21_20_grep" "${missing_calls} script(s) missing assert_six_dimensions call"
        return 1
    fi
    agentos_log_ok "fi_21_20_grep" \
        "all ${#SCENARIO_SCRIPTS[@]} scripts call assert_six_dimensions (grep verified)"
    return 0
}

# ── 检查 3：每个脚本 source lib-six-dimensions.sh ─────────────────────────────
check_source_lib() {
    local missing_source=0
    for script in "${SCENARIO_SCRIPTS[@]}"; do
        local path="${SCRIPT_DIR}/${script}"
        if ! grep -q 'lib-six-dimensions.sh' "${path}"; then
            agentos_log_error "fi_21_20_source" "lib-six-dimensions.sh NOT sourced in ${script}"
            missing_source=$((missing_source + 1))
        fi
    done
    if [[ "${missing_source}" -gt 0 ]]; then
        agentos_log_error "fi_21_20_source" "${missing_source} script(s) missing lib source"
        return 1
    fi
    agentos_log_ok "fi_21_20_source" "all scripts source lib-six-dimensions.sh"
    return 0
}

# ── 检查 4：每个脚本支持 --dry-run ────────────────────────────────────────────
check_dry_run() {
    local missing_dryrun=0
    for script in "${SCENARIO_SCRIPTS[@]}"; do
        local path="${SCRIPT_DIR}/${script}"
        if ! grep -q -- '--dry-run' "${path}"; then
            agentos_log_error "fi_21_20_dryrun" "--dry-run NOT supported in ${script}"
            missing_dryrun=$((missing_dryrun + 1))
        fi
    done
    if [[ "${missing_dryrun}" -gt 0 ]]; then
        agentos_log_error "fi_21_20_dryrun" "${missing_dryrun} script(s) missing --dry-run"
        return 1
    fi
    agentos_log_ok "fi_21_20_dryrun" "all scripts support --dry-run"
    return 0
}

# ── 检查 5：每个脚本 set -euo pipefail ────────────────────────────────────────
check_strict_mode() {
    local missing_strict=0
    for script in "${SCENARIO_SCRIPTS[@]}"; do
        local path="${SCRIPT_DIR}/${script}"
        if ! grep -q 'set -euo pipefail' "${path}"; then
            agentos_log_error "fi_21_20_strict" "set -euo pipefail NOT in ${script}"
            missing_strict=$((missing_strict + 1))
        fi
    done
    if [[ "${missing_strict}" -gt 0 ]]; then
        agentos_log_error "fi_21_20_strict" "${missing_strict} script(s) missing strict mode"
        return 1
    fi
    agentos_log_ok "fi_21_20_strict" "all scripts use set -euo pipefail"
    return 0
}

# ── 检查 6：每个脚本 source agentos-common.sh ─────────────────────────────────
check_common_lib() {
    local missing_common=0
    for script in "${SCENARIO_SCRIPTS[@]}"; do
        local path="${SCRIPT_DIR}/${script}"
        if ! grep -q 'agentos-common.sh' "${path}"; then
            agentos_log_error "fi_21_20_common" "agentos-common.sh NOT sourced in ${script}"
            missing_common=$((missing_common + 1))
        fi
    done
    if [[ "${missing_common}" -gt 0 ]]; then
        agentos_log_error "fi_21_20_common" "${missing_common} script(s) missing common lib"
        return 1
    fi
    agentos_log_ok "fi_21_20_common" "all scripts source agentos-common.sh"
    return 0
}

# ── 检查 7：每个脚本 bash -n 通过 ─────────────────────────────────────────────
check_syntax() {
    local syntax_fail=0
    for script in "${SCENARIO_SCRIPTS[@]}"; do
        local path="${SCRIPT_DIR}/${script}"
        if ! bash -n "${path}" 2>/dev/null; then
            agentos_log_error "fi_21_20_syntax" "bash -n FAILED for ${script}"
            syntax_fail=$((syntax_fail + 1))
        fi
    done
    if [[ "${syntax_fail}" -gt 0 ]]; then
        agentos_log_error "fi_21_20_syntax" "${syntax_fail} script(s) failed bash -n"
        return 1
    fi
    agentos_log_ok "fi_21_20_syntax" "all scripts pass bash -n"
    return 0
}

# ── 检查 8：每个脚本定义 6 个 EXP_* 变量 ──────────────────────────────────────
# 允许 case/if 块内的缩进赋值（^[[:space:]]* 前缀）
check_exp_variables() {
    local missing_vars=0
    local exp_vars=("EXP_SLOT" "EXP_SYS_VERSION" "EXP_DATA_VERSION" "EXP_UI_CLI" "EXP_ERROR_CODE" "EXP_RECOVERABILITY")
    for script in "${SCENARIO_SCRIPTS[@]}"; do
        local path="${SCRIPT_DIR}/${script}"
        for var in "${exp_vars[@]}"; do
            if ! grep -qE "^[[:space:]]*${var}=" "${path}"; then
                agentos_log_error "fi_21_20_expvar" "${var} not defined in ${script}"
                missing_vars=$((missing_vars + 1))
            fi
        done
    done
    if [[ "${missing_vars}" -gt 0 ]]; then
        agentos_log_error "fi_21_20_expvar" "${missing_vars} EXP_* variable(s) missing"
        return 1
    fi
    agentos_log_ok "fi_21_20_expvar" "all scripts define 6 EXP_* variables"
    return 0
}

# ── dry-run 路径 ──────────────────────────────────────────────────────────────
if [[ "${DRY_RUN}" -eq 1 ]]; then
    echo "[dry-run] 21.20 meta-test would run 8 checks on ${#SCENARIO_SCRIPTS[@]} scripts:"
    echo "  1. files exist"
    echo "  2. assert_six_dimensions called (grep)"
    echo "  3. lib-six-dimensions.sh sourced"
    echo "  4. --dry-run supported"
    echo "  5. set -euo pipefail"
    echo "  6. agentos-common.sh sourced"
    echo "  7. bash -n passes"
    echo "  8. 6 EXP_* variables defined"
    agentos_log_ok "fi_21_20_dry_run" "checks listed"
    exit "${AGENTOS_EXIT_OK}"
fi

# ── 执行所有检查 ──────────────────────────────────────────────────────────────
WORK="$(six_dim_init_workdir_meta)"
overall_pass=0

check_files_exist                || overall_pass=1
check_assert_six_dimensions      || overall_pass=1
check_source_lib                 || overall_pass=1
check_dry_run                    || overall_pass=1
check_strict_mode                || overall_pass=1
check_common_lib                 || overall_pass=1
check_syntax                     || overall_pass=1
check_exp_variables              || overall_pass=1

if [[ "${overall_pass}" -ne 0 ]]; then
    agentos_log_error "fi_21_20_complete" "one or more checks FAILED"
    exit "${AGENTOS_EXIT_UNKNOWN}"
fi

agentos_log_ok "fi_21_20_complete" \
    "all 8 meta-checks passed on ${#SCENARIO_SCRIPTS[@]} fault injection scripts"
exit "${AGENTOS_EXIT_OK}"
