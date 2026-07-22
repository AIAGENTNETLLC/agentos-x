#!/usr/bin/env bash
# AgentOS X — Hardware Test: 存储门禁
# SubTask 20.5: 断言 rootfs 所在块设备 SMART 健康 + Data 分区 Btrfs scrub 无错误
#
# 契约：
#   - 顶部 MUST source deploy/lib/agentos-common.sh
#   - 退出码使用 AGENTOS_EXIT_* 常量
#   - 支持 --dry-run
set -euo pipefail

source "$(dirname "$0")/../../lib/agentos-common.sh"

agentos_assert_strict_mode

DRY_RUN=0
WORK="${TMPDIR:-/tmp}/agentos-hw-storage-$$"

usage() {
    cat >&2 <<USAGE
Usage: test-storage-gate.sh [--dry-run] [--work-dir <dir>]
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --dry-run)   DRY_RUN=1; shift;;
        --work-dir)  WORK="$2"; shift 2;;
        -h|--help)   usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "hw_storage_arg" "unknown: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

mkdir -p "$WORK"
agentos_log_info "hw_storage_start" "dry_run=${DRY_RUN}"

# ── 断言函数 ──────────────────────────────────────────────────────────────────
detect_root_disk() {
    local root_src
    root_src=$(awk '$2=="/" {print $1; exit}' /proc/mounts 2>/dev/null || true)
    [[ -n "${root_src}" ]] || return 0
    case "${root_src}" in
        /dev/mapper/*|/dev/dm-*)
            lsblk -ndo PKNAME "${root_src}" 2>/dev/null | head -1 | sed 's|^|/dev/|'
            ;;
        /dev/nvme*|/dev/mmcblk*)
            echo "${root_src}" | sed -E 's/p[0-9]+$//'
            ;;
        /dev/sd*|/dev/vd*|/dev/xvd*|/dev/hd*)
            echo "${root_src}" | sed -E 's/[0-9]+$//'
            ;;
        *)
            lsblk -ndo PKNAME "${root_src}" 2>/dev/null | head -1 | sed 's|^|/dev/|'
            ;;
    esac
}

assert_smart_healthy() {
    local disk="$1"
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        echo "[dry-run] assert_smart_healthy: ${disk}"
        return 0
    fi
    if [[ ! -b "${disk}" ]]; then
        agentos_log_warn "assert_smart" "${disk} not a block device; skipping SMART"
        return 0
    fi
    if ! command -v smartctl >/dev/null 2>&1; then
        agentos_log_warn "assert_smart" "smartctl not available; skipping SMART check"
        return 0
    fi
    # smartctl -H 返回 PASSED 即健康
    local smart_out
    smart_out=$(smartctl -H "${disk}" 2>&1 || true)
    if echo "${smart_out}" | grep -qi "PASSED"; then
        agentos_log_ok "assert_smart" "${disk}: SMART PASSED"
    elif echo "${smart_out}" | grep -qi "FAILED"; then
        agentos_log_error "assert_smart" "${disk}: SMART FAILED"
        return 1
    else
        agentos_log_warn "assert_smart" "${disk}: SMART result ambiguous"
    fi
}

assert_btrfs_scrub_clean() {
    local mountpoint="${1:-/data}"
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        echo "[dry-run] assert_btrfs_scrub_clean: ${mountpoint}"
        return 0
    fi
    if ! command -v btrfs >/dev/null 2>&1; then
        agentos_log_warn "assert_btrfs" "btrfs command not available; skipping scrub"
        return 0
    fi
    if ! mountpoint -q "${mountpoint}"; then
        agentos_log_warn "assert_btrfs" "${mountpoint} not mounted; skipping scrub"
        return 0
    fi
    # 启动 scrub（start），等待完成（resume 阻塞），读取 status
    btrfs scrub start "${mountpoint}" >/dev/null 2>&1 || true
    btrfs scrub resume -B "${mountpoint}" >/dev/null 2>&1 || true
    local scrub_status
    scrub_status=$(btrfs scrub status "${mountpoint}" 2>&1 || true)
    # 检查是否有错误
    local errors
    errors=$(echo "${scrub_status}" | grep -E "ERROR|error" | head -1 || true)
    if [[ -n "${errors}" ]]; then
        agentos_log_error "assert_btrfs" "${mountpoint}: scrub errors: ${errors}"
        return 1
    fi
    agentos_log_ok "assert_btrfs" "${mountpoint}: scrub clean"
}

# ── dry-run 路径 ──────────────────────────────────────────────────────────────
if [[ "${DRY_RUN}" -eq 1 ]]; then
    echo "[dry-run] would detect root disk via /proc/mounts"
    echo "[dry-run] would assert SMART health via smartctl -H"
    echo "[dry-run] would assert btrfs scrub on /data (Data partition)"
    agentos_log_ok "hw_storage_dry_run" "steps printed"
    exit "${AGENTOS_EXIT_OK}"
fi

# ── 实际执行 ──────────────────────────────────────────────────────────────────
ROOT_DISK=$(detect_root_disk)
if [[ -n "${ROOT_DISK}" ]]; then
    agentos_log_info "hw_storage_disk" "root_disk=${ROOT_DISK}"
    if ! assert_smart_healthy "${ROOT_DISK}"; then
        exit "${AGENTOS_EXIT_DISK_HEALTH}"
    fi
else
    agentos_log_warn "hw_storage_disk" "could not detect root disk; skipping SMART"
fi

# Data 分区 Btrfs scrub
if ! assert_btrfs_scrub_clean "/data"; then
    exit "${AGENTOS_EXIT_DISK_HEALTH}"
fi

agentos_log_ok "hw_storage_complete" "storage gate passed"
exit "${AGENTOS_EXIT_OK}"
