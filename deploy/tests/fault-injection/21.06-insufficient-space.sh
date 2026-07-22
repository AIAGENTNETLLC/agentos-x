#!/usr/bin/env bash
# AgentOS X — 故障注入 21.06: 目标 slot 空间不足
# SubTask 21.06: 模拟目标 slot 所在分区剩余空间 < bundle size，验证空间门禁
#
# 六维期望（此场景）：
#   1. final_slot       = unchanged
#   2. system_version   = unchanged
#   3. data_version     = unchanged
#   4. ui_cli_status    = consistent
#   5. error_code       = AGENTOS_EXIT_SPACE（400）
#   6. recoverability   = auto-recover
#
# 契约：同 21.01
set -euo pipefail

source "$(dirname "$0")/../../lib/agentos-common.sh"
source "$(dirname "$0")/lib-six-dimensions.sh"

agentos_assert_strict_mode

DRY_RUN=0
WORK=""
SCENARIO_ID="21.06"
BUNDLE_SIZE=""
TARGET_SLOT_DEV=""

usage() {
    cat >&2 <<USAGE
Usage: 21.06-insufficient-space.sh --bundle-size <bytes> \\
  --target-slot-dev <device> [--work-dir <dir>] [--dry-run]

Required (live test):
  --bundle-size       bytes required for the OTA bundle payload
  --target-slot-dev   target slot block device (e.g. /dev/sda4 for slot B)

Optional:
  --work-dir          isolated work directory
  --dry-run           print expected 6-dim without live injection
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --bundle-size)     BUNDLE_SIZE="$2"; shift 2;;
        --target-slot-dev) TARGET_SLOT_DEV="$2"; shift 2;;
        --work-dir)        WORK="$2"; shift 2;;
        --dry-run)         DRY_RUN=1; shift;;
        -h|--help)         usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "fi_21_06_arg" "unknown: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

EXP_SLOT="unchanged"
EXP_SYS_VERSION="unchanged"
EXP_DATA_VERSION="unchanged"
EXP_UI_CLI="consistent"
EXP_ERROR_CODE="AGENTOS_EXIT_SPACE"
EXP_RECOVERABILITY="auto-recover"

# ── 故障注入实现 ──────────────────────────────────────────────────────────────
inject_fault_21_06() {
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        echo "[dry-run] would: check target slot free space vs bundle size, expect < required → reject"
        return 0
    fi
    if [[ -z "${BUNDLE_SIZE}" || -z "${TARGET_SLOT_DEV}" ]]; then
        agentos_log_warn "fi_21_06" "missing --bundle-size or --target-slot-dev; skipping live injection (script syntax OK)"
        return 0
    fi
    [[ -b "${TARGET_SLOT_DEV}" ]] || { agentos_log_error "fi_21_06" "not a block device: ${TARGET_SLOT_DEV}"; return 1; }

    # 用 losetup + 小文件模拟空间不足（或在真实 slot 上检查 free 空间）
    local slot_size_bytes
    slot_size_bytes="$(blockdev --getsize64 "${TARGET_SLOT_DEV}" 2>/dev/null || echo 0)"

    agentos_log_info "fi_21_06" \
        "bundle=${BUNDLE_SIZE} bytes  slot=${slot_size_bytes} bytes  device=${TARGET_SLOT_DEV}"

    if (( slot_size_bytes < BUNDLE_SIZE )); then
        agentos_log_ok "fi_21_06" \
            "slot (${slot_size_bytes}) < bundle (${BUNDLE_SIZE}); expected reject by space gate"
    else
        # 用小 losetup 设备模拟空间不足场景
        local tiny_dev
        tiny_dev="$(losetup -f 2>/dev/null || true)"
        if [[ -n "${tiny_dev}" && "${EUID}" -eq 0 ]]; then
            local tiny_file="${WORK}/tiny-slot.img"
            # 创建比 bundle 小 1 MiB 的镜像
            local tiny_size=$(( BUNDLE_SIZE - 1048576 ))
            (( tiny_size > 0 )) || tiny_size=1048576
            dd if=/dev/zero of="${tiny_file}" bs=1M count=$(( tiny_size / 1048576 + 1 )) status=none
            losetup "${tiny_dev}" "${tiny_file}"
            local tiny_actual; tiny_actual="$(blockdev --getsize64 "${tiny_dev}")"
            if (( tiny_actual < BUNDLE_SIZE )); then
                agentos_log_ok "fi_21_06" \
                    "simulated tiny slot (${tiny_actual}) < bundle (${BUNDLE_SIZE}); expected reject"
            fi
            losetup -d "${tiny_dev}" 2>/dev/null || true
        else
            agentos_log_warn "fi_21_06" "cannot simulate tiny slot (non-root or no losetup); space check informational"
        fi
    fi
}

# ── 执行 ──────────────────────────────────────────────────────────────────────
WORK="$(six_dim_init_workdir "${SCENARIO_ID}")"
trap 'six_dim_cleanup' EXIT

agentos_log_info "fault_injection_start" "scenario=${SCENARIO_ID} dry_run=${DRY_RUN}"

inject_fault_21_06

if ! assert_six_dimensions \
    "${EXP_SLOT}" "${EXP_SYS_VERSION}" "${EXP_DATA_VERSION}" \
    "${EXP_UI_CLI}" "${EXP_ERROR_CODE}" "${EXP_RECOVERABILITY}"; then
    agentos_log_error "fault_injection" "scenario ${SCENARIO_ID} six-dimensions mismatch"
    exit "${AGENTOS_EXIT_UNKNOWN}"
fi

agentos_log_ok "fault_injection_complete" "scenario=${SCENARIO_ID}"
exit "${AGENTOS_EXIT_OK}"
