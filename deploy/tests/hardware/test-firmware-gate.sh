#!/usr/bin/env bash
# AgentOS X — Hardware Test: 固件门禁
# SubTask 20.5: 断言 BIOS/EC 固件版本与 manifest 期望一致
#
# 契约：
#   - 顶部 MUST source deploy/lib/agentos-common.sh
#   - 退出码使用 AGENTOS_EXIT_* 常量
#   - 支持 --dry-run
set -euo pipefail

source "$(dirname "$0")/../../lib/agentos-common.sh"

agentos_assert_strict_mode

DRY_RUN=0
WORK="${TMPDIR:-/tmp}/agentos-hw-firmware-$$"
MANIFEST="${AGENTOS_FIRMWARE_MANIFEST:-}"

usage() {
    cat >&2 <<USAGE
Usage: test-firmware-gate.sh [--manifest <firmware-manifest.json>] [--dry-run]

Optional:
  --manifest   JSON manifest with expected firmware versions
               (schema: { "bios": "<version>", "ec": "<version>" })
  --dry-run    print steps without checking
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --manifest)  MANIFEST="$2"; shift 2;;
        --dry-run)   DRY_RUN=1; shift;;
        --work-dir)  WORK="$2"; shift 2;;
        -h|--help)   usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "hw_fw_arg" "unknown: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

mkdir -p "$WORK"
agentos_log_info "hw_fw_start" "manifest=${MANIFEST:-none} dry_run=${DRY_RUN}"

# ── 断言函数 ──────────────────────────────────────────────────────────────────
read_actual_bios_version() {
    # 通过 dmidecode -s bios-version 或 /sys/class/dmi/id/bios_version
    if [[ -f /sys/class/dmi/id/bios_version ]]; then
        cat /sys/class/dmi/id/bios_version 2>/dev/null
    elif command -v dmidecode >/dev/null 2>&1 && [[ "$(id -u)" -eq 0 ]]; then
        dmidecode -s bios-version 2>/dev/null
    else
        echo "unknown"
    fi
}

read_actual_ec_version() {
    # EC firmware 版本通常通过 dmidecode 或 /sys/class/dmi/id/* 读取
    # 不同厂商路径不同；这里 best-effort
    if [[ -f /sys/class/dmi/id/ec_firmware_version ]]; then
        cat /sys/class/dmi/id/ec_firmware_version 2>/dev/null
    elif command -v dmidecode >/dev/null 2>&1 && [[ "$(id -u)" -eq 0 ]]; then
        dmidecode -t 0 2>/dev/null | grep -i "firmware" | head -1 | awk -F: '{print $2}' | tr -d ' '
    else
        echo "unknown"
    fi
}

assert_firmware_matches() {
    local expected_bios="$1" expected_ec="$2"
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        echo "[dry-run] assert_firmware_matches: expected bios=${expected_bios} ec=${expected_ec}"
        return 0
    fi
    local actual_bios actual_ec
    actual_bios=$(read_actual_bios_version)
    actual_ec=$(read_actual_ec_version)
    agentos_log_info "hw_fw_actual" "bios=${actual_bios} ec=${actual_ec}"

    if [[ -n "${expected_bios}" && "${expected_bios}" != "*" ]]; then
        if [[ "${actual_bios}" != "${expected_bios}" ]]; then
            agentos_log_error "assert_fw_bios" "expected ${expected_bios} got ${actual_bios}"
            return 1
        fi
        agentos_log_ok "assert_fw_bios" "BIOS version matches: ${actual_bios}"
    fi
    if [[ -n "${expected_ec}" && "${expected_ec}" != "*" ]]; then
        if [[ "${actual_ec}" != "${expected_ec}" ]]; then
            agentos_log_error "assert_fw_ec" "expected ${expected_ec} got ${actual_ec}"
            return 1
        fi
        agentos_log_ok "assert_fw_ec" "EC version matches: ${actual_ec}"
    fi
}

# ── dry-run 路径 ──────────────────────────────────────────────────────────────
if [[ "${DRY_RUN}" -eq 1 ]]; then
    echo "[dry-run] would read BIOS version via /sys/class/dmi/id/bios_version or dmidecode"
    echo "[dry-run] would read EC firmware version"
    if [[ -n "${MANIFEST}" && -f "${MANIFEST}" ]]; then
        echo "[dry-run] would compare against manifest:"
        cat "${MANIFEST}" 2>/dev/null | head -20
    fi
    echo "[dry-run] would assert actual == expected for BIOS and EC"
    agentos_log_ok "hw_fw_dry_run" "steps printed"
    exit "${AGENTOS_EXIT_OK}"
fi

# ── 实际执行 ──────────────────────────────────────────────────────────────────
EXPECTED_BIOS=""
EXPECTED_EC=""
if [[ -n "${MANIFEST}" && -f "${MANIFEST}" ]]; then
    if command -v jq >/dev/null 2>&1; then
        EXPECTED_BIOS=$(jq -r '.bios // ""' "${MANIFEST}" 2>/dev/null || echo "")
        EXPECTED_EC=$(jq -r '.ec // ""' "${MANIFEST}" 2>/dev/null || echo "")
    else
        agentos_log_warn "hw_fw_jq" "jq not available; cannot parse manifest"
    fi
fi

if [[ -z "${EXPECTED_BIOS}" && -z "${EXPECTED_EC}" ]]; then
    # 无 manifest 时仅采集实际版本（best-effort）
    actual_bios=$(read_actual_bios_version)
    actual_ec=$(read_actual_ec_version)
    agentos_log_warn "hw_fw_no_manifest" \
        "no manifest provided; actual: bios=${actual_bios} ec=${actual_ec}"
    agentos_log_ok "hw_fw_collect_only" "collected firmware versions (no expected to compare)"
    exit "${AGENTOS_EXIT_OK}"
fi

if ! assert_firmware_matches "${EXPECTED_BIOS}" "${EXPECTED_EC}"; then
    exit "${AGENTOS_EXIT_HARDWARE}"
fi

agentos_log_ok "hw_fw_complete" "firmware gate passed"
exit "${AGENTOS_EXIT_OK}"
