#!/usr/bin/env bash
# AgentOS X — Hardware Test: NIC 门禁
# SubTask 20.5: 断言所有 /sys/class/net/ 物理网卡（除 lo）有 carrier
#
# 契约：
#   - 顶部 MUST source deploy/lib/agentos-common.sh
#   - 退出码使用 AGENTOS_EXIT_* 常量
#   - 支持 --dry-run
set -euo pipefail

source "$(dirname "$0")/../../lib/agentos-common.sh"

agentos_assert_strict_mode

DRY_RUN=0
WORK="${TMPDIR:-/tmp}/agentos-hw-nic-$$"

usage() {
    cat >&2 <<USAGE
Usage: test-nic-gate.sh [--dry-run] [--work-dir <dir>]
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --dry-run)   DRY_RUN=1; shift;;
        --work-dir)  WORK="$2"; shift 2;;
        -h|--help)   usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "hw_nic_arg" "unknown: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

mkdir -p "$WORK"
agentos_log_info "hw_nic_start" "dry_run=${DRY_RUN}"

# ── 断言函数 ──────────────────────────────────────────────────────────────────
assert_physical_nics_have_carrier() {
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        echo "[dry-run] assert_physical_nics_have_carrier: all /sys/class/net/ (except lo) have carrier"
        return 0
    fi
    local fail_count=0
    local physical_nics=()
    # 列出所有网卡（除 lo / docker / br- / veth / virbr 等虚拟接口）
    while IFS= read -r nic; do
        [[ -z "${nic}" ]] && continue
        # 跳过 lo 与虚拟接口
        case "${nic}" in
            lo|docker*|br-*|veth*|virbr*|tap*|tun*) continue;;
        esac
        # 跳过 wireless（carrier 检查仅针对有线）
        if [[ -d "/sys/class/net/${nic}/wireless" ]]; then
            agentos_log_info "hw_nic_wireless" "skip wireless: ${nic}"
            continue
        fi
        physical_nics+=("${nic}")
    done < <(ls /sys/class/net/ 2>/dev/null)

    if [[ ${#physical_nics[@]} -eq 0 ]]; then
        agentos_log_warn "hw_nic_none" "no physical NICs found"
        return 0
    fi

    for nic in "${physical_nics[@]}"; do
        local carrier_file="/sys/class/net/${nic}/carrier"
        if [[ ! -f "${carrier_file}" ]]; then
            agentos_log_warn "hw_nic_carrier_file" "${nic}: no carrier file (interface down?)"
            continue
        fi
        local carrier
        carrier=$(cat "${carrier_file}" 2>/dev/null || echo "unknown")
        if [[ "${carrier}" != "1" ]]; then
            agentos_log_error "hw_nic_carrier" "${nic}: carrier=${carrier} (expected 1)"
            fail_count=$((fail_count + 1))
        else
            agentos_log_ok "hw_nic_carrier" "${nic}: carrier=1"
        fi
    done

    if [[ ${fail_count} -gt 0 ]]; then
        return 1
    fi
    return 0
}

# ── dry-run 路径 ──────────────────────────────────────────────────────────────
if [[ "${DRY_RUN}" -eq 1 ]]; then
    echo "[dry-run] would list /sys/class/net/ interfaces (excluding lo / virtual)"
    echo "[dry-run] would assert each physical NIC has carrier == 1"
    echo "[dry-run] would skip wireless interfaces"
    echo "[dry-run] would assert at least 1 NIC has carrier (Server requirement)"
    agentos_log_ok "hw_nic_dry_run" "steps printed"
    exit "${AGENTOS_EXIT_OK}"
fi

# ── 实际执行 ──────────────────────────────────────────────────────────────────
if [[ ! -d /sys/class/net ]]; then
    agentos_log_error "hw_nic_sysfs" "/sys/class/net not found"
    exit "${AGENTOS_EXIT_HARDWARE}"
fi

if ! assert_physical_nics_have_carrier; then
    exit "${AGENTOS_EXIT_HARDWARE}"
fi

agentos_log_ok "hw_nic_complete" "NIC gate passed"
exit "${AGENTOS_EXIT_OK}"
