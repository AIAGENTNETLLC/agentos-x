#!/usr/bin/env bash
# AgentOS X Desktop · 真·裸盘装盘器（在 live ISO 环境内执行）
#
# 质量铁律（2026-07-18 · 装盘完成 ≠ 仍像 live）：
#   1) 必须把 ISO 侧 / 烤盘 seed 的内核 + initrd 写入目标 /boot
#   2) GRUB 必须能 Found linux image（否则 FAIL，不假装完成）
#   3) purge live-boot*（及 live 残留）后再 update-initramfs
#   4) 禁止装完仍依赖 boot=live / live-boot 钩子
#
# 布局：UEFI GPT
#   p1 ESP   512M vfat → /boot/efi
#   p2 root  剩余 ext4 → /
#   可选 p3 swap（AGENTX_SWAP_SIZE）
#
# 用法：
#   install-to-disk.sh <target_disk>
#   AGENTX_INSTALL_DISK=/dev/vda install-to-disk.sh
#   install-to-disk.sh auto
#
# 危险：清空目标磁盘。需 root。
set -euo pipefail

DISK="${1:-${AGENTX_INSTALL_DISK:-}}"
log() { echo "[install-to-disk] $*"; }
die() { echo "[install-to-disk][ERR] $*" >&2; exit 1; }

[[ $EUID -eq 0 ]] || die "需 root"

# ── 1. 选盘 ────────────────────────────────────────────────────────────────────
auto_pick_disk() {
  lsblk -dno NAME,TYPE,RM,RO | awk '$2=="disk" && $3=="0" && $4=="0" {print "/dev/"$1; exit}'
}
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
log "目标磁盘：$DISK（将被清空）"

SWAP_SIZE="${AGENTX_SWAP_SIZE:-}"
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
partprobe "$DISK" 2>/dev/null || true
udevadm settle 2>/dev/null || true
sleep 1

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
# 注意：squashfs 烤盘时 -e boot，live /boot 往往没有 vmlinuz；内核在 ISO 介质侧。
rsync -aHAXx --numeric-ids \
  --exclude=/proc/ --exclude=/sys/ --exclude=/dev/ --exclude=/run/ \
  --exclude=/mnt/ --exclude=/media/ --exclude=/tmp/* --exclude=/var/tmp/* \
  --exclude=/lost+found --exclude=/cdrom/ --exclude=/etc/fstab \
  --exclude='/var/lib/live/*' \
  --exclude='/lib/live/*' \
  / "$TARGET/"
mkdir -p "$TARGET"/{proc,sys,dev,run,tmp,mnt,media,boot}
chmod 1777 "$TARGET/tmp"
# 顶层所有权质量（镜像/落盘均要求 root:root 755）
chown root:root "$TARGET" "$TARGET/etc" 2>/dev/null || true
chmod 755 "$TARGET" "$TARGET/etc" 2>/dev/null || true

# ── 3b. 内核/initrd → 目标 /boot（强制 · 禁止靠「碰巧 rsync 到」）────────────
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

# ── 5. chroot：purge live-boot → 重建 initramfs → grub + Found linux ─────────
for m in proc sys dev dev/pts run; do mount --bind "/$m" "$TARGET/$m"; done
# resolv 供 purge/apt 需要时用（无网时 purge 仍应本地成功）
if [[ -f /etc/resolv.conf ]]; then
  cp -a /etc/resolv.conf "$TARGET/etc/resolv.conf" 2>/dev/null || true
fi

# Desktop 铁律：禁止 GRUB_TERMINAL=serial（无串口机器黑屏/卡死，表现为「装完进不了系统」）
cat > "$TARGET/etc/default/grub" <<'GRUBDEF'
GRUB_DEFAULT=0
GRUB_TIMEOUT=3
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

log "chroot: purge live-boot* → update-initramfs → grub-install → grub-mkconfig..."
chroot "$TARGET" /bin/bash -eu <<'CHROOT'
export DEBIAN_FRONTEND=noninteractive
export LC_ALL=C
unset TMPDIR TEMP TMP 2>/dev/null || true
export TMPDIR=/tmp TEMP=/tmp TMP=/tmp
mkdir -p /tmp

# 5a) 去掉 live 行为：purge live-boot 全家 + 清残留配置
# 禁止装完仍像 live（boot=live / live-boot hooks / casper）
# 只列「已安装」(Status-Abbrev=ii)：dpkg-query -W 通配会返回未装但已知的包名
# （如 live-boot-backend / live-boot-doc）→ 误 purge/误终态失败（事故 2026-07-21）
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

# 5b) 确认 /boot 有版本化内核 + modules
kcount="$(ls -1 /boot/vmlinuz-* 2>/dev/null | wc -l | tr -d ' ')"
[[ "${kcount:-0}" -ge 1 ]] || { echo "[install-to-disk][ERR] chroot 内 /boot 无 vmlinuz-*" >&2; exit 1; }
KVER="$(ls -1 /boot/vmlinuz-* 2>/dev/null | head -1 | sed 's|.*/vmlinuz-||')"
[[ -d "/lib/modules/$KVER" ]] || { echo "[install-to-disk][ERR] 无 /lib/modules/$KVER — 内核模块缺失，装盘后必无法启动" >&2; exit 1; }
echo "[install-to-disk] /boot kernels + modules/$KVER OK"
ls -la /boot/vmlinuz-* /boot/initrd.img-* 2>/dev/null || ls -la /boot/

# 5c) 重建非 live initramfs（硬失败 · 禁止沿用 live 介质 initrd）
if ! command -v update-initramfs >/dev/null 2>&1; then
  echo "[install-to-disk][ERR] 无 update-initramfs" >&2
  exit 1
fi
rm -f "/boot/initrd.img-$KVER" /boot/initrd.img 2>/dev/null || true
update-initramfs -c -k "$KVER" \
  || { echo "[install-to-disk][ERR] update-initramfs -c -k $KVER 失败" >&2; exit 1; }
[[ -s "/boot/initrd.img-$KVER" ]] || { echo "[install-to-disk][ERR] 重建后 initrd 为空/缺失" >&2; exit 1; }
ln -sfn "initrd.img-$KVER" /boot/initrd.img
# 拒绝 initrd 仍含 live-boot 脚本
if command -v lsinitramfs >/dev/null 2>&1; then
  if lsinitramfs "/boot/initrd.img-$KVER" 2>/dev/null | grep -Eiq 'scripts/live|live-boot|casper'; then
    echo "[install-to-disk][ERR] 重建 initrd 仍含 live/casper 钩子" >&2
    exit 1
  fi
fi
echo "[install-to-disk] initramfs rebuilt (non-live) ✓"

# 5d) GRUB：UEFI removable + 尝试 BIOS（桌面机不全是 EFI）
GRUB_OK=0
if [[ -d /sys/firmware/efi ]]; then
  if grub-install --target=x86_64-efi --efi-directory=/boot/efi \
    --boot-directory=/boot --bootloader-id=AgentOS --removable --no-nvram; then
    GRUB_OK=1
    echo "[install-to-disk] grub-install EFI OK"
  fi
fi
# BIOS/CSM fallback（目标盘由外层注入 /tmp/agentos-install-disk）
DISK_FOR_BIOS="$(cat /tmp/agentos-install-disk 2>/dev/null || true)"
if [[ -n "$DISK_FOR_BIOS" ]] && command -v grub-install >/dev/null 2>&1; then
  if grub-install --target=i386-pc --boot-directory=/boot "$DISK_FOR_BIOS" 2>/dev/null; then
    GRUB_OK=1
    echo "[install-to-disk] grub-install BIOS (i386-pc) OK → $DISK_FOR_BIOS"
  fi
fi
[[ "$GRUB_OK" -eq 1 ]] || { echo "[install-to-disk][ERR] grub-install 全部失败（EFI+BIOS）" >&2; exit 1; }

# 5e) grub.cfg · 必须 Found linux image · 禁止 boot=live
GRUB_OUT="$(grub-mkconfig -o /boot/grub/grub.cfg 2>&1)" || {
  echo "$GRUB_OUT"
  echo "[install-to-disk][ERR] grub-mkconfig 失败" >&2
  exit 1
}
echo "$GRUB_OUT"
echo "$GRUB_OUT" | grep -Eiq 'Found linux image' \
  || { echo "[install-to-disk][ERR] grub-mkconfig 未 Found linux image — /boot 内核未进 GRUB" >&2; exit 1; }
echo "[install-to-disk] GRUB: Found linux image ✓"

# 5f) 终态断言 — 仅已安装 (ii)；禁止把「未装但已知」包名当残留
_live_left="$(_live_installed_pkgs)"
if [[ -n "${_live_left// }" ]]; then
  echo "[install-to-disk][ERR] purge 后仍有已安装 live/casper 包:" >&2
  echo "$_live_left" | sed 's/^/  /' >&2
  dpkg-query -W -f='${db:Status-Abbrev} ${Package} ${Version}\n' \
    'live-boot*' 'live-tools*' 'live-config*' 'casper*' 2>/dev/null \
    | awk '$1 ~ /^ii/' >&2 || true
  exit 1
fi
echo "[install-to-disk] live-boot*/casper* installed packages: none ✓"
if grep -Eiq 'boot=live|boot=casper' /boot/grub/grub.cfg 2>/dev/null; then
  echo "[install-to-disk][ERR] grub.cfg 仍含 boot=live/casper — 装完仍像 live" >&2
  exit 1
fi
# 装盘完成后禁用无人值守装盘 unit（装到磁盘后不应再可被误触发）
systemctl disable agentx-autoinstall.service 2>/dev/null || true
rm -f /etc/systemd/system/multi-user.target.wants/agentx-autoinstall.service 2>/dev/null || true
mkdir -p /etc/agentx
echo "installed=1" > /etc/agentx/install-to-disk.done
date -u +%Y-%m-%dT%H:%M:%SZ >> /etc/agentx/install-to-disk.done
echo "[install-to-disk] post-install: not-live · autoinstall disabled ✓"

# 5g) 产品服务 re-enable + 硬断言（烤盘 wants 若丢 rsync / 静默失败 → 装盘收口）
# 关键：NetworkManager · agentx-daemon · agentx-api · gdm · default=graphical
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
CHROOT

# ── 6. 收尾 ────────────────────────────────────────────────────────────────────
sync
for m in dev/pts dev proc sys run; do umount -lf "$TARGET/$m" 2>/dev/null || true; done
umount -lf "$TARGET/boot/efi" 2>/dev/null || true
umount -lf "$TARGET" 2>/dev/null || true
log "完成：AgentOS X 桌面已装到 $DISK（seed 内核 · 非 live initrd · GRUB Found linux · setuid · systemd enable 过闸）。"
log "移除 ISO 后从磁盘启动（UEFI 或 BIOS）。"
