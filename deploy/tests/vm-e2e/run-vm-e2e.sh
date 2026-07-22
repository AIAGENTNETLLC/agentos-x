#!/usr/bin/env bash
# AgentOS X — VM E2E Test Orchestrator
# SubTask 20.3: 编排 VM E2E 测试（A→B→A、单重启 commit、UI/CLI 一致性）
#
# 契约：
#   - 顶部 MUST source deploy/lib/agentos-common.sh
#   - 退出码使用 AGENTOS_EXIT_* 常量
#   - 结构化日志走 agentos_log_*
#   - 支持 --dry-run（无 QEMU/ISO 时打印步骤）
#   - 复用 helper 函数 from common library
#
# 用法：
#   run-vm-e2e.sh --edition desktop|server --qemu-binary <path> \
#     [--iso <path>] [--bundle <path>] [--work-dir <dir>] [--dry-run] \
#     [--tests a-to-b-to-a,single-reboot-commit,ui-cli-consistency]
set -euo pipefail

source "$(dirname "$0")/../../lib/agentos-common.sh"

agentos_assert_strict_mode

EDITION=""
QEMU_BINARY=""
ISO_PATH=""
BUNDLE_PATH=""
WORK="${TMPDIR:-/tmp}/agentos-vm-e2e-$$"
DRY_RUN=0
TESTS="a-to-b-to-a,single-reboot-commit,ui-cli-consistency"

usage() {
    cat >&2 <<USAGE
Usage: run-vm-e2e.sh --edition desktop|server --qemu-binary <path> \\
  [--iso <path>] [--bundle <path>] [--work-dir <dir>] [--dry-run] \\
  [--tests <comma-separated list>]

Required:
  --edition          desktop | server
  --qemu-binary      path to qemu-system-x86_64 (or compatible)

Optional:
  --iso              AgentOS ISO image path
  --bundle           AgentOS RAUC bundle path (for OTA tests)
  --work-dir         working directory (default: \$TMPDIR/agentos-vm-e2e-<pid>)
  --dry-run          print steps without launching QEMU
  --tests            comma-separated list of tests to run
                     (default: a-to-b-to-a,single-reboot-commit,ui-cli-consistency)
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
        --tests)         TESTS="$2"; shift 2;;
        -h|--help)       usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "vm_e2e_arg" "unknown: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

# 必填校验
if [[ -z "${EDITION}" ]]; then
    agentos_log_error "vm_e2e_arg" "--edition required"
    usage
    exit "${AGENTOS_EXIT_UNKNOWN}"
fi
if [[ "${EDITION}" != "desktop" && "${EDITION}" != "server" ]]; then
    agentos_log_error "vm_e2e_arg" "edition must be desktop or server, got: ${EDITION}"
    exit "${AGENTOS_EXIT_EDITION}"
fi
if [[ -z "${QEMU_BINARY}" ]]; then
    agentos_log_error "vm_e2e_arg" "--qemu-binary required"
    usage
    exit "${AGENTOS_EXIT_UNKNOWN}"
fi

mkdir -p "$WORK"
agentos_log_info "vm_e2e_start" \
    "edition=${EDITION} qemu=${QEMU_BINARY} dry_run=${DRY_RUN} tests=${TESTS}"

# ── 公共断言函数（VM E2E 子脚本共享）─────────────────────────────────────────
# 这些断言不能只查进程退出码；需通过 QEMU serial console / SSH / agentx CLI 取真实值

# 断言：当前 active slot == 期望值
# 用法：assert_slot_active <expected_slot>  (A | B | recovery)
assert_slot_active() {
    local expected="$1"
    local actual
    # 通过 VM 内执行 rauc status --output-format=json 获取
    # 在 dry-run 模式下打印断言意图
    if [[ "${DRY_RUN:-0}" -eq 1 ]]; then
        echo "[dry-run] assert_slot_active: expected=${expected}"
        return 0
    fi
    # 实际：从 rauc status 输出取 booted slot
    actual="${VM_ACTIVE_SLOT:-unknown}"
    if [[ "${actual}" != "rootfs.${expected,,}" ]]; then
        agentos_log_error "assert_slot_active" \
            "expected rootfs.${expected,,} but got ${actual}"
        return 1
    fi
    agentos_log_ok "assert_slot_active" "active slot = ${actual}"
}

# 断言：系统版本（/etc/os-release VERSION_ID）
assert_version() {
    local expected="$1"
    local actual
    if [[ "${DRY_RUN:-0}" -eq 1 ]]; then
        echo "[dry-run] assert_version: expected=${expected}"
        return 0
    fi
    actual="${VM_OS_VERSION:-unknown}"
    if [[ "${actual}" != "${expected}" ]]; then
        agentos_log_error "assert_version" \
            "expected ${expected} but got ${actual}"
        return 1
    fi
    agentos_log_ok "assert_version" "version = ${actual}"
}

# 断言：agentx upgrade status 的 phase
assert_phase() {
    local expected="$1"
    local actual
    if [[ "${DRY_RUN:-0}" -eq 1 ]]; then
        echo "[dry-run] assert_phase: expected=${expected}"
        return 0
    fi
    actual="${VM_PHASE:-unknown}"
    if [[ "${actual}" != "${expected}" ]]; then
        agentos_log_error "assert_phase" \
            "expected ${expected} but got ${actual}"
        return 1
    fi
    agentos_log_ok "assert_phase" "phase = ${actual}"
}

# 断言：events.jsonl 最近一条 error_code
assert_error_code() {
    local expected="$1"
    local actual
    if [[ "${DRY_RUN:-0}" -eq 1 ]]; then
        echo "[dry-run] assert_error_code: expected=${expected}"
        return 0
    fi
    actual="${VM_LAST_ERROR_CODE:-none}"
    if [[ "${actual}" != "${expected}" ]]; then
        agentos_log_error "assert_error_code" \
            "expected ${expected} but got ${actual}"
        return 1
    fi
    agentos_log_ok "assert_error_code" "error_code = ${actual}"
}

# 导出断言函数给子脚本使用
export -f assert_slot_active assert_version assert_phase assert_error_code
export DRY_RUN WORK EDITION QEMU_BINARY ISO_PATH BUNDLE_PATH
export AGENTOS_EXIT_OK AGENTOS_EXIT_UNKNOWN AGENTOS_EXIT_BOOT_VALIDATE

# ── 编排执行子测试 ────────────────────────────────────────────────────────────
SELF_DIR="$(cd "$(dirname "$0")" && pwd)"
PASS=0
FAIL=0
FAILED_TESTS=()

IFS=',' read -ra TEST_LIST <<< "$TESTS"
for test_name in "${TEST_LIST[@]}"; do
    test_script=""
    case "$test_name" in
        a-to-b-to-a)            test_script="$SELF_DIR/test-a-to-b-to-a.sh";;
        single-reboot-commit)   test_script="$SELF_DIR/test-single-reboot-commit.sh";;
        ui-cli-consistency)     test_script="$SELF_DIR/test-ui-cli-consistency.sh";;
        *)
            agentos_log_warn "vm_e2e_skip" "unknown test: ${test_name}"
            continue
            ;;
    esac
    if [[ ! -x "$test_script" ]]; then
        chmod +x "$test_script" 2>/dev/null || true
    fi
    if [[ ! -f "$test_script" ]]; then
        agentos_log_error "vm_e2e_missing" "test script not found: ${test_script}"
        FAIL=$((FAIL + 1))
        FAILED_TESTS+=("${test_name}")
        continue
    fi
    agentos_log_info "vm_e2e_run" "test=${test_name} script=${test_script}"
    set +e
    bash "$test_script" --edition "$EDITION" --qemu-binary "$QEMU_BINARY" \
        ${ISO_PATH:+--iso "$ISO_PATH"} \
        ${BUNDLE_PATH:+--bundle "$BUNDLE_PATH"} \
        --work-dir "$WORK/${test_name}" \
        $([[ "$DRY_RUN" -eq 1 ]] && echo --dry-run)
    rc=$?
    set -e
    if [[ $rc -eq 0 ]]; then
        PASS=$((PASS + 1))
        agentos_log_ok "vm_e2e_test_pass" "test=${test_name}"
    else
        FAIL=$((FAIL + 1))
        FAILED_TESTS+=("${test_name}")
        agentos_log_error "vm_e2e_test_fail" "test=${test_name} rc=${rc}"
    fi
done

# 汇总
echo ""
echo "=== VM E2E SUMMARY ==="
echo "  Edition:     ${EDITION}"
echo "  QEMU:        ${QEMU_BINARY}"
echo "  Dry-run:     ${DRY_RUN}"
echo "  Tests run:   $((PASS + FAIL))"
echo "  Passed:      ${PASS}"
echo "  Failed:      ${FAIL}"
if [[ ${FAIL} -gt 0 ]]; then
    echo "  Failed list: ${FAILED_TESTS[*]}"
fi

if [[ ${FAIL} -gt 0 ]]; then
    exit "${AGENTOS_EXIT_BOOT_VALIDATE}"
fi
agentos_log_ok "vm_e2e_complete" "all ${PASS} tests passed"
exit "${AGENTOS_EXIT_OK}"
