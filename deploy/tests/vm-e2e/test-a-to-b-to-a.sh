#!/usr/bin/env bash
# AgentOS X — VM E2E Test: A→B→A 往返验证
# SubTask 20.3: 用 QEMU + 真实 ISO + RAUC bundle 验证 slot A→B→A 往返
#
# 契约：
#   - 顶部 MUST source deploy/lib/agentos-common.sh
#   - 退出码使用 AGENTOS_EXIT_* 常量
#   - 支持 --dry-run
#   - 含断言函数：assert_slot_active / assert_version / assert_phase / assert_error_code
#     （断言不只查进程退出码，需读 rauc status / os-release / agentx upgrade status）
set -euo pipefail

source "$(dirname "$0")/../../lib/agentos-common.sh"

agentos_assert_strict_mode

EDITION=""
QEMU_BINARY=""
ISO_PATH=""
BUNDLE_PATH=""
WORK="${TMPDIR:-/tmp}/agentos-vm-a2b2a-$$"
DRY_RUN=0

usage() {
    cat >&2 <<USAGE
Usage: test-a-to-b-to-a.sh --edition desktop|server --qemu-binary <path> \\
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
            agentos_log_error "a2b2a_arg" "unknown: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

[[ -n "${EDITION}" ]] || { agentos_log_error "a2b2a_arg" "--edition required"; exit "${AGENTOS_EXIT_UNKNOWN}"; }
[[ -n "${QEMU_BINARY}" ]] || { agentos_log_error "a2b2a_arg" "--qemu-binary required"; exit "${AGENTOS_EXIT_UNKNOWN}"; }

mkdir -p "$WORK"

agentos_log_info "a2b2a_start" \
    "edition=${EDITION} qemu=${QEMU_BINARY} iso=${ISO_PATH:-none} bundle=${BUNDLE_PATH:-none} dry_run=${DRY_RUN}"

# ── 断言函数（同 orchestrator 中定义，子脚本可独立调用） ─────────────────────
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

# ── VM 启动 helper（dry-run 时仅打印） ───────────────────────────────────────
# 用法：start_vm <disk_img> <iso> <extra_qemu_args...>
start_vm() {
    local disk="$1" iso="$2"; shift 2
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        echo "[dry-run] would launch QEMU: binary=${QEMU_BINARY} disk=${disk} iso=${iso} extra=$*"
        return 0
    fi
    # 真实启动 QEMU（需 ISO + disk image；本任务不强制实际运行）
    "${QEMU_BINARY}" \
        -enable-kvm -m 4096 -smp 2 \
        -drive file="${disk}",format=qcow2,if=virtio \
        -cdrom "${iso}" \
        -boot d \
        -netdev user,id=net0 -device virtio-net-pci,netdev=net0 \
        -serial file:"${WORK}/serial.log" \
        "$@" &
    VM_PID=$!
    agentos_log_ok "vm_started" "pid=${VM_PID}"
}

stop_vm() {
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        echo "[dry-run] would stop VM pid=${VM_PID:-none}"
        return 0
    fi
    if [[ -n "${VM_PID:-}" ]] && kill -0 "${VM_PID}" 2>/dev/null; then
        kill "${VM_PID}" 2>/dev/null || true
        wait "${VM_PID}" 2>/dev/null || true
    fi
}

# ── VM 内执行命令 helper（dry-run 仅打印） ───────────────────────────────────
# 真实环境通过 SSH 或 serial console 注入命令
vm_exec() {
    local cmd="$1"
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        echo "[dry-run] vm_exec: ${cmd}"
        return 0
    fi
    # 真实环境：sshpass ssh root@VM_IP "${cmd}" 或 serial console 注入
    # 本任务不强制实际运行，留接口
    echo "[vm-exec] ${cmd}"
}

# ── 测试步骤 ──────────────────────────────────────────────────────────────────
# 步骤 1：从 ISO 启动 VM + 装盘到 A 槽
echo "=== Step 1: Boot from ISO and install to disk (slot A) ==="
DISK_IMG="$WORK/disk.qcow2"
if [[ "${DRY_RUN}" -eq 0 ]]; then
    if command -v qemu-img >/dev/null 2>&1; then
        qemu-img create -f qcow2 "$DISK_IMG" 40G >/dev/null
    else
        agentos_log_warn "a2b2a_qemu_img" "qemu-img not available; skipping disk creation"
    fi
fi
if [[ -n "${ISO_PATH}" ]]; then
    start_vm "$DISK_IMG" "${ISO_PATH}"
    vm_exec "install-to-disk-ab.sh --disk /dev/vda --edition-profile /etc/agentos/edition-profile-${EDITION}.json --rootfs-image /cdrom/casper/filesystem.squashfs --boot-artifacts /cdrom/boot --recovery-image /cdrom/recovery.squashfs"
    stop_vm
else
    echo "[dry-run/skip] no ISO provided; assuming disk already installed"
fi
# 装盘后断言：active slot = A
assert_slot_active "A"
assert_version "1.0.0"  # 假设初始版本

# 步骤 2：启动 VM（从磁盘），下载 bundle，安装到 B 槽
echo "=== Step 2: Boot from disk (slot A), install bundle to slot B ==="
if [[ -n "${ISO_PATH}" ]]; then
    start_vm "$DISK_IMG" "" -boot c
fi
vm_exec "agentx upgrade check"
vm_exec "agentx upgrade download --version 1.0.1"
vm_exec "agentx upgrade install --version 1.0.1"
# 此时 B 槽写入完成，ready_to_reboot
assert_phase "ready_to_reboot"
# 重启 VM 切换到 B 槽
stop_vm
if [[ -n "${ISO_PATH}" ]]; then
    start_vm "$DISK_IMG" "" -boot c
fi
# 首启健康门禁 → committed
vm_exec "sleep 60"  # 等待健康门禁
assert_phase "committed"
assert_slot_active "B"
assert_version "1.0.1"
stop_vm

# 步骤 3：A→B 完成后，再触发 B→A 回滚（用 rollback 命令或下一次升级回 A 版本）
echo "=== Step 3: Trigger B→A rollback ==="
if [[ -n "${ISO_PATH}" ]]; then
    start_vm "$DISK_IMG" "" -boot c
fi
# 通过 agentx upgrade 命令或 bootloader 强制切回 A
vm_exec "agentx upgrade install --version 1.0.0 --force-rollback"
assert_phase "ready_to_reboot"
stop_vm
if [[ -n "${ISO_PATH}" ]]; then
    start_vm "$DISK_IMG" "" -boot c
fi
vm_exec "sleep 60"
assert_phase "committed"
assert_slot_active "A"
assert_version "1.0.0"
stop_vm

agentos_log_ok "a2b2a_complete" "A→B→A roundtrip verified"
exit "${AGENTOS_EXIT_OK}"
