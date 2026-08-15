#!/usr/bin/env bash
# ═════════════════════════════════════════════════════════════════════════
# DEPRECATED (v2.2 · 2026-07-26)
# RAUC 槽位管理方案已废弃，改单槽位 + btrfs 快照 + recovery 分区。
# 本文件保留仅为考古/回滚参考，新发版/MR 不得在新代码路径中引用。
# Legacy RAUC helper. Current path is single-slot + recovery.
# ═════════════════════════════════════════════════════════════════════════
# AgentOS X — 固件更新策略（shell 池脚本）
#
# 读取 hardware_class，通过 fwupdmgr 查询固件更新能力，输出固件更新策略 JSON：
#   - 双 bank + 厂商可恢复 → 允许进入"一次重启"自动事务（atomic firmware OTA）
#   - 单 bank 或掉电变砖风险 → 拆出自动提交门，输出 UI/CLI 明示要求
#
# 策略分级：
#   auto_atomic    — 双 bank，可安全自动应用 + 自动提交（一次重启）
#   guided_atomic  — 双 bank，但需用户确认后应用（不自动提交）
#   manual_only    — 单 bank 或高风险，必须 UI/CLI 明示，手动执行 + 重启确认
#   unsupported    — fwupdmgr 不可用或硬件不支持固件更新
#
# 与 RAUC 协同：
#   - RAUC bundle 可携带 firmware-*.bin（见 create-bundle.sh）
#   - agentos-updated 在 OTA 事务中调用本脚本决定固件更新策略
#   - auto_atomic：固件更新与 rootfs A/B 切换同一事务（一次重启）
#   - manual_only：固件更新拆出为独立步骤，RAUC rootfs 事务不含固件
#
# 契约：
#   - 顶部 MUST source deploy/lib/agentos-common.sh
#   - 不硬编码 hardware_class / 设备路径，均通过参数注入
#   - 退出码使用 AGENTOS_EXIT_* 常量
#   - 结构化日志走 agentos_log_*
#
# 用法：
#   firmware-update-policy.sh \
#     --hardware-class <profile> \
#     [--fwupdmgr-json <fwupdmgr-get-devices.json>] \
#     [--output <policy.json>] \
#     [--dry-run]
set -euo pipefail

source "$(dirname "$0")/../lib/agentos-common.sh"

# ── 参数解析 ─────────────────────────────────────────────────────────────────
HARDWARE_CLASS=""
FWUPDMGR_JSON=""
OUTPUT=""
DRY_RUN=0

usage() {
    cat >&2 <<USAGE
Usage: firmware-update-policy.sh --hardware-class <profile> \\
  [--fwupdmgr-json <fwupdmgr-get-devices.json>] \\
  [--output <policy.json>] [--dry-run]

Required:
  --hardware-class    hardware profile identifier (e.g. generic, rpi5, vendor-x)

Optional:
  --fwupdmgr-json    pre-captured 'fwupdmgr get-devices --json' output
                     (if omitted, script calls fwupdmgr directly)
  --output           output policy JSON path (default: stdout)
  --dry-run          do not call fwupdmgr; emit policy from hardware_class heuristic
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --hardware-class)  HARDWARE_CLASS="$2"; shift 2;;
        --fwupdmgr-json)   FWUPDMGR_JSON="$2"; shift 2;;
        --output)          OUTPUT="$2"; shift 2;;
        --dry-run)         DRY_RUN=1; shift;;
        -h|--help)         usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "firmware_policy_arg" "unknown argument: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

require_arg() {
    local name="$1" val="$2"
    if [[ -z "${val}" ]]; then
        agentos_log_error "firmware_policy_arg" "missing required argument: --${name}"
        usage
        exit "${AGENTOS_EXIT_UNKNOWN}"
    fi
}
require_arg "hardware-class" "${HARDWARE_CLASS}"

die() {
    agentos_log_error "firmware_policy" "$*"
    exit "${AGENTOS_EXIT_HARDWARE}"
}

POLICY_TS="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
agentos_log_info "firmware_policy_start" \
    "hardware_class=${HARDWARE_CLASS} dry_run=${DRY_RUN} fwupdmgr_json=${FWUPDMGR_JSON:-none}"

# ── 收集 fwupdmgr 设备信息 ────────────────────────────────────────────────────
FWUPDMGR_AVAILABLE=0
DEVICES_JSON=""
DEVICE_COUNT=0
DUAL_BANK_CAPABLE="false"
VENDOR_RECOVERABLE="false"
HAS_UPDATES="false"

if [[ "${DRY_RUN}" -eq 0 ]]; then
    if [[ -n "${FWUPDMGR_JSON}" ]]; then
        # 使用预捕获的 JSON
        if [[ -f "${FWUPDMGR_JSON}" ]]; then
            DEVICES_JSON="$(cat "${FWUPDMGR_JSON}")"
            FWUPDMGR_AVAILABLE=1
        else
            agentos_log_warn "firmware_policy" "fwupdmgr-json not found: ${FWUPDMGR_JSON}; falling back to direct query"
        fi
    fi

    if [[ "${FWUPDMGR_AVAILABLE}" -eq 0 ]] && command -v fwupdmgr >/dev/null 2>&1; then
        FWUPDMGR_AVAILABLE=1
        # fwupdmgr get-devices --json（可能需要 root；失败则降级）
        DEVICES_JSON="$(fwupdmgr get-devices --json 2>/dev/null || echo '{}')"
    fi
fi

# ── 解析设备能力 ──────────────────────────────────────────────────────────────
if [[ -n "${DEVICES_JSON}" ]]; then
    # 用 jq 解析设备数 + flags
    DEVICE_COUNT="$(echo "${DEVICES_JSON}" | jq -r '.devices | length' 2>/dev/null || echo 0)"
    # 检查是否有设备支持 Dual Image / 多 bank
    # fwupd 的 Flags 字段含 'dual-image' 时表示双 bank
    DUAL_BANK_CAPABLE="$(echo "${DEVICES_JSON}" | jq -r '
        [.devices[]? | select((.Flags // []) | any(. == "dual-image" or . == "dual-image:" )) ] | length > 0
    ' 2>/dev/null || echo "false")"
    # 厂商可恢复：检查是否有 Vendor Recovery flag 或 md-recovery
    VENDOR_RECOVERABLE="$(echo "${DEVICES_JSON}" | jq -r '
        [.devices[]? | select((.Flags // []) | any(. | tostring | test("recovery"; "i")) ) ] | length > 0
    ' 2>/dev/null || echo "false")"
    # 是否有待应用更新
    HAS_UPDATES="$(echo "${DEVICES_JSON}" | jq -r '
        [.devices[]? | select((.Flags // []) | any(. | tostring | test("updatable"; "i")) ) ] | length > 0
    ' 2>/dev/null || echo "false")"
fi

# ── hardware_class heuristic（dry-run 或 fwupdmgr 不可用时）──────────────────
# 已知的固件更新能力表（可扩展）— 不硬编码设备路径，只映射 hardware_class → 能力
hw_class_heuristic() {
    local hw="$1"
    case "${hw}" in
        generic|qemu*|virtual*)
            # 虚拟/通用硬件：通常无固件更新需求
            echo "auto_atomic"
            ;;
        rpi5|rpi-*)
            # Raspberry Pi：bootloader 在 EEPROM，双 bank + 厂商 recovery 工具
            echo "auto_atomic"
            ;;
        vendor-x-*|intel-nuc-*|amd-*)
            # 主流 x86 厂商机：通常双 bank（fwupd 支持）
            echo "guided_atomic"
            ;;
        embedded-*|iot-*|custom-board-*)
            # 嵌入式定制板：单 bank 风险高，需手动确认
            echo "manual_only"
            ;;
        *)
            # 未知 hardware_class：保守 manual_only
            echo "manual_only"
            ;;
    esac
}

# ── 决策策略 ─────────────────────────────────────────────────────────────────
POLICY="manual_only"
REASON=""

if [[ "${DRY_RUN}" -eq 1 ]]; then
    POLICY="$(hw_class_heuristic "${HARDWARE_CLASS}")"
    REASON="dry-run: heuristic from hardware_class=${HARDWARE_CLASS}"
elif [[ "${FWUPDMGR_AVAILABLE}" -eq 0 ]]; then
    POLICY="$(hw_class_heuristic "${HARDWARE_CLASS}")"
    REASON="fwupdmgr unavailable; heuristic from hardware_class=${HARDWARE_CLASS}"
elif [[ "${DUAL_BANK_CAPABLE}" == "true" && "${VENDOR_RECOVERABLE}" == "true" ]]; then
    POLICY="auto_atomic"
    REASON="dual-bank capable + vendor-recoverable (fwupd flags)"
elif [[ "${DUAL_BANK_CAPABLE}" == "true" ]]; then
    POLICY="guided_atomic"
    REASON="dual-bank capable but no vendor recovery flag; require user confirm"
else
    POLICY="$(hw_class_heuristic "${HARDWARE_CLASS}")"
    REASON="single-bank or unknown; fallback heuristic from hardware_class=${HARDWARE_CLASS}"
fi

# 策略 → 自动提交门决策
AUTO_COMMIT="false"
REQUIRES_UI_CONFIRM="false"
REQUIRES_MANUAL_REBOOT="false"
case "${POLICY}" in
    auto_atomic)
        AUTO_COMMIT="true"
        REQUIRES_UI_CONFIRM="false"
        REQUIRES_MANUAL_REBOOT="false"
        ;;
    guided_atomic)
        AUTO_COMMIT="false"
        REQUIRES_UI_CONFIRM="true"
        REQUIRES_MANUAL_REBOOT="false"
        ;;
    manual_only)
        AUTO_COMMIT="false"
        REQUIRES_UI_CONFIRM="true"
        REQUIRES_MANUAL_REBOOT="true"
        ;;
    unsupported)
        AUTO_COMMIT="false"
        REQUIRES_UI_CONFIRM="false"
        REQUIRES_MANUAL_REBOOT="false"
        ;;
esac

agentos_log_ok "firmware_policy_decision" \
    "policy=${POLICY} dual_bank=${DUAL_BANK_CAPABLE} vendor_recovery=${VENDOR_RECOVERABLE} auto_commit=${AUTO_COMMIT} ui_confirm=${REQUIRES_UI_CONFIRM}"

# ── 输出策略 JSON ─────────────────────────────────────────────────────────────
python3 - "${OUTPUT:-/dev/stdout}" "${HARDWARE_CLASS}" "${POLICY}" "${REASON}" \
    "${FWUPDMGR_AVAILABLE}" "${DEVICE_COUNT}" "${DUAL_BANK_CAPABLE}" \
    "${VENDOR_RECOVERABLE}" "${HAS_UPDATES}" "${AUTO_COMMIT}" \
    "${REQUIRES_UI_CONFIRM}" "${REQUIRES_MANUAL_REBOOT}" "${POLICY_TS}" <<'PY'
import json, sys
(out, hw, policy, reason, fwupd_ok, dev_count, dual, vendor, has_upd,
 auto_commit, ui_confirm, manual_reboot, ts) = sys.argv[1:]
report = {
    "schema": "agentos.firmware_update_policy/v1",
    "timestamp": ts,
    "hardware_class": hw,
    "policy": policy,
    "reason": reason,
    "fwupdmgr_available": fwupd_ok == "1",
    "device_count": int(dev_count) if dev_count.isdigit() else 0,
    "capabilities": {
        "dual_bank": dual == "true",
        "vendor_recoverable": vendor == "true",
        "has_updatable_devices": has_upd == "true",
    },
    "commit_gate": {
        "auto_commit": auto_commit == "true",
        "requires_ui_confirm": ui_confirm == "true",
        "requires_manual_reboot": manual_reboot == "true",
    },
    "description": {
        "auto_atomic":   "双 bank + 厂商可恢复：允许一次重启自动事务（固件 + rootfs 同事务）",
        "guided_atomic": "双 bank 但无厂商恢复：需 UI/CLI 确认后应用，不自动提交",
        "manual_only":   "单 bank 或高风险：必须 UI/CLI 明示，手动执行 + 重启确认",
        "unsupported":   "fwupdmgr 不可用或硬件不支持固件更新",
    }.get(policy, "unknown policy"),
}
target = out if out != "/dev/stdout" else "/dev/stdout"
if target == "/dev/stdout":
    print(json.dumps(report, indent=2, sort_keys=True))
else:
    with open(target, "w") as f:
        json.dump(report, f, indent=2, sort_keys=True)
    print(f"OK: wrote {target}")
PY

agentos_log_ok "firmware_policy_complete" \
    "hardware_class=${HARDWARE_CLASS} policy=${POLICY} auto_commit=${AUTO_COMMIT} receipt=${OUTPUT:-stdout}"

exit "${AGENTOS_EXIT_OK}"
