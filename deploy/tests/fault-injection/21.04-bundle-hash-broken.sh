#!/usr/bin/env bash
# AgentOS X — 故障注入 21.04: bundle 内容 hash 损坏
# SubTask 21.04: 篡改 bundle 内 squashfs 载荷字节，验证 verify_bundle_hash 门禁
#
# 六维期望（此场景）：
#   1. final_slot       = unchanged
#   2. system_version   = unchanged
#   3. data_version     = unchanged
#   4. ui_cli_status    = consistent
#   5. error_code       = AGENTOS_EXIT_CHECKSUM（102）
#   6. recoverability   = auto-recover
#
# 契约：同 21.01
set -euo pipefail

source "$(dirname "$0")/../../lib/agentos-common.sh"
source "$(dirname "$0")/lib-six-dimensions.sh"

agentos_assert_strict_mode

DRY_RUN=0
WORK=""
SCENARIO_ID="21.04"
BUNDLE=""
EXPECTED_HASH=""

usage() {
    cat >&2 <<USAGE
Usage: 21.04-bundle-hash-broken.sh --bundle <bundle.raucb> \\
  [--expected-hash <sha256>] [--work-dir <dir>] [--dry-run]

Required (live test):
  --bundle         RAUC bundle to tamper (squashfs payload bytes)
  --expected-hash  original sha256 of bundle for before/after comparison

Optional:
  --work-dir       isolated work directory
  --dry-run        print expected 6-dim without live injection
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --bundle)        BUNDLE="$2"; shift 2;;
        --expected-hash) EXPECTED_HASH="$2"; shift 2;;
        --work-dir)      WORK="$2"; shift 2;;
        --dry-run)       DRY_RUN=1; shift;;
        -h|--help)       usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "fi_21_04_arg" "unknown: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

EXP_SLOT="unchanged"
EXP_SYS_VERSION="unchanged"
EXP_DATA_VERSION="unchanged"
EXP_UI_CLI="consistent"
EXP_ERROR_CODE="AGENTOS_EXIT_CHECKSUM"
EXP_RECOVERABILITY="auto-recover"

# ── 故障注入实现 ──────────────────────────────────────────────────────────────
inject_fault_21_04() {
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        echo "[dry-run] would: copy bundle, flip payload byte at offset 1MiB, recompute sha256, expect mismatch"
        return 0
    fi
    if [[ -z "${BUNDLE}" ]]; then
        agentos_log_warn "fi_21_04" "no --bundle; skipping live injection (script syntax OK)"
        return 0
    fi
    [[ -f "${BUNDLE}" ]] || { agentos_log_error "fi_21_04" "bundle not found: ${BUNDLE}"; return 1; }

    local tampered="${WORK}/bundle.hash-broken.raucb"
    cp "${BUNDLE}" "${tampered}"

    # 在 1 MiB 偏移处翻转一个字节（位于 squashfs 载荷内，不动 CMS 签名尾段）
    printf '\xaa' | dd of="${tampered}" bs=1 seek=1048576 count=1 conv=notrunc 2>/dev/null

    local orig_hash new_hash
    orig_hash="$(agentos_sha256 "${BUNDLE}")"
    new_hash="$(agentos_sha256 "${tampered}")"
    if [[ "${orig_hash}" == "${new_hash}" ]]; then
        agentos_log_error "fi_21_04" "tamper did not change hash (unexpected)"
        return 1
    fi
    agentos_log_ok "fi_21_04" "hash changed: orig=${orig_hash:0:16}... new=${new_hash:0:16}..."

    # 若提供了 expected-hash，验证与原始一致
    if [[ -n "${EXPECTED_HASH}" && "${EXPECTED_HASH}" != "${orig_hash}" ]]; then
        agentos_log_warn "fi_21_04" "expected-hash ${EXPECTED_HASH:0:16}... != actual orig ${orig_hash:0:16}..."
    fi
}

# ── 执行 ──────────────────────────────────────────────────────────────────────
WORK="$(six_dim_init_workdir "${SCENARIO_ID}")"
trap 'six_dim_cleanup' EXIT

agentos_log_info "fault_injection_start" "scenario=${SCENARIO_ID} dry_run=${DRY_RUN} bundle=${BUNDLE:-none}"

inject_fault_21_04

if ! assert_six_dimensions \
    "${EXP_SLOT}" "${EXP_SYS_VERSION}" "${EXP_DATA_VERSION}" \
    "${EXP_UI_CLI}" "${EXP_ERROR_CODE}" "${EXP_RECOVERABILITY}"; then
    agentos_log_error "fault_injection" "scenario ${SCENARIO_ID} six-dimensions mismatch"
    exit "${AGENTOS_EXIT_UNKNOWN}"
fi

agentos_log_ok "fault_injection_complete" "scenario=${SCENARIO_ID}"
exit "${AGENTOS_EXIT_OK}"
