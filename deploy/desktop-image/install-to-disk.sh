#!/usr/bin/env bash
# AgentOS X Desktop · 单槽位 + 恢复分区 装盘器（v2.1 · 在 live ISO 环境内执行）
#
# 设计文档：docs/DESIGN-reinstall-upgrade-v2-single-slot-snapshot.md（§7、§13）
#
# 质量铁律：
#   1) 必须把 ISO 侧 / 烤盘 seed 的内核 + initrd 写入目标 /boot
#   2) GRUB 必须能 Found linux image（否则 FAIL，不假装完成）
#   3) purge live-boot*（及 live 残留）后再 update-initramfs
#   4) 禁止装完仍依赖 boot=live / live-boot 钩子
#
# 布局：UEFI GPT（设计文档 §2.1）
#   p1 BIOS boot   2 MiB    ef02  (legacy BIOS grubEmbed fallback)
#   p2 ESP         1 GiB    ef00  vfat  (签名 EFI bootloader + GRUB core + grubenv)
#   p3 rootfs     32 GiB    8300  btrfs (系统卷 · @rootfs + @rootfs.pre-upgrade-*)
#   p4 recovery    6 GiB    8300  squashfs (整个分区一个 recovery.squashfs 镜像)
#   p5 data        剩余      8300  btrfs (系统数据卷 · @home/@postgres/...)
#
# 用法：
#   install-to-disk.sh <target_disk>
#   AGENTX_INSTALL_DISK=/dev/nvme0n1 install-to-disk.sh
#   install-to-disk.sh auto
#
# 危险：清空目标磁盘。需 root。
set -euo pipefail

DISK="${1:-${AGENTX_INSTALL_DISK:-}}"
log() { echo "[install-to-disk] $*"; }
die() {
  echo "[install-to-disk][ERR] $*" >&2
  echo "[install-to-disk][ERR] ★ 装盘失败：请勿 reboot。保持 live 环境排障（journalctl -xe / dmesg）。" >&2
  echo "[install-to-disk][ERR] ★ 若已分区/半写入，目标盘可能暂时不可引导，须 live 修复或重装。" >&2
  exit 1
}

[[ $EUID -eq 0 ]] || die "需 root"

# ISO 介质挂载点探测（用于 recovery.squashfs / rootfs.squashfs 提取）
find_iso_medium() {
  for cand in \
    /run/live/medium \
    /lib/live/mount/medium \
    /run/live/rootfs \
    /cdrom \
    /media/cdrom \
    /mnt/cdrom \
    /lib/live/mount/findiso \
    /run/initramfs/live
  do
    if [[ -d "$cand" ]] && {
      [[ -f "$cand/agentos/recovery.squashfs" ]] \
        || [[ -f "$cand/live/filesystem.squashfs" ]] \
        || [[ -f "$cand/live/recovery.squashfs" ]] \
        || ls "$cand"/*.squashfs >/dev/null 2>&1
    }; then
      echo "$cand"
      return 0
    fi
  done
  return 1
}

# recovery.squashfs 解析（必须在 wipe 之前 fail-closed）
resolve_recovery_src() {
  local iso_medium="" src=""
  iso_medium="$(find_iso_medium 2>/dev/null || true)"
  if [[ -n "$iso_medium" ]]; then
    # 优先 /agentos/（不进 live-boot 叠层）；兼容历史 live/ 路径
    if [[ -f "$iso_medium/agentos/recovery.squashfs" ]]; then
      src="$iso_medium/agentos/recovery.squashfs"
    elif [[ -f "$iso_medium/live/recovery.squashfs" ]]; then
      src="$iso_medium/live/recovery.squashfs"
    elif [[ -f "$iso_medium/recovery.squashfs" ]]; then
      src="$iso_medium/recovery.squashfs"
    fi
  fi
  if [[ -z "$src" && -f /usr/lib/agentos-x/install-boot/recovery.squashfs ]]; then
    src=/usr/lib/agentos-x/install-boot/recovery.squashfs
  fi
  if [[ -z "$src" && -f /usr/local/lib/agentos-x/install-boot/recovery.squashfs ]]; then
    src=/usr/local/lib/agentos-x/install-boot/recovery.squashfs
  fi
  if [[ -n "$src" && -f "$src" ]]; then
    echo "$src"
    return 0
  fi
  return 1
}

# 收集 live/ISO 占用的底层 disk 名（不含 /dev/）
_disks_holding_path() {
  local path="$1" src majmin parent
  src="$(findmnt -no SOURCE "$path" 2>/dev/null || true)"
  [[ -n "$src" ]] || return 0
  # loop device → backing file may sit on data disk; still exclude loop's parent if any
  if [[ "$src" == /dev/loop* ]]; then
    # exclude any disk that hosts the ISO file if findiso path known
    local iso_path
    iso_path="$(cat /proc/cmdline 2>/dev/null | tr ' ' '\n' | sed -n 's/^findiso=//p' | head -1)"
    if [[ -n "$iso_path" && -f "$iso_path" ]]; then
      src="$(df -P "$iso_path" 2>/dev/null | awk 'NR==2{print $1}')"
    else
      return 0
    fi
  fi
  [[ -b "$src" ]] || return 0
  # partition → parent disk
  parent="$(lsblk -no PKNAME "$src" 2>/dev/null | head -1)"
  if [[ -n "$parent" ]]; then
    echo "$parent"
  else
    basename "$src"
  fi
}

# ── 1. 选盘（禁止 lsblk 第一块盲选 · 双盘机保护数据盘）─────────────────────
auto_pick_disk() {
  local exclude_names=() n name rm ro typ path
  # 排除：live root / boot / ISO medium 所在盘
  for p in / /run/live/medium /lib/live/mount/medium /cdrom /boot/efi; do
    n="$(_disks_holding_path "$p" 2>/dev/null || true)"
    [[ -n "$n" ]] && exclude_names+=("$n")
  done
  # findiso= 文件所在盘
  local iso_path
  iso_path="$(cat /proc/cmdline 2>/dev/null | tr ' ' '\n' | sed -n 's/^findiso=//p' | head -1)"
  if [[ -n "$iso_path" && -e "$iso_path" ]]; then
    n="$(_disks_holding_path "$(dirname "$iso_path")" 2>/dev/null || true)"
    [[ -n "$n" ]] && exclude_names+=("$n")
    # also df of the file itself
    local dev
    dev="$(df -P "$iso_path" 2>/dev/null | awk 'NR==2{print $1}')"
    if [[ -b "$dev" ]]; then
      n="$(lsblk -no PKNAME "$dev" 2>/dev/null | head -1)"
      [[ -z "$n" ]] && n="$(basename "$dev")"
      [[ -n "$n" ]] && exclude_names+=("$n")
    fi
  fi

  local candidates=() nvme_c=() other_c=()
  while read -r name typ rm ro; do
    [[ "$typ" == "disk" ]] || continue
    [[ "$rm" == "0" ]] || continue   # 可移动盘排除
    [[ "$ro" == "0" ]] || continue
    # 排除 live/ISO 所在盘
    local skip=0 ex
    for ex in "${exclude_names[@]:-}"; do
      [[ "$name" == "$ex" ]] && skip=1 && break
    done
    [[ $skip -eq 1 ]] && continue
    path="/dev/$name"
    [[ -b "$path" ]] || continue
    candidates+=("$path")
    case "$name" in
      nvme*|mmcblk*) nvme_c+=("$path") ;;
      *) other_c+=("$path") ;;
    esac
  done < <(lsblk -dno NAME,TYPE,RM,RO 2>/dev/null)

  if [[ ${#candidates[@]} -eq 0 ]]; then
    die "auto 选盘：无可用固定盘（已排除 live/ISO 介质与可移动盘）。请显式指定 AGENTX_INSTALL_DISK=/dev/…"
  fi
  # 优先唯一 NVMe（典型：系统盘）；禁止在 sda 数据盘 + nvme 双盘时误选 sda
  if [[ ${#nvme_c[@]} -eq 1 ]]; then
    echo "${nvme_c[0]}"
    return 0
  fi
  if [[ ${#nvme_c[@]} -gt 1 ]]; then
    die "auto 选盘：检测到多块 NVMe（${nvme_c[*]}），禁止盲选。请显式 AGENTX_INSTALL_DISK=/dev/nvmeXn1"
  fi
  if [[ ${#candidates[@]} -eq 1 ]]; then
    echo "${candidates[0]}"
    return 0
  fi
  die "auto 选盘：多块候选盘（${candidates[*]}），禁止选「第一块」。请显式 AGENTX_INSTALL_DISK= 或 cmdline agentx.autoinstall=/dev/…"
}

# ── 0. 预检 recovery（fail-closed · 禁止 wipe 后再发现缺 recovery）──────────
log "预检 recovery.squashfs（wipe 前）..."
RECOVERY_SRC=""
if ! RECOVERY_SRC="$(resolve_recovery_src)"; then
  die "未找到 recovery.squashfs（需 ISO live/recovery.squashfs 或 /usr/lib/agentos-x/install-boot/recovery.squashfs）。禁止半截装盘。"
fi
log "  recovery 源：$RECOVERY_SRC ($(stat -c%s "$RECOVERY_SRC" 2>/dev/null || stat -f%z "$RECOVERY_SRC") bytes)"

# cmdline findiso= 路径（排除 ISO 所在盘 / auto 用）
ISO_PATH_CMDLINE="$(cat /proc/cmdline 2>/dev/null | tr ' ' '\n' | sed -n 's/^findiso=//p' | head -1 || true)"

if [[ -z "$DISK" || "$DISK" == "auto" ]]; then
  DISK="$(auto_pick_disk)"
  [[ -n "$DISK" ]] || die "未找到可用目标磁盘（auto）"
  log "自动选定目标磁盘：$DISK"
fi
[[ -b "$DISK" ]] || die "目标不是块设备：$DISK"
LIVE_SRC="$(findmnt -no SOURCE / 2>/dev/null || true)"
if [[ -n "$LIVE_SRC" && "$LIVE_SRC" == *"$(basename "$DISK")"* ]]; then
  die "目标磁盘 $DISK 疑似 live 介质（$LIVE_SRC），拒绝"
fi
# 再次确认不是 ISO 文件所在盘
if [[ -n "$ISO_PATH_CMDLINE" && -e "$ISO_PATH_CMDLINE" ]]; then
  _iso_dev="$(df -P "$ISO_PATH_CMDLINE" 2>/dev/null | awk 'NR==2{print $1}')"
  _iso_pk="$(lsblk -no PKNAME "$_iso_dev" 2>/dev/null | head -1)"
  [[ -z "$_iso_pk" ]] && _iso_pk="$(basename "${_iso_dev:-}")"
  if [[ -n "$_iso_pk" && "$(basename "$DISK")" == "$_iso_pk" ]]; then
    die "目标磁盘 $DISK 承载安装 ISO（$ISO_PATH_CMDLINE），拒绝 wipe"
  fi
fi
log "目标磁盘：$DISK（将被清空）"

# NVMe/mmcblk 用 pN，SATA 用 N
case "$DISK" in
  *nvme*|*mmcblk*)
    P1="${DISK}p1"; P2="${DISK}p2"; P3="${DISK}p3"; P4="${DISK}p4"; P5="${DISK}p5" ;;
  *)
    P1="${DISK}1";  P2="${DISK}2";  P3="${DISK}3";  P4="${DISK}4";  P5="${DISK}5" ;;
esac

# ── 2. 分区 + 格式化 ──────────────────────────────────────────────────────────
log "GPT 分区（p1 BIOS boot 2M + p2 ESP 1G + p3 rootfs 32G btrfs + p4 recovery 6G + p5 data 剩余 btrfs）..."
wipefs -a "$DISK" >/dev/null 2>&1 || true
sgdisk -Z "$DISK" >/dev/null
sgdisk -n1:0:+2M    -t1:ef02 -c1:BIOSBOOT "$DISK" >/dev/null
sgdisk -n2:0:+1G    -t2:ef00 -c2:ESP       "$DISK" >/dev/null
sgdisk -n3:0:+32G   -t3:8300 -c3:rootfs    "$DISK" >/dev/null
sgdisk -n4:0:+6G    -t4:8300 -c4:recovery  "$DISK" >/dev/null
sgdisk -n5:0:0      -t5:8300 -c5:data      "$DISK" >/dev/null
partprobe "$DISK" 2>/dev/null || true
udevadm settle 2>/dev/null || true
sleep 1

log "格式化：ESP(vfat) + rootfs(btrfs) + data(btrfs)..."
mkfs.fat -F32 -n ESP "$P2" >/dev/null
mkfs.btrfs -f -L agentos-root "$P3" >/dev/null
mkfs.btrfs -f -L agentos-data "$P5" >/dev/null
# p4 (recovery) 不格式化 — 后续 dd 写 recovery.squashfs 整分区镜像

# ── 3. 创建 p3 系统卷子卷 + 挂载 @rootfs ────────────────────────────────────
log "创建 p3 系统卷子卷（@rootfs）..."
P3_TOP=/mnt/p3-top
mkdir -p "$P3_TOP"
mount -t btrfs -o subvol=/ "$P3" "$P3_TOP"
btrfs subvolume create "$P3_TOP/@rootfs" >/dev/null
umount "$P3_TOP"

# ── 4. 创建 p5 数据卷子卷 ─────────────────────────────────────────────────────
log "创建 p5 数据卷子卷（@home/@postgres/@secrets/@agentos-state/@etc-local/@agpk/@logs/@snapshots）..."
P5_TOP=/mnt/p5-top
mkdir -p "$P5_TOP"
mount -t btrfs -o subvol=/ "$P5" "$P5_TOP"
for sub in @home @postgres @secrets @agentos-state @etc-local @agpk @logs @snapshots; do
  btrfs subvolume create "$P5_TOP/$sub" >/dev/null
done
umount "$P5_TOP"

# ── 5. 挂载目标根 + rsync live rootfs → @rootfs ─────────────────────────────
TARGET=/mnt/agentos-target
mkdir -p "$TARGET"
mount -t btrfs -o subvol=@rootfs,compress=zstd:1 "$P3" "$TARGET"
mkdir -p "$TARGET/boot/efi"
mount "$P2" "$TARGET/boot/efi"

# ── live 源根：必须是完整产品根（含 agentx/sshd 用户）────────────────────
# 事故 2026-07-28：autoinstall 过早 → rsync `/` 时 passwd 仍是 debootstrap 23 行
# （无 agentx/sshd）→ 装后 gdm/ssh 全滅。优先完整 `/`，否则找 squashfs 挂载点。
resolve_live_root_src() {
  if grep -q '^agentx:' /etc/passwd 2>/dev/null \
    && grep -q '^sshd:' /etc/passwd 2>/dev/null \
    && [ -x /usr/bin/gnome-shell ]; then
    echo /
    return 0
  fi
  local cand
  for cand in \
    /run/live/rootfs/filesystem.squashfs \
    /lib/live/mount/rootfs/filesystem.squashfs \
    /run/live/rootfs/* \
    /lib/live/mount/rootfs/*
  do
    if [ -f "${cand}/etc/passwd" ] \
      && grep -q '^agentx:' "${cand}/etc/passwd" 2>/dev/null \
      && grep -q '^sshd:' "${cand}/etc/passwd" 2>/dev/null; then
      echo "$cand"
      return 0
    fi
  done
  return 1
}
LIVE_SRC="$(resolve_live_root_src)" \
  || die "live 源根不完整：/etc/passwd 无 agentx+sshd（live 未就绪或非产品 ISO）。拒绝装盘以免写出无桌面毒盘。"
log "live root source: $LIVE_SRC (passwd lines=$(wc -l <"$LIVE_SRC/etc/passwd" 2>/dev/null || echo 0))"

log "rsync live rootfs → $TARGET（@rootfs · 排除虚拟 fs + live 残留）..."
# 注意：squashfs 烤盘时 -e boot，live /boot 往往没有 vmlinuz；内核在 ISO 介质侧。
rsync -aHAXx --numeric-ids \
  --exclude=/proc/ --exclude=/sys/ --exclude=/dev/ --exclude=/run/ \
  --exclude=/mnt/ --exclude=/media/ --exclude=/tmp/* --exclude=/var/tmp/* \
  --exclude=/lost+found --exclude=/cdrom/ --exclude=/etc/fstab \
  --exclude='/var/lib/live/*' \
  --exclude='/lib/live/*' \
  --exclude='/home/agentx/data/secrets/' \
  --exclude='/var/lib/postgresql/' \
  --exclude='/var/lib/agentos-state/' \
  --exclude='/etc/agentos-local/' \
  --exclude='/home/agentx/data/agpk/' \
  --exclude='/var/log/agentos/' \
  "$LIVE_SRC/" "$TARGET/"
mkdir -p "$TARGET"/{proc,sys,dev,run,tmp,mnt,media,boot}
mkdir -p "$TARGET/home/agentx/data/secrets" \
         "$TARGET/var/lib/postgresql" \
         "$TARGET/var/lib/agentos-state" \
         "$TARGET/etc/agentos-local" \
         "$TARGET/home/agentx/data/agpk" \
         "$TARGET/var/log/agentos"
chmod 1777 "$TARGET/tmp"
# 顶层所有权质量（镜像/落盘均要求 root:root 755）
chown root:root "$TARGET" "$TARGET/etc" 2>/dev/null || true
chmod 755 "$TARGET" "$TARGET/etc" 2>/dev/null || true

# rsync 后硬断言：毒 passwd 不得继续写盘
if ! grep -q '^agentx:' "$TARGET/etc/passwd" 2>/dev/null; then
  die "rsync 后目标无 agentx 用户 — live 源错误，拒绝继续"
fi
if ! grep -q '^sshd:' "$TARGET/etc/passwd" 2>/dev/null; then
  die "rsync 后目标无 sshd 用户 — openssh 特权分离必炸，拒绝继续"
fi
if [[ ! -x "$TARGET/usr/sbin/gdm3" && ! -x "$TARGET/usr/sbin/gdm" ]]; then
  die "rsync 后目标无 gdm3 — 拒绝继续"
fi
log "rsync rootfs OK: agentx+sshd+gdm present"

# ── 5b. 内核/initrd → 目标 /boot（强制 · 禁止靠「碰巧 rsync 到」）────────────
# 烤盘 mksquashfs -e boot：内核不在 squashfs 内。来源优先级（装盘铁律）：
#   1) 烤入 seed：/usr/lib/agentos-x/install-boot/（非 live 钩子污染的版本化镜像 · 首选）
#   2) live 合并根 /boot 版本化文件 vmlinuz-KVER
#   3) ISO 介质 /boot（扁平名多为 live 用 initrd · 仅作 fallback）
#   4) 失败则 die（不得 silent 留下无内核盘）
seed_kernel_to_target() {
  local dest_boot="$1"
  mkdir -p "$dest_boot"

  local kver="" vmlinuz="" initrd=""
  local medium_boot="" cand
  local seed=/usr/lib/agentos-x/install-boot

  # 探测 ISO 介质挂载点
  for cand in \
    /run/live/medium/boot \
    /lib/live/mount/medium/boot \
    /run/live/rootfs/boot \
    /cdrom/boot \
    /media/cdrom/boot \
    /mnt/cdrom/boot
  do
    if [[ -f "$cand/vmlinuz" ]] || ls "$cand"/vmlinuz* >/dev/null 2>&1; then
      medium_boot="$cand"
      break
    fi
  done

  # (1) 烤盘 seed（始终在 squashfs 内 · 优先于 live 介质扁平 initrd）
  if [[ -d "$seed" ]]; then
    if [[ -f "$seed/KVER" ]]; then
      kver="$(tr -d ' \n' < "$seed/KVER")"
    fi
    if [[ -n "$kver" && -f "$seed/vmlinuz-$kver" ]]; then
      vmlinuz="$seed/vmlinuz-$kver"
    elif [[ -f "$seed/vmlinuz" ]]; then
      vmlinuz="$seed/vmlinuz"
    elif ls "$seed"/vmlinuz-* >/dev/null 2>&1; then
      vmlinuz="$(ls -1 "$seed"/vmlinuz-* 2>/dev/null | head -1)"
    fi
    if [[ -n "$kver" && -f "$seed/initrd.img-$kver" ]]; then
      initrd="$seed/initrd.img-$kver"
    elif [[ -f "$seed/initrd.img" ]]; then
      initrd="$seed/initrd.img"
    elif ls "$seed"/initrd.img* >/dev/null 2>&1; then
      initrd="$(ls -1 "$seed"/initrd.img* 2>/dev/null | head -1)"
    fi
  fi

  # (2) live /boot 版本化文件
  if [[ -z "$vmlinuz" ]] && ls /boot/vmlinuz-* >/dev/null 2>&1; then
    vmlinuz="$(ls -1 /boot/vmlinuz-* 2>/dev/null | head -1)"
    kver="${vmlinuz##*/vmlinuz-}"
    if [[ -f "/boot/initrd.img-$kver" ]]; then
      initrd="/boot/initrd.img-$kver"
    elif [[ -f /boot/initrd.img ]]; then
      initrd=/boot/initrd.img
    fi
  fi

  # (3) ISO 介质扁平名（live 启动用 · 装盘后必须 update-initramfs 重建）
  if [[ -z "$vmlinuz" && -n "$medium_boot" ]]; then
    if [[ -f "$medium_boot/vmlinuz" ]]; then
      vmlinuz="$medium_boot/vmlinuz"
    elif ls "$medium_boot"/vmlinuz-* >/dev/null 2>&1; then
      vmlinuz="$(ls -1 "$medium_boot"/vmlinuz-* 2>/dev/null | head -1)"
    fi
  fi
  if [[ -z "$initrd" && -n "$medium_boot" ]]; then
    if [[ -f "$medium_boot/initrd.img" ]]; then
      initrd="$medium_boot/initrd.img"
      log "WARN: initrd 来自 ISO 介质扁平名（可能含 live 钩子）— 后续必须 update-initramfs 重建"
    elif [[ -n "$kver" && -f "$medium_boot/initrd.img-$kver" ]]; then
      initrd="$medium_boot/initrd.img-$kver"
    elif ls "$medium_boot"/initrd.img* >/dev/null 2>&1; then
      initrd="$(ls -1 "$medium_boot"/initrd.img* 2>/dev/null | head -1)"
    fi
  fi

  [[ -n "$vmlinuz" && -f "$vmlinuz" ]] || die "找不到内核镜像（install-boot seed · live /boot · ISO medium 皆空）"
  [[ -n "$initrd" && -f "$initrd" ]] || die "找不到 initrd（install-boot seed · live /boot · ISO medium 皆空）"

  # 解析 kver：优先 seed/KVER、路径后缀、或 modules 目录
  if [[ -z "$kver" ]]; then
    if [[ "$vmlinuz" == *vmlinuz-* ]]; then
      kver="${vmlinuz##*/vmlinuz-}"
    elif [[ -f "$seed/KVER" ]]; then
      kver="$(tr -d ' \n' < "$seed/KVER")"
    else
      kver="$(ls -1 /lib/modules 2>/dev/null | head -1 || true)"
    fi
  fi
  [[ -n "$kver" ]] || die "无法解析内核版本 KVER（无法命名目标 /boot/vmlinuz-KVER）"

  log "写入目标内核：kver=$kver"
  log "  src vmlinuz=$vmlinuz"
  log "  src initrd =$initrd"
  install -D -m 644 "$vmlinuz" "$dest_boot/vmlinuz-$kver"
  install -D -m 644 "$initrd"  "$dest_boot/initrd.img-$kver"
  # 兼容链（部分 grub 模板）
  ln -sfn "vmlinuz-$kver" "$dest_boot/vmlinuz"
  ln -sfn "initrd.img-$kver" "$dest_boot/initrd.img"
  # 校验 modules 存在（否则装完可能挂）
  if [[ ! -d "$TARGET/lib/modules/$kver" && ! -d "/lib/modules/$kver" ]]; then
    log "WARN: 未见 /lib/modules/$kver（若 rsync 漏 modules，磁盘启动可能失败）"
  elif [[ ! -d "$TARGET/lib/modules/$kver" && -d "/lib/modules/$kver" ]]; then
    log "补拷 modules $kver → 目标..."
    mkdir -p "$TARGET/lib/modules"
    rsync -a "/lib/modules/$kver/" "$TARGET/lib/modules/$kver/"
  fi

  # 导出给后续 chroot 校验
  echo "$kver" > /tmp/agentos-install-kver
}

seed_kernel_to_target "$TARGET/boot"
KVER="$(cat /tmp/agentos-install-kver 2>/dev/null || true)"
[[ -f "$TARGET/boot/vmlinuz-$KVER" ]] || die "目标缺少 /boot/vmlinuz-$KVER"
[[ -f "$TARGET/boot/initrd.img-$KVER" ]] || die "目标缺少 /boot/initrd.img-$KVER"
log "目标 /boot 内核就位：vmlinuz-$KVER + initrd.img-$KVER"

# ── 6. dd recovery.squashfs → p4（整个分区一个镜像）──────────────────────────
# 源已在 wipe 前 resolve_recovery_src 锁定（P1/P2 · 禁止路径引号语法错误 / 缺料半截）
log "写 recovery.squashfs → p4 ..."
[[ -n "${RECOVERY_SRC:-}" && -f "$RECOVERY_SRC" ]] \
  || die "RECOVERY_SRC 无效（内部错误 · 应在 wipe 前已解析）"
log "  源：$RECOVERY_SRC"
dd if="$RECOVERY_SRC" of="$P4" bs=4M conv=fsync status=progress
sync

# ── 6b. 种子 data 子卷（致命：空 @home 会盖掉 rsync 进 @rootfs 的 /home/agentx）──
# fstab 把 @home 挂到 /home/agentx：若不预填，首启 home 为空 → .dmrc/dconf/产品化全丢、底栏像废了。
log "seed data subvolumes from rsynced rootfs (esp. @home)..."
_seed_subvol() {
  local sub="$1" src="$2" dest_mp
  dest_mp="/mnt/agentos-seed-${sub#@}"
  mkdir -p "$dest_mp"
  if ! mount -t btrfs -o "subvol=${sub},compress=zstd:1" "$P5" "$dest_mp"; then
    log "WARN: cannot mount $sub for seed — skip"
    return 0
  fi
  if [[ -d "$src" ]] && [[ -n "$(ls -A "$src" 2>/dev/null || true)" ]]; then
    # only seed when target subvol still empty (fresh install)
    if [[ -z "$(ls -A "$dest_mp" 2>/dev/null || true)" ]]; then
      rsync -aHAXx --numeric-ids "$src/" "$dest_mp/" \
        || log "WARN: rsync seed $sub from $src failed"
      log "  seeded $sub ← $src"
    else
      log "  $sub already has content — skip seed"
    fi
  else
    log "  seed src missing/empty for $sub ($src) — leave empty"
  fi
  umount -lf "$dest_mp" 2>/dev/null || true
  rmdir "$dest_mp" 2>/dev/null || true
}
# home：整棵 agentx 家目录（排除将由独立子卷覆盖的 data/* 路径）
_seed_home_mp=/mnt/agentos-seed-home
mkdir -p "$_seed_home_mp"
if mount -t btrfs -o "subvol=@home,compress=zstd:1" "$P5" "$_seed_home_mp"; then
  if [[ -d "$TARGET/home/agentx" ]] && [[ -z "$(ls -A "$_seed_home_mp" 2>/dev/null || true)" ]]; then
    rsync -aHAXx --numeric-ids \
      --exclude='data/secrets/' \
      --exclude='data/agpk/' \
      --exclude='data/pg/' \
      --exclude='data/state/' \
      "$TARGET/home/agentx/" "$_seed_home_mp/" \
      || log "WARN: @home seed rsync failed"
    mkdir -p "$_seed_home_mp/data/secrets" "$_seed_home_mp/data/agpk" \
             "$_seed_home_mp/.config" "$_seed_home_mp/.local/share"
    # ensure .dmrc for GDM session pin survives empty-home wipe
    if [[ -f "$TARGET/home/agentx/.dmrc" && ! -f "$_seed_home_mp/.dmrc" ]]; then
      cp -a "$TARGET/home/agentx/.dmrc" "$_seed_home_mp/.dmrc" || true
    fi
    log "  seeded @home ← $TARGET/home/agentx"
  else
    log "  @home seed skip (src missing or already non-empty)"
  fi
  umount -lf "$_seed_home_mp" 2>/dev/null || true
fi
rmdir "$_seed_home_mp" 2>/dev/null || true
_seed_subvol @agentos-state "$TARGET/var/lib/agentos-state"
_seed_subvol @etc-local     "$TARGET/etc/agentos-local"
_seed_subvol @postgres      "$TARGET/var/lib/postgresql"
_seed_subvol @logs          "$TARGET/var/log/agentos"

# ── 7. /etc/fstab（按 UUID · btrfs subvol）──────────────────────────────────
ROOT_UUID="$(blkid -s UUID -o value "$P3")"
ESP_UUID="$(blkid -s UUID -o value "$P2")"
DATA_UUID="$(blkid -s UUID -o value "$P5")"
RECOVERY_UUID="$(blkid -s UUID -o value "$P4")"

# fstab 铁律（装盘后 systemd-remount-fs / gdm / ssh 级联）：
# - btrfs 禁止 errors=remount-ro（ext4 选项；写进 btrfs → remount-fs FAILED → root 半只读 → gdm/ssh 全滅）
# - btrfs fsck 位用 0（不用 1）
# - GRUB rootflags 必须与 root 行选项对齐（subvol + compress）
# - data 挂 nofail：data 盘异常不挡 graphical/gdm（仍会 journal 记失败）
cat > "$TARGET/etc/fstab" <<FSTAB
# AgentOS X 桌面（install-to-disk v2.2 单槽+恢复 · 装后可进桌面）
UUID=$ROOT_UUID  /                       btrfs  subvol=@rootfs,compress=zstd:1,noatime  0 0
UUID=$ESP_UUID   /boot/efi               vfat   umask=0077,nofail                       0 0
UUID=$DATA_UUID  /home/agentx            btrfs  subvol=@home,compress=zstd:1,noatime,nofail,x-systemd.device-timeout=15  0 0
UUID=$DATA_UUID  /var/lib/postgresql     btrfs  subvol=@postgres,compress=zstd:1,noatime,nofail,x-systemd.device-timeout=15  0 0
UUID=$DATA_UUID  /home/agentx/data/secrets  btrfs  subvol=@secrets,compress=zstd:1,noatime,nofail,x-systemd.device-timeout=15  0 0
UUID=$DATA_UUID  /var/lib/agentos-state  btrfs  subvol=@agentos-state,compress=zstd:1,noatime,nofail,x-systemd.device-timeout=15  0 0
UUID=$DATA_UUID  /etc/agentos-local      btrfs  subvol=@etc-local,compress=zstd:1,noatime,nofail,x-systemd.device-timeout=15  0 0
UUID=$DATA_UUID  /home/agentx/data/agpk  btrfs  subvol=@agpk,compress=zstd:1,noatime,nofail,x-systemd.device-timeout=15  0 0
UUID=$DATA_UUID  /var/log/agentos        btrfs  subvol=@logs,compress=zstd:1,noatime,nofail,x-systemd.device-timeout=15  0 0
FSTAB
log "fstab: root=$ROOT_UUID esp=$ESP_UUID data=$DATA_UUID recovery=$RECOVERY_UUID (btrfs no errors=remount-ro)"

# 数据卷子卷挂载点目录预创建（fstab 挂载前 rootfs 内要有挂载点）
mkdir -p "$TARGET/home/agentx/data/secrets" \
         "$TARGET/var/lib/postgresql" \
         "$TARGET/var/lib/agentos-state" \
         "$TARGET/etc/agentos-local" \
         "$TARGET/home/agentx/data/agpk" \
         "$TARGET/var/log/agentos"

# ── 8. chroot：purge live-boot → 重建 initramfs → grub-install → grub.cfg ───
for m in proc sys dev dev/pts run; do mount --bind "/$m" "$TARGET/$m"; done
# resolv 供 purge/apt 需要时用（无网时 purge 仍应本地成功）
if [[ -f /etc/resolv.conf ]]; then
  cp -a /etc/resolv.conf "$TARGET/etc/resolv.conf" 2>/dev/null || true
fi

# Desktop 铁律：禁止 GRUB_TERMINAL=serial（无串口机器黑屏/卡死）
cat > "$TARGET/etc/default/grub" <<'GRUBDEF'
GRUB_DEFAULT=0
GRUB_TIMEOUT=5
GRUB_DISTRIBUTOR="AgentOS X Desktop"
GRUB_CMDLINE_LINUX_DEFAULT="quiet splash"
GRUB_CMDLINE_LINUX=""
GRUB_TERMINAL_OUTPUT="console"
GRUB_DISABLE_OS_PROBER=true
GRUBDEF

# setuid 硬门禁（装盘后必须可 sudo/pkexec；缺脚本 = 毒盘，禁止 soft-skip）
_SETUID_LIVE=""
for _s in \
  /usr/local/lib/agentx/assert-rootfs-setuid.sh \
  /usr/local/lib/agentos-x/assert-rootfs-setuid.sh \
  "$TARGET/usr/local/lib/agentx/assert-rootfs-setuid.sh"
do
  if [[ -x "$_s" ]] || [[ -f "$_s" ]]; then
    _SETUID_LIVE="$_s"
    break
  fi
done
if [[ -z "$_SETUID_LIVE" ]]; then
  die "assert-rootfs-setuid.sh 不在 live 根也不在目标盘 — 拒绝装盘完成（bake 必须烤入该脚本）"
fi
log "assert-rootfs-setuid on target ($_SETUID_LIVE)..."
ROOTFS="$TARGET" REPAIR=1 bash "$_SETUID_LIVE" \
  || die "assert-rootfs-setuid REPAIR 失败"
ROOTFS="$TARGET" REPAIR=0 bash "$_SETUID_LIVE" \
  || die "assert-rootfs-setuid 失败 — 拒绝交付坏 sudo 盘"

# BIOS grub-install 需要目标盘名（chroot 内可读）
mkdir -p "$TARGET/tmp"
echo "$DISK" > "$TARGET/tmp/agentos-install-disk"
# 传 chroot 内可读的分区 UUID（生成 grub.cfg 用）
echo "$ROOT_UUID" > "$TARGET/tmp/agentos-install-root-uuid"
echo "$RECOVERY_UUID" > "$TARGET/tmp/agentos-install-recovery-uuid"
echo "$ESP_UUID" > "$TARGET/tmp/agentos-install-esp-uuid"
echo "$KVER" > "$TARGET/tmp/agentos-install-kver"

log "chroot: purge live-boot* → update-initramfs → grub-install → grub.cfg ..."
chroot "$TARGET" /bin/bash -eu <<'CHROOT'
export DEBIAN_FRONTEND=noninteractive
export LC_ALL=C
unset TMPDIR TEMP TMP 2>/dev/null || true
export TMPDIR=/tmp TEMP=/tmp TMP=/tmp
mkdir -p /tmp

# 8a) 去掉 live 行为：purge live-boot 全家 + 清残留配置
_live_installed_pkgs() {
  dpkg-query -W -f='${db:Status-Abbrev}\t${Package}\n' \
    'live-boot*' 'live-tools*' 'live-config*' 'casper*' 2>/dev/null \
    | awk -F'\t' '$1 ~ /^ii/ { print $2 }' || true
}
if command -v dpkg >/dev/null 2>&1; then
  pkgs="$(_live_installed_pkgs)"
  if [[ -n "${pkgs// }" ]]; then
    echo "[install-to-disk] purge live packages (installed only):"
    echo "$pkgs" | sed 's/^/  /'
    # shellcheck disable=SC2086
    apt-get purge -y $pkgs 2>/dev/null || dpkg --purge $pkgs 2>/dev/null || true
    apt-get autoremove -y --purge 2>/dev/null || true
  else
    echo "[install-to-disk] no installed live-boot*/casper* packages (still scrub files)"
  fi
fi
rm -rf /lib/live /var/lib/live /etc/live 2>/dev/null || true
rm -f /etc/initramfs-tools/conf.d/live* 2>/dev/null || true
rm -f /usr/share/initramfs-tools/hooks/live* 2>/dev/null || true
rm -f /usr/share/initramfs-tools/scripts/live* 2>/dev/null || true
rm -f /usr/share/initramfs-tools/scripts/boot-live* 2>/dev/null || true
rm -rf /etc/casper.conf /usr/share/casper 2>/dev/null || true

# 8b) 确认 /boot 有版本化内核 + modules
kcount="$(ls -1 /boot/vmlinuz-* 2>/dev/null | wc -l | tr -d ' ')"
[[ "${kcount:-0}" -ge 1 ]] || { echo "[install-to-disk][ERR] chroot 内 /boot 无 vmlinuz-*" >&2; exit 1; }
KVER="$(cat /tmp/agentos-install-kver 2>/dev/null || echo "")"
[[ -n "$KVER" ]] || KVER="$(ls -1 /boot/vmlinuz-* 2>/dev/null | head -1 | sed 's|.*/vmlinuz-||')"
[[ -d "/lib/modules/$KVER" ]] || { echo "[install-to-disk][ERR] 无 /lib/modules/$KVER — 内核模块缺失，装盘后必无法启动" >&2; exit 1; }
echo "[install-to-disk] /boot kernels + modules/$KVER OK"
ls -la /boot/vmlinuz-* /boot/initrd.img-* 2>/dev/null || ls -la /boot/

# 8c) 重建非 live initramfs（硬失败 · 禁止沿用 live 介质 initrd）
if ! command -v update-initramfs >/dev/null 2>&1; then
  echo "[install-to-disk][ERR] 无 update-initramfs" >&2
  exit 1
fi
rm -f "/boot/initrd.img-$KVER" /boot/initrd.img 2>/dev/null || true
update-initramfs -c -k "$KVER" \
  || { echo "[install-to-disk][ERR] update-initramfs -c -k $KVER 失败" >&2; exit 1; }
[[ -s "/boot/initrd.img-$KVER" ]] || { echo "[install-to-disk][ERR] 重建后 initrd 为空/缺失" >&2; exit 1; }
ln -sfn "initrd.img-$KVER" /boot/initrd.img
if command -v lsinitramfs >/dev/null 2>&1; then
  if lsinitramfs "/boot/initrd.img-$KVER" 2>/dev/null | grep -Eiq 'scripts/live|live-boot|casper'; then
    echo "[install-to-disk][ERR] 重建 initrd 仍含 live/casper 钩子" >&2
    exit 1
  fi
fi
echo "[install-to-disk] initramfs rebuilt (non-live) ✓"

# 8c2) 内核/initrd 落到 ESP(vfat) —— 事故 2026-07-28：
# GRUB 从 btrfs @rootfs/boot 读大 initrd → "sparse file not allowed" → 装后进不了系统。
# ESP 是 vfat，无此限制；/boot 仍保留副本供 update-initramfs / 工具链。
ESP_BOOT_DIR=/boot/efi/EFI/AgentOS
mkdir -p "$ESP_BOOT_DIR"
# --sparse=never：禁止再产生 hole（vfat 上也会被 cp 搞稀疏时更糟）
if command -v cp >/dev/null 2>&1; then
  cp --sparse=never -f "/boot/vmlinuz-$KVER" "$ESP_BOOT_DIR/vmlinuz" \
    || cp -f "/boot/vmlinuz-$KVER" "$ESP_BOOT_DIR/vmlinuz"
  cp --sparse=never -f "/boot/initrd.img-$KVER" "$ESP_BOOT_DIR/initrd.img" \
    || cp -f "/boot/initrd.img-$KVER" "$ESP_BOOT_DIR/initrd.img"
else
  install -m 644 "/boot/vmlinuz-$KVER" "$ESP_BOOT_DIR/vmlinuz"
  install -m 644 "/boot/initrd.img-$KVER" "$ESP_BOOT_DIR/initrd.img"
fi
[[ -s "$ESP_BOOT_DIR/vmlinuz" && -s "$ESP_BOOT_DIR/initrd.img" ]] \
  || { echo "[install-to-disk][ERR] ESP 内核/initrd 拷贝失败" >&2; exit 1; }
echo "[install-to-disk] ESP boot payload: $ESP_BOOT_DIR/vmlinuz + initrd.img ✓"

# 8d) GRUB：UEFI 模块+cfg 放在 ESP（避免 btrfs /boot 上读模块/大文件失败）
GRUB_OK=0
# EFI：boot-directory 指到 ESP 上的 AgentOS 前缀，使 grub.cfg / modules 在 vfat
if [[ -d /sys/firmware/efi ]]; then
  if grub-install --target=x86_64-efi --efi-directory=/boot/efi \
    --boot-directory=/boot/efi/EFI/AgentOS --bootloader-id=AgentOS --removable --no-nvram; then
    GRUB_OK=1
    echo "[install-to-disk] grub-install EFI OK (boot-directory=ESP/EFI/AgentOS)"
  fi
fi
# BIOS/CSM fallback（目标盘由外层注入 /tmp/agentos-install-disk）
# BIOS 仍用 /boot 作 boot-directory（i386-pc 需要），但 linux/initrd 仍从 ESP 读
DISK_FOR_BIOS="$(cat /tmp/agentos-install-disk 2>/dev/null || true)"
if [[ -n "$DISK_FOR_BIOS" ]] && command -v grub-install >/dev/null 2>&1; then
  if grub-install --target=i386-pc --boot-directory=/boot "$DISK_FOR_BIOS" 2>/dev/null; then
    GRUB_OK=1
    echo "[install-to-disk] grub-install BIOS (i386-pc) OK → $DISK_FOR_BIOS"
  fi
fi
[[ "$GRUB_OK" -eq 1 ]] || { echo "[install-to-disk][ERR] grub-install 全部失败（EFI+BIOS）" >&2; exit 1; }

# 8e) 生成 GRUB 配置 —— 内核/initrd 只从 ESP(vfat) 加载（QEMU smoke 2026-07-28）
ROOT_UUID="$(cat /tmp/agentos-install-root-uuid)"
RECOVERY_UUID="$(cat /tmp/agentos-install-recovery-uuid)"
ESP_UUID="$(cat /tmp/agentos-install-esp-uuid 2>/dev/null || true)"
VERSION_STR="$(cat /etc/agentos-version 2>/dev/null | head -1 || echo unknown)"
# 保留 quiet splash；串口机可另加 console=（产品默认不绑死 ttyS0）
KERNEL_CMDLINE="quiet splash"

_write_grub_cfg() {
  local dest="$1"
  mkdir -p "$(dirname "$dest")"
  cat > "$dest" <<GRUBCFG
# AgentOS X — GRUB 单槽 + recovery（install-to-disk）
# 铁律：vmlinuz/initrd 从 ESP(vfat) 加载，禁止从 btrfs @rootfs/boot 读大文件
# （btrfs+GRUB → sparse file not allowed → 装后黑屏）

insmod part_gpt
insmod fat
insmod btrfs
insmod ext2
insmod gzio
insmod squashfs

# grubenv 在 ESP
search --no-floppy --fs-uuid --set=esp ${ESP_UUID}
if [ -n "\${esp}" ]; then
  load_env -f (\${esp})/EFI/agentos/grubenv
fi
if [ "\${boot_fallback}" = "true" ]; then
    set boot_fallback_count=\$((boot_fallback_count + 1))
    if [ -n "\${esp}" ]; then
      save_env -f (\${esp})/EFI/agentos/grubenv boot_fallback_count
    fi
    if [ \${boot_fallback_count} -ge 3 ]; then
        set default=recovery
        set boot_fallback=false
        if [ -n "\${esp}" ]; then
          save_env -f (\${esp})/EFI/agentos/grubenv boot_fallback boot_fallback_count
        fi
    else
        set default=agentos
    fi
else
    set default=agentos
fi
set timeout=5

menuentry "AgentOS X v${VERSION_STR}" --id agentos {
    insmod fat
    search --no-floppy --fs-uuid --set=root ${ESP_UUID}
    linux /EFI/AgentOS/vmlinuz root=UUID=${ROOT_UUID} rootflags=subvol=@rootfs,compress=zstd:1 ro ${KERNEL_CMDLINE}
    initrd /EFI/AgentOS/initrd.img
}

menuentry "AgentOS X Recovery" --id recovery {
    insmod squashfs
    search --no-floppy --fs-uuid --set=root ${RECOVERY_UUID}
    linux /vmlinuz root=/dev/ram0 ro recovery ${KERNEL_CMDLINE}
    initrd /initrd.img
}
GRUBCFG
}

[[ -n "$ESP_UUID" ]] || { echo "[install-to-disk][ERR] 缺少 ESP_UUID（无法写 GRUB 从 ESP 引导）" >&2; exit 1; }

# EFI 主路径 cfg
_write_grub_cfg /boot/efi/EFI/AgentOS/grub/grub.cfg
# 兼容：部分 grub-install 也读 /boot/grub/grub.cfg（BIOS / 旧路径）
_write_grub_cfg /boot/grub/grub.cfg
# removable 路径常见 BOOTX64 旁
mkdir -p /boot/efi/EFI/BOOT
if [[ -f /boot/efi/EFI/AgentOS/grub/grub.cfg ]]; then
  cp -f /boot/efi/EFI/AgentOS/grub/grub.cfg /boot/efi/EFI/BOOT/grub.cfg 2>/dev/null || true
fi

if grep -Eiq 'boot=live|boot=casper' /boot/efi/EFI/AgentOS/grub/grub.cfg 2>/dev/null; then
  echo "[install-to-disk][ERR] grub.cfg 仍含 boot=live/casper" >&2
  exit 1
fi
if ! grep -q 'EFI/AgentOS/vmlinuz' /boot/efi/EFI/AgentOS/grub/grub.cfg; then
  echo "[install-to-disk][ERR] grub.cfg 未指向 ESP 内核路径" >&2
  exit 1
fi
if grep -E '/@rootfs/boot/vmlinuz|/@rootfs/boot/initrd' /boot/efi/EFI/AgentOS/grub/grub.cfg; then
  echo "[install-to-disk][ERR] grub.cfg 仍从 btrfs @rootfs/boot 读内核（禁止）" >&2
  exit 1
fi
echo "[install-to-disk] grub.cfg generated (ESP kernel + recovery + boot_fallback) ✓"

# 8f) 初始化 grubenv（ESP:/EFI/agentos/grubenv · vfat）
mkdir -p /boot/efi/EFI/agentos
if ! [ -f /boot/efi/EFI/agentos/grubenv ]; then
  grub-editenv /boot/efi/EFI/agentos/grubenv create
fi
grub-editenv /boot/efi/EFI/agentos/grubenv set boot_fallback=false boot_fallback_count=0
echo "[install-to-disk] grubenv initialized at /boot/efi/EFI/agentos/grubenv ✓"

# 8g) 终态断言 — 仅已安装 (ii)；禁止把「未装但已知」包名当残留
_live_left="$(_live_installed_pkgs)"
if [[ -n "${_live_left// }" ]]; then
  echo "[install-to-disk][ERR] purge 后仍有已安装 live/casper 包:" >&2
  echo "$_live_left" | sed 's/^/  /' >&2
  exit 1
fi
echo "[install-to-disk] live-boot*/casper* installed packages: none ✓"

# 装盘完成后禁用无人值守装盘 unit
systemctl disable agentx-autoinstall.service 2>/dev/null || true
rm -f /etc/systemd/system/multi-user.target.wants/agentx-autoinstall.service 2>/dev/null || true
mkdir -p /etc/agentx /etc/agentos-x
echo "installed=1" > /etc/agentx/install-to-disk.done
date -u +%Y-%m-%dT%H:%M:%SZ >> /etc/agentx/install-to-disk.done
# Mark installed for session-brand (kill "Live Session" after first boot from disk)
touch /etc/agentos-x/installed
echo installed > /etc/agentos-x/boot-mode
# Seed brand + timezone + NTP (clock not stuck UTC epoch on first boot)
if [ -x /usr/local/bin/agentos-session-brand ]; then
  /usr/local/bin/agentos-session-brand || true
fi
systemctl enable systemd-timesyncd.service 2>/dev/null || true
systemctl enable agentos-session-brand.service 2>/dev/null || true
# Hostname / pretty for installed disk
hostnamectl set-hostname agentos-x 2>/dev/null || echo agentos-x >/etc/hostname
hostnamectl set-pretty "AgentOS X" 2>/dev/null || true
if [ -f /etc/os-release ]; then
  sed -i 's/^PRETTY_NAME=.*/PRETTY_NAME="AgentOS X"/' /etc/os-release 2>/dev/null || true
fi
if [ ! -f /etc/agentos-x/timezone.user ]; then
  ln -sfn /usr/share/zoneinfo/Asia/Shanghai /etc/localtime 2>/dev/null || true
  echo Asia/Shanghai >/etc/timezone 2>/dev/null || true
fi
# ── 进桌面铁律：gdm + ssh + 禁 snap 刷屏失败 ──
# 现场级联：remount-fs/data-mount FAIL → gdm/ssh/snapd 全滅（用户截图）
if grep -E 'errors=remount-ro' /etc/fstab 2>/dev/null | grep -v '^#' | grep -q btrfs; then
  echo "[install-to-disk][ERR] fstab btrfs 行含 errors=remount-ro（非法）" >&2
  exit 1
fi
# SSH 铁律：sshd 用户 + host keys + 可 -t；无 socket 激活打架
if ! grep -q '^sshd:' /etc/passwd 2>/dev/null; then
  echo "[install-to-disk][ERR] chroot 内无 sshd 用户" >&2
  exit 1
fi
if ! grep -q '^agentx:' /etc/passwd 2>/dev/null; then
  echo "[install-to-disk][ERR] chroot 内无 agentx 用户" >&2
  exit 1
fi
# 每机唯一 host key（勿沿用 live/烤盘共用 key）
rm -f /etc/ssh/ssh_host_* 2>/dev/null || true
ssh-keygen -A || { echo "[install-to-disk][ERR] ssh-keygen -A 失败" >&2; exit 1; }
mkdir -p /run/sshd
chmod 755 /run/sshd
# 禁 socket 激活优先（Ubuntu 偶发 ssh.socket 与 ssh.service 竞态）
systemctl disable ssh.socket 2>/dev/null || true
systemctl disable sshd.socket 2>/dev/null || true
rm -f /etc/systemd/system/sockets.target.wants/ssh.socket \
      /etc/systemd/system/sockets.target.wants/sshd.socket 2>/dev/null || true
if ! /usr/sbin/sshd -t 2>/dev/null; then
  echo "[install-to-disk][ERR] sshd -t 配置/主机钥校验失败" >&2
  /usr/sbin/sshd -t || true
  exit 1
fi
systemctl enable ssh.service 2>/dev/null || systemctl enable sshd.service 2>/dev/null || true
systemctl enable gdm.service 2>/dev/null || systemctl enable gdm3.service 2>/dev/null || true
# home 属主（@home 种子后）
if id agentx >/dev/null 2>&1; then
  chown -R agentx:agentx /home/agentx 2>/dev/null || true
fi
# 产品路径不走 snap 商店；mask 避免 snapd/seeded 循环 FAILED 刷屏
for _u in snapd.service snapd.socket snapd.seeded.service snapd.failure.service; do
  systemctl disable "$_u" 2>/dev/null || true
  systemctl mask "$_u" 2>/dev/null || true
done
# wpa_supplicant 必须可被 NM D-Bus 激活（禁止 mask，否则 Wi‑Fi unavailable/扫不到）
systemctl unmask wpa_supplicant.service 2>/dev/null || true
systemctl disable wpa_supplicant.service 2>/dev/null || true
systemctl disable agentx-notify-poll.service 2>/dev/null || true
rm -f /etc/systemd/system/multi-user.target.wants/agentx-notify-poll.service 2>/dev/null || true
# boot-commit / state / ESP 路径（ProtectSystem + ConditionPathExists=/etc/agentos-x/installed）
mkdir -p /var/lib/agentos-state /etc/agentx /etc/agentos-x /boot/efi/EFI/agentos 2>/dev/null || true
touch /etc/agentos-x/installed 2>/dev/null || true
# 默认图形目标
systemctl set-default graphical.target 2>/dev/null || true
echo "[install-to-disk] post-install: not-live · brand/time · gdm/ssh · snapd masked · wpa unmasked ✓"

# 8h) 产品服务 re-enable + 硬断言（烤盘 wants 若丢 rsync / 静默失败 → 装盘收口）
_sys_assert=/usr/local/lib/agentos-x/assert-desktop-systemd-enable.sh
if [[ ! -f "$_sys_assert" ]]; then
  _sys_assert=/usr/local/lib/agentx/assert-desktop-systemd-enable.sh
fi
if [[ ! -f "$_sys_assert" ]]; then
  echo "[install-to-disk][ERR] assert-desktop-systemd-enable.sh 未烤入目标盘" >&2
  exit 1
fi
ROOTFS=/ bash "$_sys_assert" enable \
  || { echo "[install-to-disk][ERR] Desktop systemd enable/assert 失败" >&2; exit 1; }
echo "[install-to-disk] Desktop systemd enable PASS ✓"

# 8i) 启用 boot-commit / post-install / recovery-autorollback 服务
# 这三个服务由本装盘流程写入 systemd unit，启用后首启自动触发
for _svc in agentos-boot-commit.service agentos-post-install.service; do
  if [ -f "/etc/systemd/system/$_svc" ] || [ -f "/lib/systemd/system/$_svc" ]; then
    systemctl enable "$_svc" 2>/dev/null || true
  fi
done
echo "[install-to-disk] boot-commit + post-install services enabled ✓"
CHROOT

# ── 9. 收尾 ────────────────────────────────────────────────────────────────────
sync
for m in dev/pts dev proc sys run; do umount -lf "$TARGET/$m" 2>/dev/null || true; done
umount -lf "$TARGET/boot/efi" 2>/dev/null || true
umount -lf "$TARGET" 2>/dev/null || true
log "完成：AgentOS X 桌面已装到 $DISK"
log "  布局：p1 BIOS boot / p2 ESP / p3 rootfs btrfs (@rootfs) / p4 recovery squashfs / p5 data btrfs (8 子卷)"
log "  GRUB：单槽位 + boot_fallback + recovery menuentry"
log "  grubenv：ESP:/EFI/agentos/grubenv"
log "移除 ISO 后从磁盘启动（UEFI 或 BIOS）。"
