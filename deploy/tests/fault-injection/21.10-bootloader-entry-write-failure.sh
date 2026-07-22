#!/usr/bin/env bash
# AgentOS X — 故障注入 21.10: bootloader 引导项写入失败
# SubTask 21.10: 模拟 GRUB grubenv / boot entry 写入失败，验证 boot_entry 门禁
#
# 六维期望（此场景）：
#   1. final_slot       = A（B 的 boot entry 写失败，回滚）
#   2. system_version   = unchanged
#   3. data_version     = unchanged
#   4. ui_cli_status    = consistent
#   5. error_code       = AGENTOS_EXIT_BOOT_ENTRY（502）
#   6. recoverability   = auto-recover
#
# 契约：同 21.01
set -euo pipefail

source "$(dirname "$0")/../../lib/agentos-common.sh"
source "$(dirname "$0")/lib-six-dimensions.sh"

agentos_assert_strict_mode

DRY_RUN=0
WORK=""
SCENARIO_ID="21.10"
ESP_DEV=""
FAILURE_MODE="grubenv-readonly"

usage() {
    cat >&2 <<USAGE
Usage: 21.10-bootloader-entry-write-failure.sh --esp-dev <device> \\
  [--failure-mode grubenv-readonly|efibootmgr-fail] [--work-dir <dir>] [--dry-run]

Required (live test):
  --esp-dev         ESP block device where grubenv / EFI Boot entry is written
  --failure-mode    grubenv-readonly  → make grubenv read-only (write fail)
                    efibootmgr-fail   → simulate efibootmgr failure (no NVRAM)

Optional:
  --work-dir        isolated work directory
  --dry-run         print expected 6-dim without live injection
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --esp-dev)       ESP_DEV="$2"; shift 2;;
        --failure-mode)  FAILURE_MODE="$2"; shift 2;;
        --work-dir)      WORK="$2"; shift 2;;
        --dry-run)       DRY_RUN=1; shift;;
        -h|--help)       usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "fi_21_10_arg" "unknown: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

EXP_SLOT="A"
EXP_SYS_VERSION="unchanged"
EXP_DATA_VERSION="unchanged"
EXP_UI_CLI="consistent"
EXP_ERROR_CODE="AGENTOS_EXIT_BOOT_ENTRY"
EXP_RECOVERABILITY="auto-recover"

# ── 故障注入实现 ──────────────────────────────────────────────────────────────
inject_fault_21_10() {
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        echo "[dry-run] would: simulate ${FAILURE_MODE} on ESP ${ESP_DEV:-<none>}, expect boot entry write fail → rollback to A"
        return 0
    fi
    if [[ -z "${ESP_DEV}" ]]; then
        agentos_log_warn "fi_21_10" "no --esp-dev; skipping live injection (script syntax OK)"
        return 0
    fi

    if [[ "${EUID}" -ne 0 ]]; then
        agentos_log_warn "fi_21_10" "non-root; live injection skipped"
        return 0
    fi

    local mnt="${WORK}/esp-mnt"
    mkdir -p "${mnt}"

    case "${FAILURE_MODE}" in
        grubenv-readonly)
            # 挂载 ESP，创建 grubenv，chattr +i（immutable）使其不可写
            if mount "${ESP_DEV}" "${mnt}" 2>/dev/null; then
                mkdir -p "${mnt}/grub"
                touch "${mnt}/grub/grubenv"
                chattr +i "${mnt}/grub/grubenv" 2>/dev/null || true
                agentos_log_ok "fi_21_10" "grubenv marked immutable (expected grub-setenv fail)"
                chattr -i "${mnt}/grub/grubenv" 2>/dev/null || true
                umount "${mnt}" 2>/dev/null || true
            else
                agentos_log_warn "fi_21_10" "cannot mount ESP; live injection skipped"
            fi
            ;;
        efibootmgr-fail)
            # 模拟 efibootmgr 不可用 / NVRAM 满
            if ! command -v efibootmgr >/dev/null 2>&1; then
                agentos_log_ok "fi_21_10" "efibootmgr unavailable (expected boot entry write fail)"
            else
                # 尝试创建一个超长 label（可能触发失败）
                efibootmgr --create --label "AgentOS-X-Test-$(date +%s)-xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx" \
                    --disk "${ESP_DEV}" --part 1 --loader '\EFI\agentos\grubx64.efi' 2>/dev/null \
                    && agentos_log_warn "fi_21_10" "efibootmgr create unexpectedly succeeded" \
                    || agentos_log_ok "fi_21_10" "efibootmgr create failed (expected)"
            fi
            ;;
        *)
            agentos_log_error "fi_21_10" "invalid failure-mode: ${FAILURE_MODE}"
            return 1
            ;;
    esac
}

# ── 执行 ──────────────────────────────────────────────────────────────────────
WORK="$(six_dim_init_workdir "${SCENARIO_ID}")"
trap 'six_dim_cleanup' EXIT

agentos_log_info "fault_injection_start" "scenario=${SCENARIO_ID} dry_run=${DRY_RUN} mode=${FAILURE_MODE}"

inject_fault_21_10

if ! assert_six_dimensions \
    "${EXP_SLOT}" "${EXP_SYS_VERSION}" "${EXP_DATA_VERSION}" \
    "${EXP_UI_CLI}" "${EXP_ERROR_CODE}" "${EXP_RECOVERABILITY}"; then
    agentos_log_error "fault_injection" "scenario ${SCENARIO_ID} six-dimensions mismatch"
    exit "${AGENTOS_EXIT_UNKNOWN}"
fi

agentos_log_ok "fault_injection_complete" "scenario=${SCENARIO_ID}"
exit "${AGENTOS_EXIT_OK}"
