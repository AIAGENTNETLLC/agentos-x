#!/usr/bin/env bash
# AgentOS X Server · A/B + Data + Recovery 裸盘装盘器（shell 池脚本）
#
# 阶段三布局（UEFI GPT，所有尺寸由 edition profile 注入，不硬编码）：
#   p1 BIOS boot   2 MiB   ef02  (legacy BIOS grubEmbed fallback)
#   p2 ESP         1 GiB   ef00  vfat  (签名 EFI bootloader + GRUB core)
#   p3 rootfs_a    24 GiB  8300  ext4  (active slot A · kernel/initramfs/modules 在 /boot)
#   p4 rootfs_b    24 GiB  8300  ext4  (inactive slot B · 对称)
#   p5 recovery    4 GiB   8300  squashfs/ext4 (签名救援环境)
#   p6 data        剩余    8300  btrfs (跨 slot 共享 · @home/@postgres/@agentos-state/...)
#
# 与 Desktop 版差异：
#   - rootfs_a/b 24 GiB（Server profile，无桌面栈）
#   - 不安装 display manager
#   - 启用 SSH server + AgentX API 服务
#   - GRUB 串口控制台（headless）
#   - Server 健康门禁（network/postgres/agentx_api/audit/remote_mgmt）
#
# 契约：
#   - 顶部 MUST source deploy/lib/agentos-common.sh
#   - 不硬编码路径/版本/分区大小，均通过参数或 edition profile JSON 注入
#   - 退出码使用 AGENTOS_EXIT_* 常量
#   - 结构化日志走 agentos_log_*
#
# 用法：
#   install-to-disk-ab.sh \
#     --disk <device> \
#     --edition-profile <edition-profile-server.json> \
#     --rootfs-image <rootfs.ext4> \
#     --boot-artifacts <dir> \
#     --recovery-image <recovery.squashfs> \
#     [--version <version>] \
#     [--dry-run]
#
# 危险：清空目标磁盘。需 root。
set -euo pipefail

source "$(dirname "$0")/../lib/agentos-common.sh"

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
  --edition-profile <edition-profile-server.json> \\
  --rootfs-image <rootfs.ext4> \\
  --boot-artifacts <dir> \\
  --recovery-image <recovery.squashfs> \\
  [--version <version>] [--dry-run]

Required:
  --disk              target block device (e.g. /dev/sda, /dev/nvme0n1)
  --edition-profile   server edition profile JSON (partition sizes + min_disk_gb)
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
[[ "${EDITION}" == "server" ]] || die "edition profile .edition != server（got ${EDITION}）"
MIN_DISK_GB="$(agentos_profile_get "${EDITION_PROFILE}" '.min_disk_gb')"
BIOS_BOOT_MIB="$(agentos_profile_get "${EDITION_PROFILE}" '.partitions.bios_boot.size_mib')"
ESP_MIB="$(agentos_profile_get "${EDITION_PROFILE}" '.partitions.esp.size_mib')"
ROOTFS_A_MIB="$(agentos_profile_get "${EDITION_PROFILE}" '.partitions.rootfs_a.size_mib')"
ROOTFS_B_MIB="$(agentos_profile_get "${EDITION_PROFILE}" '.partitions.rootfs_b.size_mib')"
RECOVERY_MIB="$(agentos_profile_get "${EDITION_PROFILE}" '.partitions.recovery.size_mib')"
ESP_LABEL="$(agentos_profile_get "${EDITION_PROFILE}" '.partitions.esp.label')"
ROOTFS_B_LABEL="$(agentos_profile_get "${EDITION_PROFILE}" '.partitions.rootfs_b.label')"
DATA_LABEL="$(agentos_profile_get "${EDITION_PROFILE}" '.partitions.data.label')"
EFI_BOOTLOADER_ID="$(agentos_profile_get "${EDITION_PROFILE}" '.bootloader.efi_bootloader_id')"
BOOT_ATTEMPTS_DEFAULT="$(agentos_profile_get "${EDITION_PROFILE}" '.bootloader.boot_attempts_default')"
BOOT_TIMEOUT_SEC="$(agentos_profile_get "${EDITION_PROFILE}" '.bootloader.boot_timeout_sec')"

# 串口控制台配置（Server headless）
SERIAL_ENABLED="$(agentos_profile_get "${EDITION_PROFILE}" '.bootloader.serial_console.enabled // false')"
SERIAL_CMDLINE=""
if [[ "${SERIAL_ENABLED}" == "true" ]]; then
    SERIAL_CMDLINE="$(agentos_profile_get "${EDITION_PROFILE}" '.bootloader.serial_console.cmdline')"
fi

# data subvolumes
mapfile -t DATA_SUBVOLUMES < <(agentos_profile_get "${EDITION_PROFILE}" '.partitions.data.subvolumes[]')

# Server services（SSH + AgentX API）
mapfile -t SERVER_SERVICES_ENABLED < <(agentos_profile_get "${EDITION_PROFILE}" '.services.enabled[]')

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
    "edition=${EDITION} disk=${DISK} min_disk_gb=${MIN_DISK_GB} version=${VERSION} kver=${KVER} serial=${SERIAL_ENABLED} dry_run=${DRY_RUN}"

# ── 最小容量检查（写盘前）─────────────────────────────────────────────────────
MIN_BYTES=$(( MIN_DISK_GB * 1024 * 1024 * 1024 ))
if [[ "${DRY_RUN}" -eq 0 ]]; then
    agentos_check_min_capacity "${DISK}" "${MIN_BYTES}" \
        || die "磁盘容量不足（要求 >= ${MIN_DISK_GB} GiB）"
else
    agentos_log_warn "install_to_disk_ab" "dry-run: skipping capacity check on ${DISK}"
fi

# ── 分区设备名派生 ────────────────────────────────────────────────────────────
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

# ── dry-run：只输出 receipt ──────────────────────────────────────────────────
if [[ "${DRY_RUN}" -eq 1 ]]; then
    agentos_log_warn "install_to_disk_ab" \
        "dry-run: would partition ${DISK} (bios=${BIOS_BOOT_MIB}M esp=${ESP_MIB}M rootfs_a=${ROOTFS_A_MIB}M rootfs_b=${ROOTFS_B_MIB}M recovery=${RECOVERY_MIB}M data=remaining)"
    RECEIPT_PATH="$(pwd)/install-to-disk-ab-server.receipt.json"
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
sgdisk -n "1:0:+${BIOS_BOOT_MIB}M" -t1:ef02 -c1:BIOSBOOT "${DISK}" >/dev/null
sgdisk -n "2:0:+${ESP_MIB}M" -t2:ef00 -c2:ESP "${DISK}" >/dev/null
sgdisk -n "3:0:+${ROOTFS_A_MIB}M" -t3:8300 -c3:ROOTFS_A "${DISK}" >/dev/null
sgdisk -n "4:0:+${ROOTFS_B_MIB}M" -t4:8300 -c4:ROOTFS_B "${DISK}" >/dev/null
sgdisk -n "5:0:+${RECOVERY_MIB}M" -t5:8300 -c5:RECOVERY "${DISK}" >/dev/null
sgdisk -n "6:0:0" -t6:8300 -c6:DATA "${DISK}" >/dev/null
partprobe "${DISK}" 2>/dev/null || true
udevadm settle 2>/dev/null || true
sleep 1

agentos_log_ok "install_to_disk_ab_partition" "GPT 6 partitions created on ${DISK}"

# ── 2. 格式化 ────────────────────────────────────────────────────────────────
mkfs.fat -F32 -n "${ESP_LABEL}" "${P_ESP}" >/dev/null
mkfs.ext4 -F -L "${ROOTFS_B_LABEL}" "${P_ROOTFS_B}" >/dev/null
mkfs.btrfs -f -L "${DATA_LABEL}" "${P_DATA}" >/dev/null
agentos_log_ok "install_to_disk_ab_format" "ESP + rootfs_b + data formatted"

# ── 3. 写 rootfs-image → rootfs_a ────────────────────────────────────────────
agentos_log_info "install_to_disk_ab_write_rootfs" "src=${ROOTFS_IMAGE} dst=${P_ROOTFS_A}"
ROOTFS_IMG_SIZE="$(stat -c '%s' "${ROOTFS_IMAGE}" 2>/dev/null || stat -f '%z' "${ROOTFS_IMAGE}")"
dd if="${ROOTFS_IMAGE}" of="${P_ROOTFS_A}" bs=8M status=none conv=fsync
if command -v resize2fs >/dev/null 2>&1; then
    e2fsck -f -y "${P_ROOTFS_A}" >/dev/null 2>&1 || true
    resize2fs "${P_ROOTFS_A}" >/dev/null 2>&1 || true
fi
agentos_log_ok "install_to_disk_ab_write_rootfs" "rootfs_a written src_size=${ROOTFS_IMG_SIZE}"

# ── 4. 挂载 rootfs_a → 复制 boot artifacts ────────────────────────────────────
TARGET=/mnt/agentos-target
agentos_mount_slot "${P_ROOTFS_A}" "${TARGET}"

# 修复 /tmp 权限（1777 sticky bit，X Wayland / D-Bus 套接字必需）
# rootfs image 烤入时 /tmp 权限可能不正确（755），A/B 装盘器必须显式修正
chmod 1777 "${TARGET}/tmp"

mkdir -p "${TARGET}/boot"
install -D -m 644 "${BOOT_ARTIFACTS}/vmlinuz-${KVER}" "${TARGET}/boot/vmlinuz-${KVER}"
install -D -m 644 "${BOOT_ARTIFACTS}/initrd.img-${KVER}" "${TARGET}/boot/initrd.img-${KVER}"
ln -sfn "vmlinuz-${KVER}" "${TARGET}/boot/vmlinuz"
ln -sfn "initrd.img-${KVER}" "${TARGET}/boot/initrd.img"

if [[ -d "${BOOT_ARTIFACTS}/modules/${KVER}" ]]; then
    mkdir -p "${TARGET}/lib/modules"
    rsync -a "${BOOT_ARTIFACTS}/modules/${KVER}/" "${TARGET}/lib/modules/${KVER}/"
    agentos_log_ok "install_to_disk_ab_kernel" "modules ${KVER} copied"
fi

agentos_log_ok "install_to_disk_ab_kernel" \
    "kernel+initramfs in rootfs_a /boot: vmlinuz-${KVER} + initrd.img-${KVER}"

# ── 5. 挂载 ESP → 安装 GRUB ──────────────────────────────────────────────────
mkdir -p "${TARGET}/boot/efi"
agentos_mount_slot "${P_ESP}" "${TARGET}/boot/efi"

# 写 recovery image
agentos_log_info "install_to_disk_ab_recovery" "src=${RECOVERY_IMAGE} dst=${P_RECOVERY}"
dd if="${RECOVERY_IMAGE}" of="${P_RECOVERY}" bs=8M status=none conv=fsync

mkdir -p "${TARGET}/boot/grub"
if command -v grub-install >/dev/null 2>&1; then
    grub-install --target=x86_64-efi \
        --efi-directory="${TARGET}/boot/efi" \
        --boot-directory="${TARGET}/boot" \
        --bootloader-id="${EFI_BOOTLOADER_ID}" \
        --removable --no-nvram 2>/dev/null || \
    agentos_log_warn "install_to_disk_ab_grub" "grub-install EFI failed"
    grub-install --target=i386-pc \
        --boot-directory="${TARGET}/boot" "${DISK}" 2>/dev/null || true
fi

# 版本化 EFI 文件名 + efibootmgr boot entry
EFI_FILE="agentos-x-v${VERSION}.efi"
EFI_DIR="${TARGET}/boot/efi/EFI/AgentOS"
mkdir -p "${EFI_DIR}"
if [[ -f "${TARGET}/boot/efi/EFI/BOOT/BOOTX64.EFI" ]]; then
    cp -a "${TARGET}/boot/efi/EFI/BOOT/BOOTX64.EFI" "${EFI_DIR}/${EFI_FILE}"
elif [[ -f "${EFI_DIR}/grubx64.efi" ]]; then
    cp -a "${EFI_DIR}/grubx64.efi" "${EFI_DIR}/${EFI_FILE}"
fi

if command -v efibootmgr >/dev/null 2>&1; then
    while IFS= read -r entry_id; do
        [[ -n "${entry_id}" ]] && efibootmgr -b "${entry_id}" -B >/dev/null 2>&1 || true
    done < <(efibootmgr 2>/dev/null | awk -F'\t' '/AgentOS/ {gsub(/Boot/,"",$1); gsub(/\*/,"",$1); print $1}' || true)
    efibootmgr --create \
        --disk "${DISK}" --part 2 \
        --label "AgentOS X Server v${VERSION}" \
        --loader "\\EFI\\AgentOS\\${EFI_FILE}" \
        >/dev/null 2>&1 || agentos_log_warn "install_to_disk_ab_efibootmgr" "efibootmgr create failed"
    agentos_log_ok "install_to_disk_ab_efibootmgr" "boot entry: AgentOS X Server v${VERSION}"
fi

# ── 6. grubenv A/B slot 切换配置 ─────────────────────────────────────────────
GRUBENV="${TARGET}/boot/grub/grubenv"
mkdir -p "${TARGET}/boot/grub"
if command -v grub-editenv >/dev/null 2>&1; then
    if [[ ! -f "${GRUBENV}" ]]; then
        grub-editenv "${GRUBENV}" create 2>/dev/null || true
    fi
    grub-editenv "${GRUBENV}" set default=A 2>/dev/null || true
    grub-editenv "${GRUBENV}" set timeout="${BOOT_TIMEOUT_SEC}" 2>/dev/null || true
    grub-editenv "${GRUBENV}" set boot_attempts_remaining_a="${BOOT_ATTEMPTS_DEFAULT}" 2>/dev/null || true
    grub-editenv "${GRUBENV}" set boot_attempts_remaining_b=0 2>/dev/null || true
    grub-editenv "${GRUBENV}" set slot_status_a=good 2>/dev/null || true
    grub-editenv "${GRUBENV}" set slot_status_b=empty 2>/dev/null || true
    grub-editenv "${GRUBENV}" set agentos_version="${VERSION}" 2>/dev/null || true
else
    agentos_log_warn "install_to_disk_ab_grubenv" "grub-editenv unavailable"
fi
agentos_log_ok "install_to_disk_ab_grubenv" \
    "default=A timeout=${BOOT_TIMEOUT_SEC} attempts_a=${BOOT_ATTEMPTS_DEFAULT} slot_a=good slot_b=empty"

# ── 7. grub.cfg（Server headless · 串口控制台）──────────────────────────────
ROOTFS_A_UUID="$(blkid -s UUID -o value "${P_ROOTFS_A}")"
ROOTFS_B_UUID="$(blkid -s UUID -o value "${P_ROOTFS_B}")"
ESP_UUID="$(blkid -s UUID -o value "${P_ESP}")"
RECOVERY_UUID="$(blkid -s UUID -o value "${P_RECOVERY}" 2>/dev/null || echo "")"
DATA_UUID="$(blkid -s UUID -o value "${P_DATA}")"

# Server kernel cmdline：串口 + 无 quiet splash（headless）
SERVER_CMDLINE="${SERIAL_CMDLINE} agentos.slot="
{
    echo "# AgentOS X Server A/B GRUB config (generated by install-to-disk-ab.sh)"
    echo "set default=\"\${default}\""
    echo "set timeout=\"${BOOT_TIMEOUT_SEC}\""
    if [[ "${SERIAL_ENABLED}" == "true" ]]; then
        echo "serial --speed=115200 --unit=0 --word=8 --parity=no --stop=1"
        echo "terminal_input serial console"
        echo "terminal_output serial console"
    fi
    echo "insmod part_gpt"
    echo "insmod ext2"
    echo "insmod fat"
    echo "insmod squashfs"
    echo ""
    echo "# Slot A (active)"
    echo "menuentry \"AgentOS X Server (Slot A) v${VERSION}\" --id A {"
    echo "    set root=(hd0,gpt3)"
    echo "    linux /boot/vmlinuz-${KVER} root=UUID=${ROOTFS_A_UUID} ro ${SERVER_CMDLINE}A"
    echo "    initrd /boot/initrd.img-${KVER}"
    echo "}"
    echo ""
    echo "# Slot B (inactive)"
    echo "menuentry \"AgentOS X Server (Slot B) v${VERSION}\" --id B {"
    echo "    set root=(hd0,gpt4)"
    echo "    linux /boot/vmlinuz-${KVER} root=UUID=${ROOTFS_B_UUID} ro ${SERVER_CMDLINE}B"
    echo "    initrd /boot/initrd.img-${KVER}"
    echo "}"
    echo ""
    echo "# Recovery"
    echo "menuentry \"AgentOS X Server Recovery\" --id recovery {"
    echo "    set root=(hd0,gpt5)"
    echo "    linux /recovery/vmlinuz root=UUID=${RECOVERY_UUID} ro recovery ${SERIAL_CMDLINE}"
    echo "    initrd /recovery/initrd.img"
    echo "}"
} > "${TARGET}/boot/grub/grub.cfg"
agentos_log_ok "install_to_disk_ab_grubcfg" "grub.cfg written (Server A/B + recovery, serial=${SERIAL_ENABLED})"

# ── 8. fstab ─────────────────────────────────────────────────────────────────
cat > "${TARGET}/etc/fstab" <<FSTAB
# AgentOS X Server A/B（install-to-disk-ab 生成）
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

# ── 9. Server 服务启用（SSH + AgentX API · 健康门禁）──────────────────────────
# 标记服务启用清单到 rootfs（systemd enable 在首次启动由 firstboot/agentos-boot-commit 完成）
mkdir -p "${TARGET}/etc/agentx"
python3 - "${TARGET}/etc/agentx/server-services.json" "${SERVER_SERVICES_ENABLED[@]}" <<'PY'
import json, sys
out = sys.argv[1]
services = sys.argv[2:]
doc = {
    "schema": "agentos.server_services/v1",
    "enabled": services,
    "health_gates": [
        "boot", "kernel", "driver", "firmware", "rootfs", "systemd", "data",
        "agentx", "security", "update",
        "server_network", "server_postgres", "server_agentx_api",
        "server_audit", "server_remote_mgmt"
    ],
}
with open(out, "w") as f:
    json.dump(doc, f, indent=2, sort_keys=True)
print(f"OK: wrote {out}")
PY
agentos_log_ok "install_to_disk_ab_services" \
    "server services: ${SERVER_SERVICES_ENABLED[*]}"

# ── 10. data Btrfs 初始子卷 ───────────────────────────────────────────────────
DATA_MNT=/mnt/agentos-data
agentos_mount_slot "${P_DATA}" "${DATA_MNT}" "noatime"
for sv in "${DATA_SUBVOLUMES[@]}"; do
    if [[ ! -d "${DATA_MNT}/${sv}" ]]; then
        btrfs subvolume create "${DATA_MNT}/${sv}" >/dev/null 2>&1 || \
            agentos_log_warn "install_to_disk_ab_btrfs" "subvolume create failed: ${sv}"
    fi
done
agentos_log_ok "install_to_disk_ab_btrfs" "subvolumes: ${DATA_SUBVOLUMES[*]}"

# 迁移 rootfs 的 /home/agentx 到 @home 子卷（若存在）
# rootfs image 内 useradd -m 可能已创建 /home/agentx，但 fstab 会把 @home 挂载到 /home
# 若不迁移，空的 @home 会覆盖 rootfs 的 /home/agentx
if [[ -d "${TARGET}/home/agentx" && -d "${DATA_MNT}/@home" ]]; then
    agentos_log_info "install_to_disk_ab_home_migrate" \
        "migrating ${TARGET}/home/agentx → ${DATA_MNT}/@home/agentx"
    cp -a "${TARGET}/home/agentx" "${DATA_MNT}/@home/"
    chown -R 1000:1000 "${DATA_MNT}/@home/agentx"
    rm -rf "${TARGET}/home/agentx"
    agentos_log_ok "install_to_disk_ab_home_migrate" \
        "home migrated to @home subvolume"
fi

agentos_umount_slot "${DATA_MNT}"

# ── 11. 收尾 ──────────────────────────────────────────────────────────────────
sync
agentos_umount_slot "${TARGET}/boot/efi"
agentos_umount_slot "${TARGET}"

# ── 12. 分区表 receipt ─────────────────────────────────────────────────────────
RECEIPT_PATH="$(pwd)/install-to-disk-ab-server.receipt.json"
python3 - "${RECEIPT_PATH}" "${DISK}" "${EDITION}" "${VERSION}" "${KVER}" "${DRY_RUN}" \
    "${P_BIOS}" "${P_ESP}" "${P_ROOTFS_A}" "${P_ROOTFS_B}" "${P_RECOVERY}" "${P_DATA}" \
    "${BIOS_BOOT_MIB}" "${ESP_MIB}" "${ROOTFS_A_MIB}" "${ROOTFS_B_MIB}" "${RECOVERY_MIB}" \
    "${ESP_UUID}" "${ROOTFS_A_UUID}" "${ROOTFS_B_UUID}" "${RECOVERY_UUID}" "${DATA_UUID}" \
    "${EFI_FILE}" "${BOOT_ATTEMPTS_DEFAULT}" "${BOOT_TIMEOUT_SEC}" "${SERIAL_ENABLED}" <<'PY'
import json, sys
(out, disk, edition, version, kver, dry_run,
 p_bios, p_esp, p_a, p_b, p_rec, p_data,
 m_bios, m_esp, m_a, m_b, m_rec,
 u_esp, u_a, u_b, u_rec, u_data,
 efi_file, attempts, timeout, serial) = sys.argv[1:]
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
        "serial_console": serial == "true",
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
    "disk=${DISK} edition=${EDITION} version=${VERSION} receipt=${RECEIPT_PATH} slot_a=good slot_b=empty recovery=written data=btrfs serial=${SERIAL_ENABLED}"

exit "${AGENTOS_EXIT_OK}"
