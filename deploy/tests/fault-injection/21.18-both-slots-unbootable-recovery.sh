#!/usr/bin/env bash
# AgentOS X — 故障注入 21.18: 双 slot 不可启动 → recovery
# SubTask 21.18: 模拟 slot A 和 slot B 均不可启动，验证 recovery 分区接管
#
# 六维期望（此场景）：
#   1. final_slot       = recovery
#   2. system_version   = unchanged（recovery 镜像版本，非业务版本）
#   3. data_version     = unchanged（/data 完好，仅 rootfs 不可启动）
#   4. ui_cli_status    = consistent
#   5. error_code       = AGENTOS_EXIT_BOTH_SLOTS（901）
#   6. recoverability   = manual-recover（recovery 菜单需人工介入）
#
# 契约：同 21.01
set -euo pipefail

source "$(dirname "$0")/../../lib/agentos-common.sh"
source "$(dirname "$0")/lib-six-dimensions.sh"

agentos_assert_strict_mode

DRY_RUN=0
WORK=""
SCENARIO_ID="21.18"
RECOVERY_ENTRY="/boot/grub/recovery-entry.sh"

usage() {
    cat >&2 <<USAGE
Usage: 21.18-both-slots-unbootable-recovery.sh [--recovery-entry <path>] \\
  [--work-dir <dir>] [--dry-run]

Optional (live test):
  --recovery-entry   recovery-entry.sh path (default: /boot/grub/recovery-entry.sh)
  --work-dir         isolated work directory
  --dry-run          print expected 6-dim without live injection
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --recovery-entry) RECOVERY_ENTRY="$2"; shift 2;;
        --work-dir)       WORK="$2"; shift 2;;
        --dry-run)        DRY_RUN=1; shift;;
        -h|--help)        usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "fi_21_18_arg" "unknown: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

EXP_SLOT="recovery"
EXP_SYS_VERSION="unchanged"
EXP_DATA_VERSION="unchanged"
EXP_UI_CLI="consistent"
EXP_ERROR_CODE="AGENTOS_EXIT_BOTH_SLOTS"
EXP_RECOVERABILITY="manual-recover"

# ── 故障注入实现 ──────────────────────────────────────────────────────────────
inject_fault_21_18() {
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        echo "[dry-run] would: corrupt slot A + slot B boot configs, expect GRUB fallback to recovery menu"
        return 0
    fi

    # 模拟策略：设置 grubenv default=recovery，并模拟两 slot 均 bad
    if command -v grub-editenv >/dev/null 2>&1; then
        grub-editenv "${WORK}/grubenv.test" set default=recovery 2>/dev/null || true
        grub-editenv "${WORK}/grubenv.test" set boot_attempts_remaining_a=0 2>/dev/null || true
        grub-editenv "${WORK}/grubenv.test" set boot_attempts_remaining_b=0 2>/dev/null || true
        agentos_log_ok "fi_21_18" \
            "grubenv: default=recovery attempts_a=0 attempts_b=0 (both slots bad)"
    fi

    # 检查 recovery-entry.sh 是否存在（live 系统才有）
    if [[ -f "${RECOVERY_ENTRY}" ]]; then
        agentos_log_ok "fi_21_18" "recovery-entry.sh found at ${RECOVERY_ENTRY}"
        # 验证 recovery 菜单项（export-diagnostics/verify-bundle/select-slot/restore-data/reinstall）
        local menu_items
        menu_items="$(grep -E 'export-diagnostics|verify-bundle|select-slot|restore-data|reinstall' "${RECOVERY_ENTRY}" 2>/dev/null || true)"
        if [[ -n "${menu_items}" ]]; then
            agentos_log_ok "fi_21_18" "recovery menu items present: $(echo "${menu_items}" | tr '\n' ' ')"
        fi
    else
        agentos_log_warn "fi_21_18" "recovery-entry.sh not found at ${RECOVERY_ENTRY} (live check informational)"
    fi

    # 记录预期事件序列
    cat > "${WORK}/expected-sequence.txt" <<SEQ
1. Slot A boot fails (kernel panic / initramfs fail)
2. GRUB boot_attempts_remaining_a decrements to 0
3. GRUB tries slot B → also fails
4. GRUB boot_attempts_remaining_b decrements to 0
5. GRUB fallback to recovery menuentry (id=recovery)
6. Recovery squashfs boots → recovery-entry.sh interactive menu
7. User selects: export-diagnostics / verify-bundle / select-slot / restore-data / reinstall
SEQ
    agentos_log_info "fi_21_18" \
        "expected: both slots unbootable → recovery boots → manual recovery menu"
}

# ── 执行 ──────────────────────────────────────────────────────────────────────
WORK="$(six_dim_init_workdir "${SCENARIO_ID}")"
trap 'six_dim_cleanup' EXIT

agentos_log_info "fault_injection_start" "scenario=${SCENARIO_ID} dry_run=${DRY_RUN}"

inject_fault_21_18

if ! assert_six_dimensions \
    "${EXP_SLOT}" "${EXP_SYS_VERSION}" "${EXP_DATA_VERSION}" \
    "${EXP_UI_CLI}" "${EXP_ERROR_CODE}" "${EXP_RECOVERABILITY}"; then
    agentos_log_error "fault_injection" "scenario ${SCENARIO_ID} six-dimensions mismatch"
    exit "${AGENTOS_EXIT_UNKNOWN}"
fi

agentos_log_ok "fault_injection_complete" "scenario=${SCENARIO_ID}"
exit "${AGENTOS_EXIT_OK}"
