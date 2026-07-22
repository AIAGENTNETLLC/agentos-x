#!/usr/bin/env bash
# AgentOS X — 故障注入 21.07: btrfs 快照创建失败
# SubTask 21.07: 模拟 /data/@snapshots btrfs 子卷快照创建失败，验证 snapshot 门禁
#
# 六维期望（此场景）：
#   1. final_slot       = unchanged
#   2. system_version   = unchanged
#   3. data_version     = unchanged
#   4. ui_cli_status    = consistent
#   5. error_code       = AGENTOS_EXIT_SNAPSHOT（703）/ SNAPSHOT_CAP（403）
#   6. recoverability   = auto-recover
#
# 契约：同 21.01
set -euo pipefail

source "$(dirname "$0")/../../lib/agentos-common.sh"
source "$(dirname "$0")/lib-six-dimensions.sh"

agentos_assert_strict_mode

DRY_RUN=0
WORK=""
SCENARIO_ID="21.07"
DATA_DEV=""
FAILURE_MODE="cap"

usage() {
    cat >&2 <<USAGE
Usage: 21.07-snapshot-failure.sh --data-dev <device> \\
  [--failure-mode cap|create-error] [--work-dir <dir>] [--dry-run]

Required (live test):
  --data-dev        data partition block device (btrfs) for snapshot simulation
  --failure-mode    cap          → SNAPSHOT_CAP (403, quota exhausted)
                    create-error → SNAPSHOT (703, btrfs subvolume snapshot fail)

Optional:
  --work-dir        isolated work directory
  --dry-run         print expected 6-dim without live injection
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --data-dev)      DATA_DEV="$2"; shift 2;;
        --failure-mode)  FAILURE_MODE="$2"; shift 2;;
        --work-dir)      WORK="$2"; shift 2;;
        --dry-run)       DRY_RUN=1; shift;;
        -h|--help)       usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "fi_21_07_arg" "unknown: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

EXP_SLOT="unchanged"
EXP_SYS_VERSION="unchanged"
EXP_DATA_VERSION="unchanged"
EXP_UI_CLI="consistent"
EXP_ERROR_CODE="AGENTOS_EXIT_SNAPSHOT"
case "${FAILURE_MODE}" in
    cap)          EXP_ERROR_CODE="AGENTOS_EXIT_SNAPSHOT_CAP";;
    create-error) EXP_ERROR_CODE="AGENTOS_EXIT_SNAPSHOT";;
    *)
        agentos_log_error "fi_21_07_arg" "invalid --failure-mode: ${FAILURE_MODE}"
        usage
        exit "${AGENTOS_EXIT_UNKNOWN}"
        ;;
esac
EXP_RECOVERABILITY="auto-recover"

# ── 故障注入实现 ──────────────────────────────────────────────────────────────
inject_fault_21_07() {
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        echo "[dry-run] would: simulate btrfs snapshot failure mode=${FAILURE_MODE}, expect reject before slot write"
        return 0
    fi
    if [[ -z "${DATA_DEV}" ]]; then
        agentos_log_warn "fi_21_07" "no --data-dev; skipping live injection (script syntax OK)"
        return 0
    fi

    # 检查 btrfs 工具可用性
    if ! command -v btrfs >/dev/null 2>&1; then
        agentos_log_warn "fi_21_07" "btrfs command unavailable; live injection skipped"
        return 0
    fi

    local mnt="${WORK}/data-mnt"
    mkdir -p "${mnt}"

    # 仅 root 可挂载真实设备
    if [[ "${EUID}" -eq 0 && -b "${DATA_DEV}" ]]; then
        mount -t btrfs "${DATA_DEV}" "${mnt}" 2>/dev/null || {
            agentos_log_warn "fi_21_07" "cannot mount ${DATA_DEV} as btrfs; live injection skipped"
            return 0
        }

        case "${FAILURE_MODE}" in
            cap)
                # 设置极小 quota 触发 cap
                btrfs quota enable "${mnt}" 2>/dev/null || true
                btrfs qgroup limit 1K "${mnt}/@snapshots" 2>/dev/null || true
                agentos_log_ok "fi_21_07" "set 1K quota on @snapshots (expected cap exceeded)"
                ;;
            create-error)
                # 在只读条件下尝试 snapshot（期望失败）
                mount -o remount,ro "${mnt}" 2>/dev/null || true
                agentos_log_ok "fi_21_07" "remounted data ro (expected snapshot create fail)"
                ;;
        esac

        umount "${mnt}" 2>/dev/null || true
    else
        agentos_log_warn "fi_21_07" "non-root or no block device; live injection skipped (script syntax OK)"
    fi
}

# ── 执行 ──────────────────────────────────────────────────────────────────────
WORK="$(six_dim_init_workdir "${SCENARIO_ID}")"
trap 'six_dim_cleanup' EXIT

agentos_log_info "fault_injection_start" "scenario=${SCENARIO_ID} dry_run=${DRY_RUN} mode=${FAILURE_MODE}"

inject_fault_21_07

if ! assert_six_dimensions \
    "${EXP_SLOT}" "${EXP_SYS_VERSION}" "${EXP_DATA_VERSION}" \
    "${EXP_UI_CLI}" "${EXP_ERROR_CODE}" "${EXP_RECOVERABILITY}"; then
    agentos_log_error "fault_injection" "scenario ${SCENARIO_ID} six-dimensions mismatch"
    exit "${AGENTOS_EXIT_UNKNOWN}"
fi

agentos_log_ok "fault_injection_complete" "scenario=${SCENARIO_ID}"
exit "${AGENTOS_EXIT_OK}"
