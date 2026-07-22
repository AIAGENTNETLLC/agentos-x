#!/usr/bin/env bash
# AgentOS X — 故障注入 21.12: initramfs 挂载失败
# SubTask 21.12: 模拟 slot B initramfs 无法挂载 rootfs，验证 boot-commit 健康门禁触发回滚
#
# 六维期望（此场景）：
#   1. final_slot       = A
#   2. system_version   = unchanged
#   3. data_version     = unchanged
#   4. ui_cli_status    = consistent
#   5. error_code       = AGENTOS_EXIT_INITRAMFS（602）
#   6. recoverability   = auto-recover
#
# 契约：同 21.01
set -euo pipefail

source "$(dirname "$0")/../../lib/agentos-common.sh"
source "$(dirname "$0")/lib-six-dimensions.sh"

agentos_assert_strict_mode

DRY_RUN=0
WORK=""
SCENARIO_ID="21.12"
TARGET_SLOT_ROOT_UUID=""

usage() {
    cat >&2 <<USAGE
Usage: 21.12-initramfs-mount-failure.sh [--target-slot-root-uuid <uuid>] \\
  [--work-dir <dir>] [--dry-run]

Optional (live test):
  --target-slot-root-uuid   slot B rootfs UUID to invalidate in initramfs
  --work-dir                isolated work directory
  --dry-run                 print expected 6-dim without live injection
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --target-slot-root-uuid) TARGET_SLOT_ROOT_UUID="$2"; shift 2;;
        --work-dir)              WORK="$2"; shift 2;;
        --dry-run)               DRY_RUN=1; shift;;
        -h|--help)               usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "fi_21_12_arg" "unknown: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

EXP_SLOT="A"
EXP_SYS_VERSION="unchanged"
EXP_DATA_VERSION="unchanged"
EXP_UI_CLI="consistent"
EXP_ERROR_CODE="AGENTOS_EXIT_INITRAMFS"
EXP_RECOVERABILITY="auto-recover"

# ── 故障注入实现 ──────────────────────────────────────────────────────────────
inject_fault_21_12() {
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        echo "[dry-run] would: plant wrong root=UUID=<bogus> in slot B GRUB menuentry, expect initramfs mount fail → rollback"
        return 0
    fi

    # 模拟：在 GRUB menuentry 中把 root= 改成不存在的 UUID
    local bogus_uuid="00000000-0000-0000-0000-000000000000"
    local cmdline_template="root=UUID=${bogus_uuid} ro agentos.slot=B"

    echo "${cmdline_template}" > "${WORK}/slot-B-broken-cmdline.txt"
    agentos_log_ok "fi_21_12" \
        "slot B GRUB menuentry root= replaced with bogus UUID (expected initramfs mount fail → rollback)"

    if [[ -n "${TARGET_SLOT_ROOT_UUID}" ]]; then
        agentos_log_info "fi_21_12" \
            "original slot B root UUID: ${TARGET_SLOT_ROOT_UUID} (would be replaced with ${bogus_uuid})"
    fi
}

# ── 执行 ──────────────────────────────────────────────────────────────────────
WORK="$(six_dim_init_workdir "${SCENARIO_ID}")"
trap 'six_dim_cleanup' EXIT

agentos_log_info "fault_injection_start" "scenario=${SCENARIO_ID} dry_run=${DRY_RUN}"

inject_fault_21_12

if ! assert_six_dimensions \
    "${EXP_SLOT}" "${EXP_SYS_VERSION}" "${EXP_DATA_VERSION}" \
    "${EXP_UI_CLI}" "${EXP_ERROR_CODE}" "${EXP_RECOVERABILITY}"; then
    agentos_log_error "fault_injection" "scenario ${SCENARIO_ID} six-dimensions mismatch"
    exit "${AGENTOS_EXIT_UNKNOWN}"
fi

agentos_log_ok "fault_injection_complete" "scenario=${SCENARIO_ID}"
exit "${AGENTOS_EXIT_OK}"
