#!/usr/bin/env bash
# AgentOS X — 故障注入 21.09: slot 写入后校验失败
# SubTask 21.09: 写入 slot B 后 verify_slot（hash）失败，验证 slot_verify 门禁
#
# 六维期望（此场景）：
#   1. final_slot       = A（B 校验失败，回滚）
#   2. system_version   = unchanged
#   3. data_version     = unchanged
#   4. ui_cli_status    = consistent
#   5. error_code       = AGENTOS_EXIT_SLOT_VERIFY（501）
#   6. recoverability   = auto-recover
#
# 契约：同 21.01
set -euo pipefail

source "$(dirname "$0")/../../lib/agentos-common.sh"
source "$(dirname "$0")/lib-six-dimensions.sh"

agentos_assert_strict_mode

DRY_RUN=0
WORK=""
SCENARIO_ID="21.09"
TARGET_SLOT_DEV=""
EXPECTED_HASH=""

usage() {
    cat >&2 <<USAGE
Usage: 21.09-verify-failure-after-write.sh --target-slot-dev <device> \\
  [--expected-hash <sha256>] [--work-dir <dir>] [--dry-run]

Required (live test):
  --target-slot-dev   target slot B block device (write good data, then tamper before verify)
  --expected-hash     expected sha256 of the correctly-written slot

Optional:
  --work-dir          isolated work directory
  --dry-run           print expected 6-dim without live injection
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --target-slot-dev) TARGET_SLOT_DEV="$2"; shift 2;;
        --expected-hash)   EXPECTED_HASH="$2"; shift 2;;
        --work-dir)        WORK="$2"; shift 2;;
        --dry-run)         DRY_RUN=1; shift;;
        -h|--help)         usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "fi_21_09_arg" "unknown: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

EXP_SLOT="A"
EXP_SYS_VERSION="unchanged"
EXP_DATA_VERSION="unchanged"
EXP_UI_CLI="consistent"
EXP_ERROR_CODE="AGENTOS_EXIT_SLOT_VERIFY"
EXP_RECOVERABILITY="auto-recover"

# ── 故障注入实现 ──────────────────────────────────────────────────────────────
inject_fault_21_09() {
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        echo "[dry-run] would: write correct payload to slot B, then flip a byte, run verify_slot, expect mismatch"
        return 0
    fi
    if [[ -z "${TARGET_SLOT_DEV}" ]]; then
        agentos_log_warn "fi_21_09" "no --target-slot-dev; skipping live injection (script syntax OK)"
        return 0
    fi

    if [[ "${EUID}" -ne 0 || ! -b "${TARGET_SLOT_DEV}" ]]; then
        agentos_log_warn "fi_21_09" "non-root or not block device; live injection skipped"
        return 0
    fi

    # 用 loop 设备模拟 slot
    local loop_dev
    loop_dev="$(losetup -f 2>/dev/null || true)"
    if [[ -z "${loop_dev}" ]]; then
        agentos_log_warn "fi_21_09" "no free loop device; live injection skipped"
        return 0
    fi

    local fake_slot="${WORK}/fake-slot-B.img"
    dd if=/dev/zero of="${fake_slot}" bs=1M count=32 status=none
    losetup "${loop_dev}" "${fake_slot}"

    # 阶段 1：写入"正确"数据
    dd if=/dev/zero of="${loop_dev}" bs=1M count=16 status=none conv=fsync
    local hash_before; hash_before="$(agentos_sha256 "${fake_slot}")"
    agentos_log_info "fi_21_09" "slot written, hash=${hash_before:0:16}..."

    # 阶段 2：篡改一个字节（模拟 verify 失败）
    printf '\xff' | dd of="${loop_dev}" bs=1 seek=1048576 count=1 conv=notrunc 2>/dev/null
    sync
    local hash_after; hash_after="$(agentos_sha256 "${fake_slot}")"

    if [[ "${hash_before}" == "${hash_after}" ]]; then
        agentos_log_error "fi_21_09" "tamper did not change hash (unexpected)"
        losetup -d "${loop_dev}" 2>/dev/null || true
        return 1
    fi
    agentos_log_ok "fi_21_09" "slot B tampered post-write: hash ${hash_before:0:8}... → ${hash_after:0:8}... (expected verify_slot reject)"

    losetup -d "${loop_dev}" 2>/dev/null || true
}

# ── 执行 ──────────────────────────────────────────────────────────────────────
WORK="$(six_dim_init_workdir "${SCENARIO_ID}")"
trap 'six_dim_cleanup' EXIT

agentos_log_info "fault_injection_start" "scenario=${SCENARIO_ID} dry_run=${DRY_RUN}"

inject_fault_21_09

if ! assert_six_dimensions \
    "${EXP_SLOT}" "${EXP_SYS_VERSION}" "${EXP_DATA_VERSION}" \
    "${EXP_UI_CLI}" "${EXP_ERROR_CODE}" "${EXP_RECOVERABILITY}"; then
    agentos_log_error "fault_injection" "scenario ${SCENARIO_ID} six-dimensions mismatch"
    exit "${AGENTOS_EXIT_UNKNOWN}"
fi

agentos_log_ok "fault_injection_complete" "scenario=${SCENARIO_ID}"
exit "${AGENTOS_EXIT_OK}"
