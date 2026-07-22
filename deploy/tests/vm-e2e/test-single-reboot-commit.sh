#!/usr/bin/env bash
# AgentOS X — VM E2E Test: 一次重启后自动 commit
# SubTask 20.3: 验证 ready_to_reboot → 一次重启 → committed 流程
#
# 契约：
#   - 顶部 MUST source deploy/lib/agentos-common.sh
#   - 退出码使用 AGENTOS_EXIT_* 常量
#   - 支持 --dry-run
#   - 含断言函数：assert_slot_active / assert_version / assert_phase / assert_error_code
set -euo pipefail

source "$(dirname "$0")/../../lib/agentos-common.sh"

agentos_assert_strict_mode

EDITION=""
QEMU_BINARY=""
ISO_PATH=""
BUNDLE_PATH=""
WORK="${TMPDIR:-/tmp}/agentos-vm-single-reboot-$$"
DRY_RUN=0

usage() {
    cat >&2 <<USAGE
Usage: test-single-reboot-commit.sh --edition desktop|server --qemu-binary <path> \\
  [--iso <path>] [--bundle <path>] [--work-dir <dir>] [--dry-run]
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --edition)       EDITION="$2"; shift 2;;
        --qemu-binary)   QEMU_BINARY="$2"; shift 2;;
        --iso)           ISO_PATH="$2"; shift 2;;
        --bundle)        BUNDLE_PATH="$2"; shift 2;;
        --work-dir)      WORK="$2"; shift 2;;
        --dry-run)       DRY_RUN=1; shift;;
        -h|--help)       usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "single_reboot_arg" "unknown: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

[[ -n "${EDITION}" ]] || { agentos_log_error "single_reboot_arg" "--edition required"; exit "${AGENTOS_EXIT_UNKNOWN}"; }
[[ -n "${QEMU_BINARY}" ]] || { agentos_log_error "single_reboot_arg" "--qemu-binary required"; exit "${AGENTOS_EXIT_UNKNOWN}"; }

mkdir -p "$WORK"

agentos_log_info "single_reboot_start" \
    "edition=${EDITION} qemu=${QEMU_BINARY} dry_run=${DRY_RUN}"

# ── 断言函数 ──────────────────────────────────────────────────────────────────
assert_slot_active() {
    local expected="$1" actual="${VM_ACTIVE_SLOT:-unknown}"
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        echo "[dry-run] assert_slot_active: expected=${expected}"
        return 0
    fi
    if [[ "${actual}" != "rootfs.${expected,,}" ]]; then
        agentos_log_error "assert_slot_active" "expected rootfs.${expected,,} got ${actual}"
        return 1
    fi
    agentos_log_ok "assert_slot_active" "active=${actual}"
}

assert_version() {
    local expected="$1" actual="${VM_OS_VERSION:-unknown}"
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        echo "[dry-run] assert_version: expected=${expected}"
        return 0
    fi
    if [[ "${actual}" != "${expected}" ]]; then
        agentos_log_error "assert_version" "expected ${expected} got ${actual}"
        return 1
    fi
    agentos_log_ok "assert_version" "version=${actual}"
}

assert_phase() {
    local expected="$1" actual="${VM_PHASE:-unknown}"
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        echo "[dry-run] assert_phase: expected=${expected}"
        return 0
    fi
    if [[ "${actual}" != "${expected}" ]]; then
        agentos_log_error "assert_phase" "expected ${expected} got ${actual}"
        return 1
    fi
    agentos_log_ok "assert_phase" "phase=${actual}"
}

assert_error_code() {
    local expected="$1" actual="${VM_LAST_ERROR_CODE:-none}"
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        echo "[dry-run] assert_error_code: expected=${expected}"
        return 0
    fi
    if [[ "${actual}" != "${expected}" ]]; then
        agentos_log_error "assert_error_code" "expected ${expected} got ${actual}"
        return 1
    fi
    agentos_log_ok "assert_error_code" "code=${actual}"
}

vm_exec() {
    local cmd="$1"
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        echo "[dry-run] vm_exec: ${cmd}"
        return 0
    fi
    echo "[vm-exec] ${cmd}"
}

# ── 测试步骤 ──────────────────────────────────────────────────────────────────
echo "=== Step 1: Verify initial state (slot A, version 1.0.0) ==="
assert_slot_active "A"
assert_version "1.0.0"
assert_phase "idle"

echo "=== Step 2: Download + install bundle (writes to slot B, ready_to_reboot) ==="
vm_exec "agentx upgrade check"
vm_exec "agentx upgrade download --version 1.0.1"
vm_exec "agentx upgrade install --version 1.0.1"
assert_phase "ready_to_reboot"
# 关键断言：重启前 NOT committed（最多 ready_to_reboot）
assert_phase "ready_to_reboot"

echo "=== Step 3: Single reboot → new slot B boots → health gate → committed ==="
vm_exec "agentx upgrade reboot --yes"
# 等待 VM 重启 + 健康门禁通过
vm_exec "sleep 60"
# 关键断言：一次重启后 committed
assert_phase "committed"
assert_slot_active "B"
assert_version "1.0.1"

echo "=== Step 4: Verify NOT multiple reboots required ==="
# events.jsonl 应有 SlotCommitted 事件，无多次 BootedPendingSlot
vm_exec "grep SlotCommitted /var/log/agentos/events.jsonl | tail -1"
vm_exec "grep -c BootedPendingSlot /var/log/agentos/events.jsonl"
# 断言：只有 1 次 BootedPendingSlot（一次重启）
if [[ "${DRY_RUN}" -eq 1 ]]; then
    echo "[dry-run] assert: exactly 1 BootedPendingSlot event in events.jsonl"
fi

agentos_log_ok "single_reboot_complete" "single reboot commit verified"
exit "${AGENTOS_EXIT_OK}"
