#!/usr/bin/env bash
# ═════════════════════════════════════════════════════════════════════════
# DEPRECATED (v2.2 · 2026-07-26)
# RAUC 槽位管理方案已废弃，改单槽位 + btrfs 快照 + recovery 分区。
# 本文件保留仅为考古/回滚参考，新发版/MR 不得在新代码路径中引用。
# 详见 docs/DESIGN-reinstall-upgrade-v2-single-slot-snapshot.md
# ═════════════════════════════════════════════════════════════════════════
# AgentOS X — Secure Boot 链配置（shell 池脚本）
#
# 检查 UEFI Secure Boot 状态，并配置 AgentOS MOK (Machine Owner Key) 链：
#   1. mokutil --sb-state 查询 Secure Boot 是否启用
#   2. 若启用：验证 kernel/initramfs/EFI bootloader 已签名（sbverify / pesign）
#   3. 注册 AgentOS MOK key（mokutil --import，需用户在下次重启确认）
#   4. 输出 Secure Boot status report（JSON）
#
# Secure Boot 信任链（与 RAUC X.509 内层签名独立）：
#   - Platform Key (PK) + Key Exchange Key (KEK)：厂方或用户自管
#   - MOK (Machine Owner Key)：AgentOS 自签，由 mokutil 注册到 MOK list
#   - kernel/initramfs/GRUB EFI：用 MOK 私钥签名（sbverify 验证）
#   - RAUC bundle：用 RAUC X.509 签名（独立信任链，不依赖 Secure Boot）
#
# 契约：
#   - 顶部 MUST source deploy/lib/agentos-common.sh
#   - 不硬编码路径/key 文件，均通过参数注入
#   - 退出码使用 AGENTOS_EXIT_* 常量
#   - 结构化日志走 agentos_log_*
#
# 用法：
#   secure-boot-profile.sh \
#     --action status|verify|import \
#     --mok-key <mok.der> \
#     [--mok-enroll-password <pw>] \
#     [--kernel <vmlinuz>] \
#     [--initramfs <initrd.img>] \
#     [--efi-loader <BOOTX64.EFI>] \
#     [--output <report.json>]
set -euo pipefail

source "$(dirname "$0")/../lib/agentos-common.sh"

# ── 参数解析 ─────────────────────────────────────────────────────────────────
ACTION=""
MOK_KEY=""
MOK_ENROLL_PASSWORD=""
KERNEL=""
INITRAMFS=""
EFI_LOADER=""
OUTPUT=""

usage() {
    cat >&2 <<USAGE
Usage: secure-boot-profile.sh --action status|verify|import \\
  --mok-key <mok.der> \\
  [--mok-enroll-password <pw>] \\
  [--kernel <vmlinuz>] [--initramfs <initrd.img>] \\
  [--efi-loader <BOOTX64.EFI>] \\
  [--output <report.json>]

Required:
  --action    status | verify | import
  --mok-key   MOK public cert (.der) for verify/import; status can omit

Action-specific:
  status:  query Secure Boot state (mokutil --sb-state), no key needed
  verify:  verify kernel/initramfs/EFI signed by MOK (requires --mok-key + artifacts)
  import:  enroll MOK into MOK list (mokutil --import; requires reboot to confirm)

Optional:
  --mok-enroll-password   password for mokutil --import enrollment (interactive if omitted)
  --kernel                kernel image to verify
  --initramfs             initramfs image to verify
  --efi-loader            EFI bootloader to verify
  --output                output JSON report path
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --action)               ACTION="$2"; shift 2;;
        --mok-key)              MOK_KEY="$2"; shift 2;;
        --mok-enroll-password)  MOK_ENROLL_PASSWORD="$2"; shift 2;;
        --kernel)               KERNEL="$2"; shift 2;;
        --initramfs)            INITRAMFS="$2"; shift 2;;
        --efi-loader)           EFI_LOADER="$2"; shift 2;;
        --output)               OUTPUT="$2"; shift 2;;
        -h|--help)              usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "secure_boot_arg" "unknown argument: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

require_arg() {
    local name="$1" val="$2"
    if [[ -z "${val}" ]]; then
        agentos_log_error "secure_boot_arg" "missing required argument: --${name}"
        usage
        exit "${AGENTOS_EXIT_UNKNOWN}"
    fi
}
require_arg "action" "${ACTION}"

die() {
    agentos_log_error "secure_boot" "$*"
    exit "${AGENTOS_EXIT_SECURITY}"
}

case "${ACTION}" in
    status|verify|import) ;;
    *)
        die "action must be status|verify|import, got: ${ACTION}"
        ;;
esac

# status 模式不需要 mok-key；verify/import 需要
if [[ "${ACTION}" != "status" ]]; then
    require_arg "mok-key" "${MOK_KEY}"
    if [[ ! -f "${MOK_KEY}" ]]; then
        die "MOK key not found: ${MOK_KEY}"
    fi
fi

# mokutil 可用性检查（所有 action 都需要）
if ! command -v mokutil >/dev/null 2>&1; then
    agentos_log_warn "secure_boot" "mokutil not found; Secure Boot inspection limited"
    MOKUTIL_AVAILABLE=0
else
    MOKUTIL_AVAILABLE=1
fi

REPORT_TS="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
agentos_log_info "secure_boot_start" "action=${ACTION} mokutil=${MOKUTIL_AVAILABLE}"

# ── action: status ──────────────────────────────────────────────────────────
do_status() {
    local sb_state="unknown"
    local sb_enabled="false"
    if [[ "${MOKUTIL_AVAILABLE}" -eq 1 ]]; then
        sb_state="$(mokutil --sb-state 2>/dev/null | head -1 || echo "unknown")"
        if echo "${sb_state}" | grep -qi 'enabled'; then
            sb_enabled="true"
        fi
    fi

    # 列出已注册 MOK（若可读）
    local mok_list=""
    if [[ "${MOKUTIL_AVAILABLE}" -eq 1 ]]; then
        mok_list="$(mokutil --list-enrolled 2>/dev/null | grep -E 'Subject:|Fingerprint:' || echo "")"
    fi

    python3 - "${OUTPUT:-/dev/stdout}" "${sb_state}" "${sb_enabled}" "${MOKUTIL_AVAILABLE}" "${mok_list}" "${REPORT_TS}" <<'PY'
import json, sys
(out, state, enabled, mokutil_ok, mok_list, ts) = sys.argv[1:]
report = {
    "schema": "agentos.secure_boot_report/v1",
    "timestamp": ts,
    "action": "status",
    "secure_boot_state": state,
    "secure_boot_enabled": enabled == "true",
    "mokutil_available": mokutil_ok == "1",
    "enrolled_mok_summary": mok_list.strip() if mok_list else "",
}
target = out if out != "/dev/stdout" else "/dev/stdout"
if target == "/dev/stdout":
    print(json.dumps(report, indent=2, sort_keys=True))
else:
    with open(target, "w") as f:
        json.dump(report, f, indent=2, sort_keys=True)
    print(f"OK: wrote {target}")
PY
    agentos_log_ok "secure_boot_status" "sb=${sb_state} enabled=${sb_enabled} mokutil=${MOKUTIL_AVAILABLE}"
}

# ── action: verify ──────────────────────────────────────────────────────────
do_verify() {
    local sb_state="unknown"
    if [[ "${MOKUTIL_AVAILABLE}" -eq 1 ]]; then
        sb_state="$(mokutil --sb-state 2>/dev/null | head -1 || echo "unknown")"
    fi
    local sb_enabled="false"
    if echo "${sb_state}" | grep -qi 'enabled'; then
        sb_enabled="true"
    fi

    # 若 Secure Boot 未启用，verify 为 informational（不强制签名）
    if [[ "${sb_enabled}" == "false" ]]; then
        agentos_log_warn "secure_boot_verify" \
            "Secure Boot disabled; signature verification is informational only"
    fi

    # sbverify / pesign 验证签名
    local verify_tool=""
    if command -v sbverify >/dev/null 2>&1; then
        verify_tool="sbverify"
    elif command -v pesign >/dev/null 2>&1; then
        verify_tool="pesign"
    fi

    local kernel_ok="skipped"
    local initramfs_ok="skipped"
    local efi_ok="skipped"

    verify_artifact() {
        local artifact="$1" label="$2"
        if [[ -z "${artifact}" ]]; then
            echo "skipped"
            return
        fi
        if [[ ! -f "${artifact}" ]]; then
            agentos_log_warn "secure_boot_verify" "${label} not found: ${artifact}"
            echo "missing"
            return
        fi
        if [[ -z "${verify_tool}" ]]; then
            agentos_log_warn "secure_boot_verify" "no sbverify/pesign; cannot verify ${label}"
            echo "no_tool"
            return
        fi
        if [[ "${verify_tool}" == "sbverify" ]]; then
            if sbverify --cert "${MOK_KEY}" "${artifact}" >/dev/null 2>&1; then
                agentos_log_ok "secure_boot_verify" "${label} signature OK (${artifact})"
                echo "verified"
            else
                agentos_log_error "secure_boot_verify" "${label} signature FAIL (${artifact})"
                echo "failed"
            fi
        else
            # pesign 验证（-S 显示签名）
            if pesign -S -i "${artifact}" 2>/dev/null | grep -qi 'signature'; then
                echo "signed"
            else
                echo "unsigned"
            fi
        fi
    }

    kernel_ok="$(verify_artifact "${KERNEL}" "kernel")"
    initramfs_ok="$(verify_artifact "${INITRAMFS}" "initramfs")"
    efi_ok="$(verify_artifact "${EFI_LOADER}" "efi-loader")"

    python3 - "${OUTPUT:-/dev/stdout}" "${sb_state}" "${sb_enabled}" "${MOKUTIL_AVAILABLE}" \
        "${kernel_ok}" "${initramfs_ok}" "${efi_ok}" "${verify_tool:-none}" "${REPORT_TS}" <<'PY'
import json, sys
(out, state, enabled, mokutil_ok, k_ok, i_ok, e_ok, tool, ts) = sys.argv[1:]
report = {
    "schema": "agentos.secure_boot_report/v1",
    "timestamp": ts,
    "action": "verify",
    "secure_boot_state": state,
    "secure_boot_enabled": enabled == "true",
    "mokutil_available": mokutil_ok == "1",
    "verify_tool": tool,
    "artifacts": {
        "kernel":    {"path": "", "status": k_ok},
        "initramfs": {"path": "", "status": i_ok},
        "efi_loader":{"path": "", "status": e_ok},
    },
}
target = out if out != "/dev/stdout" else "/dev/stdout"
if target == "/dev/stdout":
    print(json.dumps(report, indent=2, sort_keys=True))
else:
    with open(target, "w") as f:
        json.dump(report, f, indent=2, sort_keys=True)
    print(f"OK: wrote {target}")
PY

    # Secure Boot 启用时，签名失败 = 安全风险 → 非零退出
    if [[ "${sb_enabled}" == "true" ]]; then
        if [[ "${kernel_ok}" == "failed" || "${efi_ok}" == "failed" ]]; then
            die "Secure Boot enabled but artifact signature verification failed"
        fi
    fi
}

# ── action: import ──────────────────────────────────────────────────────────
do_import() {
    if [[ "${MOKUTIL_AVAILABLE}" -eq 0 ]]; then
        die "mokutil not available; cannot import MOK"
    fi
    # mokutil --import 需要密码（用户在下次重启时确认 enrollment）
    # 此处不交互；若提供 password 则通过 stdin 传入
    local import_ok="false"
    if [[ -n "${MOK_ENROLL_PASSWORD}" ]]; then
        # 通过 stdin 传密码（mokutil 会读两次）
        if printf '%s\n%s\n' "${MOK_ENROLL_PASSWORD}" "${MOK_ENROLL_PASSWORD}" | \
            mokutil --import "${MOK_KEY}" >/dev/null 2>&1; then
            import_ok="true"
        fi
    else
        # 无密码：提示需交互（不在脚本中阻塞）
        agentos_log_warn "secure_boot_import" \
            "no --mok-enroll-password; mokutil --import needs interactive password (enqueue pending)"
        # 仍尝试 import（会交互提示密码）— 但在非 TTY 环境会失败
        if mokutil --import "${MOK_KEY}" >/dev/null 2>&1; then
            import_ok="true"
        fi
    fi

    local pending_reboot="true"
    if [[ "${import_ok}" == "true" ]]; then
        agentos_log_ok "secure_boot_import" \
            "MOK enqueued; reboot required to confirm enrollment (${MOK_KEY})"
    else
        agentos_log_warn "secure_boot_import" \
            "mokutil --import failed (may require interactive TTY); manual enrollment needed"
    fi

    python3 - "${OUTPUT:-/dev/stdout}" "${MOK_KEY}" "${import_ok}" "${pending_reboot}" "${REPORT_TS}" <<'PY'
import json, sys
(out, mok_key, import_ok, pending, ts) = sys.argv[1:]
report = {
    "schema": "agentos.secure_boot_report/v1",
    "timestamp": ts,
    "action": "import",
    "mok_key": mok_key,
    "import_enqueued": import_ok == "true",
    "pending_reboot": pending == "true",
}
target = out if out != "/dev/stdout" else "/dev/stdout"
if target == "/dev/stdout":
    print(json.dumps(report, indent=2, sort_keys=True))
else:
    with open(target, "w") as f:
        json.dump(report, f, indent=2, sort_keys=True)
    print(f"OK: wrote {target}")
PY
}

# ── 派发 ─────────────────────────────────────────────────────────────────────
case "${ACTION}" in
    status) do_status ;;
    verify) do_verify ;;
    import) do_import ;;
esac

agentos_log_ok "secure_boot_complete" "action=${ACTION} mok_key=${MOK_KEY:-none}"

exit "${AGENTOS_EXIT_OK}"
