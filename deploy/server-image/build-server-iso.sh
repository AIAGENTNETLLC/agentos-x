#!/bin/bash
# AgentOS X 裸金属无头服务器 ISO 构建脚本
#
# 目标：烤出可 U 盘/裸金属 boot 的 headless ISO。无 GUI，无 DRM，无 seatd，
# 无 Chromium。boot 后 systemd PID1 → agentx-daemon + office-suite-api。
# cloud-init 友好（首配走 install-server.sh 或 env 变量）。
#
# ════════════════════════════════════════════════════════════════════════════
# 烤入内容：
#   1. agentx release binary（--no-default-features·headless·宇上 build）→ /usr/local/bin/agentx
#   2. office-suite-api binary → /usr/local/bin/office-suite-api
#   3. agentx-api binary → /usr/local/bin/agentx-api
#   4. 嵌入式 PG runtime（assemble_embedded_pg.sh 产物）→ /opt/agentx/runtime/pg
#   5. server-image/systemd units（daemon/pg-init/firewall/office-suite-api）
#   6. pg-init.sh + install-server.sh 辅助脚本
#   7. OTA 验签公钥（Ed25519·/etc/agentx/ota/pubkeys.ed25519）
#   8. office license 验签公钥（/etc/agentx/office/license_pubkeys.json）
#   9. kernel + initrd → ISO /boot
#  10. 末尾烤进清单自检
# ════════════════════════════════════════════════════════════════════════════
#
# glibc 兼容：ISO userland = Ubuntu noble (glibc 2.39)，与宇 build host 同版本，
# headless binary 可直接 host glibc 编（--no-default-features 无 GUI 系统库依赖）。
#
# Linux-only (Ubuntu 24.04 build host). macOS cannot run this script.
# 前置：apt install debootstrap squashfs-tools grub-pc-bin grub-efi-amd64-bin xorriso ubuntu-keyring
#       apt install postgresql-16 postgresql-16-pgvector   # assemble_embedded_pg.sh 取源
# 用法：bash build-server-iso.sh [输出ISO路径]  （默认 /tmp/agentx-server.iso）
# 环境变量（可覆盖）：
#   AGENTX_BINARY         agentx headless binary（--no-default-features）
#   OFFICE_SUITE_API_BINARY  office-suite-api binary
#   AGENTX_API_BINARY     agentx-api binary
#   PG_RUNTIME            已组装好的嵌入式 PG runtime 目录（含 bin/lib/share）
#   PG_MAJOR              嵌入式 PG 大版本（默认 16）
#   DISTRO                ubuntu（默认）| debian
#   SUITE                 noble（默认）| bookworm
#   MIRROR                apt mirror URL（默认 China 镜像）
#   OTA_PUBKEYS_EXTRA     额外 OTA 公钥文件路径（轮换演练）
#   OFFICE_LICENSE_PUBKEYS_FILE  office 公钥 json 文件（默认同目录 office_license_pubkeys.json）
set -euo pipefail

SELF_DIR="$(cd "$(dirname "$0")" && pwd)"
# Shared A+C apt pool (Desktop+Server · data disk) + CN mirror + direct
# shellcheck source=/dev/null
[ -f "$SELF_DIR/../common/apt-cache-env.sh" ] && . "$SELF_DIR/../common/apt-cache-env.sh"
WORK_DIR="${WORK_DIR:-/srv/agentnet-data/iso-bake/work/server}"
ISO_OUT="${1:-${ISO_OUT:-/srv/agentnet-data/iso-bake/out/agentos-x-server.iso}}"

# ── base 发行版（与 os-image-iso/build-iso.sh 相同：Ubuntu noble glibc 2.39）──────────
DISTRO="${DISTRO:-ubuntu}"
SUITE="${SUITE:-noble}"
case "$DISTRO" in
  ubuntu)
    # 国内镜像（宇在国内·aliyun 速度快·与 os-image-iso 保持一致）
    # Prefer shared A+C env (tuna+direct); allow MIRROR override
    MIRROR="${MIRROR:-${AGENTOS_APT_MIRROR:-https://mirrors.tuna.tsinghua.edu.cn/ubuntu}}"
    KEYRING_PKG="ubuntu-keyring"
    KERNEL_PKG="linux-image-generic"
    ;;
  debian)
    MIRROR="${MIRROR:-http://mirrors.aliyun.com/debian}"
    KEYRING_PKG="debian-archive-keyring"
    KERNEL_PKG="linux-image-amd64"
    ;;
  *) echo "ERR: 未知 DISTRO=$DISTRO（支持 ubuntu / debian）" >&2; exit 1;;
esac

# ── binary 路径（默认宇 build 产物路径）─────────────────────────────────────────
AGENTX_BINARY="${AGENTX_BINARY:-/home/agentnet/agentos-x-server-build/target/release/agentx}"
OFFICE_SUITE_API_BINARY="${OFFICE_SUITE_API_BINARY:-/home/agentnet/agentos-x-server-build/target/release/office-suite-api}"
AGENTX_API_BINARY="${AGENTX_API_BINARY:-/home/agentnet/agentos-x-server-build/target/release/agentx-api}"

# ── 嵌入式 PG runtime 源（留空则现场组装）────────────────────────────────────
PG_RUNTIME="${PG_RUNTIME:-}"
PG_MAJOR="${PG_MAJOR:-16}"

# ── rootfs 内固定路径（与 pg_embedded.rs 咬合）───────────────────────────────
ROOTFS_AGENTX_HOME=/opt/agentx
ROOTFS_PG_DIR="$ROOTFS_AGENTX_HOME/runtime/pg"

require_file() { [ -e "$1" ] || { echo "ERR: 缺少 $2 → $1" >&2; exit 1; }; }

echo "=== [0/8] 前置校验 ==="
require_file "$AGENTX_BINARY" "agentx headless binary (AGENTX_BINARY)"
echo "  agentx binary         : $AGENTX_BINARY"
echo "  office-suite-api      : ${OFFICE_SUITE_API_BINARY}（缺则 [SKIP]）"
echo "  agentx-api            : ${AGENTX_API_BINARY}（缺则 [SKIP]）"
echo "  PG runtime            : ${PG_RUNTIME:-'(现场组装 postgresql-'$PG_MAJOR')'}"
echo "  ISO 输出              : $ISO_OUT"
# Host bake deps (persistent apt · 2026-07-21): fail BEFORE debootstrap
if [ -z "${PG_RUNTIME:-}" ]; then
  if [ ! -x "/usr/lib/postgresql/${PG_MAJOR}/bin/initdb" ]; then
    echo "ERR: host postgresql-${PG_MAJOR} 缺失 — apt install postgresql-${PG_MAJOR}（或设 PG_RUNTIME）" >&2
    exit 1
  fi
  if [ ! -f "/usr/lib/postgresql/${PG_MAJOR}/lib/vector.so" ]; then
    echo "ERR: host pgvector 缺失 — apt install postgresql-${PG_MAJOR}-pgvector（或设 PG_RUNTIME）" >&2
    echo "     宇: sudo /srv/agentnet-data/dev/install-bake-host-deps.sh && apt-mark manual postgresql-${PG_MAJOR}-pgvector" >&2
    exit 1
  fi
  echo "  host PG+pgvector     : OK (postgresql-${PG_MAJOR} + vector.so)"
fi

echo "=== [1/8] 清理工作目录 ==="
for m in rootfs/dev/pts rootfs/dev rootfs/sys rootfs/proc; do
  sudo umount -lf "$WORK_DIR/$m" 2>/dev/null || true
done
sudo rm -rf "$WORK_DIR"
mkdir -p "$WORK_DIR"/iso/{boot/grub,live}

echo "=== [2/8] debootstrap $DISTRO $SUITE minimal headless rootfs ==="
# 去掉所有 GUI 专属包：
#   ✗ seatd / libseat1（DRM master broker）
#   ✗ libdrm2 / libinput10 / libgbm1 / libvulkan1 / mesa-vulkan-drivers（GPU/输入）
#   ✗ agentx-gui.service / agentx.target（GUI 入口）
# 保留：systemd + networkd + resolved + timesyncd + nftables + 磁盘工具 + 基础 CLI
# A: debootstrap --cache-dir reuses shared archives when present
_DEB_CACHE_ARGS=()
if [ -n "${AGENTOS_APT_ARCHIVES:-}" ]; then
  mkdir -p "$AGENTOS_APT_ARCHIVES/partial"
  _DEB_CACHE_ARGS=(--cache-dir="$AGENTOS_APT_ARCHIVES")
  echo "  debootstrap cache-dir=$AGENTOS_APT_ARCHIVES"
fi
sudo debootstrap \
  --variant=minbase \
  --components=main,universe \
  "${_DEB_CACHE_ARGS[@]}" \
  --include="$KERNEL_PKG",initramfs-tools,live-boot,live-boot-initramfs-tools,systemd-sysv,udev,busybox,dbus,systemd-resolved,systemd-timesyncd,nftables,util-linux,parted,gdisk,dosfstools,e2fsprogs,rsync,squashfs-tools,efibootmgr,grub2-common,grub-efi-amd64-bin,grub-pc-bin,ca-certificates,git,curl,jq,openssh-client,openssh-server,passwd,login,libpam-modules,libpam-modules-bin,libpam-runtime,libpam-systemd,ubuntu-keyring,gnupg,gpgv,apt-utils \
  "$SUITE" "$WORK_DIR/rootfs" \
  "$MIRROR"

# ── [2b/8] server packages via server-base + shared A+C apt pool ───────────
echo "=== [2b/8] server-base install (A+C pool · CN direct · optional OFFLINE) ==="
# Shared pool: /srv/agentnet-data/dev/caches/apt/{archives,offline-pool}
# Seed once: sudo bash deploy/server-image/server-base/seed-server-apt-pool.sh
# (same pool as Desktop; seed merges Server lists into C without wiping Desktop debs)
agentos_apt_force_direct_env 2>/dev/null || true
echo "  APT_ARCHIVES=${AGENTOS_APT_ARCHIVES:-unset} OFFLINE=${AGENTOS_APT_OFFLINE:-0} DIRECT=${AGENTOS_APT_DIRECT:-1}"
echo "  MIRROR=$MIRROR"
SERVER_BASE_DIR="${SERVER_BASE_DIR:-$SELF_DIR/server-base}"
export AGENTOS_SERVER_INSTALL_EXTRAS=1
export ROOTFS="$WORK_DIR/rootfs"
if [ -x "$SERVER_BASE_DIR/install-agentos-server-base.sh" ]; then
  bash "$SERVER_BASE_DIR/install-agentos-server-base.sh"
else
  echo "ERR: missing $SERVER_BASE_DIR/install-agentos-server-base.sh" >&2
  exit 1
fi
sudo tee "$WORK_DIR/rootfs/usr/sbin/policy-rc.d" >/dev/null <<'POLICYEOF'
#!/bin/sh
exit 101
POLICYEOF
sudo chmod 755 "$WORK_DIR/rootfs/usr/sbin/policy-rc.d"
for m in proc sys dev dev/pts; do
  sudo mkdir -p "$WORK_DIR/rootfs/$m"
  mountpoint -q "$WORK_DIR/rootfs/$m" 2>/dev/null || sudo mount --bind "/$m" "$WORK_DIR/rootfs/$m" 2>/dev/null || true
done
if [ -d /home/agentnet/playwright-browsers ]; then
  sudo mkdir -p "$WORK_DIR/rootfs/host-playwright-browsers"
  sudo mount --bind /home/agentnet/playwright-browsers "$WORK_DIR/rootfs/host-playwright-browsers" || true
fi

echo "=== [2c] base-security 钉包（内核/tar · OTA 同源 · Server 无 ntfs）==="
BASE_SECURITY_DIR="${BASE_SECURITY_DIR:-$SELF_DIR/../base-security}"
# re-bind A for pin apt (install-server-base unbinds on exit)
if [ -n "${AGENTOS_APT_ARCHIVES:-}" ] && [ -d "${AGENTOS_APT_ARCHIVES:-}" ]; then
  agentos_apt_bind_archives "$WORK_DIR/rootfs" || true
fi
if [ -f "$BASE_SECURITY_DIR/install-pinned-in-chroot.sh" ]; then
  ROOTFS="$WORK_DIR/rootfs" FLAVOR=server bash "$BASE_SECURITY_DIR/install-pinned-in-chroot.sh"
else
  echo "WARN: base-security install script missing at $BASE_SECURITY_DIR" >&2
fi
agentos_apt_unbind_archives "$WORK_DIR/rootfs" 2>/dev/null || true
# [2d] AgentOS server-base manufacture stamps (explicit list + assert · no desktop meta)
echo "=== [2d] agentos server-base re-assert (L0-06 · install already adapted) ==="
SERVER_BASE_DIR="${SERVER_BASE_DIR:-$SELF_DIR/server-base}"
if [ -f "$SERVER_BASE_DIR/assert-server-base.sh" ]; then
  ROOTFS="$WORK_DIR/rootfs" bash "$SERVER_BASE_DIR/assert-server-base.sh"
else
  echo "ERR: missing server-base assert at $SERVER_BASE_DIR" >&2
  exit 1
fi
# hard ban desktop meta on server rootfs
if sudo chroot "$WORK_DIR/rootfs" dpkg -l ubuntu-desktop-minimal 2>/dev/null | grep -q '^ii'; then
  echo "ERR: ubuntu-desktop-minimal on Server ISO rootfs" >&2
  exit 1
fi
sudo umount -lf "$WORK_DIR/rootfs/host-playwright-browsers" 2>/dev/null || true
for m in dev/pts dev sys proc; do sudo umount -lf "$WORK_DIR/rootfs/$m" 2>/dev/null || true; done
sudo rm -f "$WORK_DIR/rootfs/usr/sbin/policy-rc.d"
# Host-side chromium/playwright bake-in (no nested quotes in chroot)
if [ -d /home/agentnet/playwright-browsers ]; then
  sudo mkdir -p "$WORK_DIR/rootfs/opt/agentx/browsers"
  sudo cp -a /home/agentnet/playwright-browsers/. "$WORK_DIR/rootfs/opt/agentx/browsers/"
  echo "playwright browsers copied host-side into rootfs /opt/agentx/browsers"
else
  echo "WARN: /home/agentnet/playwright-browsers missing" >&2
fi

echo "=== [3/8] 安装 binary ==="
sudo install -D -m 755 "$AGENTX_BINARY" "$WORK_DIR/rootfs/usr/local/bin/agentx"
sudo ln -sf /usr/local/bin/agentx "$WORK_DIR/rootfs/usr/bin/agentx"
echo "  agentx binary 已烤入 /usr/local/bin/agentx"

if [ -e "$OFFICE_SUITE_API_BINARY" ]; then
  sudo install -D -m 755 "$OFFICE_SUITE_API_BINARY" "$WORK_DIR/rootfs/usr/local/bin/office-suite-api"
  echo "  office-suite-api : 烤入 /usr/local/bin/office-suite-api"
else
  echo "  [SKIP] office-suite-api 缺失（OFFICE_SUITE_API_BINARY 未存在）" >&2
fi

if [ -e "$AGENTX_API_BINARY" ]; then
  sudo install -D -m 755 "$AGENTX_API_BINARY" "$WORK_DIR/rootfs/usr/local/bin/agentx-api"
  echo "  agentx-api : 烤入 /usr/local/bin/agentx-api"
else
  echo "  [SKIP] agentx-api 缺失（AGENTX_API_BINARY 未存在）" >&2
fi

# ── pg-init.sh + install-server.sh + install-to-disk.sh 辅助脚本 ─────────────
sudo install -D -m 755 "$SELF_DIR/install-server.sh" \
  "$WORK_DIR/rootfs/usr/local/lib/agentx/install-server.sh"
echo "  install-server.sh 烤入 /usr/local/lib/agentx/install-server.sh"

# 真·裸盘装盘器（live 环境内把 rootfs 落到磁盘·UEFI grub）
sudo install -D -m 755 "$SELF_DIR/install-to-disk.sh" \
  "$WORK_DIR/rootfs/usr/local/lib/agentx/install-to-disk.sh"
echo "  install-to-disk.sh 烤入 /usr/local/lib/agentx/install-to-disk.sh"
_SETUID_SRC="${SETUID_ASSERT:-$SELF_DIR/../desktop-image/assert-rootfs-setuid.sh}"
if [ ! -f "$_SETUID_SRC" ]; then
  echo "ERR: missing assert-rootfs-setuid.sh at $_SETUID_SRC" >&2
  exit 1
fi
sudo install -D -m 755 "$_SETUID_SRC" \
  "$WORK_DIR/rootfs/usr/local/lib/agentx/assert-rootfs-setuid.sh"
echo "  assert-rootfs-setuid.sh 烤入 /usr/local/lib/agentx/"

# ── 无人值守装盘守卫 + systemd unit（cloud/PXE/裸金属·kernel cmdline 触发）──────
# 仅当 /proc/cmdline 含 agentx.autoinstall=<disk|auto> 时执行装盘→poweroff；
# 否则（含装好后从磁盘启动）no-op 立即退出，对正常运行零影响。
sudo tee "$WORK_DIR/rootfs/usr/local/lib/agentx/autoinstall-guard.sh" >/dev/null <<'AIEOF'
#!/usr/bin/env bash
# 无人值守装盘守卫：cmdline agentx.autoinstall=<disk|auto> 触发
set -uo pipefail
CMDLINE="$(cat /proc/cmdline 2>/dev/null || true)"
DISK=""
for tok in $CMDLINE; do
  case "$tok" in agentx.autoinstall=*) DISK="${tok#agentx.autoinstall=}" ;; esac
done
[[ -z "$DISK" ]] && exit 0   # 未请求·no-op（装好后正常启动走这里）
echo "[autoinstall] 触发无人值守装盘 → ${DISK}"
if /usr/local/lib/agentx/install-to-disk.sh "$DISK"; then
  echo "[autoinstall] 装盘成功，3s 后 poweroff（请移除 ISO 后从磁盘启动）"
  sleep 3; systemctl poweroff
else
  echo "[autoinstall][ERR] 装盘失败，保留 live 供排查"
fi
AIEOF
sudo chmod 755 "$WORK_DIR/rootfs/usr/local/lib/agentx/autoinstall-guard.sh"

sudo tee "$WORK_DIR/rootfs/etc/systemd/system/agentx-autoinstall.service" >/dev/null <<'AISVC'
[Unit]
Description=AgentOS X 无人值守装盘（cmdline agentx.autoinstall 触发·否则 no-op）
DefaultDependencies=no
After=systemd-udev-settle.service local-fs.target
Wants=systemd-udev-settle.service
Before=agentx-pg-init.service agentx-daemon.service office-suite-api.service
ConditionKernelCommandLine=agentx.autoinstall

[Service]
Type=oneshot
ExecStart=/usr/local/lib/agentx/autoinstall-guard.sh
StandardOutput=journal+console
StandardError=journal+console

[Install]
WantedBy=multi-user.target
AISVC
sudo ln -sf ../agentx-autoinstall.service \
  "$WORK_DIR/rootfs/etc/systemd/system/multi-user.target.wants/agentx-autoinstall.service"
echo "  install-to-disk.sh + autoinstall 守卫/unit 烤入（ConditionKernelCommandLine 守门·正常启动 no-op）"

# pg-init.sh：内联写入（与 install-server.sh 里保持一致·单文件独立）
sudo tee "$WORK_DIR/rootfs/usr/local/lib/agentx/pg-init.sh" >/dev/null <<'PGINIT_EOF'
#!/usr/bin/env bash
# AgentOS X 嵌入式 PG 首启初始化（幂等·marker 守卫）
# 自包含 bundle 布局（assemble_embedded_pg.sh 产物·与 pg_embedded.rs 咬合）：
#   runtime/pg/usr/lib/postgresql/<maj>/bin/{initdb,postgres,pg_ctl,createdb,psql}
#   runtime/pg/usr/share/postgresql/<maj>/*  (bki·相对偏移自动命中·无需软链)
#   runtime/pg/runtimelibs/*.so              (自带 libpq/libxml2/libicu 等)
set -euo pipefail

AGENTX_HOME="${AGENTX_HOME:-/opt/agentx}"
PG_DATA="$AGENTX_HOME/pg/data"
PG_MARKER="$AGENTX_HOME/pg/.initialized"
PG_ROOT="${AGENTX_HOME}/runtime/pg"

# 定位 bundle bin（最高 major·不硬编码版本）+ pkglibdir
PG_BIN=""
for d in "$PG_ROOT"/usr/lib/postgresql/*/bin; do
    [[ -x "$d/postgres" ]] && PG_BIN="$d"
done
[[ -n "$PG_BIN" ]] || { echo "[pg-init] ERR: 找不到嵌入式 PG bin（$PG_ROOT/usr/lib/postgresql/*/bin）" >&2; exit 1; }
PG_PKGLIB="$(dirname "$PG_BIN")/lib"

# 自带运行时库（不靠系统 libpq/libxml2）→ LD_LIBRARY_PATH
export LD_LIBRARY_PATH="$PG_ROOT/runtimelibs:$PG_PKGLIB${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"

if [[ -f "$PG_MARKER" ]]; then
    echo "[pg-init] 已初始化（marker 存在），跳过"
    exit 0
fi

echo "[pg-init] initdb $PG_DATA..."
mkdir -p "$PG_DATA"
"$PG_BIN/initdb" -D "$PG_DATA" --username=postgres --encoding=UTF8 --locale=C --auth=trust

PG_SOCKET_DIR="$(dirname "$PG_DATA")/sock"
mkdir -p "$PG_SOCKET_DIR"
"$PG_BIN/pg_ctl" start -w -t 30 -D "$PG_DATA" \
    -o "-c listen_addresses='' -c unix_socket_directories=$PG_SOCKET_DIR"

"$PG_BIN/createdb" -h "$PG_SOCKET_DIR" -U postgres agentx_mem    2>/dev/null || true
"$PG_BIN/createdb" -h "$PG_SOCKET_DIR" -U postgres agentx_office 2>/dev/null || true

"$PG_BIN/pg_ctl" stop -m fast -D "$PG_DATA"

touch "$PG_MARKER"
echo "[pg-init] 完成"
PGINIT_EOF
sudo chmod 755 "$WORK_DIR/rootfs/usr/local/lib/agentx/pg-init.sh"
echo "  pg-init.sh 烤入 /usr/local/lib/agentx/pg-init.sh"

echo "=== [4/8] 嵌入式 PG runtime → $ROOTFS_PG_DIR ==="
sudo mkdir -p "$WORK_DIR/rootfs$ROOTFS_AGENTX_HOME"
if [ -n "$PG_RUNTIME" ]; then
  require_file "$PG_RUNTIME/bin/initdb" "预组装 PG (PG_RUNTIME/bin/initdb)"
  sudo mkdir -p "$WORK_DIR/rootfs$ROOTFS_PG_DIR"
  sudo cp -a "$PG_RUNTIME/." "$WORK_DIR/rootfs$ROOTFS_PG_DIR/"
else
  sudo bash "$SELF_DIR/../embedded-pg/assemble_embedded_pg.sh" \
    "$WORK_DIR/rootfs$ROOTFS_AGENTX_HOME" "$PG_MAJOR"
fi

# ── 嵌入式 PG 自包含：bundle 保留编译期 usr/ 树（postgres.bki 相对偏移自动命中）
#    + runtimelibs 自带运行时库（LD_LIBRARY_PATH 注入）。不再需要 ISO 软链兜底。
echo "=== [4b/8] systemd units（server-image 专用·无 GUI）==="
# server-image 的 units：agentx-daemon / agentx-pg-init / agentx-firewall / office-suite-api
# 不装：agentx-gui.service / seatd.service / agentx-usb-mount@.service
UNIT_SRC="$SELF_DIR/systemd"
UNIT_DST="$WORK_DIR/rootfs/etc/systemd/system"
sudo mkdir -p "$UNIT_DST"
for unit in agentx-daemon.service agentx-pg-init.service agentx-firewall.service office-suite-api.service agentx-api.service agentx-housekeep.service agentx-housekeep.timer agentx-notify-poll.service agentx-notify-poll.timer; do
  require_file "$UNIT_SRC/$unit" "systemd 单元 ($unit)"
  sudo install -D -m 644 "$UNIT_SRC/$unit" "$UNIT_DST/$unit"
done

# chroot enable + set-default multi-user.target（headless 无 GUI target）
# 创建 agentx 用户（daemon service User=agentx）
sudo mount --bind /proc "$WORK_DIR/rootfs/proc"
sudo mount --bind /sys  "$WORK_DIR/rootfs/sys"
sudo mount --bind /dev  "$WORK_DIR/rootfs/dev"
sudo chroot "$WORK_DIR/rootfs" /bin/sh -eux -c '
  # agentx：服务账号 + 可 SSH 登录（产品铁律：装完即可远程）
  getent group  agentx >/dev/null || groupadd -r agentx
  getent passwd agentx >/dev/null || \
    useradd -r -g agentx -m -d /opt/agentx -s /bin/bash \
            -c "AgentOS X service account" agentx
  # 已存在则改为可登录 shell（旧烤盘 nologin → 无法 ssh agentx）
  usermod -s /bin/bash -d /opt/agentx agentx 2>/dev/null || true
  mkdir -p /opt/agentx /opt/agentx/run /opt/agentx/pg /home/agentx
  chown -R agentx:agentx /opt/agentx
  # ── SSH 产品铁律（与 Desktop 一致）──
  #   agentx / agentx · root / agentx · 开机 enable ssh · 密码登录 · 允许 root 密码
  echo "root:agentx" | chpasswd
  echo "agentx:agentx" | chpasswd
  usermod -U root || true
  usermod -U agentx || true
  mkdir -p /etc/ssh/sshd_config.d
  printf "%s\n" \
    "# AgentOS X Server · product remote access" \
    "PasswordAuthentication yes" \
    "KbdInteractiveAuthentication yes" \
    "PermitRootLogin yes" \
    "PubkeyAuthentication yes" \
    "UsePAM yes" \
    > /etc/ssh/sshd_config.d/99-agentos-x-ssh.conf
  chmod 644 /etc/ssh/sshd_config.d/99-agentos-x-ssh.conf
  systemctl enable ssh.service 2>/dev/null || systemctl enable sshd.service 2>/dev/null || true

  # enable services（multi-user.target）
  systemctl enable systemd-networkd.service  || true
  systemctl enable systemd-resolved.service  || true
  systemctl enable systemd-timesyncd.service || true
  systemctl enable agentx-pg-init.service
  # 空策略 firewall = drop 22。Server 仍 enable unit，但落地策略必须带 SSH。
  # 产品 binary firewall apply 已默认 22；另写 nft 兜底，旧 binary 也不砍远程。
  systemctl enable agentx-firewall.service
  mkdir -p /usr/local/lib/agentx
  printf "%s\n" \
    "#!/bin/sh" \
    "# Ensure SSH:22 accepted even if agentx firewall apply is empty/old" \
    "nft list table inet agentx_fw >/dev/null 2>&1 || exit 0" \
    "nft add rule inet agentx_fw input tcp dport 22 ct state new accept comment ssh 2>/dev/null || true" \
    > /usr/local/lib/agentx/ensure-ssh-nft.sh
  chmod 755 /usr/local/lib/agentx/ensure-ssh-nft.sh
  printf "%s\n" \
    "[Unit]" \
    "Description=AgentOS X ensure SSH port 22 in agentx_fw" \
    "After=agentx-firewall.service network.target" \
    "Wants=agentx-firewall.service" \
    "[Service]" \
    "Type=oneshot" \
    "ExecStart=/usr/local/lib/agentx/ensure-ssh-nft.sh" \
    "RemainAfterExit=yes" \
    "[Install]" \
    "WantedBy=multi-user.target" \
    > /etc/systemd/system/agentx-ensure-ssh.service
  systemctl enable agentx-ensure-ssh.service
  systemctl enable agentx-daemon.service
  systemctl enable office-suite-api.service
  systemctl enable agentx-api.service
  # OS 系统维生闭环（timer 备份路径；daemon 内亦有周期）
  systemctl enable agentx-housekeep.timer
  # 系统通知总线：CDN poll → inbox（agentx notify poll）
  systemctl enable agentx-notify-poll.timer
  systemctl enable ssh.service 2>/dev/null || systemctl enable sshd.service 2>/dev/null || true

  # headless：default.target = multi-user.target（不是 agentx.target）
  systemctl set-default multi-user.target

  # 确保 serial console getty 可用（headless boot 串口登录调试）
  systemctl enable getty@ttyS0.service || true
  # getty 本机密码登录（救援）
  systemctl enable getty@tty1.service || true
'
for m in dev sys proc; do sudo umount -lf "$WORK_DIR/rootfs/$m" 2>/dev/null || true; done

echo "=== [4b2/8] 默认 DHCP 网络（裸金属/VPS 开箱即网络在线）==="
# 无网配置时 systemd-networkd-wait-online 会卡到超时，daemon/office-api（After=network-online.target）
# 被无限阻住。裸金属/VPS 绝大多数走 DHCP，故烤入匹配所有有线网卡的 DHCP 默认配置，
# network-online.target 开箱即达。静态 IP 由 install-server.sh / cloud-init 覆盖此默认。
sudo mkdir -p "$WORK_DIR/rootfs/etc/systemd/network"
sudo tee "$WORK_DIR/rootfs/etc/systemd/network/10-dhcp-en.network" >/dev/null <<'NETEOF'
# AgentOS X Server · 默认有线 DHCP（en* / eth*）·静态配置可覆盖
[Match]
Name=en* eth*
[Network]
DHCP=yes
[DHCPv4]
RouteMetric=100
[DHCPv6]
RouteMetric=100
NETEOF
sudo chmod 644 "$WORK_DIR/rootfs/etc/systemd/network/10-dhcp-en.network"
echo "  /etc/systemd/network/10-dhcp-en.network（en*/eth* DHCP）已烤入"

echo "=== [4c/8] NTP 校时（T1·daemon HMAC ±300s 窗口硬依赖）==="
sudo mkdir -p "$WORK_DIR/rootfs/etc/systemd"
sudo tee "$WORK_DIR/rootfs/etc/systemd/timesyncd.conf" >/dev/null <<'TIMESYNCD_EOF'
# AgentOS X Server · NTP 时钟同步
# daemon HMAC 鉴权有 ±300s 时间窗；系统时钟漂移会让 agent 认证失败。
[Time]
NTP=ntp.aliyun.com cn.pool.ntp.org
FallbackNTP=pool.ntp.org time.cloudflare.com
TIMESYNCD_EOF

echo "=== [4d/8] OTA 验签公钥（Ed25519·/etc/agentx/ota/pubkeys.ed25519）==="
OTA_PUBKEY_OTA_2026_06="slk2MgMQOLjV0655uME4sndOE3xw2QW0OPT95BS53hk="
OTA_PUBKEY_OTA_2026_07_18="qKDW0yIW2soeNa3T/c65SCDap5DDW8Jd+hiqHrPkb0g="
OTA_PUBKEYS_EXTRA="${OTA_PUBKEYS_EXTRA:-}"
sudo mkdir -p "$WORK_DIR/rootfs/etc/agentx/ota"
sudo tee "$WORK_DIR/rootfs/etc/agentx/ota/pubkeys.ed25519" >/dev/null <<OTA_EOF
# AgentOS X Server · OTA 升级包 Ed25519 验签公钥
# 契约: 地基/文档/对接契约/OTA_RELEASE_SIGN.md
# key_id=ota-2026-06
# key_id=ota-2026-07-18
$OTA_PUBKEY_OTA_2026_07_18
$OTA_PUBKEY_OTA_2026_06
OTA_EOF
if [ -n "$OTA_PUBKEYS_EXTRA" ] && [ -f "$OTA_PUBKEYS_EXTRA" ]; then
  sudo tee -a "$WORK_DIR/rootfs/etc/agentx/ota/pubkeys.ed25519" >/dev/null < "$OTA_PUBKEYS_EXTRA"
fi
sudo chmod 644 "$WORK_DIR/rootfs/etc/agentx/ota/pubkeys.ed25519"

# 已装盘 OTA 发布源（与 Desktop 同源；Server 无 GUI，更新走 agentx CLI/API）
sudo tee "$WORK_DIR/rootfs/etc/agentx/ota.env" >/dev/null <<'EOF'
# AgentOS X Server · OTA release source
AGENTOS_OTA_BASE_URL=https://downloads.aiagentnet.cloud/ota
AGENTOS_OTA_PRODUCT=agentx-runtime
AGENTOS_OTA_CHANNEL=stable
AGENTOS_OTA_PUBKEYS=/etc/agentx/ota/pubkeys.ed25519
EOF
sudo chmod 644 "$WORK_DIR/rootfs/etc/agentx/ota.env"
# Default tracks public OTA 1.x line (kent 2026-07-30)
AGENTOS_RUNTIME_VERSION="${AGENTOS_RUNTIME_VERSION:-1.3.22}"
sudo mkdir -p "$WORK_DIR/rootfs/opt/agentx"
echo "$AGENTOS_RUNTIME_VERSION" | sudo tee "$WORK_DIR/rootfs/opt/agentx/runtime.version" >/dev/null
echo "$AGENTOS_RUNTIME_VERSION" | sudo tee "$WORK_DIR/rootfs/opt/agentx/version" >/dev/null
echo "  ota.env + runtime.version=$AGENTOS_RUNTIME_VERSION 已烤入"

echo "=== [4e/8] office license 验签公钥（硬依赖 · 禁止空 keys / 禁止装完再补）==="
# 根因：历史上默认路径 ../os-image-iso/ 常未进仓，脚本静默写 {keys:[]} 或完全不装 →
# 自检 MISS 或 fail-closed 锁办公。真源文件必须与 build-server-iso.sh 同仓提交。
_office_pk_resolved=""
for _cand in \
  "${OFFICE_LICENSE_PUBKEYS_FILE:-}" \
  "$SELF_DIR/office_license_pubkeys.json" \
  "$SELF_DIR/../os-image-iso/office_license_pubkeys.json"
do
  [ -n "$_cand" ] && [ -f "$_cand" ] || continue
  if grep -q 'pubkey_b64' "$_cand" 2>/dev/null && ! grep -qE '"keys"[[:space:]]*:[[:space:]]*\[\s*\]' "$_cand" 2>/dev/null; then
    _office_pk_resolved="$_cand"
    break
  fi
done
if [ -z "$_office_pk_resolved" ]; then
  echo "ERR: 缺少有效 office license 公钥 JSON（需含 pubkey_b64，禁止空 keys）" >&2
  echo "  期望路径（任一）：" >&2
  echo "    \$OFFICE_LICENSE_PUBKEYS_FILE" >&2
  echo "    $SELF_DIR/office_license_pubkeys.json" >&2
  echo "    $SELF_DIR/../os-image-iso/office_license_pubkeys.json" >&2
  echo "  真源：deploy/server-image/office_license_pubkeys.json（与本脚本同仓）" >&2
  exit 1
fi
sudo mkdir -p "$WORK_DIR/rootfs/etc/agentx/office"
sudo install -D -m 644 "$_office_pk_resolved" \
  "$WORK_DIR/rootfs/etc/agentx/office/license_pubkeys.json"
echo "  office license 公钥 : 烤入 ← $_office_pk_resolved"
# 自检：必须非空 keys
if ! sudo grep -q 'pubkey_b64' "$WORK_DIR/rootfs/etc/agentx/office/license_pubkeys.json"; then
  echo "ERR: 烤入后 license_pubkeys.json 仍无 pubkey_b64" >&2
  exit 1
fi

# 树根 Office facts + IM + AGIN 出厂默认（与桌面一致；禁止烤入 FACTS 服务 token）
sudo tee "$WORK_DIR/rootfs/etc/agentx/root.env" >/dev/null <<'EOF'
AGENTX_TREE_ROOT_BASE=https://api.agentnet.ink
AGENTX_IM_API_BASE=https://api.agentnet.ink
ROOT_IDENTITY_URL=https://api.agentnet.ink/identity
# 不烤入 AGENTX_ROOT_FACTS_TOKEN：facts Bearer = 主账号 operator JWT
EOF
sudo chmod 644 "$WORK_DIR/rootfs/etc/agentx/root.env"
echo "  /etc/agentx/root.env 已烤入（无 FACTS 服务 token）"

sudo tee "$WORK_DIR/rootfs/etc/agentx/market.env" >/dev/null <<'MEOF'
AGPK_SHARE_SOURCES_URL=https://api.agentnet.ink/share/v1/agpk/sources
MEOF
sudo chmod 644 "$WORK_DIR/rootfs/etc/agentx/market.env"
# OS 维生出厂配置（auto_apply_safe=true · SPEC R2）
sudo mkdir -p "$WORK_DIR/rootfs/opt/agentx"
sudo tee "$WORK_DIR/rootfs/opt/agentx/housekeep.json" >/dev/null <<'HKEOF'
{
  "interval_secs": 60,
  "root_mount": "/",
  "extra_mounts": [],
  "disk_warn_pct": 85.0,
  "disk_crit_pct": 95.0,
  "mem_warn_pct": 85.0,
  "mem_crit_pct": 95.0,
  "cpu_warn_pct": 90.0,
  "cpu_crit_pct": 98.0,
  "auto_apply_safe": true,
  "enabled": true,
  "cache_max_age_days": 7,
  "tmp_max_age_hours": 24,
  "cpu_sample_ms": 200,
  "notify": {
    "enabled": true,
    "min_level": "warn",
    "cooldown_secs": 1800,
    "im": { "enabled": true, "conversation_id": null },
    "mail": { "enabled": true, "to": null }
  }
}
HKEOF
sudo chmod 644 "$WORK_DIR/rootfs/opt/agentx/housekeep.json"
sudo chown agentx:agentx "$WORK_DIR/rootfs/opt/agentx/housekeep.json" 2>/dev/null || true

echo "=== [4f/8] 开机横幅（/etc/issue + /etc/motd·headless server）==="
sudo tee "$WORK_DIR/rootfs/etc/issue" >/dev/null <<'ISSUE_EOF'

   AgentOS X — Headless Server
   使用指南: /opt/agentx/docs/ | 首配: agentx server-setup | 日志: journalctl -u agentx-daemon

ISSUE_EOF
sudo tee "$WORK_DIR/rootfs/etc/motd" >/dev/null <<'MOTD_EOF'

╭──────────────────────────────────────────────────────────╮
│  AgentOS X · Headless Server                             │
│  首配: agentx server-setup                               │
│  服务状态: systemctl status agentx-daemon                │
│  日志: journalctl -u agentx-daemon -f                    │
╰──────────────────────────────────────────────────────────╯

MOTD_EOF


echo "=== [4z] 镜像质量：/ /etc root:root 755 + install-boot seed ==="
sudo chown root:root "$WORK_DIR/rootfs" "$WORK_DIR/rootfs/etc"
sudo chmod 755 "$WORK_DIR/rootfs" "$WORK_DIR/rootfs/etc"
KVER=$(ls "$WORK_DIR/rootfs/boot/vmlinuz-"* 2>/dev/null | head -1 | sed 's/.*vmlinuz-//')
if [ -z "$KVER" ]; then
  echo "ERR: rootfs 无 /boot/vmlinuz-*，无法 seed install-boot" >&2
  exit 1
fi
sudo install -d -m 755 "$WORK_DIR/rootfs/usr/lib/agentos-x/install-boot"
sudo cp -a "$WORK_DIR/rootfs/boot/vmlinuz-$KVER" "$WORK_DIR/rootfs/usr/lib/agentos-x/install-boot/vmlinuz"
sudo cp -a "$WORK_DIR/rootfs/boot/vmlinuz-$KVER" "$WORK_DIR/rootfs/usr/lib/agentos-x/install-boot/vmlinuz-$KVER"
if [ -f "$WORK_DIR/rootfs/boot/initrd.img-$KVER" ]; then
  sudo cp -a "$WORK_DIR/rootfs/boot/initrd.img-$KVER" "$WORK_DIR/rootfs/usr/lib/agentos-x/install-boot/initrd.img"
  sudo cp -a "$WORK_DIR/rootfs/boot/initrd.img-$KVER" "$WORK_DIR/rootfs/usr/lib/agentos-x/install-boot/initrd.img-$KVER"
fi
printf '%s\n' "$KVER" | sudo tee "$WORK_DIR/rootfs/usr/lib/agentos-x/install-boot/KVER" >/dev/null
sudo chown -R root:root "$WORK_DIR/rootfs/usr/lib/agentos-x/install-boot"
echo "  install-boot seed kver=$KVER"
sudo chown root:root "$WORK_DIR/rootfs" "$WORK_DIR/rootfs/etc"
sudo chmod 755 "$WORK_DIR/rootfs" "$WORK_DIR/rootfs/etc"

echo "=== [4s] setuid/sudoers 硬门禁（禁止 agentx 拥有 sudo/pkexec）==="
SETUID_ASSERT="${SETUID_ASSERT:-$SELF_DIR/../desktop-image/assert-rootfs-setuid.sh}"
if [ -f "$SETUID_ASSERT" ]; then
  sudo -E env ROOTFS="$WORK_DIR/rootfs" REPAIR=1 bash "$SETUID_ASSERT"
  sudo -E env ROOTFS="$WORK_DIR/rootfs" REPAIR=0 bash "$SETUID_ASSERT"
  if sudo test -d "$WORK_DIR/rootfs/opt/agentx"; then
    sudo chown -R agentx:agentx "$WORK_DIR/rootfs/opt/agentx" 2>/dev/null || true
  fi
  if sudo test -d "$WORK_DIR/rootfs/home/agentx"; then
    sudo chown -R agentx:agentx "$WORK_DIR/rootfs/home/agentx" 2>/dev/null || true
  fi
  echo "  [4s] setuid/sudoers PASS"
else
  echo "ERR: missing assert-rootfs-setuid.sh" >&2
  exit 1
fi

echo "=== [5/8] 打包 squashfs filesystem ==="
sudo mksquashfs "$WORK_DIR/rootfs" "$WORK_DIR/iso/live/filesystem.squashfs" \
  -comp xz -b 1M -no-exports -no-progress -quiet

echo "=== [6/8] 拷 kernel + initrd ==="
KERNEL=$(sudo ls "$WORK_DIR/rootfs/boot/vmlinuz-"* | head -1)
INITRD=$(sudo ls "$WORK_DIR/rootfs/boot/initrd.img-"* | head -1)
sudo cp "$KERNEL" "$WORK_DIR/iso/boot/vmlinuz"
sudo cp "$INITRD" "$WORK_DIR/iso/boot/initrd.img"

echo "=== [7/8] 写 GRUB config（headless·串口 console）+ 线条稿 brand splash ==="
# Server uses line-art brand only (Brand Pack · 02/line-art projection)
BRAND_DIR="$SELF_DIR/../brand"
BRAND_ROOTFS="$WORK_DIR/rootfs/usr/share/agentos-x/brand"
sudo mkdir -p "$BRAND_ROOTFS/server"
if [[ -d "$BRAND_DIR/server" ]]; then
  sudo cp -a "$BRAND_DIR/server/." "$BRAND_ROOTFS/server/"
  echo "  服务器线条稿品牌 → /usr/share/agentos-x/brand/server/"
fi
if [[ -f "$BRAND_DIR/server/grub-splash-line.png" ]]; then
  sudo cp "$BRAND_DIR/server/grub-splash-line.png" "$WORK_DIR/iso/boot/grub/splash.png"
  echo "  GRUB line-art splash → /boot/grub/splash.png"
fi
# quiet product MOTD (no GUI · still branded)
sudo tee "$WORK_DIR/rootfs/etc/motd" >/dev/null <<'MOTD'
AgentOS X Server
AgentNet · Enterprise AI Agent Communication OS
Brand (line art): /usr/share/agentos-x/brand/server/line-art-512.png
MOTD
if [[ -f "$BRAND_DIR/server/install-banner.png" ]]; then
  sudo cp "$BRAND_DIR/server/install-banner.png" "$WORK_DIR/rootfs/usr/share/agentos-x/install-banner.png"
fi

# ISO 根路径别名（EFI hybrid 时 search fallback）
if [ -f "$WORK_DIR/iso/boot/vmlinuz" ]; then
  sudo cp -a "$WORK_DIR/iso/boot/vmlinuz" "$WORK_DIR/iso/vmlinuz" 2>/dev/null || true
  sudo cp -a "$WORK_DIR/iso/boot/initrd.img" "$WORK_DIR/iso/initrd.img" 2>/dev/null || true
fi
# 介质侧体积硬闸
if [ ! -s "$WORK_DIR/iso/boot/vmlinuz" ] || [ ! -s "$WORK_DIR/iso/boot/initrd.img" ]; then
  echo "ERR: Server ISO medium missing non-empty boot/vmlinuz or initrd.img" >&2
  exit 1
fi

sudo tee "$WORK_DIR/iso/boot/grub/grub.cfg" >/dev/null <<'GRUB_EOF'
# AgentOS X Server · ISO GRUB
# MUST search ISO9660 for /boot/vmlinuz — EFI hybrid small FAT has no kernel.
set default=0
# 默认菜单项：0=正常 live·2=无人值守装盘（SERVER_ISO_DEFAULT_ENTRY 覆盖·测试/PXE 用）
set default=__DEFAULT_ENTRY__
set timeout=5

insmod all_video
insmod gzio
insmod part_gpt
insmod part_msdos
insmod iso9660
insmod fat
insmod zstd
insmod xzio
insmod lzopio

# Brand splash (line art · optional gfx when a display is attached)
if loadfont unicode ; then true ; fi
insmod gfxterm
insmod png
set gfxmode=auto
if background_image /boot/grub/splash.png ; then
  terminal_output gfxterm
  set color_normal=white/black
  set color_highlight=black/light-gray
fi

# 串口 console（headless·无 VNC/KVM 图形·直接串口或 SSH 验证）
serial --speed=115200 --unit=0 --word=8 --parity=no --stop=1
terminal_input console serial
# Keep serial for headless; gfxterm only when splash loaded
if background_image /boot/grub/splash.png ; then true ; else terminal_output console serial ; fi

# Probe ISO9660 volume holding the kernel (not the EFI stub partition)
search --no-floppy --set=root --file /boot/vmlinuz
if [ ! -e /boot/vmlinuz ]; then
  search --no-floppy --set=root --file /vmlinuz
fi

menuentry "AgentOS X Server (headless · systemd + agentx-daemon)" {
    insmod gzio
    insmod iso9660
    search --no-floppy --set=root --file /boot/vmlinuz
    if [ -e /boot/vmlinuz ]; then
      linux /boot/vmlinuz boot=live console=tty0 console=ttyS0,115200n8
      initrd /boot/initrd.img
    elif [ -e /vmlinuz ]; then
      linux /vmlinuz boot=live console=tty0 console=ttyS0,115200n8
      initrd /initrd.img
    else
      echo "ERROR: kernel not found on ISO (/boot/vmlinuz)"
      sleep 10
    fi
}

menuentry "AgentOS X Server (串口调试·仅 ttyS0)" {
    insmod gzio
    insmod iso9660
    search --no-floppy --set=root --file /boot/vmlinuz
    if [ -e /boot/vmlinuz ]; then
      linux /boot/vmlinuz boot=live console=ttyS0,115200n8
      initrd /boot/initrd.img
    elif [ -e /vmlinuz ]; then
      linux /vmlinuz boot=live console=ttyS0,115200n8
      initrd /initrd.img
    else
      echo "ERROR: kernel not found on ISO"
      sleep 10
    fi
}

menuentry "AgentOS X Server — 无人值守装盘到本机磁盘 (autoinstall·清空目标盘)" {
    insmod gzio
    insmod iso9660
    search --no-floppy --set=root --file /boot/vmlinuz
    if [ -e /boot/vmlinuz ]; then
      linux /boot/vmlinuz boot=live console=tty0 console=ttyS0,115200n8 agentx.autoinstall=auto
      initrd /boot/initrd.img
    elif [ -e /vmlinuz ]; then
      linux /vmlinuz boot=live console=tty0 console=ttyS0,115200n8 agentx.autoinstall=auto
      initrd /initrd.img
    else
      echo "ERROR: kernel not found on ISO — cannot install"
      sleep 10
    fi
}
GRUB_EOF
# 注入默认菜单项（生产默认 0=live·SERVER_ISO_DEFAULT_ENTRY=2 则开机即无人值守装盘）
sudo sed -i "s/__DEFAULT_ENTRY__/${SERVER_ISO_DEFAULT_ENTRY:-0}/" "$WORK_DIR/iso/boot/grub/grub.cfg"
echo "  grub 默认菜单项：${SERVER_ISO_DEFAULT_ENTRY:-0}（0=live / 2=autoinstall）"
if ! grep -q 'search --no-floppy --set=root --file /boot/vmlinuz' "$WORK_DIR/iso/boot/grub/grub.cfg"; then
  echo "ERR: Server grub.cfg missing kernel search — refuse mkrescue" >&2
  exit 1
fi

echo "=== [8/8] grub-mkrescue 烤 ISO ==="
for _need in grub-mkrescue mformat mcopy xorriso; do
  if ! command -v "$_need" >/dev/null 2>&1; then
    echo "ERR: missing $_need — run deploy/gates/ensure-iso-bake-host-deps.sh" >&2
    exit 1
  fi
done
sudo grub-mkrescue \
  --output="$ISO_OUT" \
  "$WORK_DIR/iso" \
  2>&1
# 出盘后硬闸
if command -v xorriso >/dev/null 2>&1; then
  if ! xorriso -indev "$ISO_OUT" -find /boot/vmlinuz -exec report_lba -- 2>/dev/null | grep -q .; then
    echo "ERR: Server ISO missing /boot/vmlinuz after mkrescue" >&2
    exit 1
  fi
  echo "  [OK]   Server ISO contains /boot/vmlinuz"
fi

echo ""
echo "=== 自洽性自检 ==="
ROOTFS="$WORK_DIR/rootfs"
CHECK_OK=1

check() {
  if sudo test -e "$2" || sudo test -L "$2"; then
    printf '  [OK]   %-44s %s\n' "$1" "$2"
  else
    printf '  [MISS] %-44s %s\n' "$1" "$2"
    CHECK_OK=0
  fi
}
check_tool() {
  local found
  found=$(sudo chroot "$ROOTFS" sh -c "command -v $2 2>/dev/null" || true)
  if [ -n "$found" ]; then
    printf '  [OK]   %-44s %s\n' "$1" "$found"
  else
    printf '  [MISS] %-44s (命令 %s 不在 rootfs PATH)\n' "$1" "$2"
    CHECK_OK=0
  fi
}
check_soft() {
  if sudo test -e "$2" || sudo test -L "$2"; then
    printf '  [OK]   %-44s %s\n' "$1" "$2"
  else
    printf '  [WARN] %-44s (缺·非阻断)\n' "$1"
  fi
}

echo "-- 1. agentx binary --"
check "agentx binary"             "$ROOTFS/usr/local/bin/agentx"
check "agentx symlink"            "$ROOTFS/usr/bin/agentx"
check_soft "office-suite-api"     "$ROOTFS/usr/local/bin/office-suite-api"
check_soft "agentx-api"           "$ROOTFS/usr/local/bin/agentx-api"

echo "-- 2. 嵌入式 PG runtime（自包含 bundle）--"
PG_BUNDLE_BIN="$ROOTFS$ROOTFS_PG_DIR/usr/lib/postgresql/$PG_MAJOR/bin"
PG_BUNDLE_LIB="$ROOTFS$ROOTFS_PG_DIR/usr/lib/postgresql/$PG_MAJOR/lib"
check "PG initdb"   "$PG_BUNDLE_BIN/initdb"
check "PG postgres" "$PG_BUNDLE_BIN/postgres"
check "PG pg_ctl"   "$PG_BUNDLE_BIN/pg_ctl"
check "PG createdb" "$PG_BUNDLE_BIN/createdb"
# postgres.bki：保留编译期 usr/ 树后相对偏移自动命中（不再靠软链）
check "PG postgres.bki (bundle)" "$ROOTFS$ROOTFS_PG_DIR/usr/share/postgresql/$PG_MAJOR/postgres.bki"
check "PG vector.so (pgvector)"  "$PG_BUNDLE_LIB/vector.so"
# runtimelibs：自带运行时库（libpq/libxml2/libicu 等·不靠系统 apt）
if [ -d "$ROOTFS$ROOTFS_PG_DIR/runtimelibs" ] && [ "$(sudo ls "$ROOTFS$ROOTFS_PG_DIR/runtimelibs" 2>/dev/null | wc -l)" -gt 0 ]; then
  printf '  [OK]   %-44s (%s 个)\n' "PG runtimelibs 自带运行时库" "$(sudo ls "$ROOTFS$ROOTFS_PG_DIR/runtimelibs" | wc -l | tr -d ' ')"
else
  printf '  [MISS] %-44s\n' "PG runtimelibs 自带运行时库"; CHECK_OK=0
fi
# 关键：bundle 自带 LD_LIBRARY_PATH(runtimelibs:pkglibdir) 下 NEEDED 共享库全可解析
# （不依赖系统 libpq/libxml2·minbase rootfs 已无 apt 装的它们）
sudo mount --bind /proc "$ROOTFS/proc" 2>/dev/null || true
PG_LD="$ROOTFS_PG_DIR/runtimelibs:$ROOTFS_PG_DIR/usr/lib/postgresql/$PG_MAJOR/lib"
PG_LDD_MISS=$(sudo chroot "$ROOTFS" /usr/bin/env LD_LIBRARY_PATH="$PG_LD" \
  sh -c 'ldd '"$ROOTFS_PG_DIR"'/usr/lib/postgresql/'"$PG_MAJOR"'/bin/initdb '"$ROOTFS_PG_DIR"'/usr/lib/postgresql/'"$PG_MAJOR"'/bin/postgres '"$ROOTFS_PG_DIR"'/usr/lib/postgresql/'"$PG_MAJOR"'/bin/psql 2>/dev/null | grep -c "not found" || true' 2>/dev/null)
sudo umount -lf "$ROOTFS/proc" 2>/dev/null || true
# 注意：grep -c 零匹配退出码 1，故内层用 `|| true` 兜底，PG_LDD_MISS 只取计数值
if [ "${PG_LDD_MISS:-99}" = "0" ]; then
  printf '  [OK]   %-44s\n' "PG 共享库全可解析（自带 LD_LIBRARY_PATH·无系统 PG）"
else
  printf '  [MISS] %-44s (ldd not-found=%s·runtimelibs 漏收?)\n' "PG 共享库可解析" "${PG_LDD_MISS}"
  CHECK_OK=0
fi

echo "-- 3. 辅助脚本 --"
check "pg-init.sh"          "$ROOTFS/usr/local/lib/agentx/pg-init.sh"
check "install-server.sh"   "$ROOTFS/usr/local/lib/agentx/install-server.sh"
check "install-to-disk.sh"  "$ROOTFS/usr/local/lib/agentx/install-to-disk.sh"
check "autoinstall-guard.sh" "$ROOTFS/usr/local/lib/agentx/autoinstall-guard.sh"
check "autoinstall unit"     "$ROOTFS/etc/systemd/system/agentx-autoinstall.service"

echo "-- 4. systemd units + enable --"
for unit in agentx-daemon.service agentx-pg-init.service agentx-firewall.service office-suite-api.service agentx-api.service agentx-housekeep.service agentx-housekeep.timer agentx-notify-poll.service agentx-notify-poll.timer; do
  check "unit $unit" "$ROOTFS/etc/systemd/system/$unit"
done
# 检查 multi-user.target.wants 下的 enable 符号链接
for svc in agentx-pg-init.service agentx-firewall.service agentx-daemon.service office-suite-api.service agentx-api.service; do
  if sudo test -L "$ROOTFS/etc/systemd/system/multi-user.target.wants/$svc"; then
    printf '  [OK]   %-44s %s\n' "enabled $svc" "multi-user.target.wants/$svc"
  else
    printf '  [MISS] %-44s (未 enable)\n' "enabled $svc"
    CHECK_OK=0
  fi
done
# housekeep timer → timers.target.wants
if sudo test -L "$ROOTFS/etc/systemd/system/timers.target.wants/agentx-housekeep.timer" \
  || sudo test -L "$ROOTFS/etc/systemd/system/multi-user.target.wants/agentx-housekeep.timer"; then
  printf '  [OK]   %-44s\n' "enabled agentx-housekeep.timer"
else
  printf '  [MISS] %-44s (未 enable timer)\n' "enabled agentx-housekeep.timer"
  CHECK_OK=0
fi
# notify-poll timer（系统通知总线）
if sudo test -L "$ROOTFS/etc/systemd/system/timers.target.wants/agentx-notify-poll.timer" \
  || sudo test -L "$ROOTFS/etc/systemd/system/multi-user.target.wants/agentx-notify-poll.timer"; then
  printf '  [OK]   %-44s\n' "enabled agentx-notify-poll.timer"
else
  printf '  [MISS] %-44s (未 enable timer)\n' "enabled agentx-notify-poll.timer"
  CHECK_OK=0
fi
# default.target 指向 multi-user.target
DEFAULT_LINK=$(sudo readlink "$ROOTFS/etc/systemd/system/default.target" 2>/dev/null || true)
if printf '%s' "$DEFAULT_LINK" | grep -q "multi-user.target"; then
  printf '  [OK]   %-44s %s\n' "default.target → multi-user.target" "$DEFAULT_LINK"
else
  printf '  [MISS] %-44s (default.target=%s)\n' "default.target → multi-user.target" "${DEFAULT_LINK:-未设置}"
  CHECK_OK=0
fi

echo "-- 5. SSH 产品默认（装完可远程）--"
check "sshd_config.d/99-agentos-x-ssh.conf" "$ROOTFS/etc/ssh/sshd_config.d/99-agentos-x-ssh.conf"
if sudo test -f "$ROOTFS/etc/ssh/sshd_config.d/99-agentos-x-ssh.conf" \
  && sudo grep -q "PermitRootLogin yes" "$ROOTFS/etc/ssh/sshd_config.d/99-agentos-x-ssh.conf" \
  && sudo grep -q "PasswordAuthentication yes" "$ROOTFS/etc/ssh/sshd_config.d/99-agentos-x-ssh.conf"; then
  printf '  [OK]   %-44s\n' "SSH password+root allowed"
else
  printf '  [MISS] %-44s\n' "SSH password+root allowed"
  CHECK_OK=0
fi
if sudo ls "$ROOTFS/etc/systemd/system/multi-user.target.wants/" 2>/dev/null | grep -qE '^ssh'; then
  printf '  [OK]   %-44s\n' "ssh enabled multi-user.wants"
else
  printf '  [MISS] %-44s\n' "ssh enabled multi-user.wants"
  CHECK_OK=0
fi
if sudo chroot "$ROOTFS" getent passwd agentx 2>/dev/null | grep -q "/bin/bash"; then
  printf '  [OK]   %-44s\n' "agentx shell /bin/bash (SSH login)"
else
  printf '  [MISS] %-44s\n' "agentx shell /bin/bash (SSH login)"
  CHECK_OK=0
fi

echo "-- 5b. NTP 校时 + 默认网络 --"
check "timesyncd.conf" "$ROOTFS/etc/systemd/timesyncd.conf"
check "默认 DHCP networkd 配置" "$ROOTFS/etc/systemd/network/10-dhcp-en.network"
if sudo grep -q "ntp.aliyun.com" "$ROOTFS/etc/systemd/timesyncd.conf" 2>/dev/null; then
  printf '  [OK]   %-44s\n' "timesyncd NTP 国内池"
else
  printf '  [MISS] %-44s\n' "timesyncd NTP 国内池"
  CHECK_OK=0
fi

echo "-- 6. OTA + office 公钥 --"
check "OTA pubkeys"         "$ROOTFS/etc/agentx/ota/pubkeys.ed25519"
check "ota.env"             "$ROOTFS/etc/agentx/ota.env"
check "runtime.version"     "$ROOTFS/opt/agentx/runtime.version"
check "office license keys" "$ROOTFS/etc/agentx/office/license_pubkeys.json"
check "root.env (tree/im/identity)" "$ROOTFS/etc/agentx/root.env"
check "market.env" "$ROOTFS/etc/agentx/market.env"
# 出厂关键 env 不得再缺 / 不得再烤死域
if sudo grep -q 'AGENTX_TREE_ROOT_BASE=https://api.agentnet.ink' "$ROOTFS/etc/agentx/root.env" \
  && sudo grep -q 'AGENTX_IM_API_BASE=https://api.agentnet.ink' "$ROOTFS/etc/agentx/root.env" \
  && sudo grep -q 'ROOT_IDENTITY_URL=https://api.agentnet.ink/identity' "$ROOTFS/etc/agentx/root.env"; then
  printf '  [OK]   %-40s\n' "root.env api.agentnet.ink triad"
else
  printf '  [MISS] %-40s\n' "root.env api.agentnet.ink triad"
  CHECK_OK=0
fi
if sudo grep -q 'eos-gating.aiagentnet.cloud' "$ROOTFS/etc/systemd/system/agentx-daemon.service" 2>/dev/null; then
  printf '  [MISS] %-40s\n' "daemon still has dead ROOT_EOS_URL"
  CHECK_OK=0
else
  printf '  [OK]   %-40s\n' "daemon no dead eos-gating URL"
fi
if sudo grep -q "slk2MgMQOLjV0655uME4sndOE3xw2QW0OPT95BS53hk=" \
    "$ROOTFS/etc/agentx/ota/pubkeys.ed25519" 2>/dev/null; then
  printf '  [OK]   %-44s\n' "OTA 真公钥 ota-2026-06"
else
  printf '  [MISS] %-44s\n' "OTA 真公钥 ota-2026-06"
  CHECK_OK=0
fi

echo "-- 7. kernel + ISO --"
check "ISO vmlinuz"  "$WORK_DIR/iso/boot/vmlinuz"
check "ISO initrd"   "$WORK_DIR/iso/boot/initrd.img"
check "ISO 文件"     "$ISO_OUT"

echo "-- 8. 服务用户 agentx --"
if sudo chroot "$ROOTFS" getent passwd agentx >/dev/null 2>&1; then
  printf '  [OK]   %-44s\n' "服务用户 agentx"
else
  printf '  [MISS] %-44s\n' "服务用户 agentx"
  CHECK_OK=0
fi

echo "-- 9. 基础 CLI / nodejs --"
check_tool "curl"    curl
check_tool "git"     git
check_tool "jq"      jq
check_tool "node"    node
# Server 产品口径：不要求 Chromium（kent·无头服务器无 browser 搜索面）
# 若宿主已有 playwright cache 则烤入并记 OK；缺失只 WARN，不阻断发布
if sudo sh -c "ls $ROOTFS/opt/agentx/browsers/*/chrome*/headless_shell 2>/dev/null || ls $ROOTFS/opt/agentx/browsers/*/*/chrome-headless-shell 2>/dev/null" >/dev/null 2>&1; then
  printf '  [OK]   %-44s\n' "headless Chromium (optional)"
else
  printf '  [SKIP] %-44s (server 不要求 browser)\n' "headless Chromium"
fi

echo ""
echo "=== BUILD COMPLETE ==="
ls -lh "$ISO_OUT" 2>/dev/null || true
file "$ISO_OUT" 2>/dev/null || true
echo ""
if [ "$CHECK_OK" -eq 1 ]; then
  echo "✅ 自洽性自检全通过：headless server ISO 就绪，boot 后零外部下载。"
else
  echo "❌ 自洽性自检有 [MISS] 项（见上）：修复后重烤。" >&2
  exit 2
fi
