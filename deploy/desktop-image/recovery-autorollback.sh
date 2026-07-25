#!/usr/bin/env bash
# AgentOS X Recovery — 启动时自动检测升级标记并回滚
#
# 由 recovery 环境的 systemd service 调用（agentos-recovery-autorollback.service）
# 逻辑（设计文档 §6.3）：
#   1. 检测 /var/lib/agentos-state/upgrade-in-progress（OTA/常规重装标记）
#      - 有则自动回滚到 @rootfs.pre-upgrade-* 快照
#      - 如 p5 有 @postgres.pre-upgrade-* 快照，一并回滚
#      - 清除标记 + grub-editenv 清除 boot_fallback + 重启
#   2. 检测 /var/lib/agentos-state/wipe-in-progress（全量重装标记）
#      - 不自动回滚（无快照）
#      - 启动 recovery 桌面，提示用户重新装盘或从 sda1 恢复数据
#   3. 无标记 → 正常进入 recovery 桌面（用户手动操作）
#
# 危险：本脚本在 recovery 环境执行，会删除 @rootfs 子卷。需 root。
set -euo pipefail

log() { echo "[recovery-autorollback] $*"; }
die() { echo "[recovery-autorollback][ERR] $*" >&2; exit 1; }

# NVMe 设备名派生（nvme/mmcblk 用 pN，其余用 N）
part_dev() {
    local disk="$1" idx="$2"
    case "${disk}" in
        *nvme*|*mmcblk*) echo "${disk}p${idx}";;
        *)               echo "${disk}${idx}";;
    esac
}

# 查找 NVMe 系统盘（含 p3 btrfs + p4 squashfs + p5 btrfs）
find_nvme() {
    for dev in /dev/nvme0n1 /dev/nvme1n1 /dev/sdb /dev/sdc; do
        if [ -b "${dev}" ]; then
            # 检测 p3 是否是 btrfs
            local p3; p3=$(part_dev "${dev}" 3)
            if blkid "${p3}" 2>/dev/null | grep -q 'TYPE="btrfs"'; then
                echo "${dev}"
                return 0
            fi
        fi
    done
    return 1
}

NVME=$(find_nvme) || die "未找到 NVMe 系统盘（含 btrfs p3）"
P3=$(part_dev "${NVME}" 3)
P4=$(part_dev "${NVME}" 4)
P5=$(part_dev "${NVME}" 5)
ESP=$(part_dev "${NVME}" 2)

log "系统盘：${NVME}（p3=rootfs, p4=recovery, p5=data, p2=ESP）"

# 挂载 p3 顶层
mkdir -p /mnt/p3-top
mount -t btrfs -o subvol=/ "${P3}" /mnt/p3-top

# 检测 upgrade-in-progress 标记
STATE_FILE="/mnt/p3-top/@rootfs/var/lib/agentos-state/upgrade-in-progress"
WIPE_FILE="/mnt/p3-top/@rootfs/var/lib/agentos-state/wipe-in-progress"

if [ -f "${STATE_FILE}" ]; then
    log "检测到 upgrade-in-progress 标记，开始自动回滚..."

    # 找最近一次快照
    SNAPSHOT=$(ls -d /mnt/p3-top/@rootfs.pre-upgrade-* 2>/dev/null | sort -r | head -1)
    if [ -z "${SNAPSHOT}" ]; then
        log "ERR: 无 @rootfs.pre-upgrade-* 快照可回滚，进入 recovery 桌面等待用户操作"
        umount /mnt/p3-top
        exit 1
    fi
    log "回滚到快照：${SNAPSHOT}"

    # 回滚系统卷
    btrfs subvolume delete /mnt/p3-top/@rootfs
    btrfs subvolume snapshot "${SNAPSHOT}" /mnt/p3-top/@rootfs
    log "系统卷回滚完成"

    # 检测 p5 是否有 @postgres 快照需要回滚
    mkdir -p /mnt/p5-top
    mount -t btrfs -o subvol=/ "${P5}" /mnt/p5-top
    PG_SNAPSHOT=$(ls -d /mnt/p5-top/@snapshots/@postgres.pre-upgrade-* 2>/dev/null | sort -r | head -1)
    if [ -n "${PG_SNAPSHOT}" ]; then
        log "检测到 PG 快照，回滚 @postgres：${PG_SNAPSHOT}"
        btrfs subvolume delete /mnt/p5-top/@postgres
        btrfs subvolume snapshot "${PG_SNAPSHOT}" /mnt/p5-top/@postgres
        log "PG 数据回滚完成"
        # 清理 PG 快照
        btrfs subvolume delete "${PG_SNAPSHOT}" 2>/dev/null || true
    fi
    umount /mnt/p5-top

    # 清除标记
    rm -f "${STATE_FILE}"
    rm -f /mnt/p3-top/@rootfs/var/lib/agentos-state/upgrade-failed
    rm -f /mnt/p3-top/@rootfs/etc/agentx/needs-migration
    log "标记已清除"

    # grub-editenv 清除 boot_fallback（在 ESP 上操作）
    mkdir -p /mnt/esp
    mount -t vfat "${ESP}" /mnt/esp
    if [ -f /mnt/esp/EFI/agentos/grubenv ]; then
        grub-editenv /mnt/esp/EFI/agentos/grubenv unset boot_fallback boot_fallback_count
        log "grubenv boot_fallback 已清除"
    fi
    umount /mnt/esp

    umount /mnt/p3-top
    log "回滚完成，3 秒后重启..."
    sleep 3
    reboot

elif [ -f "${WIPE_FILE}" ]; then
    log "检测到 wipe-in-progress 标记（全量重装失败），不自动回滚（无快照）"
    log "请用户在 recovery 桌面手动操作："
    log "  1. 重新装盘：bash /usr/local/lib/agentos-x/install-to-disk.sh"
    log "  2. 从 sda1 恢复数据（如有备份）"
    umount /mnt/p3-top
    # 不重启，进入 recovery 桌面
    exit 0

else
    log "无升级标记，正常进入 recovery 桌面"
    umount /mnt/p3-top
    exit 0
fi
