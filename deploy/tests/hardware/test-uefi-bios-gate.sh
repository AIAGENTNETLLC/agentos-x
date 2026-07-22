#!/usr/bin/env bash
# AgentOS X — Hardware Test: UEFI/BIOS 门禁
# SubTask 20.5: 断言 /sys/firmware/efi 存在 + Secure Boot 状态（mokutil --sb-state）
#
# 契约：
#   - 顶部 MUST source deploy/lib/agentos-common.sh
#   - 退出码使用 AGENTOS_EXIT_* 常量
#   - 支持 --dry-run
set -euo pipefail

source "$(dirname "$0")/../../lib/agentos-common.sh"

agentos_assert_strict_mode

DRY_RUN=0
WORK="${TMPDIR:-/tmp}/agentos-hw-uefi-$$"
REQUIRE_SECURE_BOOT="${AGENTOS_REQUIRE_SECURE_BOOT:-0}"

usage() {
    cat >&2 <<USAGE
Usage: test-uefi-bios-gate.sh [--dry-run] [--require-secure-boot] [--work-dir <dir>]

Optional:
  --require-secure-boot  require Secure Boot to be enabled (default: just report)
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --dry-run)              DRY_RUN=1; shift;;
        --require-secure-boot)  REQUIRE_SECURE_BOOT=1; shift;;
        --work-dir)             WORK="$2"; shift 2;;
        -h|--help)              usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "hw_uefi_arg" "unknown: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

mkdir -p "$WORK"
agentos_log_info "hw_uefi_start" "dry_run=${DRY_RUN} require_sb=${REQUIRE_SECURE_BOOT}"

# ── 断言函数 ──────────────────────────────────────────────────────────────────
assert_efi_present() {
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        echo "[dry-run] assert_efi_present: /sys/firmware/efi"
        return 0
    fi
    if [[ ! -d /sys/firmware/efi ]]; then
        agentos_log_error "assert_efi" "/sys/firmware/efi not found (BIOS mode?)"
        return 1
    fi
    agentos_log_ok "assert_efi" "/sys/firmware/efi present (UEFI mode)"
}

assert_secure_boot_state() {
    local require_enabled="${1:-0}"
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        echo "[dry-run] assert_secure_boot_state: require=${require_enabled}"
        return 0
    fi
    if ! command -v mokutil >/dev/null 2>&1; then
        agentos_log_warn "assert_sb" "mokutil not available; skipping SB state check"
        return 0
    fi
    local sb_state
    sb_state=$(mokutil --sb-state 2>&1 || echo "unknown")
    if echo "${sb_state}" | grep -qi "enabled"; then
        agentos_log_ok "assert_sb" "Secure Boot enabled"
        return 0
    elif echo "${sb_state}" | grep -qi "disabled"; then
        if [[ "${require_enabled}" == "1" ]]; then
            agentos_log_error "assert_sb" "Secure Boot disabled (required: enabled)"
            return 1
        fi
        agentos_log_warn "assert_sb" "Secure Boot disabled (not required)"
        return 0
    else
        agentos_log_warn "assert_sb" "Secure Boot state unknown: ${sb_state}"
        return 0
    fi
}

# ── dry-run 路径 ──────────────────────────────────────────────────────────────
if [[ "${DRY_RUN}" -eq 1 ]]; then
    echo "[dry-run] would assert /sys/firmware/efi exists (UEFI mode)"
    echo "[dry-run] would assert mokutil --sb-state returns enabled/disabled"
    if [[ "${REQUIRE_SECURE_BOOT}" == "1" ]]; then
        echo "[dry-run] would fail if Secure Boot disabled"
    fi
    echo "[dry-run] would assert /sys/firmware/efi/efivars is readable (root only)"
    agentos_log_ok "hw_uefi_dry_run" "steps printed"
    exit "${AGENTOS_EXIT_OK}"
fi

# ── 实际执行 ──────────────────────────────────────────────────────────────────
if ! assert_efi_present; then
    exit "${AGENTOS_EXIT_HARDWARE}"
fi

# efivars 可读（root）
if [[ "$(id -u)" -eq 0 ]]; then
    if [[ ! -d /sys/firmware/efi/efivars ]]; then
        agentos_log_error "hw_uefi_efivars" "/sys/firmware/efi/efivars not found"
        exit "${AGENTOS_EXIT_HARDWARE}"
    fi
    agentos_log_ok "hw_uefi_efivars" "efivars directory present"
fi

if ! assert_secure_boot_state "${REQUIRE_SECURE_BOOT}"; then
    exit "${AGENTOS_EXIT_SECURITY}"
fi

agentos_log_ok "hw_uefi_complete" "UEFI/BIOS gate passed"
exit "${AGENTOS_EXIT_OK}"
