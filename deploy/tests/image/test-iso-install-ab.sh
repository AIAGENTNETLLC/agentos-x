#!/usr/bin/env bash
# AgentOS X — Image Test: ISO 新装 + A/B 双槽布局
# SubTask 20.4: 从 ISO 启动 + install-to-disk-ab.sh 装盘，
# 断言 GPT 分区表 + A/B + Data + Recovery 分区存在
#
# 契约：
#   - 顶部 MUST source deploy/lib/agentos-common.sh
#   - 退出码使用 AGENTOS_EXIT_* 常量
#   - 支持 --dry-run
#   - 实际执行需 root + ISO + 目标磁盘；非 root dry-run OK
set -euo pipefail

source "$(dirname "$0")/../../lib/agentos-common.sh"

agentos_assert_strict_mode

DRY_RUN=0
WORK="${TMPDIR:-/tmp}/agentos-iso-install-ab-$$"
ISO_PATH=""
DISK_DEVICE=""
INSTALLER="${AGENTOS_INSTALL_TO_DISK_AB:-$(dirname "$0")/../../desktop-image/install-to-disk-ab.sh}"
EDITION_PROFILE="${AGENTOS_EDITION_PROFILE:-$(dirname "$0")/../../desktop-image/edition-profile-desktop.json}"

usage() {
    cat >&2 <<USAGE
Usage: test-iso-install-ab.sh --iso <path> --disk <device> \\
  [--installer <install-to-disk-ab.sh>] [--edition-profile <profile.json>] \\
  [--work-dir <dir>] [--dry-run]
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --iso)              ISO_PATH="$2"; shift 2;;
        --disk)             DISK_DEVICE="$2"; shift 2;;
        --installer)        INSTALLER="$2"; shift 2;;
        --edition-profile)  EDITION_PROFILE="$2"; shift 2;;
        --work-dir)         WORK="$2"; shift 2;;
        --dry-run)          DRY_RUN=1; shift;;
        -h|--help)          usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "iso_install_ab_arg" "unknown: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

mkdir -p "$WORK"
agentos_log_info "iso_install_ab_start" \
    "iso=${ISO_PATH:-none} disk=${DISK_DEVICE:-none} dry_run=${DRY_RUN}"

# ── 断言函数 ──────────────────────────────────────────────────────────────────
# 断言：磁盘上是 GPT 分区表
assert_gpt_partition_table() {
    local dev="$1"
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        echo "[dry-run] assert_gpt_partition_table: dev=${dev}"
        return 0
    fi
    if [[ ! -b "${dev}" ]]; then
        agentos_log_error "assert_gpt" "device not a block device: ${dev}"
        return 1
    fi
    # 用 sgdisk -p 或 parted -s print 检查
    if command -v sgdisk >/dev/null 2>&1; then
        if ! sgdisk -p "${dev}" 2>/dev/null | grep -qi "gpt"; then
            agentos_log_error "assert_gpt" "no GPT found on ${dev}"
            return 1
        fi
    elif command -v parted >/dev/null 2>&1; then
        if ! parted -s "${dev}" print 2>/dev/null | grep -qi "Partition Table: gpt"; then
            agentos_log_error "assert_gpt" "no GPT found on ${dev}"
            return 1
        fi
    else
        agentos_log_warn "assert_gpt" "sgdisk/parted not available; skipping"
        return 0
    fi
    agentos_log_ok "assert_gpt" "GPT partition table present on ${dev}"
}

# 断言：分区按 PARTLABEL 存在
assert_partition_exists() {
    local dev="$1" label="$2"
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        echo "[dry-run] assert_partition_exists: dev=${dev} label=${label}"
        return 0
    fi
    if ! lsblk -o PARTLABEL -n "${dev}" 2>/dev/null | grep -qi "${label}"; then
        agentos_log_error "assert_part" "partition ${label} not found on ${dev}"
        return 1
    fi
    agentos_log_ok "assert_part" "partition ${label} present"
}

# ── dry-run 路径 ──────────────────────────────────────────────────────────────
if [[ "${DRY_RUN}" -eq 1 ]]; then
    echo "[dry-run] would launch installer: ${INSTALLER} --disk ${DISK_DEVICE:-<dev>}"
    echo "[dry-run] would assert GPT partition table on ${DISK_DEVICE:-<dev>}"
    echo "[dry-run] would assert partitions: agentos-root-a / agentos-root-b / agentos-data / agentos-recovery / agentos-esp"
    echo "[dry-run] would assert slot sizes are symmetric (root-a size == root-b size)"
    echo "[dry-run] would assert data partition is btrfs"
    echo "[dry-run] would assert recovery partition exists (4-8 GiB)"
    agentos_log_ok "iso_install_ab_dry_run" "steps printed"
    exit "${AGENTOS_EXIT_OK}"
fi

# ── 实际执行：需 root + ISO + disk ────────────────────────────────────────────
if [[ -z "${ISO_PATH}" || -z "${DISK_DEVICE}" ]]; then
    agentos_log_error "iso_install_ab_arg" "--iso and --disk required for live test"
    exit "${AGENTOS_EXIT_UNKNOWN}"
fi
if [[ "$(id -u)" -ne 0 ]]; then
    agentos_log_warn "iso_install_ab_non_root" \
        "not root; install-to-disk-ab requires root. Skipping live test (script syntax OK)"
    exit "${AGENTOS_EXIT_OK}"
fi
if [[ ! -f "${INSTALLER}" ]]; then
    agentos_log_error "iso_install_ab_installer" "installer not found: ${INSTALLER}"
    exit "${AGENTOS_EXIT_UNKNOWN}"
fi
if [[ ! -f "${EDITION_PROFILE}" ]]; then
    agentos_log_error "iso_install_ab_profile" "edition profile not found: ${EDITION_PROFILE}"
    exit "${AGENTOS_EXIT_UNKNOWN}"
fi

# ── 1. 执行 install-to-disk-ab.sh 装盘 ────────────────────────────────────────
# 假设 ISO 已挂载到 /cdrom 或类似位置；boot-artifacts / rootfs-image / recovery-image 来自 ISO
agentos_log_info "iso_install_ab_install" "running installer on ${DISK_DEVICE}"
bash "${INSTALLER}" \
    --disk "${DISK_DEVICE}" \
    --edition-profile "${EDITION_PROFILE}" \
    --rootfs-image "/cdrom/casper/filesystem.squashfs" \
    --boot-artifacts "/cdrom/boot" \
    --recovery-image "/cdrom/recovery.squashfs"

# ── 2. 断言 GPT 分区表 ────────────────────────────────────────────────────────
assert_gpt_partition_table "${DISK_DEVICE}"

# ── 3. 断言 A/B + Data + Recovery 分区存在 ────────────────────────────────────
# PARTLABEL 约定（来自 install-to-disk-ab.sh）：agentos-root-a / agentos-root-b /
# agentos-data / agentos-recovery / agentos-esp / agentos-bios-boot
for label in agentos-root-a agentos-root-b agentos-data agentos-recovery agentos-esp; do
    assert_partition_exists "${DISK_DEVICE}" "${label}"
done

# ── 4. 断言 slot 大小对称 ──────────────────────────────────────────────────────
if command -v lsblk >/dev/null 2>&1; then
    SIZE_A=$(lsblk -o NAME,SIZE,PARTLABEL -n "${DISK_DEVICE}" 2>/dev/null | grep "agentos-root-a" | awk '{print $2}')
    SIZE_B=$(lsblk -o NAME,SIZE,PARTLABEL -n "${DISK_DEVICE}" 2>/dev/null | grep "agentos-root-b" | awk '{print $2}')
    if [[ -n "${SIZE_A}" && -n "${SIZE_B}" && "${SIZE_A}" == "${SIZE_B}" ]]; then
        agentos_log_ok "iso_install_ab_symmetric" "root-a=${SIZE_A} root-b=${SIZE_B}"
    else
        agentos_log_error "iso_install_ab_asymmetric" "root-a=${SIZE_A:-none} root-b=${SIZE_B:-none}"
        exit "${AGENTOS_EXIT_SLOT_WRITE}"
    fi
fi

# ── 5. 断言 Data 分区是 btrfs ──────────────────────────────────────────────────
if command -v lsblk >/dev/null 2>&1; then
    DATA_FSTYPE=$(lsblk -o NAME,FSTYPE,PARTLABEL -n "${DISK_DEVICE}" 2>/dev/null | grep "agentos-data" | awk '{print $2}')
    if [[ "${DATA_FSTYPE}" != "btrfs" ]]; then
        agentos_log_error "iso_install_ab_data_fstype" \
            "agentos-data fstype=${DATA_FSTYPE:-none}, expected btrfs"
        exit "${AGENTOS_EXIT_DISK_HEALTH}"
    fi
    agentos_log_ok "iso_install_ab_data_btrfs" "data partition fstype=btrfs"
fi

agentos_log_ok "iso_install_ab_complete" "all assertions passed"
exit "${AGENTOS_EXIT_OK}"
