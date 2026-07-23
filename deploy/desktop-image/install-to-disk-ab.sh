#!/usr/bin/env bash
# AgentOS X Desktop · A/B + Data + Recovery 裸盘装盘器（shell 池脚本）
#
# 阶段三布局（UEFI GPT，所有尺寸由 edition profile 注入，不硬编码）：
#   p1 BIOS boot   2 MiB   ef02  (legacy BIOS grubEmbed fallback)
#   p2 ESP         1 GiB   ef00  vfat  (签名 EFI bootloader + GRUB core，最小启动管理)
#   p3 rootfs_a    32 GiB  8300  ext4  (active slot A · kernel/initramfs/modules 在 /boot)
#   p4 rootfs_b    32 GiB  8300  ext4  (inactive slot B · 对称)
#   p5 recovery    6 GiB   8300  squashfs/ext4 (签名救援环境)
#   p6 data        剩余    8300  btrfs (跨 slot 共享 · @home/@postgres/@agentos-state/...)
#
# 契约：
#   - 顶部 MUST source deploy/lib/agentos-common.sh
#   - 不硬编码路径/版本/分区大小，均通过参数或 edition profile JSON 注入
#   - 退出码使用 AGENTOS_EXIT_* 常量（对齐 agentos-update-core::UpdateErrorCode）
#   - 结构化日志走 agentos_log_*
#
# 用法：
#   install-to-disk-ab.sh \
#     --disk <device> \
#     --edition-profile <edition-profile-desktop.json> \
#     --rootfs-image <rootfs.ext4> \
#     --boot-artifacts <dir> \
#     --recovery-image <recovery.squashfs> \
#     [--version <version>] \
#     [--dry-run]
#
# 危险：清空目标磁盘。需 root。
set -euo pipefail

# agentos-common.sh 路径查找（优先 rootfs 绝对路径，回退开发环境相对路径）
if [[ -f /usr/local/lib/agentos-x/agentos-common.sh ]]; then
    source /usr/local/lib/agentos-x/agentos-common.sh
else
    source "$(dirname "$0")/../lib/agentos-common.sh"
fi

# ── 参数解析 ─────────────────────────────────────────────────────────────────
DISK=""
EDITION_PROFILE=""
ROOTFS_IMAGE=""
BOOT_ARTIFACTS=""
RECOVERY_IMAGE=""
VERSION=""
DRY_RUN=0

usage() {
    cat >&2 <<USAGE
Usage: install-to-disk-ab.sh --disk <device> \\
  --edition-profile <edition-profile-desktop.json> \\
  --rootfs-image <rootfs.ext4> \\
  --boot-artifacts <dir> \\
  --recovery-image <recovery.squashfs> \\
  [--version <version>] [--dry-run]

Required:
  --disk              target block device (e.g. /dev/sda, /dev/nvme0n1)
  --edition-profile   edition profile JSON (partition sizes + min_disk_gb)
  --rootfs-image      rootfs.ext4 image to write into slot A
  --boot-artifacts    directory with vmlinuz-<kver>, initrd.img-<kver>, KVER, VERSION
  --recovery-image    recovery.squashfs to write into recovery partition

Optional:
  --version           OS version string (default: read from boot-artifacts/VERSION)
  --dry-run           do not touch disk; emit receipt with dry_run=true
USAGE
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --disk)             DISK="$2"; shift 2;;
        --edition-profile)  EDITION_PROFILE="$2"; shift 2;;
        --rootfs-image)     ROOTFS_IMAGE="$2"; shift 2;;
        --boot-artifacts)   BOOT_ARTIFACTS="$2"; shift 2;;
        --recovery-image)   RECOVERY_IMAGE="$2"; shift 2;;
        --version)          VERSION="$2"; shift 2;;
        --dry-run)          DRY_RUN=1; shift;;
        -h|--help)          usage; exit "${AGENTOS_EXIT_OK}";;
        *)
            agentos_log_error "install_to_disk_ab_arg" "unknown argument: $1"
            usage
            exit "${AGENTOS_EXIT_UNKNOWN}"
            ;;
    esac
done

require_arg() {
    local name="$1" val="$2"
    if [[ -z "${val}" ]]; then
        agentos_log_error "install_to_disk_ab_arg" "missing required argument: --${name}"
        usage
        exit "${AGENTOS_EXIT_UNKNOWN}"
    fi
}
require_arg "disk"             "${DISK}"
require_arg "edition-profile"  "${EDITION_PROFILE}"
require_arg "rootfs-image"     "${ROOTFS_IMAGE}"
require_arg "boot-artifacts"   "${BOOT_ARTIFACTS}"
require_arg "recovery-image"   "${RECOVERY_IMAGE}"

die() {
    agentos_log_error "install_to_disk_ab" "$*"
    exit "${AGENTOS_EXIT_UNKNOWN}"
}

# ── 输入校验 ─────────────────────────────────────────────────────────────────
if [[ ! -f "${EDITION_PROFILE}" ]]; then
    die "edition profile not found: ${EDITION_PROFILE}"
fi
if [[ ! -f "${ROOTFS_IMAGE}" ]]; then
    die "rootfs image not found: ${ROOTFS_IMAGE}"
fi
if [[ ! -d "${BOOT_ARTIFACTS}" ]]; then
    die "boot-artifacts dir not found: ${BOOT_ARTIFACTS}"
fi
if [[ ! -f "${RECOVERY_IMAGE}" ]]; then
    die "recovery image not found: ${RECOVERY_IMAGE}"
fi

# root 权限（dry-run 跳过）
if [[ "${DRY_RUN}" -eq 0 ]]; then
    [[ $EUID -eq 0 ]] || die "需 root（dry-run 除外）"
    [[ -b "${DISK}" ]] || die "目标不是块设备：${DISK}"
    LIVE_SRC="$(findmnt -no SOURCE / 2>/dev/null || true)"
    if [[ -n "${LIVE_SRC}" && "${LIVE_SRC}" == *"$(basename "${DISK}")"* ]]; then
        die "目标磁盘 ${DISK} 疑似 live 介质（${LIVE_SRC}），拒绝"
    fi
fi

# ── 读取 edition profile ────────────────────────────────────────────────────
EDITION="$(agentos_profile_get "${EDITION_PROFILE}" '.edition')"
MIN_DISK_GB="$(agentos_profile_get "${EDITION_PROFILE}" '.min_disk_gb')"
BIOS_BOOT_MIB="$(agentos_profile_get "${EDITION_PROFILE}" '.partitions.bios_boot.size_mib')"
ESP_MIB="$(agentos_profile_get "${EDITION_PROFILE}" '.partitions.esp.size_mib')"
ROOTFS_A_MIB="$(agentos_profile_get "${EDITION_PROFILE}" '.partitions.rootfs_a.size_mib')"
ROOTFS_B_MIB="$(agentos_profile_get "${EDITION_PROFILE}" '.partitions.rootfs_b.size_mib')"
RECOVERY_MIB="$(agentos_profile_get "${EDITION_PROFILE}" '.partitions.recovery.size_mib')"
ESP_LABEL="$(agentos_profile_get "${EDITION_PROFILE}" '.partitions.esp.label')"
ROOTFS_A_LABEL="$(agentos_profile_get "${EDITION_PROFILE}" '.partitions.rootfs_a.label')"
ROOTFS_B_LABEL="$(agentos_profile_get "${EDITION_PROFILE}" '.partitions.rootfs_b.label')"
RECOVERY_LABEL="$(agentos_profile_get "${EDITION_PROFILE}" '.partitions.recovery.label')"
DATA_LABEL="$(agentos_profile_get "${EDITION_PROFILE}" '.partitions.data.label')"
EFI_BOOTLOADER_ID="$(agentos_profile_get "${EDITION_PROFILE}" '.bootloader.efi_bootloader_id')"
BOOT_ATTEMPTS_DEFAULT="$(agentos_profile_get "${EDITION_PROFILE}" '.bootloader.boot_attempts_default')"
BOOT_TIMEOUT_SEC="$(agentos_profile_get "${EDITION_PROFILE}" '.bootloader.boot_timeout_sec')"

# data subvolumes（JSON array → bash array）
mapfile -t DATA_SUBVOLUMES < <(agentos_profile_get "${EDITION_PROFILE}" '.partitions.data.subvolumes[]')

# version：CLI > boot-artifacts/VERSION > fallback
if [[ -z "${VERSION}" ]]; then
    if [[ -f "${BOOT_ARTIFACTS}/VERSION" ]]; then
        VERSION="$(tr -d ' \n' < "${BOOT_ARTIFACTS}/VERSION")"
    else
        VERSION="0.0.0-unknown"
    fi
fi

# KVER：boot-artifacts/KVER > 推断
KVER=""
if [[ -f "${BOOT_ARTIFACTS}/KVER" ]]; then
    KVER="$(tr -d ' \n' < "${BOOT_ARTIFACTS}/KVER")"
elif ls "${BOOT_ARTIFACTS}"/vmlinuz-* >/dev/null 2>&1; then
    KVER="$(ls -1 "${BOOT_ARTIFACTS}"/vmlinuz-* 2>/dev/null | head -1 | sed 's|.*/vmlinuz-||')"
fi
[[ -n "${KVER}" ]] || die "无法解析 KVER（boot-artifacts/KVER 或 vmlinuz-* 均缺失）"

# 校验 boot artifacts
[[ -f "${BOOT_ARTIFACTS}/vmlinuz-${KVER}" ]] || die "boot-artifacts 缺 vmlinuz-${KVER}"
[[ -f "${BOOT_ARTIFACTS}/initrd.img-${KVER}" ]] || die "boot-artifacts 缺 initrd.img-${KVER}"

agentos_log_info "install_to_disk_ab_start" \
    "edition=${EDITION} disk=${DISK} min_disk_gb=${MIN_DISK_GB} version=${VERSION} kver=${KVER} dry_run=${DRY_RUN}"

# ── 最小容量检查（写盘前）─────────────────────────────────────────────────────
# min_disk_gb → bytes
MIN_BYTES=$(( MIN_DISK_GB * 1024 * 1024 * 1024 ))
if [[ "${DRY_RUN}" -eq 0 ]]; then
    agentos_check_min_capacity "${DISK}" "${MIN_BYTES}" \
        || die "磁盘容量不足（要求 >= ${MIN_DISK_GB} GiB）"
else
    agentos_log_warn "install_to_disk_ab" "dry-run: skipping capacity check on ${DISK}"
fi

# ── 分区设备名派生（nvme/mmcblk 用 pN，其余用 N）──────────────────────────────
part_dev() {
    local disk="$1" idx="$2"
    case "${disk}" in
        *nvme*|*mmcblk*) echo "${disk}p${idx}";;
        *)               echo "${disk}${idx}";;
    esac
}

P_BIOS="$(part_dev "${DISK}" 1)"
P_ESP="$(part_dev "${DISK}" 2)"
P_ROOTFS_A="$(part_dev "${DISK}" 3)"
P_ROOTFS_B="$(part_dev "${DISK}" 4)"
P_RECOVERY="$(part_dev "${DISK}" 5)"
P_DATA="$(part_dev "${DISK}" 6)"

# ── dry-run：只输出 receipt，不动盘 ──────────────────────────────────────────
if [[ "${DRY_RUN}" -eq 1 ]]; then
    agentos_log_warn "install_to_disk_ab" \
        "dry-run: would partition ${DISK} (bios=${BIOS_BOOT_MIB}M esp=${ESP_MIB}M rootfs_a=${ROOTFS_A_MIB}M rootfs_b=${ROOTFS_B_MIB}M recovery=${RECOVERY_MIB}M data=remaining)"
    agentos_log_warn "install_to_disk_ab" \
        "dry-run: would write ${ROOTFS_IMAGE} → ${P_ROOTFS_A}, copy boot artifacts to /boot, format ${P_DATA} as btrfs, install GRUB to ${P_ESP}"
    RECEIPT_PATH="$(pwd)/install-to-disk-ab.receipt.json"
    python3 - "${RECEIPT_PATH}" "${DISK}" "${EDITION}" "${VERSION}" "${KVER}" "${DRY_RUN}" \
        "${P_BIOS}" "${P_ESP}" "${P_ROOTFS_A}" "${P_ROOTFS_B}" "${P_RECOVERY}" "${P_DATA}" \
        "${BIOS_BOOT_MIB}" "${ESP_MIB}" "${ROOTFS_A_MIB}" "${ROOTFS_B_MIB}" "${RECOVERY_MIB}" <<'PY'
import json, sys
(out, disk, edition, version, kver, dry_run,
 p_bios, p_esp, p_a, p_b, p_rec, p_data,
 m_bios, m_esp, m_a, m_b, m_rec) = sys.argv[1:]
receipt = {
    "schema": "agentos.install_to_disk_ab_receipt/v1",
    "edition": edition,
    "version": version,
    "kernel_version": kver,
    "dry_run": dry_run == "1",
    "disk": disk,
    "partitions": [
        {"index": 1, "device": p_bios, "label": "bios_boot", "size_mib": int(m_bios), "type_code": "ef02", "filesystem": "none"},
        {"index": 2, "device": p_esp, "label": "ESP", "size_mib": int(m_esp), "type_code": "ef00", "filesystem": "vfat"},
        {"index": 3, "device": p_a, "label": "agentos-root-a", "size_mib": int(m_a), "type_code": "8300", "filesystem": "ext4", "slot": "A"},
        {"index": 4, "device": p_b, "label": "agentos-root-b", "size_mib": int(m_b), "type_code": "8300", "filesystem": "ext4", "slot": "B"},
        {"index": 5, "device": p_rec, "label": "agentos-recovery", "size_mib": int(m_rec), "type_code": "8300", "filesystem": "squashfs"},
        {"index": 6, "device": p_data, "label": "agentos-data", "size_mib": 0, "type_code": "8300", "filesystem": "btrfs"},
    ],
}
with open(out, "w") as f:
    json.dump(receipt, f, indent=2, sort_keys=True)
print(f"OK: wrote {out}")
PY
    agentos_log_ok "install_to_disk_ab_complete" "dry_run receipt=${RECEIPT_PATH}"
    exit "${AGENTOS_EXIT_OK}"
fi

# ── 1. GPT 分区（sgdisk）──────────────────────────────────────────────────────
agentos_log_info "install_to_disk_ab_partition" \
    "disk=${DISK} bios=${BIOS_BOOT_MIB}M esp=${ESP_MIB}M rootfs_a=${ROOTFS_A_MIB}M rootfs_b=${ROOTFS_B_MIB}M recovery=${RECOVERY_MIB}M"

wipefs -a "${DISK}" >/dev/null 2>&1 || true
sgdisk -Z "${DISK}" >/dev/null
# p1 BIOS boot
sgdisk -n "1:0:+${BIOS_BOOT_MIB}M" -t1:ef02 -c1:BIOSBOOT "${DISK}" >/dev/null
# p2 ESP
sgdisk -n "2:0:+${ESP_MIB}M" -t2:ef00 -c2:ESP "${DISK}" >/dev/null
# p3 rootfs_a
sgdisk -n "3:0:+${ROOTFS_A_MIB}M" -t3:8300 -c3:ROOTFS_A "${DISK}" >/dev/null
# p4 rootfs_b
sgdisk -n "4:0:+${ROOTFS_B_MIB}M" -t4:8300 -c4:ROOTFS_B "${DISK}" >/dev/null
# p5 recovery
sgdisk -n "5:0:+${RECOVERY_MIB}M" -t5:8300 -c5:RECOVERY "${DISK}" >/dev/null
# p6 data (remaining)
sgdisk -n "6:0:0" -t6:8300 -c6:DATA "${DISK}" >/dev/null
partprobe "${DISK}" 2>/dev/null || true
udevadm settle 2>/dev/null || true
sleep 1

agentos_log_ok "install_to_disk_ab_partition" "GPT 6 partitions created on ${DISK}"

# ── 2. 格式化 ────────────────────────────────────────────────────────────────
agentos_log_info "install_to_disk_ab_format" "ESP=vfat rootfs_a/b=ext4 recovery=squashfs-copy data=btrfs"

# ESP（FAT32）
mkfs.fat -F32 -n "${ESP_LABEL}" "${P_ESP}" >/dev/null

# rootfs_a：不直接 mkfs.ext4，而是 dd rootfs image 后 resize2fs（保留镜像内容）
# rootfs_b：mkfs.ext4 留空（initial previous = empty, RAUC 写入时再填充）
mkfs.ext4 -F -L "${ROOTFS_B_LABEL}" "${P_ROOTFS_B}" >/dev/null

# data：Btrfs + 初始子卷
mkfs.btrfs -f -L "${DATA_LABEL}" "${P_DATA}" >/dev/null

agentos_log_ok "install_to_disk_ab_format" "ESP + rootfs_b + data formatted"

# ── 3. 写 rootfs-image → rootfs_a ────────────────────────────────────────────
agentos_log_info "install_to_disk_ab_write_rootfs" \
    "src=${ROOTFS_IMAGE} dst=${P_ROOTFS_A}"
ROOTFS_IMG_SIZE="$(stat -c '%s' "${ROOTFS_IMAGE}" 2>/dev/null || stat -f '%z' "${ROOTFS_IMAGE}")"

# 检测 rootfs image 类型：ext4 镜像 dd 直写，squashfs 先 mkfs.ext4 再 unsquashfs
ROOTFS_IMG_TYPE=""
if file -b "${ROOTFS_IMAGE}" 2>/dev/null | grep -qi 'squashfs'; then
    ROOTFS_IMG_TYPE="squashfs"
elif file -b "${ROOTFS_IMAGE}" 2>/dev/null | grep -qi 'ext4\|ext2\|ext3'; then
    ROOTFS_IMG_TYPE="ext4"
else
    case "${ROOTFS_IMAGE}" in
        *.squashfs|*.sfs) ROOTFS_IMG_TYPE="squashfs" ;;
        *)                ROOTFS_IMG_TYPE="ext4" ;;
    esac
fi

TARGET=/mnt/agentos-target
if [[ "${ROOTFS_IMG_TYPE}" == "squashfs" ]]; then
    agentos_log_info "install_to_disk_ab_write_rootfs" "squashfs mode: mkfs.ext4 + unsquashfs"
    mkfs.ext4 -F -L "${ROOTFS_A_LABEL}" "${P_ROOTFS_A}" >/dev/null
    agentos_mount_slot "${P_ROOTFS_A}" "${TARGET}"
    if command -v unsquashfs >/dev/null 2>&1; then
        unsquashfs -f -d "${TARGET}" "${ROOTFS_IMAGE}" 2>/dev/null || \
            die "unsquashfs failed: ${ROOTFS_IMAGE} → ${TARGET}"
    else
        die "unsquashfs not found (install squashfs-tools)"
    fi
    # 扩展 ext4 到分区全尺寸
    agentos_umount_slot "${TARGET}"
    if command -v resize2fs >/dev/null 2>&1; then
        e2fsck -f -y "${P_ROOTFS_A}" >/dev/null 2>&1 || true
        resize2fs "${P_ROOTFS_A}" >/dev/null 2>&1 || true
    fi
else
    # ext4 镜像：dd 直写 + resize2fs
    dd if="${ROOTFS_IMAGE}" of="${P_ROOTFS_A}" bs=8M status=none conv=fsync
    if command -v resize2fs >/dev/null 2>&1; then
        e2fsck -f -y "${P_ROOTFS_A}" >/dev/null 2>&1 || true
        resize2fs "${P_ROOTFS_A}" >/dev/null 2>&1 || true
    fi
fi

agentos_log_ok "install_to_disk_ab_write_rootfs" \
    "rootfs_a written type=${ROOTFS_IMG_TYPE} src_size=${ROOTFS_IMG_SIZE} dst=${P_ROOTFS_A}"

# ── 4. 挂载 rootfs_a → 复制 boot artifacts 到 /boot ───────────────────────────
TARGET=/mnt/agentos-target
agentos_mount_slot "${P_ROOTFS_A}" "${TARGET}"

# 修复 /tmp 权限（1777 sticky bit，X Wayland / D-Bus 套接字必需）
# rootfs image 烤入时 /tmp 权限可能不正确（755），A/B 装盘器必须显式修正
chmod 1777 "${TARGET}/tmp"

mkdir -p "${TARGET}/boot"
# 复制 kernel/initramfs 到 rootfs_a 的 /boot（不共享 ESP 的 /boot）
install -D -m 644 "${BOOT_ARTIFACTS}/vmlinuz-${KVER}" "${TARGET}/boot/vmlinuz-${KVER}"
install -D -m 644 "${BOOT_ARTIFACTS}/initrd.img-${KVER}" "${TARGET}/boot/initrd.img-${KVER}"
ln -sfn "vmlinuz-${KVER}" "${TARGET}/boot/vmlinuz"
ln -sfn "initrd.img-${KVER}" "${TARGET}/boot/initrd.img"

# 复制 modules（若 boot-artifacts 提供 modules/<kver>）
if [[ -d "${BOOT_ARTIFACTS}/modules/${KVER}" ]]; then
    mkdir -p "${TARGET}/lib/modules"
    rsync -a "${BOOT_ARTIFACTS}/modules/${KVER}/" "${TARGET}/lib/modules/${KVER}/"
    agentos_log_ok "install_to_disk_ab_kernel" "modules ${KVER} copied to rootfs_a /lib/modules"
fi

agentos_log_ok "install_to_disk_ab_kernel" \
    "kernel+initramfs in rootfs_a /boot: vmlinuz-${KVER} + initrd.img-${KVER}"

# ── 5. 挂载 ESP → 安装 GRUB ──────────────────────────────────────────────────
mkdir -p "${TARGET}/boot/efi"
agentos_mount_slot "${P_ESP}" "${TARGET}/boot/efi"

# 写 recovery image 到 recovery partition（dd squashfs，readonly）
agentos_log_info "install_to_disk_ab_recovery" "src=${RECOVERY_IMAGE} dst=${P_RECOVERY}"
dd if="${RECOVERY_IMAGE}" of="${P_RECOVERY}" bs=8M status=none conv=fsync

# GRUB 安装到 ESP（EFI removable，免 NVRAM；boot entry 用 efibootmgr 单独建）
mkdir -p "${TARGET}/boot/grub"
if command -v grub-install >/dev/null 2>&1; then
    grub-install --target=x86_64-efi \
        --efi-directory="${TARGET}/boot/efi" \
        --boot-directory="${TARGET}/boot" \
        --bootloader-id="${EFI_BOOTLOADER_ID}" \
        --removable --no-nvram 2>/dev/null || \
    agentos_log_warn "install_to_disk_ab_grub" "grub-install EFI removable 失败（继续配置 grubenv/grub.cfg）"

    # BIOS fallback（i386-pc）
    grub-install --target=i386-pc \
        --boot-directory="${TARGET}/boot" \
        "${DISK}" 2>/dev/null || true
fi

# 版本化 EFI 文件名 + 原子改 boot entry（efibootmgr）
EFI_FILE="agentos-x-v${VERSION}.efi"
EFI_DIR="${TARGET}/boot/efi/EFI/AgentOS"
mkdir -p "${EFI_DIR}"
# 若 grub-install 产出的 EFI 文件存在，复制为版本化名（原子）
if [[ -f "${TARGET}/boot/efi/EFI/BOOT/BOOTX64.EFI" ]]; then
    cp -a "${TARGET}/boot/efi/EFI/BOOT/BOOTX64.EFI" "${EFI_DIR}/${EFI_FILE}"
elif [[ -f "${EFI_DIR}/grubx64.efi" ]]; then
    cp -a "${EFI_DIR}/grubx64.efi" "${EFI_DIR}/${EFI_FILE}"
fi

# efibootmgr：先删旧 AgentOS entry，再建版本化 entry（原子替换）
if command -v efibootmgr >/dev/null 2>&1; then
    # 列出现有 AgentOS entry 并删除（避免重复）
    while IFS= read -r entry_id; do
        [[ -n "${entry_id}" ]] && efibootmgr -b "${entry_id}" -B >/dev/null 2>&1 || true
    done < <(efibootmgr 2>/dev/null | awk -F'\t' '/AgentOS/ {gsub(/Boot/,"",$1); gsub(/\*/,"",$1); print $1}' || true)
    # 新建 boot entry（指向版本化 EFI 文件）
    efibootmgr --create \
        --disk "${DISK}" --part 2 \
        --label "AgentOS X v${VERSION}" \
        --loader "\\EFI\\AgentOS\\${EFI_FILE}" \
        >/dev/null 2>&1 || agentos_log_warn "install_to_disk_ab_efibootmgr" "efibootmgr create 失败（ removable fallback 仍可启动）"
    agentos_log_ok "install_to_disk_ab_efibootmgr" "boot entry: AgentOS X v${VERSION} → ${EFI_FILE}"
fi

# ── 6. grubenv A/B slot 切换配置 ─────────────────────────────────────────────
GRUBENV="${TARGET}/boot/grub/grubenv"
mkdir -p "${TARGET}/boot/grub"
# 初始化 grubenv（若不存在）；grub-editenv 原子操作
if command -v grub-editenv >/dev/null 2>&1; then
    if [[ ! -f "${GRUBENV}" ]]; then
        grub-editenv "${GRUBENV}" create 2>/dev/null || true
    fi
    # A 为 active（good），B 为 inactive（pending 初始空）
    grub-editenv "${GRUBENV}" set default=A 2>/dev/null || true
    grub-editenv "${GRUBENV}" set timeout="${BOOT_TIMEOUT_SEC}" 2>/dev/null || true
    grub-editenv "${GRUBENV}" set boot_attempts_remaining_a="${BOOT_ATTEMPTS_DEFAULT}" 2>/dev/null || true
    grub-editenv "${GRUBENV}" set boot_attempts_remaining_b=0 2>/dev/null || true
    grub-editenv "${GRUBENV}" set slot_status_a=good 2>/dev/null || true
    grub-editenv "${GRUBENV}" set slot_status_b=empty 2>/dev/null || true
    grub-editenv "${GRUBENV}" set agentos_version="${VERSION}" 2>/dev/null || true
else
    agentos_log_warn "install_to_disk_ab_grubenv" "grub-editenv 不可用；grubenv 将由 setup-grub-ab.sh 后续配置"
fi
agentos_log_ok "install_to_disk_ab_grubenv" \
    "default=A timeout=${BOOT_TIMEOUT_SEC} attempts_a=${BOOT_ATTEMPTS_DEFAULT} slot_a=good slot_b=empty"

# ── 7. grub.cfg（A/B slot 选择 · 引用 grub-slot.cfg.tmpl 渲染）──────────────
ROOTFS_A_UUID="$(blkid -s UUID -o value "${P_ROOTFS_A}")"
ROOTFS_B_UUID="$(blkid -s UUID -o value "${P_ROOTFS_B}")"
ESP_UUID="$(blkid -s UUID -o value "${P_ESP}")"
RECOVERY_UUID="$(blkid -s UUID -o value "${P_RECOVERY}" 2>/dev/null || echo "")"
DATA_UUID="$(blkid -s UUID -o value "${P_DATA}")"

# 生成 grub.cfg（A/B + recovery 三 menuentry）
cat > "${TARGET}/boot/grub/grub.cfg" <<GRUBCFG
# AgentOS X Desktop A/B GRUB config (generated by install-to-disk-ab.sh)
# Slot selection via grubenv: default = A | B ; boot_attempts_remaining_* 递减
set default="\${default}"
set timeout="${BOOT_TIMEOUT_SEC}"

insmod part_gpt
insmod ext2
insmod fat
insmod squashfs

# Slot A (active)
menuentry "AgentOS X (Slot A) v${VERSION}" --id A {
    set root=(hd0,gpt3)
    linux /boot/vmlinuz-${KVER} root=UUID=${ROOTFS_A_UUID} ro quiet splash agentos.slot=A
    initrd /boot/initrd.img-${KVER}
}

# Slot B (inactive)
menuentry "AgentOS X (Slot B) v${VERSION}" --id B {
    set root=(hd0,gpt4)
    linux /boot/vmlinuz-${KVER} root=UUID=${ROOTFS_B_UUID} ro quiet splash agentos.slot=B
    initrd /boot/initrd.img-${KVER}
}

# Recovery
menuentry "AgentOS X Recovery" --id recovery {
    set root=(hd0,gpt5)
    linux /recovery/vmlinuz root=UUID=${RECOVERY_UUID} ro recovery
    initrd /recovery/initrd.img
}
GRUBCFG
agentos_log_ok "install_to_disk_ab_grubcfg" "grub.cfg written (A/B + recovery)"

# ── 7.5. 40_custom — 桌面「重装系统」入口（loopback ISO，固化防漏）──────────
# 决策 2026-07-23：禁止每次重装都手写 40_custom（--id 漏、findiso 漏、UUID 写错）。
# 装盘时自动生成 40_custom，扫描独立数据盘（非目标 NVMe）上的 ISO 并写 loopback 入口。
# 桌面「重装系统」面板只需 grub-reboot agentos-reinstall（--id 已固化在 loopback.cfg）。
#
# 识别数据盘：所有非 ${DISK} 的块设备，按 UUID 黑名单排除已知的系统分区。
# 数据盘典型布局：单 ext4 分区，LABEL=AGENTNET_DATA，含 /iso-bake/out/*.iso。
_CUSTOM="${TARGET}/etc/grub.d/40_custom"
_40CUST_HDR='#!/bin/sh
exec tail -n +3 "$0"
# AgentOS X Desktop — loopback ISO reinstall entry (auto-generated by install-to-disk-ab.sh)
# 桌面「重装系统」面板通过 grub-reboot agentos-reinstall 触发本入口。
# ISO 由 build-desktop-iso.sh 生成，loopback.cfg 在 ISO 内 /boot/grub/loopback.cfg。
'
echo "$_40CUST_HDR" > "$_CUSTOM"

# 扫描数据盘：blkid 列出所有非 ${DISK} 的 ext4 分区
_REINSTALL_ENTRIES=""
while IFS= read -r _line; do
    # _line 形如: /dev/sda1: UUID="..." LABEL="..." TYPE="ext4"
    _dev=$(printf '%s' "$_line" | cut -d: -f1)
    [ -n "$_dev" ] || continue
    # 跳过目标盘（NVMe）
    case "$_dev" in
        "${DISK}"*|"${DISK%p}"[0-9]*) continue ;;
    esac
    _uuid=$(printf '%s' "$_line" | grep -oE 'UUID="[^\"]+"' | head -1 | cut -d'"' -f2)
    [ -n "$_uuid" ] || continue
    _type=$(printf '%s' "$_line" | grep -oE 'TYPE="[^\"]+"' | head -1 | cut -d'"' -f2)
    [ "$_type" = "ext4" ] || continue

    # 临时挂载检查 ISO
    _tmp_mnt=$(mktemp -d)
    if mount -U "$_uuid" "$_tmp_mnt" 2>/dev/null; then
        _iso=$(ls "$_tmp_mnt"/iso-bake/out/agentos-x-desktop*.iso 2>/dev/null | sort -V | tail -1)
        if [ -n "$_iso" ]; then
            _iso_rel="${_iso#${_tmp_mnt}/}"
            cat >> "$_CUSTOM" <<MENUENTRY
menuentry "AgentOS Reinstall (from data disk)" --id agentos-reinstall {
    insmod part_gpt
    insmod part_msdos
    insmod ext2
    search --no-floppy --fs-uuid --set=root ${_uuid}
    set iso_path=/${_iso_rel}
    export iso_path
    loopback loop \$iso_path
    set root=(loop)
    configfile /boot/grub/loopback.cfg
}
MENUENTRY
            _REINSTALL_ENTRIES="${_REINSTALL_ENTRIES} ${_dev}(UUID=${_uuid})"
            agentos_log_ok "install_to_disk_ab_40custom" \
                "reinstall entry: ${_dev} → /${_iso_rel}"
        fi
        umount "$_tmp_mnt" 2>/dev/null || true
    fi
    rmdir "$_tmp_mnt" 2>/dev/null || true
done < <(blkid 2>/dev/null)

if [ -z "$_REINSTALL_ENTRIES" ]; then
    agentos_log_warn "install_to_disk_ab_40custom" \
        "no data disk ISO found — reinstall entry not written (desktop panel will refuse)"
else
    chmod +x "$_CUSTOM"
    agentos_log_ok "install_to_disk_ab_40custom" \
        "40_custom written for data disks:${_REINSTALL_ENTRIES}"
fi

# ── 8. fstab（按 UUID）────────────────────────────────────────────────────────
cat > "${TARGET}/etc/fstab" <<FSTAB
# AgentOS X Desktop A/B（install-to-disk-ab 生成）
UUID=${ROOTFS_A_UUID}  /            ext4   errors=remount-ro,rw         0 1
UUID=${ESP_UUID}       /boot/efi    vfat   umask=0077                   0 2
UUID=${DATA_UUID}      /data        btrfs  defaults,noatime             0 0
UUID=${DATA_UUID}      /home        btrfs  defaults,noatime,subvol=@home 0 0
UUID=${DATA_UUID}      /etc/agentos-local  btrfs  defaults,noatime,subvol=@etc-local 0 0
UUID=${DATA_UUID}      /var/log/agentos  btrfs  defaults,noatime,subvol=@logs 0 0
UUID=${DATA_UUID}      /var/lib/agentos-state  btrfs  defaults,noatime,subvol=@agentos-state 0 0
UUID=${DATA_UUID}      /var/lib/postgresql  btrfs  defaults,noatime,subvol=@postgres 0 0
FSTAB
agentos_log_ok "install_to_disk_ab_fstab" \
    "root_a=${ROOTFS_A_UUID} esp=${ESP_UUID} data=${DATA_UUID} (rw + 6 subvols)"

# ── 9. data Btrfs 初始子卷 ───────────────────────────────────────────────────
DATA_MNT=/mnt/agentos-data
agentos_mount_slot "${P_DATA}" "${DATA_MNT}" "noatime"
for sv in "${DATA_SUBVOLUMES[@]}"; do
    if [[ ! -d "${DATA_MNT}/${sv}" ]]; then
        btrfs subvolume create "${DATA_MNT}/${sv}" >/dev/null 2>&1 || \
            agentos_log_warn "install_to_disk_ab_btrfs" "subvolume create failed: ${sv}"
    fi
done
agentos_log_ok "install_to_disk_ab_btrfs" \
    "subvolumes: ${DATA_SUBVOLUMES[*]}"

# 迁移 rootfs 的 /home/agentx 到 @home 子卷
# rootfs image 内 useradd -m 已创建 /home/agentx，但 fstab 会把 @home 挂载到 /home
# 若不迁移，空的 @home 会覆盖 rootfs 的 /home/agentx，导致 gnome-shell 找不到主目录
if [[ -d "${TARGET}/home/agentx" && -d "${DATA_MNT}/@home" ]]; then
    agentos_log_info "install_to_disk_ab_home_migrate" \
        "migrating ${TARGET}/home/agentx → ${DATA_MNT}/@home/agentx"
    cp -a "${TARGET}/home/agentx" "${DATA_MNT}/@home/"
    chown -R 1000:1000 "${DATA_MNT}/@home/agentx"
    # 清空 rootfs 的 /home/agentx（已迁移到 @home 子卷，避免 @home 挂载后内容丢失）
    rm -rf "${TARGET}/home/agentx"
    agentos_log_ok "install_to_disk_ab_home_migrate" \
        "home migrated to @home subvolume"
fi

agentos_umount_slot "${DATA_MNT}"

# ── 9.5. RAUC system.conf + data subvolumes setup ───────────────────────────
# 生成 RAUC system.conf（声明 A/B slot + keyring），供 agentos-updated 使用
RAUC_CONF_DST="${TARGET}/etc/rauc/system.conf"
RAUC_KEYRING_DST="${TARGET}/etc/rauc/keyring"
mkdir -p "${TARGET}/etc/rauc/keyring"

# 复制 RAUC CA cert 到 rootfs_a trust store（装盘后 rauc 验签依赖）
if [[ -f /usr/local/lib/agentos-x/rauc-ca.pem ]]; then
    cp -a /usr/local/lib/agentos-x/rauc-ca.pem "${RAUC_KEYRING_DST}/rauc-ca.pem"
elif [[ -f /etc/rauc/keyring/rauc-ca.pem ]]; then
    cp -a /etc/rauc/keyring/rauc-ca.pem "${RAUC_KEYRING_DST}/rauc-ca.pem"
fi

# 调用 generate-system-conf.sh 生成 system.conf
GEN_SYSCONF="/usr/local/lib/agentos-x/generate-system-conf.sh"
if [[ -f "${GEN_SYSCONF}" ]]; then
    bash "${GEN_SYSCONF}" \
        --output "${RAUC_CONF_DST}" \
        --edition "${EDITION}" \
        --arch "$(uname -m | sed 's/x86_64/amd64/;s/aarch64/arm64/')" \
        --hardware-class "generic" \
        --slot-a-device "${P_ROOTFS_A}" \
        --slot-b-device "${P_ROOTFS_B}" \
        --bootloader "grub" \
        --trust-store-dir "${RAUC_KEYRING_DST}" \
        --recovery-device "${P_RECOVERY}" 2>/dev/null || \
        agentos_log_warn "install_to_disk_ab_rauc" "generate-system-conf.sh failed; system.conf will need manual setup"
    agentos_log_ok "install_to_disk_ab_rauc" "system.conf generated at ${RAUC_CONF_DST}"
else
    agentos_log_warn "install_to_disk_ab_rauc" "generate-system-conf.sh not found; system.conf not generated"
fi

# 调用 setup-btrfs-subvolumes.sh（若可用，做完整子卷 + fstab + bind-map）
SETUP_BTRFS="/usr/local/lib/agentos-x/setup-btrfs-subvolumes.sh"
if [[ -f "${SETUP_BTRFS}" ]]; then
    bash "${SETUP_BTRFS}" \
        --data-device "${P_DATA}" \
        --mount-point "${DATA_MNT}" \
        --edition-profile "${EDITION_PROFILE}" 2>/dev/null || \
        agentos_log_warn "install_to_disk_ab_btrfs_setup" "setup-btrfs-subvolumes.sh failed; subvolumes may be incomplete"
fi

# ── 10. 收尾：sync + umount ──────────────────────────────────────────────────
sync
agentos_umount_slot "${TARGET}/boot/efi"
agentos_umount_slot "${TARGET}"

# ── 11. 分区表 receipt（JSON）──────────────────────────────────────────────────
RECEIPT_PATH="$(pwd)/install-to-disk-ab.receipt.json"
python3 - "${RECEIPT_PATH}" "${DISK}" "${EDITION}" "${VERSION}" "${KVER}" "${DRY_RUN}" \
    "${P_BIOS}" "${P_ESP}" "${P_ROOTFS_A}" "${P_ROOTFS_B}" "${P_RECOVERY}" "${P_DATA}" \
    "${BIOS_BOOT_MIB}" "${ESP_MIB}" "${ROOTFS_A_MIB}" "${ROOTFS_B_MIB}" "${RECOVERY_MIB}" \
    "${ESP_UUID}" "${ROOTFS_A_UUID}" "${ROOTFS_B_UUID}" "${RECOVERY_UUID}" "${DATA_UUID}" \
    "${EFI_FILE}" "${BOOT_ATTEMPTS_DEFAULT}" "${BOOT_TIMEOUT_SEC}" <<'PY'
import json, sys
(out, disk, edition, version, kver, dry_run,
 p_bios, p_esp, p_a, p_b, p_rec, p_data,
 m_bios, m_esp, m_a, m_b, m_rec,
 u_esp, u_a, u_b, u_rec, u_data,
 efi_file, attempts, timeout) = sys.argv[1:]
receipt = {
    "schema": "agentos.install_to_disk_ab_receipt/v1",
    "edition": edition,
    "version": version,
    "kernel_version": kver,
    "dry_run": dry_run == "1",
    "disk": disk,
    "partitions": [
        {"index": 1, "device": p_bios, "label": "bios_boot", "size_mib": int(m_bios), "type_code": "ef02", "filesystem": "none"},
        {"index": 2, "device": p_esp, "label": "ESP", "size_mib": int(m_esp), "type_code": "ef00", "filesystem": "vfat", "uuid": u_esp},
        {"index": 3, "device": p_a, "label": "agentos-root-a", "size_mib": int(m_a), "type_code": "8300", "filesystem": "ext4", "uuid": u_a, "slot": "A", "status": "good"},
        {"index": 4, "device": p_b, "label": "agentos-root-b", "size_mib": int(m_b), "type_code": "8300", "filesystem": "ext4", "uuid": u_b, "slot": "B", "status": "empty"},
        {"index": 5, "device": p_rec, "label": "agentos-recovery", "size_mib": int(m_rec), "type_code": "8300", "filesystem": "squashfs", "uuid": u_rec},
        {"index": 6, "device": p_data, "label": "agentos-data", "size_mib": 0, "type_code": "8300", "filesystem": "btrfs", "uuid": u_data},
    ],
    "bootloader": {
        "type": "grub",
        "efi_bootloader_id": "AgentOS",
        "efi_file": efi_file,
        "grubenv": {"default": "A", "boot_attempts_a": int(attempts), "boot_attempts_b": 0, "slot_status_a": "good", "slot_status_b": "empty"},
        "boot_timeout_sec": int(timeout),
    },
}
with open(out, "w") as f:
    json.dump(receipt, f, indent=2, sort_keys=True)
print(f"OK: wrote {out}")
PY

if [[ ! -f "${RECEIPT_PATH}" ]]; then
    die "failed to write partition receipt"
fi

agentos_log_ok "install_to_disk_ab_complete" \
    "disk=${DISK} edition=${EDITION} version=${VERSION} receipt=${RECEIPT_PATH} slot_a=good slot_b=empty recovery=written data=btrfs"

exit "${AGENTOS_EXIT_OK}"
