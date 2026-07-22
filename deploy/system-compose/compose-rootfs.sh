#!/usr/bin/env bash
# AgentOS X — 统一 system-compose 装配器入口
#
# 全栈原子 OTA 的同源装配核心：同一份 composition.lock.json 同时驱动
# OTA bundle 与 ISO rootfs 装配（dual-track same-source）。
#
# 契约：
#   - 顶部 MUST source deploy/lib/agentos-common.sh
#   - 不硬编码路径/版本/分区大小，均通过参数或 JSON profile 注入
#   - 退出码使用 AGENTOS_EXIT_* 常量（对齐 agentos-update-core::UpdateErrorCode）
#   - 结构化日志走 agentos_log_*
#   - 禁止 live 自动发现：所有输入必须在 composition.lock.json / package_pins.json 中声明
#
# 用法：
#   compose-rootfs.sh \
#     --edition desktop|server \
#     --arch amd64|arm64 \
#     --hardware-class <profile> \
#     --lock <composition.lock.json> \
#     --pins <package_pins.json> \
#     --source-dir <agentos-x tip> \
#     --output-dir <artifact dir>
set -euo pipefail

source "$(dirname "$0")/../lib/agentos-common.sh"

SELF_DIR="$(cd "$(dirname "$0")" && pwd)"
LIB_DIR="${SELF_DIR}/lib"
PROFILE_DIR="${SELF_DIR}/profiles"

# ── 参数解析 ─────────────────────────────────────────────────────────────────
EDITION=""
ARCH=""
HARDWARE_CLASS=""
LOCK=""
PINS=""
SOURCE_DIR=""
OUTPUT_DIR=""

usage() {
    cat >&2 <<USAGE
Usage: compose-rootfs.sh --edition desktop|server --arch amd64|arm64 \\
  --hardware-class <profile> --lock <composition.lock.json> \\
  --pins <package_pins.json> --source-dir <agentos-x tip> \\
  --output-dir <artifact dir>

Required:
  --edition         desktop | server
  --arch            amd64 | arm64
  --hardware-class  hardware profile identifier (e.g. generic, rpi5)
  --lock            path to composition.lock.json
  --pins            path to package_pins.json
  --source-dir      agentos-x tip checkout (真源)
  --output-dir      artifact output directory
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --edition)        EDITION="$2"; shift 2;;
        --arch)           ARCH="$2"; shift 2;;
        --hardware-class) HARDWARE_CLASS="$2"; shift 2;;
        --lock)           LOCK="$2"; shift 2;;
        --pins)           PINS="$2"; shift 2;;
        --source-dir)     SOURCE_DIR="$2"; shift 2;;
        --output-dir)     OUTPUT_DIR="$2"; shift 2;;
        -h|--help)        usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "compose_rootfs_arg" "unknown argument: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

# ── 参数校验 ─────────────────────────────────────────────────────────────────
require_arg() {
    local name="$1" val="$2"
    if [[ -z "${val}" ]]; then
        agentos_log_error "compose_rootfs_arg" "missing required argument: --${name}"
        usage
        exit "${AGENTOS_EXIT_UNKNOWN}"
    fi
}
require_arg "edition"        "${EDITION}"
require_arg "arch"           "${ARCH}"
require_arg "hardware-class" "${HARDWARE_CLASS}"
require_arg "lock"           "${LOCK}"
require_arg "pins"           "${PINS}"
require_arg "source-dir"     "${SOURCE_DIR}"
require_arg "output-dir"     "${OUTPUT_DIR}"

case "${EDITION}" in
    desktop|server) ;;
    *)
        agentos_log_error "compose_rootfs_edition" "invalid edition: ${EDITION} (desktop|server)"
        exit "${AGENTOS_EXIT_EDITION}"
        ;;
esac

case "${ARCH}" in
    amd64|arm64) ;;
    *)
        agentos_log_error "compose_rootfs_arch" "invalid arch: ${ARCH} (amd64|arm64)"
        exit "${AGENTOS_EXIT_ARCH}"
        ;;
esac

if [[ ! -f "${LOCK}" ]]; then
    agentos_log_error "compose_rootfs_lock" "composition.lock.json not found: ${LOCK}"
    exit "${AGENTOS_EXIT_UNKNOWN}"
fi
if [[ ! -f "${PINS}" ]]; then
    agentos_log_error "compose_rootfs_pins" "package_pins.json not found: ${PINS}"
    exit "${AGENTOS_EXIT_UNKNOWN}"
fi
if [[ ! -d "${SOURCE_DIR}" ]]; then
    agentos_log_error "compose_rootfs_source" "source-dir not found: ${SOURCE_DIR}"
    exit "${AGENTOS_EXIT_UNKNOWN}"
fi
if [[ ! -d "${SOURCE_DIR}/.git" && ! -f "${SOURCE_DIR}/.git" ]]; then
    agentos_log_error "compose_rootfs_source" "source-dir is not a git checkout: ${SOURCE_DIR}"
    exit "${AGENTOS_EXIT_UNKNOWN}"
fi

PROFILE="${PROFILE_DIR}/${EDITION}.json"
if [[ ! -f "${PROFILE}" ]]; then
    agentos_log_error "compose_rootfs_profile" "edition profile not found: ${PROFILE}"
    exit "${AGENTOS_EXIT_EDITION}"
fi

mkdir -p "${OUTPUT_DIR}"

agentos_log_info "compose_rootfs_start" \
    "edition=${EDITION} arch=${ARCH} hw=${HARDWARE_CLASS} lock=${LOCK} pins=${PINS} source=${SOURCE_DIR} out=${OUTPUT_DIR}"

# ── 读取 composition.lock.json 关键字段 ──────────────────────────────────────
LOCK_SOURCE_SHA="$(agentos_composition_get "${LOCK}" '.source_sha')"
LOCK_EDITION="$(agentos_composition_get "${LOCK}" '.edition')"
LOCK_ARCH="$(agentos_composition_get "${LOCK}" '.arch')"
LOCK_HARDWARE_CLASS="$(agentos_composition_get "${LOCK}" '.hardware_class')"
LOCK_PACKAGE_PINS_DIGEST="$(agentos_composition_get "${LOCK}" '.package_pins_digest')"

if [[ -z "${LOCK_SOURCE_SHA}" || "${LOCK_SOURCE_SHA}" == "null" ]]; then
    agentos_log_error "compose_rootfs_lock" "composition.lock.json missing source_sha"
    exit "${AGENTOS_EXIT_UNKNOWN}"
fi

# ── 交叉校验：lock edition/arch/hardware 与命令行一致 ────────────────────────
if [[ "${LOCK_EDITION}" != "${EDITION}" ]]; then
    agentos_log_error "compose_rootfs_edition" \
        "lock edition='${LOCK_EDITION}' != cli edition='${EDITION}'"
    exit "${AGENTOS_EXIT_EDITION}"
fi
if [[ "${LOCK_ARCH}" != "${ARCH}" ]]; then
    agentos_log_error "compose_rootfs_arch" \
        "lock arch='${LOCK_ARCH}' != cli arch='${ARCH}'"
    exit "${AGENTOS_EXIT_ARCH}"
fi
if [[ -n "${LOCK_HARDWARE_CLASS}" && "${LOCK_HARDWARE_CLASS}" != "null" \
      && "${LOCK_HARDWARE_CLASS}" != "${HARDWARE_CLASS}" ]]; then
    agentos_log_error "compose_rootfs_hardware" \
        "lock hardware_class='${LOCK_HARDWARE_CLASS}' != cli hardware-class='${HARDWARE_CLASS}'"
    exit "${AGENTOS_EXIT_HARDWARE}"
fi

agentos_log_ok "compose_rootfs_lock_read" \
    "source_sha=${LOCK_SOURCE_SHA} edition=${LOCK_EDITION} arch=${LOCK_ARCH} hw=${LOCK_HARDWARE_CLASS}"

# ── 阶段 1: 禁止 live 自动发现 ────────────────────────────────────────────────
# shellcheck source=lib/verify-no-live-discovery.sh
source "${LIB_DIR}/verify-no-live-discovery.sh"

agentos_log_info "compose_rootfs_phase" "phase=verify_no_live_discovery"
verify_input_declared "${SOURCE_DIR}" "${LOCK}" "${PINS}" \
    || exit "${AGENTOS_EXIT_ETC_DRIFT}"
verify_input_declared "${LOCK}" "${LOCK}" "${PINS}" \
    || exit "${AGENTOS_EXIT_ETC_DRIFT}"
verify_input_declared "${PINS}" "${LOCK}" "${PINS}" \
    || exit "${AGENTOS_EXIT_ETC_DRIFT}"
verify_input_declared "${PROFILE}" "${LOCK}" "${PINS}" \
    || exit "${AGENTOS_EXIT_ETC_DRIFT}"
scan_for_live_fallback "${LOCK}" "${PINS}" \
    || exit "${AGENTOS_EXIT_ETC_DRIFT}"

agentos_log_ok "compose_rootfs_phase" "phase=verify_no_live_discovery done"

# ── 阶段 2: 装配 rootfs ──────────────────────────────────────────────────────
# shellcheck source=lib/assemble-rootfs.sh
source "${LIB_DIR}/assemble-rootfs.sh"

agentos_log_info "compose_rootfs_phase" "phase=assemble_rootfs"
ROOTFS_DIGEST="" BOOT_DIGEST=""
assemble_rootfs \
    "${EDITION}" "${ARCH}" "${HARDWARE_CLASS}" \
    "${LOCK}" "${PINS}" "${SOURCE_DIR}" "${PROFILE}" "${OUTPUT_DIR}"
# assemble_rootfs 导出 ROOTFS_DIGEST / BOOT_DIGEST
agentos_log_ok "compose_rootfs_phase" \
    "phase=assemble_rootfs done rootfs_digest=${ROOTFS_DIGEST} boot_digest=${BOOT_DIGEST}"

# ── 阶段 3: 生成 SBOM ────────────────────────────────────────────────────────
# shellcheck source=lib/generate-sbom.sh
source "${LIB_DIR}/generate-sbom.sh"

agentos_log_info "compose_rootfs_phase" "phase=generate_sbom"
SBOM_DIGEST=""
generate_sbom "${LOCK}" "${PINS}" "${OUTPUT_DIR}"
# generate_sbom 导出 SBOM_DIGEST / SBOM_PATH
agentos_log_ok "compose_rootfs_phase" "phase=generate_sbom done sbom_digest=${SBOM_DIGEST}"

# ── 阶段 4: 生成 provenance ──────────────────────────────────────────────────
# shellcheck source=lib/generate-provenance.sh
source "${LIB_DIR}/generate-provenance.sh"

agentos_log_info "compose_rootfs_phase" "phase=generate_provenance"
generate_provenance \
    "${LOCK}" "${PINS}" "${OUTPUT_DIR}" \
    "${ROOTFS_DIGEST}" "${BOOT_DIGEST}" "${SBOM_DIGEST}"
agentos_log_ok "compose_rootfs_phase" "phase=generate_provenance done"

# ── 阶段 5: 同源双轨输出 ─────────────────────────────────────────────────────
# shellcheck source=lib/prepare-outputs.sh
source "${LIB_DIR}/prepare-outputs.sh"

agentos_log_info "compose_rootfs_phase" "phase=prepare_outputs"
prepare_outputs "${EDITION}" "${LOCK}" "${PINS}" "${OUTPUT_DIR}" "${SOURCE_DIR}"
agentos_log_ok "compose_rootfs_phase" "phase=prepare_outputs done"

agentos_log_ok "compose_rootfs_complete" \
    "edition=${EDITION} arch=${ARCH} rootfs_digest=${ROOTFS_DIGEST} sbom_digest=${SBOM_DIGEST}"

exit "${AGENTOS_EXIT_OK}"
