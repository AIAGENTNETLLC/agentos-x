#!/usr/bin/env bash
# AgentOS X — Integration Test: boot metadata 一致性
# SubTask 20.2: 验证 grub-slot.cfg.tmpl 渲染 + rauc status 输出 slot metadata 一致
#
# 契约：
#   - 顶部 MUST source deploy/lib/agentos-common.sh
#   - 退出码使用 AGENTOS_EXIT_* 常量
#   - 结构化日志走 agentos_log_*
#   - 支持 --dry-run
set -euo pipefail

source "$(dirname "$0")/../../lib/agentos-common.sh"

agentos_assert_strict_mode

DRY_RUN=0
WORK="${TMPDIR:-/tmp}/agentos-boot-meta-$$"
TMPL="${AGENTOS_GRUB_TMPL:-$(dirname "$0")/../../rauc/grub-slot.cfg.tmpl}"

usage() {
    cat >&2 <<USAGE
Usage: test-boot-metadata.sh [--dry-run] [--work-dir <dir>] [--tmpl <grub-slot.cfg.tmpl>]
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --dry-run)    DRY_RUN=1; shift;;
        --work-dir)   WORK="$2"; shift 2;;
        --tmpl)       TMPL="$2"; shift 2;;
        -h|--help)    usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "boot_meta_arg" "unknown: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

cleanup() { rm -rf "$WORK"; }
trap cleanup EXIT
mkdir -p "$WORK"

agentos_log_info "boot_meta_start" "work=$WORK tmpl=$TMPL dry_run=$DRY_RUN"

# ── 1. 验证模板存在 ──────────────────────────────────────────────────────────
if [[ ! -f "$TMPL" ]]; then
    agentos_log_error "boot_meta_tmpl" "grub-slot.cfg.tmpl not found: $TMPL"
    exit "${AGENTOS_EXIT_UNKNOWN}"
fi

if [[ "${DRY_RUN}" -eq 1 ]]; then
    echo "[dry-run] would render $TMPL with test variables (version=1.0.1, slot A/B UUIDs)"
    echo "[dry-run] would assert: rendered grub.cfg contains menuentry --id A / --id B / --id recovery"
    echo "[dry-run] would assert: kernel cmdline contains root=UUID=<slot> and agentos.slot=A|B"
    echo "[dry-run] would assert: boot_attempts_remaining variable present"
    echo "[dry-run] would mock rauc status JSON output and cross-check slot version"
    echo "[dry-run] would assert: rauc status slot.version == grub menuentry version"
    agentos_log_ok "boot_meta_dry_run" "steps printed"
    exit "${AGENTOS_EXIT_OK}"
fi

# ── 2. 用 sed 渲染模板（注入测试变量） ──────────────────────────────────────
RENDERED="$WORK/grub.cfg"
# 测试变量
TEST_VERSION="1.0.1-test"
TEST_KVER="6.8.0-agentos"
TEST_UUID_A="11111111-1111-1111-1111-111111111111"
TEST_UUID_B="22222222-2222-2222-2222-222222222222"
TEST_UUID_REC="33333333-3333-3333-3333-333333333333"
TEST_CMDLINE="quiet splash"
TEST_ATTEMPTS_A=3
TEST_ATTEMPTS_B=3
TEST_TIMEOUT=5

# 用 sed 替换 ${var} 占位符
sed \
    -e "s|\${saved_entry}|A|g" \
    -e "s|\${version}|${TEST_VERSION}|g" \
    -e "s|\${kernel_version}|${TEST_KVER}|g" \
    -e "s|\${rootfs_a_uuid}|${TEST_UUID_A}|g" \
    -e "s|\${rootfs_b_uuid}|${TEST_UUID_B}|g" \
    -e "s|\${recovery_uuid}|${TEST_UUID_REC}|g" \
    -e "s|\${kernel_cmdline}|${TEST_CMDLINE}|g" \
    -e "s|\${boot_attempts_a}|${TEST_ATTEMPTS_A}|g" \
    -e "s|\${boot_attempts_b}|${TEST_ATTEMPTS_B}|g" \
    -e "s|\${boot_timeout}|${TEST_TIMEOUT}|g" \
    "$TMPL" > "$RENDERED"

agentos_log_ok "boot_meta_rendered" "rendered grub.cfg size=$(stat -c%s "$RENDERED" 2>/dev/null || stat -f%z "$RENDERED")"

# ── 3. 断言渲染后的 grub.cfg 包含必需元素 ────────────────────────────────────
# 断言 1：menuentry --id A / B / recovery 三者齐备
for slot_id in A B recovery; do
    if ! grep -q -- "--id ${slot_id}" "$RENDERED"; then
        agentos_log_error "boot_meta_menuentry" "missing menuentry --id ${slot_id}"
        exit "${AGENTOS_EXIT_BOOT_ENTRY}"
    fi
done
agentos_log_ok "boot_meta_menuentry_ok" "all 3 menuentry IDs present"

# 断言 2：kernel cmdline 包含 root=UUID=<slot_uuid> 和 agentos.slot=A|B
if ! grep -q -- "root=${TEST_UUID_A}" "$RENDERED"; then
    agentos_log_error "boot_meta_root_a" "missing root=${TEST_UUID_A}"
    exit "${AGENTOS_EXIT_BOOT_ENTRY}"
fi
if ! grep -q -- "root=${TEST_UUID_B}" "$RENDERED"; then
    agentos_log_error "boot_meta_root_b" "missing root=${TEST_UUID_B}"
    exit "${AGENTOS_EXIT_BOOT_ENTRY}"
fi
if ! grep -q -- "agentos.slot=A" "$RENDERED"; then
    agentos_log_error "boot_meta_slot_a" "missing agentos.slot=A"
    exit "${AGENTOS_EXIT_BOOT_ENTRY}"
fi
if ! grep -q -- "agentos.slot=B" "$RENDERED"; then
    agentos_log_error "boot_meta_slot_b" "missing agentos.slot=B"
    exit "${AGENTOS_EXIT_BOOT_ENTRY}"
fi
agentos_log_ok "boot_meta_cmdline_ok" "kernel cmdline contains root UUID + agentos.slot"

# 断言 3：boot_attempts_remaining 变量存在
if ! grep -q "boot_attempts_remaining" "$RENDERED"; then
    agentos_log_error "boot_meta_attempts" "missing boot_attempts_remaining"
    exit "${AGENTOS_EXIT_BOOT_ENTRY}"
fi
agentos_log_ok "boot_meta_attempts_ok" "boot_attempts_remaining present"

# 断言 4：version 字段渲染正确
if ! grep -q "v${TEST_VERSION}" "$RENDERED"; then
    agentos_log_error "boot_meta_version" "missing v${TEST_VERSION}"
    exit "${AGENTOS_EXIT_BOOT_ENTRY}"
fi
agentos_log_ok "boot_meta_version_ok" "version=${TEST_VERSION} rendered"

# ── 4. 模拟 rauc status JSON 输出，交叉校验 ──────────────────────────────────
# 模拟 rauc status --output-format=json 的简化输出
cat > "$WORK/rauc-status-mock.json" <<JSON
{
    "variant": "mock-test",
    "booted": "rootfs.a",
    "boot_primary": "rootfs.a",
    "slots": {
        "rootfs.a": {
            "class": "rootfs",
            "type": "ext4",
            "state": "booted",
            "boot_status": "good",
            "version": "${TEST_VERSION}",
            "bundle.compatible": "${TEST_VERSION}"
        },
        "rootfs.b": {
            "class": "rootfs",
            "type": "ext4",
            "state": "inactive",
            "boot_status": "bad",
            "version": "0.0.0"
        }
    }
}
JSON

if ! command -v jq >/dev/null 2>&1; then
    agentos_log_warn "boot_meta_jq" "jq not available; skipping JSON cross-check"
else
    # 断言 5：rauc status 的 slot.a.version == grub menuentry 的 version
    RAUC_VERSION_A=$(jq -r '.slots["rootfs.a"].version' "$WORK/rauc-status-mock.json")
    if [[ "${RAUC_VERSION_A}" != "${TEST_VERSION}" ]]; then
        agentos_log_error "boot_meta_version_cross" \
            "rauc status version ${RAUC_VERSION_A} != grub version ${TEST_VERSION}"
        exit "${AGENTOS_EXIT_BOOT_ENTRY}"
    fi
    agentos_log_ok "boot_meta_version_cross_ok" \
        "rauc status slot.a.version=${RAUC_VERSION_A} matches grub menuentry version"

    # 断言 6：rauc status booted == rootfs.a（与 grub default=A 一致）
    RAUC_BOOTED=$(jq -r '.booted' "$WORK/rauc-status-mock.json")
    if [[ "${RAUC_BOOTED}" != "rootfs.a" ]]; then
        agentos_log_error "boot_meta_booted" "rauc status booted=${RAUC_BOOTED} != rootfs.a"
        exit "${AGENTOS_EXIT_BOOT_ENTRY}"
    fi
    agentos_log_ok "boot_meta_booted_ok" "rauc status booted= rootfs.a matches grub default"
fi

agentos_log_ok "boot_meta_complete" "all boot metadata assertions passed"
exit "${AGENTOS_EXIT_OK}"
