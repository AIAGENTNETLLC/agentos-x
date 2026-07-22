#!/usr/bin/env bash
# AgentOS X — 故障注入 21.13: systemd 关键单元启动超时
# SubTask 21.13: 模拟 boot-commit 健康门禁依赖的 systemd 关键单元超时（5min deadline）
#
# 六维期望（此场景）：
#   1. final_slot       = A
#   2. system_version   = unchanged
#   3. data_version     = unchanged
#   4. ui_cli_status    = consistent
#   5. error_code       = AGENTOS_EXIT_SYSTEMD（603）/ HEALTH_GATE（800）
#   6. recoverability   = auto-recover
#
# 契约：同 21.01
set -euo pipefail

source "$(dirname "$0")/../../lib/agentos-common.sh"
source "$(dirname "$0")/lib-six-dimensions.sh"

agentos_assert_strict_mode

DRY_RUN=0
WORK=""
SCENARIO_ID="21.13"
TARGET_UNIT="agentos-health-check.service"
DEADLINE_SEC=300

usage() {
    cat >&2 <<USAGE
Usage: 21.13-systemd-unit-timeout.sh [--target-unit <unit>] \\
  [--deadline-sec <N>] [--work-dir <dir>] [--dry-run]

Optional (live test):
  --target-unit     systemd unit to stall (default: agentos-health-check.service)
  --deadline-sec    boot-commit health gate deadline in seconds (default: 300 = 5min)
  --work-dir        isolated work directory
  --dry-run         print expected 6-dim without live injection
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --target-unit)   TARGET_UNIT="$2"; shift 2;;
        --deadline-sec)  DEADLINE_SEC="$2"; shift 2;;
        --work-dir)      WORK="$2"; shift 2;;
        --dry-run)       DRY_RUN=1; shift;;
        -h|--help)       usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "fi_21_13_arg" "unknown: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

EXP_SLOT="A"
EXP_SYS_VERSION="unchanged"
EXP_DATA_VERSION="unchanged"
EXP_UI_CLI="consistent"
EXP_ERROR_CODE="AGENTOS_EXIT_SYSTEMD"
EXP_RECOVERABILITY="auto-recover"

# ── 故障注入实现 ──────────────────────────────────────────────────────────────
inject_fault_21_13() {
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        echo "[dry-run] would: plant ${TARGET_UNIT} drop-in with ExecStart=/bin/sleep $((DEADLINE_SEC + 60)), expect deadline exceeded → rollback"
        return 0
    fi

    # 生成 systemd drop-in 片段（不实际安装，仅模拟）
    local dropin_dir="${WORK}/systemd-${TARGET_UNIT}.d"
    mkdir -p "${dropin_dir}"
    cat > "${dropin_dir}/stall.conf" <<DROPIN
[Service]
ExecStart=
ExecStart=/bin/sleep $((DEADLINE_SEC + 60))
TimeoutStartSec=${DEADLINE_SEC}
DROPIN

    agentos_log_ok "fi_21_13" \
        "drop-in ${dropin_dir}/stall.conf created (sleep $((DEADLINE_SEC + 60))s vs deadline ${DEADLINE_SEC}s)"
    agentos_log_info "fi_21_13" \
        "expected: boot-commit health gate times out at ${DEADLINE_SEC}s → mark slot B bad → rollback to A"

    # 记录预期事件序列
    cat > "${WORK}/expected-events.txt" <<EVENTS
1. slot B boots, systemd starts ${TARGET_UNIT}
2. ${TARGET_UNIT} sleeps $((DEADLINE_SEC + 60))s
3. boot-commit.service deadline (${DEADLINE_SEC}s) exceeded
4. boot-commit marks slot B bad, resets boot_attempts_remaining_b=0
5. next boot → GRUB picks slot A (rollback)
EVENTS
}

# ── 执行 ──────────────────────────────────────────────────────────────────────
WORK="$(six_dim_init_workdir "${SCENARIO_ID}")"
trap 'six_dim_cleanup' EXIT

agentos_log_info "fault_injection_start" "scenario=${SCENARIO_ID} dry_run=${DRY_RUN} unit=${TARGET_UNIT}"

inject_fault_21_13

if ! assert_six_dimensions \
    "${EXP_SLOT}" "${EXP_SYS_VERSION}" "${EXP_DATA_VERSION}" \
    "${EXP_UI_CLI}" "${EXP_ERROR_CODE}" "${EXP_RECOVERABILITY}"; then
    agentos_log_error "fault_injection" "scenario ${SCENARIO_ID} six-dimensions mismatch"
    exit "${AGENTOS_EXIT_UNKNOWN}"
fi

agentos_log_ok "fault_injection_complete" "scenario=${SCENARIO_ID}"
exit "${AGENTOS_EXIT_OK}"
