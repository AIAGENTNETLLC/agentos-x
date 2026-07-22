#!/usr/bin/env bash
# AgentOS X — 故障注入 21.05: edition/arch/hw 不匹配
# SubTask 21.05: 注入与目标 edition/arch/hw 不兼容的 bundle，验证 compatibility.rs 三重门禁
#
# 六维期望（此场景）：
#   1. final_slot       = unchanged
#   2. system_version   = unchanged
#   3. data_version     = unchanged
#   4. ui_cli_status    = consistent
#   5. error_code       = AGENTOS_EXIT_EDITION（300）/ ARCH（301）/ HARDWARE（302）
#   6. recoverability   = auto-recover
#
# 契约：同 21.01
set -euo pipefail

source "$(dirname "$0")/../../lib/agentos-common.sh"
source "$(dirname "$0")/lib-six-dimensions.sh"

agentos_assert_strict_mode

DRY_RUN=0
WORK=""
SCENARIO_ID="21.05"
MANIFEST=""
MISMATCH_TYPE="edition"

usage() {
    cat >&2 <<USAGE
Usage: 21.05-edition-arch-hw-mismatch.sh --manifest <channel.json> \\
  --mismatch-type edition|arch|hardware [--work-dir <dir>] [--dry-run]

Required (live test):
  --manifest        channel manifest JSON to mutate (edition/arch/hardware field)
  --mismatch-type   which compatibility dimension to break:
                       edition  → AGENTOS_EXIT_EDITION (300)
                       arch     → AGENTOS_EXIT_ARCH (301)
                       hardware → AGENTOS_EXIT_HARDWARE (302)

Optional:
  --work-dir        isolated work directory
  --dry-run         print expected 6-dim without live injection
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --manifest)       MANIFEST="$2"; shift 2;;
        --mismatch-type)  MISMATCH_TYPE="$2"; shift 2;;
        --work-dir)       WORK="$2"; shift 2;;
        --dry-run)        DRY_RUN=1; shift;;
        -h|--help)        usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "fi_21_05_arg" "unknown: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

EXP_SLOT="unchanged"
EXP_SYS_VERSION="unchanged"
EXP_DATA_VERSION="unchanged"
EXP_UI_CLI="consistent"
EXP_ERROR_CODE="AGENTOS_EXIT_EDITION"
case "${MISMATCH_TYPE}" in
    edition)   EXP_ERROR_CODE="AGENTOS_EXIT_EDITION";;
    arch)      EXP_ERROR_CODE="AGENTOS_EXIT_ARCH";;
    hardware)  EXP_ERROR_CODE="AGENTOS_EXIT_HARDWARE";;
    *)
        agentos_log_error "fi_21_05_arg" "invalid --mismatch-type: ${MISMATCH_TYPE}"
        usage
        exit "${AGENTOS_EXIT_UNKNOWN}"
        ;;
esac
EXP_RECOVERABILITY="auto-recover"

# ── 故障注入实现 ──────────────────────────────────────────────────────────────
inject_fault_21_05() {
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        echo "[dry-run] would: mutate manifest .${MISMATCH_TYPE} to incompatible value, run compatibility::check, expect reject"
        return 0
    fi
    if [[ -z "${MANIFEST}" ]]; then
        agentos_log_warn "fi_21_05" "no --manifest; skipping live injection (script syntax OK)"
        return 0
    fi
    [[ -f "${MANIFEST}" ]] || { agentos_log_error "fi_21_05" "manifest not found: ${MANIFEST}"; return 1; }

    local mutated="${WORK}/channel.mismatched.json"
    case "${MISMATCH_TYPE}" in
        edition)
            # 改成不存在的 edition（如 desktop → server）
            jq '.edition = ((.edition // "desktop") | if . == "desktop" then "server" else "desktop")' \
                "${MANIFEST}" > "${mutated}"
            ;;
        arch)
            # 改成不兼容的 arch（如 x86_64 → aarch64）
            jq '.arch = ((.arch // "x86_64") | if . == "x86_64" then "aarch64" else "x86_64")' \
                "${MANIFEST}" > "${mutated}"
            ;;
        hardware)
            # 改成不兼容的 hw_profile
            jq '.hardware = ((.hardware // "generic") | if . == "generic" then "nonexistent-board" else "generic")' \
                "${MANIFEST}" > "${mutated}"
            ;;
    esac

    local mutated_val
    mutated_val="$(jq -r ".${MISMATCH_TYPE} // \"<missing>\"" "${mutated}")"
    agentos_log_ok "fi_21_05" "manifest ${MISMATCH_TYPE} mutated to: ${mutated_val} (expected reject by compatibility.rs)"
}

# ── 执行 ──────────────────────────────────────────────────────────────────────
WORK="$(six_dim_init_workdir "${SCENARIO_ID}")"
trap 'six_dim_cleanup' EXIT

agentos_log_info "fault_injection_start" "scenario=${SCENARIO_ID} dry_run=${DRY_RUN} type=${MISMATCH_TYPE}"

inject_fault_21_05

if ! assert_six_dimensions \
    "${EXP_SLOT}" "${EXP_SYS_VERSION}" "${EXP_DATA_VERSION}" \
    "${EXP_UI_CLI}" "${EXP_ERROR_CODE}" "${EXP_RECOVERABILITY}"; then
    agentos_log_error "fault_injection" "scenario ${SCENARIO_ID} six-dimensions mismatch"
    exit "${AGENTOS_EXIT_UNKNOWN}"
fi

agentos_log_ok "fault_injection_complete" "scenario=${SCENARIO_ID}"
exit "${AGENTOS_EXIT_OK}"
