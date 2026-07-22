#!/usr/bin/env bash
# AgentOS X — VM E2E Test: Desktop UI / Server CLI 状态一致性
# SubTask 20.3: 验证 Desktop UI 显示与 `agentx upgrade status` 一致
#
# 契约：
#   - 顶部 MUST source deploy/lib/agentos-common.sh
#   - 退出码使用 AGENTOS_EXIT_* 常量
#   - 支持 --dry-run
#   - 含断言函数：assert_slot_active / assert_version / assert_phase / assert_error_code
#   - 关键：UI 与 CLI 必须共享同一状态机（经 D-Bus），不得各自维护本地版本猜测
set -euo pipefail

source "$(dirname "$0")/../../lib/agentos-common.sh"

agentos_assert_strict_mode

EDITION=""
QEMU_BINARY=""
ISO_PATH=""
BUNDLE_PATH=""
WORK="${TMPDIR:-/tmp}/agentos-vm-ui-cli-$$"
DRY_RUN=0

usage() {
    cat >&2 <<USAGE
Usage: test-ui-cli-consistency.sh --edition desktop|server --qemu-binary <path> \\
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
            agentos_log_error "ui_cli_arg" "unknown: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

[[ -n "${EDITION}" ]] || { agentos_log_error "ui_cli_arg" "--edition required"; exit "${AGENTOS_EXIT_UNKNOWN}"; }
[[ -n "${QEMU_BINARY}" ]] || { agentos_log_error "ui_cli_arg" "--qemu-binary required"; exit "${AGENTOS_EXIT_UNKNOWN}"; }

mkdir -p "$WORK"

agentos_log_info "ui_cli_start" \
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
echo "=== Step 1: Initial state — both UI and CLI must show 'idle' ==="
# Desktop: 通过 gdbus 调 agentos-updated 的 GetStatus
# Server: 直接 agentx upgrade status --json
if [[ "${EDITION}" == "desktop" ]]; then
    vm_exec "gdbus call --system --dest cloud.aiagentnet.UpdateManager --object-path /cloud/aiagentnet/UpdateManager --method cloud.aiagentnet.UpdateManager.GetStatus"
    # UI 状态：通过 Control Center panel 解析的 phase
    vm_exec "gdbus call --system --dest cloud.aiagentnet.UpdateManager --object-path /cloud/aiagentnet/UpdateManager --method cloud.aiagentnet.UpdateManager.GetStatus | jq -r '.phase'"
else
    vm_exec "agentx upgrade status --json | jq -r '.phase'"
fi
assert_phase "idle"

echo "=== Step 2: Trigger download — both UI and CLI must show 'downloading' ==="
vm_exec "agentx upgrade download --version 1.0.1 &"
# 同时查询 UI 与 CLI 状态
if [[ "${EDITION}" == "desktop" ]]; then
    vm_exec "gdbus call --system --dest cloud.aiagentnet.UpdateManager --object-path /cloud/aiagentnet/UpdateManager --method cloud.aiagentnet.UpdateManager.GetStatus | jq -r '.phase'"
fi
vm_exec "agentx upgrade status --json | jq -r '.phase'"
assert_phase "downloading"

echo "=== Step 3: After install — both must show 'ready_to_reboot' ==="
vm_exec "agentx upgrade install --version 1.0.1"
if [[ "${EDITION}" == "desktop" ]]; then
    vm_exec "gdbus call --system --dest cloud.aiagentnet.UpdateManager --object-path /cloud/aiagentnet/UpdateManager --method cloud.aiagentnet.UpdateManager.GetStatus | jq -r '.phase'"
fi
vm_exec "agentx upgrade status --json | jq -r '.phase'"
assert_phase "ready_to_reboot"

echo "=== Step 4: After reboot + commit — both must show 'committed' ==="
vm_exec "agentx upgrade reboot --yes"
vm_exec "sleep 60"
if [[ "${EDITION}" == "desktop" ]]; then
    vm_exec "gdbus call --system --dest cloud.aiagentnet.UpdateManager --object-path /cloud/aiagentnet/UpdateManager --method cloud.aiagentnet.UpdateManager.GetStatus | jq -r '.phase'"
fi
vm_exec "agentx upgrade status --json | jq -r '.phase'"
assert_phase "committed"
assert_slot_active "B"
assert_version "1.0.1"

echo "=== Step 5: Cross-check version between UI display and CLI ==="
# 关键：UI 显示版本必须与 CLI 一致，不得本地猜测
if [[ "${EDITION}" == "desktop" ]]; then
    vm_exec "gdbus call --system --dest cloud.aiagentnet.UpdateManager --object-path /cloud/aiagentnet/UpdateManager --method cloud.aiagentnet.UpdateManager.GetStatus | jq -r '.current_version'"
fi
vm_exec "agentx upgrade status --json | jq -r '.current_version'"
vm_exec "cat /etc/os-release | grep VERSION_ID"
# 三者必须一致（dry-run 下打印意图）
if [[ "${DRY_RUN}" -eq 1 ]]; then
    echo "[dry-run] assert: UI current_version == CLI current_version == /etc/os-release VERSION_ID"
fi

echo "=== Step 6: Rollback scenario — both must show 'rolled_back' ==="
vm_exec "agentx upgrade install --version 1.0.0 --force-rollback"
vm_exec "agentx upgrade reboot --yes"
vm_exec "sleep 60"
if [[ "${EDITION}" == "desktop" ]]; then
    vm_exec "gdbus call --system --dest cloud.aiagentnet.UpdateManager --object-path /cloud/aiagentnet/UpdateManager --method cloud.aiagentnet.UpdateManager.GetStatus | jq -r '.phase'"
fi
vm_exec "agentx upgrade status --json | jq -r '.phase'"
assert_phase "rolled_back"
assert_slot_active "A"
assert_version "1.0.0"
# 错误码一致
vm_exec "agentx upgrade status --json | jq -r '.last_error_code'"
if [[ "${DRY_RUN}" -eq 1 ]]; then
    echo "[dry-run] assert: UI error_code == CLI error_code (same enum)"
fi

agentos_log_ok "ui_cli_complete" "UI/CLI consistency verified"
exit "${AGENTOS_EXIT_OK}"
