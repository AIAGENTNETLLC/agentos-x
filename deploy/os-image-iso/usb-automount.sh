#!/bin/sh
# AgentOS X · USB 自动挂载脚本（C-6·烤入 installed rootfs /usr/local/lib/agentx/usb-automount.sh）
# 由 agentx-usb-mount@.service（udev 在插盘时拉起）调用，入参 $1 = 块设备内核名（如 sdb1）。
#
# 行为：
#   1. 用 blkid 取卷标 + fs 类型；卷标为挂载点目录名（无标签回退设备名），冲突时加 -N 后缀避撞；
#   2. systemd-mount（非裸 mount）挂到 /media/<挂载名>——挂载点纳入 systemd 管理，
#      拔盘设备消失时由 BindsTo 自动卸载，避免悬挂挂载点 / 脏 inode；
#   3. vfat/exfat 用 uid/gid + utf8 选项让普通用户可读写；其它 fs 直接挂。
#   挂载后 product-agentx 的 usb_storage::scan_usb_storage() 读 /proc/mounts 即可感知（agent-native）。
set -eu

KNAME="${1:?用法: usb-automount.sh <块设备内核名>}"
DEV="/dev/$KNAME"
MEDIA_ROOT="/media"

[ -b "$DEV" ] || { echo "agentx-usb-automount: $DEV 不是块设备，跳过" >&2; exit 0; }

# 取卷标 / fs 类型（blkid 来自 util-linux·rootfs 已 include）。
LABEL="$(blkid -o value -s LABEL "$DEV" 2>/dev/null || true)"
FSTYPE="$(blkid -o value -s TYPE "$DEV" 2>/dev/null || true)"
[ -n "$FSTYPE" ] || { echo "agentx-usb-automount: $DEV 无文件系统，跳过" >&2; exit 0; }

# 挂载点名：卷标优先，回退内核名；把可能破坏路径的字符替换成下划线。
NAME="${LABEL:-$KNAME}"
NAME="$(printf '%s' "$NAME" | tr ' /\\:' '____')"
[ -n "$NAME" ] || NAME="$KNAME"

# 冲突避撞：若 /media/<NAME> 已被占用（已挂别的设备），追加 -<内核名>。
TARGET="$MEDIA_ROOT/$NAME"
if mountpoint -q "$TARGET" 2>/dev/null; then
  TARGET="$MEDIA_ROOT/${NAME}-${KNAME}"
fi

mkdir -p "$TARGET"

# fs 相关挂载选项：vfat/exfat 无 unix 权限，给 uid/gid=1000(首个普通用户) + utf8，普通用户可读写。
case "$FSTYPE" in
  vfat|exfat|msdos)
    OPTS="rw,nosuid,nodev,uid=1000,gid=1000,utf8,flush"
    ;;
  ntfs|ntfs3)
    OPTS="rw,nosuid,nodev,uid=1000,gid=1000"
    ;;
  *)
    OPTS="rw,nosuid,nodev"
    ;;
esac

# systemd-mount：建立瞬态 .mount 单元，纳入 systemd 设备绑定（拔盘自动卸载）。
# --no-block 不阻塞 udev worker；-t 指定 fs 类型；-o 挂载选项。
exec systemd-mount --no-block --collect -t "$FSTYPE" -o "$OPTS" "$DEV" "$TARGET"
