#!/usr/bin/env bash
# AgentOS X 桌面·真·裸盘装盘器（在 live ISO 环境内执行）。
#
# 把当前 live rootfs 真正落到目标磁盘（裸金属/VPS），重启后从磁盘 UEFI 启动、
# 不再依赖 ISO/live。区别于 install-server.sh（在已有 Linux 上装服务）。
#
#   UEFI GPT 布局：  p1 ESP   512M vfat   → /boot/efi
#                    p2 root  剩余 ext4   → /
#   rootfs 来源：    live 合并根 /（squashfs+overlay）·rsync 落盘
#   引导：           grub-install x86_64-efi --removable（写 /EFI/BOOT/BOOTX64.EFI·
#                    OVMF/任意 UEFI 固件免 NVRAM 即可启动·避开 signed-grub prefix 坑）
#
# 用法：
#   install-to-disk.sh <target_disk>          # 显式磁盘，如 /dev/vda /dev/sda /dev/nvme0n1
#   AGENTX_INSTALL_DISK=/dev/vda install-to-disk.sh
#   install-to-disk.sh auto                    # 自动选第一块非可移动整盘（无人值守）
#
# 危险操作：会清空目标磁盘。需 root。
set -euo pipefail

DISK="${1:-${AGENTX_INSTALL_DISK:-}}"
log() { echo "[install-to-disk] $*"; }
die() { echo "[install-to-disk][ERR] $*" >&2; exit 1; }

[[ $EUID -eq 0 ]] || die "需 root"

# ── 1. 选盘 ────────────────────────────────────────────────────────────────────
auto_pick_disk() {
  # 第一块 TYPE=disk、非只读、非可移动（排除 ISO sr0/loop/可移动 U 盘）
  lsblk -dno NAME,TYPE,RM,RO | awk '$2=="disk" && $3=="0" && $4=="0" {print "/dev/"$1; exit}'
}
if [[ -z "$DISK" || "$DISK" == "auto" ]]; then
  DISK="$(auto_pick_disk)"
  [[ -n "$DISK" ]] || die "未找到可用目标磁盘（auto）"
  log "自动选定目标磁盘：$DISK"
fi
[[ -b "$DISK" ]] || die "目标不是块设备：$DISK"
# 安全：不能是当前 live 介质所在设备
LIVE_SRC="$(findmnt -no SOURCE / 2>/dev/null || true)"
if [[ -n "$LIVE_SRC" && "$LIVE_SRC" == *"$(basename "$DISK")"* ]]; then
  die "目标磁盘 $DISK 疑似 live 介质（$LIVE_SRC），拒绝"
fi
log "目标磁盘：$DISK（将被清空）"

# 分区命名：nvme/mmc 用 p1/p2/p3，sd/vd 用 1/2/3
SWAP_SIZE="${AGENTX_SWAP_SIZE:-}"  # e.g. 2G / 4096M；空表示不创建 swap
case "$DISK" in
  *nvme*|*mmcblk*) P1="${DISK}p1"; P2="${DISK}p2"; P3="${DISK}p3" ;;
  *) P1="${DISK}1"; P2="${DISK}2"; P3="${DISK}3" ;;
esac

# ── 2. 分区 + 格式化 ──────────────────────────────────────────────────────────
if [[ -n "$SWAP_SIZE" ]]; then
  log "GPT 分区（ESP 512M + root 剩余 - $SWAP_SIZE swap）..."
else
  log "GPT 分区（ESP 512M + root 剩余）..."
fi
wipefs -a "$DISK" >/dev/null 2>&1 || true
sgdisk -Z "$DISK" >/dev/null
sgdisk -n1:0:+512M -t1:ef00 -c1:ESP "$DISK" >/dev/null
if [[ -n "$SWAP_SIZE" ]]; then
  sgdisk -n2:0:-"$SWAP_SIZE" -t2:8300 -c2:root "$DISK" >/dev/null
  sgdisk -n3:0:0            -t3:8200 -c3:swap "$DISK" >/dev/null
else
  sgdisk -n2:0:0     -t2:8300 -c2:root "$DISK" >/dev/null
fi
partprobe "$DISK" 2>/dev/null || true; udevadm settle 2>/dev/null || true; sleep 1

log "格式化 ESP(vfat) + root(ext4)..."
mkfs.fat -F32 -n ESP "$P1" >/dev/null
mkfs.ext4 -F -L agentos-root "$P2" >/dev/null
if [[ -n "$SWAP_SIZE" ]]; then
  log "格式化 swap $SWAP_SIZE..."
  mkswap -L agentos-swap "$P3" >/dev/null
fi

# ── 3. 挂载 + rsync live rootfs → 磁盘 ────────────────────────────────────────
TARGET=/mnt/agentos-target
mkdir -p "$TARGET"
mount "$P2" "$TARGET"
mkdir -p "$TARGET/boot/efi"
mount "$P1" "$TARGET/boot/efi"

log "rsync live rootfs → $TARGET（排除虚拟 fs + live 残留）..."
rsync -aHAXx --numeric-ids \
  --exclude=/proc/ --exclude=/sys/ --exclude=/dev/ --exclude=/run/ \
  --exclude=/mnt/ --exclude=/media/ --exclude=/tmp/* --exclude=/var/tmp/* \
  --exclude=/lost+found --exclude=/cdrom/ --exclude=/etc/fstab \
  --exclude='/var/lib/live/*' \
  / "$TARGET/"
# 重建必要虚拟挂载点
mkdir -p "$TARGET"/{proc,sys,dev,run,tmp,mnt,media}
chmod 1777 "$TARGET/tmp"

# ── 4. /etc/fstab（按 UUID）──────────────────────────────────────────────────
ROOT_UUID="$(blkid -s UUID -o value "$P2")"
ESP_UUID="$(blkid -s UUID -o value "$P1")"
if [[ -n "$SWAP_SIZE" ]]; then
  SWAP_UUID="$(blkid -s UUID -o value "$P3")"
  cat > "$TARGET/etc/fstab" <<FSTAB
# AgentOS X 桌面（install-to-disk 生成）
UUID=$ROOT_UUID  /          ext4  errors=remount-ro  0 1
UUID=$ESP_UUID   /boot/efi  vfat  umask=0077         0 2
UUID=$SWAP_UUID  none       swap  sw                 0 0
FSTAB
  log "fstab: root=$ROOT_UUID esp=$ESP_UUID swap=$SWAP_UUID"
else
  cat > "$TARGET/etc/fstab" <<FSTAB
# AgentOS X 桌面（install-to-disk 生成）
UUID=$ROOT_UUID  /          ext4  errors=remount-ro  0 1
UUID=$ESP_UUID   /boot/efi  vfat  umask=0077         0 2
FSTAB
  log "fstab: root=$ROOT_UUID esp=$ESP_UUID"
fi

# ── 5. chroot 装 grub UEFI + 生成 grub.cfg + 重建非 live initramfs ────────────
for m in proc sys dev dev/pts run; do mount --bind "/$m" "$TARGET/$m"; done
cat > "$TARGET/etc/default/grub" <<'GRUBDEF'
GRUB_DEFAULT=0
GRUB_TIMEOUT=2
GRUB_DISTRIBUTOR="AgentOS X Desktop"
GRUB_CMDLINE_LINUX_DEFAULT=""
GRUB_CMDLINE_LINUX="quiet splash console=tty0"
GRUB_TERMINAL="console serial"
GRUB_SERIAL_COMMAND="serial --speed=115200 --unit=0 --word=8 --parity=no --stop=1"
GRUB_DISABLE_OS_PROBER=true
GRUBDEF

log "chroot: grub-install (x86_64-efi --removable) + grub-mkconfig + update-initramfs..."
chroot "$TARGET" /bin/bash -eu <<'CHROOT'
export DEBIAN_FRONTEND=noninteractive
# --removable 写 /EFI/BOOT/BOOTX64.EFI（OVMF/任意 UEFI 免 NVRAM 启动·便携）
grub-install --target=x86_64-efi --efi-directory=/boot/efi \
  --boot-directory=/boot --bootloader-id=AgentOS --removable --no-nvram
# 重建非 live initramfs（去掉 boot=live 行为·按 fstab 本地根启动）
update-initramfs -u -k all 2>/dev/null || update-initramfs -c -k all 2>/dev/null || true
grub-mkconfig -o /boot/grub/grub.cfg
CHROOT

# ── 6. 收尾 ────────────────────────────────────────────────────────────────────
sync
for m in dev/pts dev proc sys run; do umount -lf "$TARGET/$m" 2>/dev/null || true; done
umount -lf "$TARGET/boot/efi" 2>/dev/null || true
umount -lf "$TARGET" 2>/dev/null || true
log "完成：AgentOS X 桌面已装到 $DISK。移除 ISO 后从磁盘 UEFI 启动即可。"
