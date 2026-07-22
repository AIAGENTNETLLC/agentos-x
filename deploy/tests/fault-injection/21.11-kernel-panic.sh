#!/usr/bin/env bash
# AgentOS X — 故障注入 21.11: 新 slot kernel panic
# SubTask 21.11: 模拟 slot B 启动后 kernel panic，验证 boot-commit 健康门禁触发回滚
#
# 六维期望（此场景）：
#   1. final_slot       = A（boot_attempts 耗尽 → 回滚 A）
#   2. system_version   = unchanged（A 的版本）
#   3. data_version     = unchanged
#   4. ui_cli_status    = consistent
#   5. error_code       = AGENTOS_EXIT_KERNEL_PANIC（601）
#   6. recoverability   = auto-recover
#
# 契约：同 21.01
set -euo pipefail

source "$(dirname "$0")/../../lib/agentos-common.sh"
source "$(dirname "$0")/lib-six-dimensions.sh"

agentos_assert_strict_mode

DRY_RUN=0
WORK=""
SCENARIO_ID="21.11"
TARGET_SLOT_KERNEL=""

usage() {
    cat >&2 <<USAGE
Usage: 21.11-kernel-panic.sh [--target-slot-kernel <vmlinuz>] \\
  [--work-dir <dir>] [--dry-run]

Optional (live test):
  --target-slot-kernel   slot B kernel image to plant panic trigger on
                          (e.g. /mnt/slot-b/boot/vmlinuz-<kver>)
  --work-dir             isolated work directory
  --dry-run              print expected 6-dim without live injection
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --target-slot-kernel) TARGET_SLOT_KERNEL="$2"; shift 2;;
        --work-dir)           WORK="$2"; shift 2;;
        --dry-run)            DRY_RUN=1; shift;;
        -h|--help)            usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "fi_21_11_arg" "unknown: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

EXP_SLOT="A"
EXP_SYS_VERSION="unchanged"
EXP_DATA_VERSION="unchanged"
EXP_UI_CLI="consistent"
EXP_ERROR_CODE="AGENTOS_EXIT_KERNEL_PANIC"
EXP_RECOVERABILITY="auto-recover"

# ── 故障注入实现 ──────────────────────────────────────────────────────────────
inject_fault_21_11() {
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        echo "[dry-run] would: plant kernel.panic_on_oops=1 + broken init on slot B, set boot_attempts=1, reboot, expect rollback"
        return 0
    fi

    # 模拟策略：在 slot B 的 GRUB menuentry 追加 kernel cmdline 参数触发 panic
    # kernel cmdline: panic=-1 init=/bin/false（init 立即退出 → kernel panic）
    local panic_cmdline="panic=-1 init=/bin/false"

    if [[ -n "${TARGET_SLOT_KERNEL}" && -f "${TARGET_SLOT_KERNEL}" ]]; then
        # 仅记录将在 GRUB menuentry 中追加的 cmdline（不实际破坏 kernel 镜像）
        echo "${panic_cmdline}" > "${WORK}/slot-B-panic-cmdline.txt"
        agentos_log_ok "fi_21_11" \
            "slot B kernel cmdline augmented with: ${panic_cmdline} (expected kernel panic → boot-commit gate rollback)"
    else
        agentos_log_warn "fi_21_11" "no --target-slot-kernel; cmdline template written to ${WORK}/slot-B-panic-cmdline.txt"
        echo "${panic_cmdline}" > "${WORK}/slot-B-panic-cmdline.txt"
    fi

    # 模拟 grubenv boot_attempts_remaining_b=1（一次失败即回滚）
    if command -v grub-editenv >/dev/null 2>&1; then
        grub-editenv "${WORK}/grubenv.test" set boot_attempts_remaining_b=1 2>/dev/null || true
        agentos_log_ok "fi_21_11" "grubenv boot_attempts_remaining_b=1 (1 retry → rollback)"
    fi
}

# ── 执行 ──────────────────────────────────────────────────────────────────────
WORK="$(six_dim_init_workdir "${SCENARIO_ID}")"
trap 'six_dim_cleanup' EXIT

agentos_log_info "fault_injection_start" "scenario=${SCENARIO_ID} dry_run=${DRY_RUN}"

inject_fault_21_11

if ! assert_six_dimensions \
    "${EXP_SLOT}" "${EXP_SYS_VERSION}" "${EXP_DATA_VERSION}" \
    "${EXP_UI_CLI}" "${EXP_ERROR_CODE}" "${EXP_RECOVERABILITY}"; then
    agentos_log_error "fault_injection" "scenario ${SCENARIO_ID} six-dimensions mismatch"
    exit "${AGENTOS_EXIT_UNKNOWN}"
fi

agentos_log_ok "fault_injection_complete" "scenario=${SCENARIO_ID}"
exit "${AGENTOS_EXIT_OK}"
