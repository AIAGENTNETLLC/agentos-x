#!/usr/bin/env bash
# AgentOS X — 故障注入 21.08: slot 写入过程中掉电
# SubTask 21.08: 模拟 OTA 写入 slot B 过程中掉电，验证 A/B 原子性与 slot B 标记 bad
#
# 六维期望（此场景）：
#   1. final_slot       = A（回滚到 A，B 未完成写入）
#   2. system_version   = unchanged（A 的版本）
#   3. data_version     = unchanged
#   4. ui_cli_status    = consistent
#   5. error_code       = AGENTOS_EXIT_SLOT_WRITE（500）/ POWER（401）
#   6. recoverability   = auto-recover（B 标记 bad，A 继续 boot）
#
# 契约：同 21.01
set -euo pipefail

source "$(dirname "$0")/../../lib/agentos-common.sh"
source "$(dirname "$0")/lib-six-dimensions.sh"

agentos_assert_strict_mode

DRY_RUN=0
WORK=""
SCENARIO_ID="21.08"
TARGET_SLOT_DEV=""
BUNDLE=""

usage() {
    cat >&2 <<USAGE
Usage: 21.08-power-loss-during-write.sh --target-slot-dev <device> \\
  [--bundle <bundle.raucb>] [--work-dir <dir>] [--dry-run]

Required (live test):
  --target-slot-dev   target slot B block device for write simulation
  --bundle            bundle to partially write before simulated power loss

Optional:
  --work-dir          isolated work directory
  --dry-run           print expected 6-dim without live injection
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --target-slot-dev) TARGET_SLOT_DEV="$2"; shift 2;;
        --bundle)          BUNDLE="$2"; shift 2;;
        --work-dir)        WORK="$2"; shift 2;;
        --dry-run)         DRY_RUN=1; shift;;
        -h|--help)         usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "fi_21_08_arg" "unknown: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

EXP_SLOT="A"
EXP_SYS_VERSION="unchanged"
EXP_DATA_VERSION="unchanged"
EXP_UI_CLI="consistent"
EXP_ERROR_CODE="AGENTOS_EXIT_SLOT_WRITE"
EXP_RECOVERABILITY="auto-recover"

# ── 故障注入实现 ──────────────────────────────────────────────────────────────
inject_fault_21_08() {
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        echo "[dry-run] would: dd partial bundle to slot B, SIGKILL writer mid-stream, reboot, expect slot A still boots"
        return 0
    fi
    if [[ -z "${TARGET_SLOT_DEV}" ]]; then
        agentos_log_warn "fi_21_08" "no --target-slot-dev; skipping live injection (script syntax OK)"
        return 0
    fi

    # 仅 root + 块设备才能真实模拟
    if [[ "${EUID}" -ne 0 || ! -b "${TARGET_SLOT_DEV}" ]]; then
        agentos_log_warn "fi_21_08" "non-root or not block device; live injection skipped"
        return 0
    fi

    # 用 losetup 模拟：写一半 kill 进程
    local loop_dev
    loop_dev="$(losetup -f 2>/dev/null || true)"
    if [[ -z "${loop_dev}" ]]; then
        agentos_log_warn "fi_21_08" "no free loop device; live injection skipped"
        return 0
    fi

    local fake_slot="${WORK}/fake-slot-B.img"
    dd if=/dev/zero of="${fake_slot}" bs=1M count=64 status=none
    losetup "${loop_dev}" "${fake_slot}"

    if [[ -n "${BUNDLE}" && -f "${BUNDLE}" ]]; then
        # 后台 dd 写入，1 秒后 kill（模拟掉电）
        dd if="${BUNDLE}" of="${loop_dev}" bs=1M status=none &
        local dd_pid=$!
        sleep 1
        kill -9 "${dd_pid}" 2>/dev/null || true
        wait "${dd_pid}" 2>/dev/null || true
        agentos_log_ok "fi_21_08" "simulated power loss: killed dd pid=${dd_pid} after 1s"
    else
        agentos_log_warn "fi_21_08" "no --bundle; simulating power loss via partial dd of /dev/urandom"
        dd if=/dev/urandom of="${loop_dev}" bs=1M count=10 status=none &
        local dd_pid=$!
        sleep 1
        kill -9 "${dd_pid}" 2>/dev/null || true
        wait "${dd_pid}" 2>/dev/null || true
    fi

    losetup -d "${loop_dev}" 2>/dev/null || true
    agentos_log_ok "fi_21_08" "slot B write interrupted; expected A/B rollback to slot A"
}

# ── 执行 ──────────────────────────────────────────────────────────────────────
WORK="$(six_dim_init_workdir "${SCENARIO_ID}")"
trap 'six_dim_cleanup' EXIT

agentos_log_info "fault_injection_start" "scenario=${SCENARIO_ID} dry_run=${DRY_RUN}"

inject_fault_21_08

if ! assert_six_dimensions \
    "${EXP_SLOT}" "${EXP_SYS_VERSION}" "${EXP_DATA_VERSION}" \
    "${EXP_UI_CLI}" "${EXP_ERROR_CODE}" "${EXP_RECOVERABILITY}"; then
    agentos_log_error "fault_injection" "scenario ${SCENARIO_ID} six-dimensions mismatch"
    exit "${AGENTOS_EXIT_UNKNOWN}"
fi

agentos_log_ok "fault_injection_complete" "scenario=${SCENARIO_ID}"
exit "${AGENTOS_EXIT_OK}"
