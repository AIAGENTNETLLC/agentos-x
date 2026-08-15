#!/usr/bin/env bash
# ═════════════════════════════════════════════════════════════════════════
# DEPRECATED (v2.2 · 2026-07-26)
# RAUC 槽位管理方案已废弃，改单槽位 + btrfs 快照 + recovery 分区。
# 本文件保留仅为考古/回滚参考，新发版/MR 不得在新代码路径中引用。
# Legacy RAUC helper. Current path is single-slot + recovery.
# ═════════════════════════════════════════════════════════════════════════
# AgentOS X — RAUC system.conf 生成器（shell 池脚本）
#
# 生成目标设备的 RAUC system.conf：声明 A/B rootfs slot + 可选 recovery slot +
# keyring（指向设备 trust store 中的 rauc-ca.pem）。
#
# system.conf [system].compatible 与 bundle manifest [update].compatible 严格
# 一致（agentos-x-${edition}-${arch}-${hardware_class}），RAUC 据此拒绝不兼容
# bundle（外层 Ed25519 channel manifest 验签之外的镜像侧第二道兼容性闸）。
#
# 契约：
#   - 顶部 MUST source deploy/lib/agentos-common.sh
#   - 不硬编码路径/版本/分区大小，均通过参数注入
#   - 退出码使用 AGENTOS_EXIT_* 常量（对齐 agentos-update-core::UpdateErrorCode）
#   - 结构化日志走 agentos_log_*
#
# 用法：
#   generate-system-conf.sh \
#     --output <system.conf> \
#     --edition desktop|server \
#     --arch amd64|arm64 \
#     --hardware-class <profile> \
#     --slot-a-device <dev> \
#     --slot-b-device <dev> \
#     --bootloader grub|uboot \
#     --trust-store-dir <dir> \
#     [--recovery-device <dev>]
set -euo pipefail

source "$(dirname "$0")/../lib/agentos-common.sh"

# ── 参数解析 ─────────────────────────────────────────────────────────────────
OUTPUT=""
EDITION=""
ARCH=""
HARDWARE_CLASS=""
SLOT_A_DEVICE=""
SLOT_B_DEVICE=""
BOOTLOADER=""
TRUST_STORE_DIR=""
RECOVERY_DEVICE=""

usage() {
    cat >&2 <<USAGE
Usage: generate-system-conf.sh --output <system.conf> \\
  --edition desktop|server --arch amd64|arm64 \\
  --hardware-class <profile> --slot-a-device <dev> --slot-b-device <dev> \\
  --bootloader grub|uboot --trust-store-dir <dir> [--recovery-device <dev>]

Required:
  --output            output system.conf path
  --edition           desktop | server
  --arch              amd64 | arm64
  --hardware-class    hardware profile identifier (e.g. generic, rpi5)
  --slot-a-device     block device for rootfs A slot (e.g. /dev/sda2)
  --slot-b-device     block device for rootfs B slot (e.g. /dev/sda3)
  --bootloader        grub | uboot
  --trust-store-dir   directory containing rauc-ca.pem (device trust store)

Optional:
  --recovery-device   block device for readonly recovery slot
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --output)           OUTPUT="$2"; shift 2;;
        --edition)          EDITION="$2"; shift 2;;
        --arch)             ARCH="$2"; shift 2;;
        --hardware-class)   HARDWARE_CLASS="$2"; shift 2;;
        --slot-a-device)    SLOT_A_DEVICE="$2"; shift 2;;
        --slot-b-device)    SLOT_B_DEVICE="$2"; shift 2;;
        --bootloader)       BOOTLOADER="$2"; shift 2;;
        --trust-store-dir)  TRUST_STORE_DIR="$2"; shift 2;;
        --recovery-device)  RECOVERY_DEVICE="$2"; shift 2;;
        -h|--help)          usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "generate_system_conf_arg" "unknown argument: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

require_arg() {
    local name="$1" val="$2"
    if [[ -z "${val}" ]]; then
        agentos_log_error "generate_system_conf_arg" "missing required argument: --${name}"
        usage
        exit "${AGENTOS_EXIT_UNKNOWN}"
    fi
}
require_arg "output"           "${OUTPUT}"
require_arg "edition"          "${EDITION}"
require_arg "arch"             "${ARCH}"
require_arg "hardware-class"   "${HARDWARE_CLASS}"
require_arg "slot-a-device"    "${SLOT_A_DEVICE}"
require_arg "slot-b-device"    "${SLOT_B_DEVICE}"
require_arg "bootloader"       "${BOOTLOADER}"
require_arg "trust-store-dir"  "${TRUST_STORE_DIR}"

# ── 参数校验 ─────────────────────────────────────────────────────────────────
case "${EDITION}" in
    desktop|server) ;;
    *)
        agentos_log_error "generate_system_conf_edition" "invalid edition: ${EDITION} (desktop|server)"
        exit "${AGENTOS_EXIT_EDITION}"
        ;;
esac

case "${ARCH}" in
    amd64|arm64) ;;
    *)
        agentos_log_error "generate_system_conf_arch" "invalid arch: ${ARCH} (amd64|arm64)"
        exit "${AGENTOS_EXIT_ARCH}"
        ;;
esac

case "${BOOTLOADER}" in
    grub|uboot) ;;
    *)
        agentos_log_error "generate_system_conf_bootloader" \
            "invalid bootloader: ${BOOTLOADER} (grub|uboot)"
        exit "${AGENTOS_EXIT_BOOTLOADER}"
        ;;
esac

if [[ ! -d "${TRUST_STORE_DIR}" ]]; then
    agentos_log_error "generate_system_conf_trust" \
        "trust-store-dir not found: ${TRUST_STORE_DIR}"
    exit "${AGENTOS_EXIT_UNKNOWN}"
fi
if [[ ! -f "${TRUST_STORE_DIR}/rauc-ca.pem" ]]; then
    agentos_log_error "generate_system_conf_trust" \
        "rauc-ca.pem missing in trust store: ${TRUST_STORE_DIR}"
    exit "${AGENTOS_EXIT_BUNDLE_SIG}"
fi

OUTPUT_DIR="$(cd "$(dirname "${OUTPUT}")" && pwd)"
OUTPUT_BASENAME="$(basename "${OUTPUT}")"
mkdir -p "${OUTPUT_DIR}"
OUTPUT_PATH="${OUTPUT_DIR}/${OUTPUT_BASENAME}"

agentos_log_info "generate_system_conf_start" \
    "edition=${EDITION} arch=${ARCH} hw=${HARDWARE_CLASS} bootloader=${BOOTLOADER} slot_a=${SLOT_A_DEVICE} slot_b=${SLOT_B_DEVICE}"

# ── 生成 system.conf ─────────────────────────────────────────────────────────
# compatible 与 bundle manifest [update].compatible 严格一致
{
    cat <<EOF
[system]
compatible=agentos-x-${EDITION}-${ARCH}-${HARDWARE_CLASS}
bootloader=${BOOTLOADER}
mountprefix=/mnt/rauc

[keyring]
path=${TRUST_STORE_DIR}/rauc-ca.pem

[slot.rootfs.0]
device=${SLOT_A_DEVICE}
type=ext4
bootname=A

[slot.rootfs.1]
device=${SLOT_B_DEVICE}
type=ext4
bootname=B
EOF

    # recovery slot（可选，readonly）
    if [[ -n "${RECOVERY_DEVICE}" ]]; then
        cat <<EOF

[slot.recovery.0]
device=${RECOVERY_DEVICE}
type=ext4
readonly=true
EOF
    fi
} > "${OUTPUT_PATH}"

if [[ ! -f "${OUTPUT_PATH}" ]]; then
    agentos_log_error "generate_system_conf" "failed to write system.conf"
    exit "${AGENTOS_EXIT_UNKNOWN}"
fi

CONF_SHA256="$(agentos_sha256 "${OUTPUT_PATH}")"
agentos_log_ok "generate_system_conf_complete" \
    "path=${OUTPUT_PATH} sha256=${CONF_SHA256} compatible=agentos-x-${EDITION}-${ARCH}-${HARDWARE_CLASS} bootloader=${BOOTLOADER} recovery=$([[ -n "${RECOVERY_DEVICE}" ]] && echo yes || echo no)"

exit "${AGENTOS_EXIT_OK}"
