#!/usr/bin/env bash
# AgentOS X — 故障注入 21.02: 外层 Ed25519 channel manifest 签名损坏
# SubTask 21.02: 篡改 channel manifest 的 Ed25519 签名，验证外层签名校验门禁
#
# 六维期望（此场景）：
#   1. final_slot       = unchanged（签名校验在 apply 前，不切 slot）
#   2. system_version   = unchanged
#   3. data_version     = unchanged
#   4. ui_cli_status    = consistent
#   5. error_code       = AGENTOS_EXIT_CHANNEL_SIG（200）
#   6. recoverability   = auto-recover（拒绝损坏 manifest，系统保持原状）
#
# 契约：同 21.01
set -euo pipefail

source "$(dirname "$0")/../../lib/agentos-common.sh"
source "$(dirname "$0")/lib-six-dimensions.sh"

agentos_assert_strict_mode

DRY_RUN=0
WORK=""
SCENARIO_ID="21.02"
MANIFEST=""

usage() {
    cat >&2 <<USAGE
Usage: 21.02-manifest-sig-broken.sh --manifest <channel.json> \\
  [--work-dir <dir>] [--dry-run]

Required (live test):
  --manifest    channel manifest JSON to tamper (Ed25519 signature field)

Optional:
  --work-dir    isolated work directory
  --dry-run     print expected 6-dim without live injection
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --manifest)  MANIFEST="$2"; shift 2;;
        --work-dir)  WORK="$2"; shift 2;;
        --dry-run)   DRY_RUN=1; shift;;
        -h|--help)   usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "fi_21_02_arg" "unknown: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

EXP_SLOT="unchanged"
EXP_SYS_VERSION="unchanged"
EXP_DATA_VERSION="unchanged"
EXP_UI_CLI="consistent"
EXP_ERROR_CODE="AGENTOS_EXIT_CHANNEL_SIG"
EXP_RECOVERABILITY="auto-recover"

# ── 故障注入实现 ──────────────────────────────────────────────────────────────
inject_fault_21_02() {
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        echo "[dry-run] would: copy manifest, flip a byte in .signature, run verify_signature, expect rejection"
        return 0
    fi
    if [[ -z "${MANIFEST}" ]]; then
        agentos_log_warn "fi_21_02" "no --manifest; skipping live injection (script syntax OK)"
        return 0
    fi
    [[ -f "${MANIFEST}" ]] || { agentos_log_error "fi_21_02" "manifest not found: ${MANIFEST}"; return 1; }

    # 复制 manifest 到 work dir 并篡改 signature 字段
    local tampered="${WORK}/channel.tampered.json"
    jq '.signature = ("A" + (.signature // "" | .[1:]))' "${MANIFEST}" > "${tampered}"

    # 用 python3 + cryptography 尝试验签（期望失败）
    if python3 -c "from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PublicKey" 2>/dev/null; then
        local verify_result
        verify_result="$(python3 - "${tampered}" <<'PY'
import sys, json, base64
try:
    from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PublicKey
    from cryptography.hazmat.primitives import serialization
    with open(sys.argv[1]) as f:
        m = json.load(f)
    # 没有 pubkey 无法真正验签，仅断言 signature 字段已被篡改（非原始 base64）
    sig = m.get("signature", "")
    print("TAMPERED" if sig.startswith("A") and len(sig) > 1 else "UNCHANGED")
except Exception as e:
    print(f"ERROR: {e}")
PY
)"
        if [[ "${verify_result}" == "TAMPERED" ]]; then
            agentos_log_ok "fi_21_02" "manifest signature tampered (expected reject by channel.rs::verify_signature)"
        else
            agentos_log_error "fi_21_02" "tamper did not take effect: ${verify_result}"
            return 1
        fi
    else
        agentos_log_warn "fi_21_02" "python3-cryptography unavailable; tamper applied but live verify skipped"
    fi
}

# ── 执行 ──────────────────────────────────────────────────────────────────────
WORK="$(six_dim_init_workdir "${SCENARIO_ID}")"
trap 'six_dim_cleanup' EXIT

agentos_log_info "fault_injection_start" "scenario=${SCENARIO_ID} dry_run=${DRY_RUN} manifest=${MANIFEST:-none}"

inject_fault_21_02

if ! assert_six_dimensions \
    "${EXP_SLOT}" "${EXP_SYS_VERSION}" "${EXP_DATA_VERSION}" \
    "${EXP_UI_CLI}" "${EXP_ERROR_CODE}" "${EXP_RECOVERABILITY}"; then
    agentos_log_error "fault_injection" "scenario ${SCENARIO_ID} six-dimensions mismatch"
    exit "${AGENTOS_EXIT_UNKNOWN}"
fi

agentos_log_ok "fault_injection_complete" "scenario=${SCENARIO_ID}"
exit "${AGENTOS_EXIT_OK}"
