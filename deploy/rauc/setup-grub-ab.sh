#!/usr/bin/env bash
# ═════════════════════════════════════════════════════════════════════════
# DEPRECATED (v2.2 · 2026-07-26)
# A/B 槽位 GRUB 切换方案已废弃，改单槽位 + btrfs 快照 + recovery 分区。
# 当前真源 = grub-single.cfg.tmpl；本文件保留仅为考古/回滚参考。
# Legacy RAUC helper. Current path is single-slot + recovery.
# ═════════════════════════════════════════════════════════════════════════
# AgentOS X — GRUB A/B slot 切换配置（shell 池脚本）
#
# 配置 GRUB environment variables 实现 A/B slot 切换：
#   - boot_attempts_remaining_a / _b：剩余引导尝试次数（每次引导递减）
#   - slot_status_a / _b：good | pending | bad | empty
#   - default：当前 active slot（A | B | recovery）
#
# A/B 切换状态机（与 agentos-boot-commit.service 协同）：
#   1. RAUC 写新 image 到 inactive slot → slot_status=pending, attempts=N
#   2. grub-editenv set default=<inactive> → 下次引导切到新 slot
#   3. 引导时 GRUB 递减 attempts；agentos-boot-commit 在健康门禁全过后：
#      - mark slot good（slot_status=good, attempts 重置）
#   4. 若 attempts 降到 0 仍未 mark good → GRUB 自动 rollback 到另一 good slot
#
# 原子操作契约：
#   - 先写临时 grubenv 文件，验证格式后 rename 到目标（避免半写状态）
#   - grub-editenv 自身是原子写，但本脚本额外做 temp+rename 兜底
#
# 契约：
#   - 顶部 MUST source deploy/lib/agentos-common.sh
#   - 不硬编码路径/版本，均通过参数注入
#   - 退出码使用 AGENTOS_EXIT_* 常量
#   - 结构化日志走 agentos_log_*
#
# 用法：
#   setup-grub-ab.sh \
#     --grubenv <path/to/grubenv> \
#     --active-slot <A|B> \
#     --boot-attempts <N> \
#     [--slot-a-status <good|pending|bad|empty>] \
#     [--slot-b-status <good|pending|bad|empty>] \
#     [--slot-a-attempts <N>] \
#     [--slot-b-attempts <N>] \
#     [--version <version>] \
#     [--timeout <sec>] \
#     [--render-grub-cfg <grub.cfg.tmpl>:<output.grub.cfg>]
set -euo pipefail

source "$(dirname "$0")/../lib/agentos-common.sh"

SELF_DIR="$(cd "$(dirname "$0")" && pwd)"

# ── 参数解析 ─────────────────────────────────────────────────────────────────
GRUBENV=""
ACTIVE_SLOT=""
BOOT_ATTEMPTS=""
SLOT_A_STATUS=""
SLOT_B_STATUS=""
SLOT_A_ATTEMPTS=""
SLOT_B_ATTEMPTS=""
VERSION=""
TIMEOUT=""
RENDER_GRUB_CFG=""

usage() {
    cat >&2 <<USAGE
Usage: setup-grub-ab.sh --grubenv <path> --active-slot <A|B> --boot-attempts <N> \\
  [--slot-a-status <status>] [--slot-b-status <status>] \\
  [--slot-a-attempts <N>] [--slot-b-attempts <N>] \\
  [--version <version>] [--timeout <sec>] \\
  [--render-grub-cfg <template.tmpl>:<output.cfg>]

Required:
  --grubenv         path to grubenv file (will create if absent)
  --active-slot     A | B (the slot to set as default)
  --boot-attempts   default boot attempts remaining for newly-active slot

Optional:
  --slot-a-status   good | pending | bad | empty (default: keep existing or good)
  --slot-b-status   good | pending | bad | empty
  --slot-a-attempts override attempts for slot A
  --slot-b-attempts override attempts for slot B
  --version         AgentOS version string (written to grubenv)
  --timeout         GRUB menu timeout in seconds
  --render-grub-cfg template:output — render grub.cfg from grub-slot.cfg.tmpl
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --grubenv)          GRUBENV="$2"; shift 2;;
        --active-slot)      ACTIVE_SLOT="$2"; shift 2;;
        --boot-attempts)    BOOT_ATTEMPTS="$2"; shift 2;;
        --slot-a-status)    SLOT_A_STATUS="$2"; shift 2;;
        --slot-b-status)    SLOT_B_STATUS="$2"; shift 2;;
        --slot-a-attempts)  SLOT_A_ATTEMPTS="$2"; shift 2;;
        --slot-b-attempts)  SLOT_B_ATTEMPTS="$2"; shift 2;;
        --version)          VERSION="$2"; shift 2;;
        --timeout)          TIMEOUT="$2"; shift 2;;
        --render-grub-cfg)  RENDER_GRUB_CFG="$2"; shift 2;;
        -h|--help)          usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "setup_grub_ab_arg" "unknown argument: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

require_arg() {
    local name="$1" val="$2"
    if [[ -z "${val}" ]]; then
        agentos_log_error "setup_grub_ab_arg" "missing required argument: --${name}"
        usage
        exit "${AGENTOS_EXIT_UNKNOWN}"
    fi
}
require_arg "grubenv"       "${GRUBENV}"
require_arg "active-slot"   "${ACTIVE_SLOT}"
require_arg "boot-attempts" "${BOOT_ATTEMPTS}"

die() {
    agentos_log_error "setup_grub_ab" "$*"
    exit "${AGENTOS_EXIT_BOOTLOADER}"
}

# 校验 slot
case "${ACTIVE_SLOT}" in
    A|B) ;;
    *) die "active-slot must be A or B, got: ${ACTIVE_SLOT}";;
esac

# 校验 attempts 为正整数
if ! [[ "${BOOT_ATTEMPTS}" =~ ^[0-9]+$ ]]; then
    die "boot-attempts must be non-negative integer, got: ${BOOT_ATTEMPTS}"
fi

# 校验 status 值
validate_status() {
    local val="$1" name="$2"
    if [[ -n "${val}" ]]; then
        case "${val}" in
            good|pending|bad|empty) ;;
            *) die "${name} must be good|pending|bad|empty, got: ${val}";;
        esac
    fi
}
validate_status "${SLOT_A_STATUS}" "--slot-a-status"
validate_status "${SLOT_B_STATUS}" "--slot-b-status"

# 校验 timeout
if [[ -n "${TIMEOUT}" ]] && ! [[ "${TIMEOUT}" =~ ^[0-9]+$ ]]; then
    die "timeout must be non-negative integer, got: ${TIMEOUT}"
fi

if ! command -v grub-editenv >/dev/null 2>&1; then
    die "grub-editenv not found; required for A/B slot switching"
fi

agentos_log_info "setup_grub_ab_start" \
    "grubenv=${GRUBENV} active=${ACTIVE_SLOT} attempts=${BOOT_ATTEMPTS} a_status=${SLOT_A_STATUS:-keep} b_status=${SLOT_B_STATUS:-keep}"

# ── 原子写 grubenv（temp + rename 兜底）──────────────────────────────────────
# grub-editenv 自身是原子写，但若 grubenv 不存在需先 create
GRUBENV_DIR="$(dirname "${GRUBENV}")"
mkdir -p "${GRUBENV_DIR}"

# 若 grubenv 不存在，先 create（写到临时文件再 rename，避免半写）
if [[ ! -f "${GRUBENV}" ]]; then
    TMP_GRUBENV="$(mktemp -t agentos-grubenv.XXXXXX)"
    grub-editenv "${TMP_GRUBENV}" create 2>/dev/null || {
        rm -f "${TMP_GRUBENV}"
        die "grub-editenv create failed"
    }
    # 验证临时文件可读
    if ! grub-editenv "${TMP_GRUBENV}" list >/dev/null 2>&1; then
        rm -f "${TMP_GRUBENV}"
        die "temp grubenv verification failed (list)"
    fi
    mv -f "${TMP_GRUBENV}" "${GRUBENV}"
    agentos_log_ok "setup_grub_ab_init" "grubenv created at ${GRUBENV}"
fi

# ── 设置 grubenv 变量 ────────────────────────────────────────────────────────
# default = active slot
grub-editenv "${GRUBENV}" set default="${ACTIVE_SLOT}" 2>/dev/null || \
    die "grub-editenv set default=${ACTIVE_SLOT} failed"

# timeout（可选）
if [[ -n "${TIMEOUT}" ]]; then
    grub-editenv "${GRUBENV}" set timeout="${TIMEOUT}" 2>/dev/null || true
fi

# version（可选）
if [[ -n "${VERSION}" ]]; then
    grub-editenv "${GRUBENV}" set agentos_version="${VERSION}" 2>/dev/null || true
fi

# slot status + attempts
# 默认：active slot = pending（待 boot-commit 确认 good），inactive 保持或 good
if [[ -z "${SLOT_A_STATUS}" ]]; then
    if [[ "${ACTIVE_SLOT}" == "A" ]]; then
        SLOT_A_STATUS="pending"
    else
        SLOT_A_STATUS="good"
    fi
fi
if [[ -z "${SLOT_B_STATUS}" ]]; then
    if [[ "${ACTIVE_SLOT}" == "B" ]]; then
        SLOT_B_STATUS="pending"
    else
        SLOT_B_STATUS="good"
    fi
fi

# attempts：active slot 用 --boot-attempts（除非 override），inactive 用 0 或 override
if [[ -z "${SLOT_A_ATTEMPTS}" ]]; then
    if [[ "${ACTIVE_SLOT}" == "A" ]]; then
        SLOT_A_ATTEMPTS="${BOOT_ATTEMPTS}"
    else
        SLOT_A_ATTEMPTS="0"
    fi
fi
if [[ -z "${SLOT_B_ATTEMPTS}" ]]; then
    if [[ "${ACTIVE_SLOT}" == "B" ]]; then
        SLOT_B_ATTEMPTS="${BOOT_ATTEMPTS}"
    else
        SLOT_B_ATTEMPTS="0"
    fi
fi

grub-editenv "${GRUBENV}" set slot_status_a="${SLOT_A_STATUS}" 2>/dev/null || true
grub-editenv "${GRUBENV}" set slot_status_b="${SLOT_B_STATUS}" 2>/dev/null || true
grub-editenv "${GRUBENV}" set boot_attempts_remaining_a="${SLOT_A_ATTEMPTS}" 2>/dev/null || true
grub-editenv "${GRUBENV}" set boot_attempts_remaining_b="${SLOT_B_ATTEMPTS}" 2>/dev/null || true

agentos_log_ok "setup_grub_ab_grubenv" \
    "default=${ACTIVE_SLOT} slot_a=${SLOT_A_STATUS}/${SLOT_A_ATTEMPTS} slot_b=${SLOT_B_STATUS}/${SLOT_B_ATTEMPTS}"

# ── 可选：渲染 grub.cfg（从模板）──────────────────────────────────────────────
if [[ -n "${RENDER_GRUB_CFG}" ]]; then
    TMPL="${RENDER_GRUB_CFG%%:*}"
    OUTPUT_CFG="${RENDER_GRUB_CFG#*:}"
    if [[ "${TMPL}" == "${OUTPUT_CFG}" ]] || [[ -z "${OUTPUT_CFG}" ]]; then
        die "--render-grub-cfg format must be <template.tmpl>:<output.cfg>"
    fi
    if [[ ! -f "${TMPL}" ]]; then
        die "grub.cfg template not found: ${TMPL}"
    fi

    # 从 grubenv 读取当前值用于渲染
    SAVED_ENTRY="$(grub-editenv "${GRUBENV}" list 2>/dev/null | awk -F= '/^default=/{print $2}' || echo "${ACTIVE_SLOT}")"
    ATTEMPTS_A="$(grub-editenv "${GRUBENV}" list 2>/dev/null | awk -F= '/^boot_attempts_remaining_a=/{print $2}' || echo "${SLOT_A_ATTEMPTS}")"
    ATTEMPTS_B="$(grub-editenv "${GRUBENV}" list 2>/dev/null | awk -F= '/^boot_attempts_remaining_b=/{print $2}' || echo "${SLOT_B_ATTEMPTS}")"
    GRUB_TIMEOUT="$(grub-editenv "${GRUBENV}" list 2>/dev/null | awk -F= '/^timeout=/{print $2}' || echo "${TIMEOUT:-5}")"
    AGENTOS_VER="$(grub-editenv "${GRUBENV}" list 2>/dev/null | awk -F= '/^agentos_version=/{print $2}' || echo "${VERSION:-unknown}")"

    # rootfs UUID 由调用方通过环境变量注入（不在此处 blkid，避免依赖设备路径）
    ROOTFS_A_UUID="${AGENTOS_ROOTFS_A_UUID:-}"
    ROOTFS_B_UUID="${AGENTOS_ROOTFS_B_UUID:-}"
    RECOVERY_UUID="${AGENTOS_RECOVERY_UUID:-}"
    KERNEL_VERSION="${AGENTOS_KERNEL_VERSION:-}"
    KERNEL_CMDLINE="${AGENTOS_KERNEL_CMDLINE:-quiet splash}"

    if [[ -z "${ROOTFS_A_UUID}" || -z "${ROOTFS_B_UUID}" || -z "${KERNEL_VERSION}" ]]; then
        agentos_log_warn "setup_grub_ab_render" \
            "ROOTFS_A_UUID/ROOTFS_B_UUID/KERNEL_VERSION not set in env; rendering with placeholders"
    fi

    # 原子写：temp + rename
    TMP_CFG="$(mktemp -t agentos-grub-cfg.XXXXXX)"
    python3 - "${TMPL}" "${TMP_CFG}" \
        "${SAVED_ENTRY}" "${AGENTOS_VER}" "${KERNEL_VERSION}" \
        "${ROOTFS_A_UUID}" "${ROOTFS_B_UUID}" "${RECOVERY_UUID}" \
        "${KERNEL_CMDLINE}" "${ATTEMPTS_A}" "${ATTEMPTS_B}" "${GRUB_TIMEOUT}" <<'PY'
import sys
(tmpl, out, saved_entry, version, kver,
 ua, ub, urec, cmdline, att_a, att_b, timeout) = sys.argv[1:]
with open(tmpl) as f:
    s = f.read()
mapping = {
    "${saved_entry}":      saved_entry,
    "${version}":          version,
    "${kernel_version}":   kver,
    "${rootfs_a_uuid}":    ua,
    "${rootfs_b_uuid}":    ub,
    "${recovery_uuid}":    urec,
    "${kernel_cmdline}":   cmdline,
    "${boot_attempts_a}":  att_a,
    "${boot_attempts_b}":  att_b,
    "${boot_timeout}":     timeout,
}
for k, v in mapping.items():
    s = s.replace(k, v)
with open(out, "w") as f:
    f.write(s)
print(f"OK: rendered {out}")
PY
    if [[ ! -s "${TMP_CFG}" ]]; then
        rm -f "${TMP_CFG}"
        die "grub.cfg render produced empty file"
    fi
    # 验证渲染结果含 menuentry（基本 sanity）
    if ! grep -q 'menuentry' "${TMP_CFG}" 2>/dev/null; then
        rm -f "${TMP_CFG}"
        die "rendered grub.cfg has no menuentry (sanity check failed)"
    fi
    OUTPUT_DIR="$(cd "$(dirname "${OUTPUT_CFG}")" && pwd)"
    OUTPUT_BASE="$(basename "${OUTPUT_CFG}")"
    mkdir -p "${OUTPUT_DIR}"
    mv -f "${TMP_CFG}" "${OUTPUT_DIR}/${OUTPUT_BASE}"
    agentos_log_ok "setup_grub_ab_render" "grub.cfg rendered → ${OUTPUT_DIR}/${OUTPUT_BASE}"
fi

# ── 输出 receipt ─────────────────────────────────────────────────────────────
RECEIPT_PATH="$(pwd)/setup-grub-ab.receipt.json"
SETUP_TS="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
python3 - "${RECEIPT_PATH}" "${GRUBENV}" "${ACTIVE_SLOT}" \
    "${SLOT_A_STATUS}" "${SLOT_A_ATTEMPTS}" \
    "${SLOT_B_STATUS}" "${SLOT_B_ATTEMPTS}" \
    "${TIMEOUT:-}" "${VERSION:-}" "${SETUP_TS}" <<'PY'
import json, sys
(out, grubenv, active, sa, aa, sb, ab, timeout, version, ts) = sys.argv[1:]
receipt = {
    "schema": "agentos.setup_grub_ab_receipt/v1",
    "timestamp": ts,
    "grubenv_path": grubenv,
    "active_slot": active,
    "slot_a": {"status": sa, "attempts_remaining": int(aa)},
    "slot_b": {"status": sb, "attempts_remaining": int(ab)},
}
if timeout:
    receipt["timeout"] = int(timeout)
if version:
    receipt["version"] = version
with open(out, "w") as f:
    json.dump(receipt, f, indent=2, sort_keys=True)
print(f"OK: wrote {out}")
PY

agentos_log_ok "setup_grub_ab_complete" \
    "grubenv=${GRUBENV} active=${ACTIVE_SLOT} a=${SLOT_A_STATUS}/${SLOT_A_ATTEMPTS} b=${SLOT_B_STATUS}/${SLOT_B_ATTEMPTS} receipt=${RECEIPT_PATH}"

exit "${AGENTOS_EXIT_OK}"
