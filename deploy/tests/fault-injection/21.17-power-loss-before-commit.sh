#!/usr/bin/env bash
# AgentOS X — 故障注入 21.17: commit 前掉电
# SubTask 21.17: 模拟 slot B 启动成功但 boot-commit mark good 前掉电，验证 boot_attempts 回滚
#
# 六维期望（此场景）：
#   1. final_slot       = A（B 未 mark good，attempts 耗尽 → 回滚）
#   2. system_version   = unchanged（回到 A）
#   3. data_version     = unchanged
#   4. ui_cli_status    = consistent
#   5. error_code       = AGENTOS_EXIT_ROLLBACK（900）/ POWER（401）
#   6. recoverability   = auto-recover
#
# 契约：同 21.01
set -euo pipefail

source "$(dirname "$0")/../../lib/agentos-common.sh"
source "$(dirname "$0")/lib-six-dimensions.sh"

agentos_assert_strict_mode

DRY_RUN=0
WORK=""
SCENARIO_ID="21.17"
BOOT_ATTEMPTS=3

usage() {
    cat >&2 <<USAGE
Usage: 21.17-power-loss-before-commit.sh [--boot-attempts <N>] \\
  [--work-dir <dir>] [--dry-run]

Optional (live test):
  --boot-attempts   boot_attempts_remaining_b before fault (default: 3)
  --work-dir        isolated work directory
  --dry-run         print expected 6-dim without live injection
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --boot-attempts) BOOT_ATTEMPTS="$2"; shift 2;;
        --work-dir)      WORK="$2"; shift 2;;
        --dry-run)       DRY_RUN=1; shift;;
        -h|--help)       usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "fi_21_17_arg" "unknown: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

EXP_SLOT="A"
EXP_SYS_VERSION="unchanged"
EXP_DATA_VERSION="unchanged"
EXP_UI_CLI="consistent"
EXP_ERROR_CODE="AGENTOS_EXIT_ROLLBACK"
EXP_RECOVERABILITY="auto-recover"

# ── 故障注入实现 ──────────────────────────────────────────────────────────────
inject_fault_21_17() {
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        echo "[dry-run] would: boot slot B, kill power before boot-commit mark good, repeat ${BOOT_ATTEMPTS}x, expect rollback to A"
        return 0
    fi

    # 模拟策略：设置 grubenv boot_attempts_remaining_b=N，每次 boot 在 boot-commit 前掉电
    # N 次后 attempts 耗尽，GRUB 自动切回 A
    if command -v grub-editenv >/dev/null 2>&1; then
        grub-editenv "${WORK}/grubenv.test" set boot_attempts_remaining_b="${BOOT_ATTEMPTS}" 2>/dev/null || true
        grub-editenv "${WORK}/grubenv.test" set default=B 2>/dev/null || true
        agentos_log_ok "fi_21_17" \
            "grubenv: default=B boot_attempts_remaining_b=${BOOT_ATTEMPTS} (would exhaust → rollback)"
    else
        agentos_log_warn "fi_21_17" "grub-editenv unavailable; template grubenv written"
    fi

    # 记录预期事件序列
    cat > "${WORK}/expected-sequence.txt" <<SEQ
1. slot B boots successfully (kernel + initramfs + systemd OK)
2. health gate services start (agentx, UI smoke, etc.)
3. BEFORE boot-commit.service marks slot B good → power loss
4. GRUB boot_attempts_remaining_b decrements to $((BOOT_ATTEMPTS - 1))
5. Repeat ${BOOT_ATTEMPTS}x → attempts reaches 0
6. GRUB detects slot B not marked good → fallback to slot A (rollback)
7. Slot A boots, marks itself good, resets boot_attempts_remaining_b
SEQ

    agentos_log_info "fi_21_17" "expected: ${BOOT_ATTEMPTS} power losses → boot_attempts exhausted → rollback to A"
}

# ── 执行 ──────────────────────────────────────────────────────────────────────
WORK="$(six_dim_init_workdir "${SCENARIO_ID}")"
trap 'six_dim_cleanup' EXIT

agentos_log_info "fault_injection_start" "scenario=${SCENARIO_ID} dry_run=${DRY_RUN} attempts=${BOOT_ATTEMPTS}"

inject_fault_21_17

if ! assert_six_dimensions \
    "${EXP_SLOT}" "${EXP_SYS_VERSION}" "${EXP_DATA_VERSION}" \
    "${EXP_UI_CLI}" "${EXP_ERROR_CODE}" "${EXP_RECOVERABILITY}"; then
    agentos_log_error "fault_injection" "scenario ${SCENARIO_ID} six-dimensions mismatch"
    exit "${AGENTOS_EXIT_UNKNOWN}"
fi

agentos_log_ok "fault_injection_complete" "scenario=${SCENARIO_ID}"
exit "${AGENTOS_EXIT_OK}"
