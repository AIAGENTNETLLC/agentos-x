#!/usr/bin/env bash
# AgentOS X — 故障注入 21.03: 内层 RAUC X.509/CMS bundle 签名损坏
# SubTask 21.03: 篡改 RAUC bundle 的 CMS 签名段，验证内层签名校验门禁
#
# 六维期望（此场景）：
#   1. final_slot       = unchanged
#   2. system_version   = unchanged
#   3. data_version     = unchanged
#   4. ui_cli_status    = consistent
#   5. error_code       = AGENTOS_EXIT_BUNDLE_SIG（201）
#   6. recoverability   = auto-recover
#
# 契约：同 21.01
set -euo pipefail

source "$(dirname "$0")/../../lib/agentos-common.sh"
source "$(dirname "$0")/lib-six-dimensions.sh"

agentos_assert_strict_mode

DRY_RUN=0
WORK=""
SCENARIO_ID="21.03"
BUNDLE=""
TRUST_STORE=""

usage() {
    cat >&2 <<USAGE
Usage: 21.03-bundle-sig-broken.sh --bundle <bundle.raucb> \\
  [--trust-store <dir>] [--work-dir <dir>] [--dry-run]

Required (live test):
  --bundle       RAUC bundle (.raucb) to tamper (CMS signature segment)
  --trust-store  RAUC X.509 trust store dir for verification

Optional:
  --work-dir     isolated work directory
  --dry-run      print expected 6-dim without live injection
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --bundle)      BUNDLE="$2"; shift 2;;
        --trust-store) TRUST_STORE="$2"; shift 2;;
        --work-dir)    WORK="$2"; shift 2;;
        --dry-run)     DRY_RUN=1; shift;;
        -h|--help)     usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "fi_21_03_arg" "unknown: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

EXP_SLOT="unchanged"
EXP_SYS_VERSION="unchanged"
EXP_DATA_VERSION="unchanged"
EXP_UI_CLI="consistent"
EXP_ERROR_CODE="AGENTOS_EXIT_BUNDLE_SIG"
EXP_RECOVERABILITY="auto-recover"

# ── 故障注入实现 ──────────────────────────────────────────────────────────────
inject_fault_21_03() {
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        echo "[dry-run] would: copy bundle, flip bytes in CMS signature trailer, run rauc verify, expect fail"
        return 0
    fi
    if [[ -z "${BUNDLE}" ]]; then
        agentos_log_warn "fi_21_03" "no --bundle; skipping live injection (script syntax OK)"
        return 0
    fi
    [[ -f "${BUNDLE}" ]] || { agentos_log_error "fi_21_03" "bundle not found: ${BUNDLE}"; return 1; }

    # 复制 bundle 到 work dir 并篡改尾部字节（CMS 签名通常在 bundle 末尾）
    local tampered="${WORK}/bundle.tampered.raucb"
    cp "${BUNDLE}" "${tampered}"
    # 翻转最后 64 字节中的一个字节（不破坏 squashfs 载荷，仅动签名段）
    local size; size="$(stat -c '%s' "${tampered}" 2>/dev/null || stat -f '%z' "${tampered}")"
    if [[ "${size}" -gt 64 ]]; then
        # 用 dd 写入一个篡改字节到 bundle 尾部
        printf '\xff' | dd of="${tampered}" bs=1 seek=$((size - 32)) count=1 conv=notrunc 2>/dev/null
        agentos_log_ok "fi_21_03" "bundle CMS trailer tampered at offset $((size - 32))"
    fi

    # 用 rauc verify 验证（期望失败）
    if command -v rauc >/dev/null 2>&1 && [[ -n "${TRUST_STORE}" && -d "${TRUST_STORE}" ]]; then
        if rauc --keyring="${TRUST_STORE}" verify "${tampered}" 2>/dev/null; then
            agentos_log_error "fi_21_03" "rauc verify unexpectedly SUCCEEDED on tampered bundle"
            return 1
        else
            agentos_log_ok "fi_21_03" "rauc verify rejected tampered bundle (expected)"
        fi
    else
        agentos_log_warn "fi_21_03" "rauc or trust-store unavailable; tamper applied but live verify skipped"
    fi
}

# ── 执行 ──────────────────────────────────────────────────────────────────────
WORK="$(six_dim_init_workdir "${SCENARIO_ID}")"
trap 'six_dim_cleanup' EXIT

agentos_log_info "fault_injection_start" "scenario=${SCENARIO_ID} dry_run=${DRY_RUN} bundle=${BUNDLE:-none}"

inject_fault_21_03

if ! assert_six_dimensions \
    "${EXP_SLOT}" "${EXP_SYS_VERSION}" "${EXP_DATA_VERSION}" \
    "${EXP_UI_CLI}" "${EXP_ERROR_CODE}" "${EXP_RECOVERABILITY}"; then
    agentos_log_error "fault_injection" "scenario ${SCENARIO_ID} six-dimensions mismatch"
    exit "${AGENTOS_EXIT_UNKNOWN}"
fi

agentos_log_ok "fault_injection_complete" "scenario=${SCENARIO_ID}"
exit "${AGENTOS_EXIT_OK}"
