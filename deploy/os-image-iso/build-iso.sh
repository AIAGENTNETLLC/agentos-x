#!/bin/bash
# AgentOS X Model-B 可启动 ISO 构建脚本（P0-0 全量装配自洽 + P0-5a installed 启动编排·2026-06-16）
# 工具链: debootstrap(Ubuntu noble) + mksquashfs + grub-mkrescue(xorriso)
#
# ════════════════════════════════════════════════════════════════════════════
# 自洽目标（P0-0 规格）：单个 ISO 把以下产物全烤进去，boot 后零外部下载依赖：
#   1. agentx release binary（宇上 build·按 ISO 内 userland glibc 编）→ /usr/local/bin/agentx
#   2. 嵌入式 PG runtime（assemble_embedded_pg.sh 产物）→ /opt/agentx/runtime/pg
#   3. 安装器 shell-out 的标准工具进 live rootfs（lsblk/parted/sgdisk/mkfs.*/rsync/unsquashfs/grub/efibootmgr）
#   4. kernel + initrd（含 DRM/输入/块设备/ext4/squashfs/vfat 模块）→ ISO /boot
#   5. live system.json（启动 GUI 安装器·非 daemon 心跳 demo）→ /etc/agentx/system.json
#   6. headless Chromium headless_shell（playwright 烤入·browser.* 工具 + web.search 零配置搜索）
#      → /opt/agentx/browsers/chromium_headless_shell-<rev>/chrome-headless-shell-linux64/chrome-headless-shell
#      原理：browser_state.rs BrowserState 单例 lazy init 进程·首次调用 browser.* 工具或 web.search 时启动；
#      web.search 双路：配了 AGENTX_SEARCH_ENDPOINT 走 SearXNG JSON API（快路），未配走 headless 浏览器
#      导航 DuckDuckGo HTML lite（https://html.duckduckgo.com/html/·纯 SSR·无 JS 依赖·零配置默认）。
#   7. 系统使用指南（agent 自知·file.read 回答"怎么用"）→ /opt/agentx/docs/AgentOS_X_使用指南.md
#   8. 开机欢迎横幅（agent-first OS 开机仪式·控制台/VNC boot 显示）→ /etc/issue + /etc/motd
#   9. 末尾「烤进清单」自检（binary/PG/工具/kernel+initrd/headless_shell/使用指南/欢迎横幅 全在）
# ════════════════════════════════════════════════════════════════════════════
#
# 🔴 glibc 兼容铁律（P0-5a 起 base 改 Ubuntu noble）：ISO 内 userland = debootstrap 的
#    **Ubuntu 24.04 noble（glibc 2.39）**，与宇构建机（example-server-01·Ubuntu 24.04·glibc 2.39）
#    **同版本系统库**。这样宇 host 直接 `cargo build --release` 产出的 glibc 动态 binary（含
#    GUI 依赖的 libdrm/libinput/libgbm/libseat/libvulkan 等系统库）在 ISO rootfs 里**原生跑**，
#    无需 musl 静态 / zigbuild 跨 glibc——避开 GUI 系统库交叉编译。
#    合法路线（按优先）：
#      A) host glibc 直编（推荐·noble↔noble 同版本最省事）：
#         cargo build --release -p agentx-cli
#      B) musl 静态（仍合法·零 libc 依赖；但 GUI 动态库链接仍依赖 rootfs 系统库）。
#    部署前自检：objdump -T <binary> | grep -o "GLIBC_[0-9.]*" | sort -V | tail -1 ≤ 2.39
#
# 仅在 Linux（宇 example-server-01·Ubuntu 24.04）执行；本机 macOS 不支持。
# 前置：apt install debootstrap squashfs-tools grub-pc-bin grub-efi-amd64-bin xorriso ubuntu-keyring
#       apt install postgresql-16 postgresql-16-pgvector   # assemble_embedded_pg.sh 取源
#       （host glibc 直编无需 musl-tools；走路线 B 才需 rustup target add x86_64-unknown-linux-musl）
# 用法：bash build-iso.sh [输出ISO路径]   （默认 /tmp/agentx-os.iso）
# 环境变量（全部变量化·可覆盖）：
#   AGENTX_BINARY  agentx release binary 路径（宇上 build 产出后传入）
#                  （兼容旧名 AGENTX_BIN；AGENTX_BINARY 优先）
#   PG_RUNTIME     已组装好的嵌入式 PG runtime 目录（含 bin/lib/share）；
#                  留空则脚本现场调 assemble_embedded_pg.sh 生成（需 host 装 postgresql-16）
#   PG_MAJOR       嵌入式 PG 大版本（默认 16），仅在现场组装时使用
set -euo pipefail

SELF_DIR="$(cd "$(dirname "$0")" && pwd)"
WORK_DIR=/tmp/agentx-iso-work
ISO_OUT=${1:-/tmp/agentx-os.iso}

# ── base 发行版（P0-5a：默认 Ubuntu noble·glibc 2.39 与宇 host 一致；可覆盖回 debian/bookworm）──
DISTRO="${DISTRO:-ubuntu}"          # ubuntu | debian
SUITE="${SUITE:-noble}"             # noble(24.04) | bookworm | ...
case "$DISTRO" in
  ubuntu) MIRROR="${MIRROR:-http://archive.ubuntu.com/ubuntu}"; KEYRING_PKG="ubuntu-keyring";;
  debian) MIRROR="${MIRROR:-http://deb.debian.org/debian}";      KEYRING_PKG="debian-archive-keyring";;
  *) echo "ERR: 未知 DISTRO=$DISTRO（支持 ubuntu / debian）" >&2; exit 1;;
esac
# Ubuntu 内核包名 linux-image-generic（非 Debian 的 linux-image-amd64）。
case "$DISTRO" in
  ubuntu) KERNEL_PKG="linux-image-generic";;
  debian) KERNEL_PKG="linux-image-amd64";;
esac

# ── agentx binary 路径（AGENTX_BINARY 优先，回退旧 AGENTX_BIN）──
# P0-5a 起默认走宇 host glibc 直编产物（noble↔noble 同 glibc 2.39）：target/release/agentx。
# 走 musl 路线时显式传 AGENTX_BINARY 指向 target/x86_64-unknown-linux-musl/release/agentx。
AGENTX_BINARY="${AGENTX_BINARY:-${AGENTX_BIN:-/home/agentnet/agentx-build/产品线/AgentOS X/代码/target/release/agentx}}"

# ── 嵌入式 PG runtime 源（留空则现场组装）────────────────────────────────────
PG_RUNTIME="${PG_RUNTIME:-}"
PG_MAJOR="${PG_MAJOR:-16}"

# ── 预装件 binary 源（批次2·宇 host 编 / 官方 release·留空则烤入段跳过并标 [SKIP]）──────
# A-1 Forge V2 API：宇 host `cargo build --release -p agent-forge-api`（noble↔noble glibc 2.39 直跑）
#   产物 产品线/AGENT FORGE/代码/target/release/agent-forge-api。
FORGE_API_BINARY="${FORGE_API_BINARY:-/home/agentnet/agentx-build/产品线/AGENT FORGE/代码/target/release/agent-forge-api}"
# A-1 Forge V2 MCP：纯 node builtin·零 npm 依赖·直接烤 .js 源（src/index.js / claude-channel.js）。
FORGE_MCP_SRC="${FORGE_MCP_SRC:-/home/agentnet/agentx-build/产品线/AGENT FORGE/代码/mcp/agent-forge-mcp}"
# A-2 Forgejo：官方 release Go 单 binary（linux-amd64），宇上 curl 下载后传入路径。
#   取法见 build_verify_steps；留空则烤入段跳过并标 [SKIP]（draft·真烤在宇取真 binary）。
FORGEJO_BINARY="${FORGEJO_BINARY:-}"
# 办公套件总装 API（Wave7·daemon office_mount 拉起·宇 host `cargo build --release -p office-suite-api`）
#   产物 产品线/AgentOS X/代码/target/release/office-suite-api。留空则烤入段跳过并标 [SKIP]。
OFFICE_SUITE_API_BINARY="${OFFICE_SUITE_API_BINARY:-/home/agentnet/agentx-build/产品线/AgentOS X/代码/target/release/office-suite-api}"

# ── rootfs 内固定路径（与 product-agentx 代码事实咬合）──────────────────────
#    pg_embedded.rs::connect_embedded 从 <AGENTX_HOME>/runtime/pg/bin/{initdb,postgres,pg_ctl} 读，
#    故 AGENTX_HOME 固定为 /opt/agentx，PG 装到 /opt/agentx/runtime/pg。
ROOTFS_AGENTX_HOME=/opt/agentx
ROOTFS_PG_DIR="$ROOTFS_AGENTX_HOME/runtime/pg"

require_file() { [ -e "$1" ] || { echo "ERR: 缺少 $2 → $1" >&2; exit 1; }; }

echo "=== [0/9] 前置校验 ==="
require_file "$AGENTX_BINARY" "agentx binary (AGENTX_BINARY)"
echo "  agentx binary : $AGENTX_BINARY"
echo "  PG runtime    : ${PG_RUNTIME:-'(现场组装 postgresql-'$PG_MAJOR')'}"
echo "  ISO 输出      : $ISO_OUT"

echo "=== [1/9] Cleaning work dir ==="
# 先卸载上次烤可能遗留的 bind-mount（[2b/9]/[2c/9] 用 /proc /sys /dev·若上次 abort 没卸载，
#   /sys 里 nvidia_modeset/sections 等是只读绑定·rm -rf 删不掉会报 "Operation not permitted"
#   致清理失败、整次烤中止）——清理前无条件反向 umount -lf，幂等（没挂也不报错）。
for m in rootfs/dev/pts rootfs/dev rootfs/sys rootfs/proc; do
  sudo umount -lf "$WORK_DIR/$m" 2>/dev/null || true
done
sudo rm -rf "$WORK_DIR"
mkdir -p "$WORK_DIR"/iso/{boot/grub,live}

echo "=== [2/9] debootstrap $DISTRO $SUITE minimal rootfs ==="
# 双 PID1 语义：
#   - live ISO（grub.cfg init=…agentx run-init）= agentx 当 PID1 跑 GUI 安装器（不变）；
#   - installed 系统（agentx-target / set-default）= systemd 当 PID1，拉 agentx-gui + agentx-daemon（P0-5a）。
# 故 rootfs 保留 systemd-sysv 既作 live 底座（udev/挂载/日志），又作 installed PID1。
# include 列表分组：
#   [基础] $KERNEL_PKG + live-boot + systemd-sysv + systemd(networkd) + udev + busybox
#   [installed 启动编排·P0-5a] systemd-resolved（DNS·配合 networkd）+ seatd（DRM master broker·GUI 前置）
#   [系统校时·T1] systemd-timesyncd（NTP 时钟同步·daemon HMAC ±300s 窗口防重放硬依赖·
#       装机后时钟漂移会让 agent 鉴权直接失败，故 installed 系统必须开机自启校时）
#   [安装器 shell-out 标准工具] util-linux(lsblk) parted gdisk(sgdisk) dosfstools(mkfs.fat)
#       e2fsprogs(mkfs.ext4) rsync squashfs-tools(unsquashfs/mksquashfs) efibootmgr
#       grub-efi-amd64-bin grub-pc-bin（grub-install 装盘期用）
#   [GUI 运行时依赖·P0-5a 扩] libdrm2 libinput10 libgbm1 fontconfig libseat1 libvulkan1
#       mesa-vulkan-drivers（DRM scanout + libinput 键鼠 + seatd seat 接入 + Vulkan 渲染后端·
#       firstboot/对话/安装三套 GUI 渲染需要；字体已 include_bytes! 进 binary，无需 fonts 包）
#   [电源 / 笔记本事件·C-4/C-5] upower（电池 / 交流电状态 D-Bus 服务·笔记本电源感知；
#       suspend/hibernate 与合盖 / 电源键由 systemd-logind 接管，logind 随 systemd 包已在，
#       无需额外装包，仅需 logind.conf.d / sleep.conf.d drop-in 配置·见 [4e/9]）
#   [高级安装 D-1..D-8 shell-out 工具·install_disk.rs] cryptsetup + cryptsetup-initramfs
#       (D-1/D-2 LUKS luksFormat/open + 开机解锁钩子进 initrd) lvm2(D-5 pvcreate/vgcreate/lvcreate)
#       mdadm(D-5 软 RAID --create) os-prober(D-8 双系统探测既有 OS)
#       shim-signed + grub-efi-amd64-signed(D-7 Secure Boot 签名链·--uefi-secure-boot)
#   [中文输入法词库·C-1] libime-data（fcitx5 libime 拼音词库 dict.txt/词频表）+
#       fcitx5-table-data（备用码表）。⚠️ 架构校正：AgentOS X GUI 是自研 compositor
#       （DRM scanout + wgpu/vello·非 X11/Wayland），fcitx5 daemon/前端依赖 wl_text_input/IBus
#       协议挂不进本进程内自渲染栈——故 IME 引擎 in-process 实现（gui/ime.rs 拼音状态机 +
#       候选框，NotoSansSC 已 include_bytes! 进 binary 能直接画中文）。这里只装 fcitx5 的
#       「词库数据文件」供 product-agentx 侧 PinyinDict impl 读取（与 dashboard 探针同范式：
#       重 IO 在产品侧·图形 crate 只持纯状态机 + trait），不启 fcitx5 daemon。
#   [基础 CLI·批次2 A-18] git curl jq openssh-client ca-certificates（rsync 已在上方装机工具组）
#       开箱即用的基础命令行：git（配合预装 Forgejo clone/push）、curl（探活/API）、jq（JSON 处理）、
#       openssh-client（git over ssh 到 Forgejo 127.0.0.1:2222）、ca-certificates（TLS 根证书）。
#   [Forge V2 MCP 运行时·批次2 A-1] nodejs（agent-forge-mcp 是纯 node builtin 实现·零 npm 依赖·
#       只需 node 运行时即可跑 src/index.js --stdio；不装 npm/node_modules，烤入 .js 源文件直跑）。
#   [npm·agent 自装外部 CLI] npm（agent 经 gated Shell 能力 `npm install -g` 自主装外部 agent CLI：
#       Claude Code、Codex CLI 等。Claude Code 亦可走官方 native 脚本 curl|bash 装·不依赖 npm；
#       npm 烤入让 npm 系工具开箱即装·省 agent 先 apt install npm 那一步）。
#   [软件生态 / 网络·H 范式下轻量] flatpak（H-1 第三方包·agent 经 Shell 能力 flatpak install；
#       snapd 可选不默认装——snap 拉 systemd 一堆 mount + 后台 daemon 偏重，flatpak 更贴 agent OS
#       范式·按需 apt install snapd 即可补） + hostapd（H-3 无线热点·firstboot/对话写 conf 起服务） +
#       iw（H-3 无线网卡查询） + nfs-common（H-4 NFS client·mount -t nfs） +
#       sshfs（H-4 SSHFS FUSE·sshfs 远端目录） + cifs-utils（H-4 SMB/CIFS client·mount -t cifs）。
#       说明：装包 / 起应用 / 配热点 / 挂网盘都经现有 gated Shell 能力跑标准命令（命令由
#       product-agentx::software_ecosystem::build_*_command 构造·非自由 shell）；本镜像只把这些
#       client / server 工具烤进 rootfs，让对应能力「可用经 shell」。.desktop 启动器为纯解析
#       （software_ecosystem::scan_desktop_apps 读 /usr/share/applications 等·无需额外包）。
#   [多用户认证·F-1..F-5] passwd（useradd/groupadd/usermod·F-1 用户/组管理）+
#       login + libpam-modules + libpam-runtime（F-2 传统 login/PAM 可选登录路径·当前默认对话直入，
#       login/PAM 作为兜底登录链就绪）+ fprintd + libpam-fprintd（F-4 指纹识别·能力占位·daemon 装上）。
#       ⚠️ 当前是单 operator OS，多用户优先级低：只装底座包让能力可用，不建额外用户（出厂仍单 operator）。
#       锁屏（F-3）= GUI 自渲染 compositor 锁屏态（gui crate 内·密码解锁），无额外包；
#       用户级 services（F-5）= systemd --user（systemd 包已含 user manager·见 [4g/9] linger 配置）。
#   [外设·G-1 摄像头] v4l-utils（v4l2-ctl 枚举 /dev/video*·agent 拍照/录像能力底座；
#       libv4l-0 运行时随 v4l-utils 依赖拉入）。
#   [外设·G-2 打印] cups + cups-client（lpstat/lp·agent 打印能力·CUPS 打印后台 + 客户端）。
#   [外设·G-3 扫描] sane-utils（scanimage -L/scanimage·agent 扫描能力·配本地 Paperless 完整版归档）。
#   [initramfs] initramfs-tools（生成含块设备/fs 模块的 initrd）
sudo debootstrap \
  --variant=minbase \
  --components=main,universe \
  --include="$KERNEL_PKG",initramfs-tools,live-boot,live-boot-initramfs-tools,systemd-sysv,udev,busybox,dbus,systemd-resolved,systemd-timesyncd,nftables,seatd,util-linux,parted,gdisk,dosfstools,e2fsprogs,rsync,squashfs-tools,efibootmgr,grub2-common,grub-efi-amd64-bin,grub-pc-bin,cryptsetup,cryptsetup-initramfs,lvm2,mdadm,os-prober,shim-signed,grub-efi-amd64-signed,libdrm2,libinput10,libgbm1,fontconfig,libseat1,libvulkan1,mesa-vulkan-drivers,ca-certificates,git,curl,jq,openssh-client,passwd,login,libpam-modules,libpam-runtime \
  "$SUITE" "$WORK_DIR/rootfs" \
  "$MIRROR"

# ── [2b/9] chroot apt 装重型 userland 包（关键·避 debootstrap second-stage postinst 失败）─────
# 教训：cups/fcitx5/fprintd/sane/flatpak/upower 等的 postinst 在 debootstrap minimal 二阶段无
#   /proc /sys /dev + 无 dbus 运行时配置失败（dconf-service is at fault），debootstrap 重试 5 次后 abort。
#   正解=debootstrap 只装 boot/系统必需，这些 userland 包在 debootstrap 后的 chroot 里 apt 装
#   （bind-mount /proc /sys /dev + policy-rc.d 挡服务启动 + DEBIAN_FRONTEND=noninteractive）。
echo "=== [2b/9] chroot apt 装重型 userland 包（IME/打印/扫描/相机/网络/flatpak/电源）==="
# 中文输入法：librime 成熟引擎(.so) + rime 词库数据 + luna_pinyin_simp 简体全拼 schema。
# （旧手搓引擎用的 libime-data/fcitx5-table-extra 已弃·gui::rime 嵌 librime 取代。）
EXTRA_PKGS="upower librime1t64 librime-data rime-data-luna-pinyin nodejs npm flatpak hostapd iw nfs-common sshfs cifs-utils fprintd libpam-fprintd v4l-utils cups cups-client sane-utils gocryptfs fuse3 eject"
# policy-rc.d：chroot 内一切服务启动返回 101（不启动·只配置）
sudo tee "$WORK_DIR/rootfs/usr/sbin/policy-rc.d" >/dev/null <<'POLICYEOF'
#!/bin/sh
exit 101
POLICYEOF
sudo chmod 755 "$WORK_DIR/rootfs/usr/sbin/policy-rc.d"
# bind-mount（apt postinst 需 /proc /sys /dev）
sudo mount --bind /proc    "$WORK_DIR/rootfs/proc"
sudo mount --bind /sys     "$WORK_DIR/rootfs/sys"
sudo mount --bind /dev     "$WORK_DIR/rootfs/dev"
sudo mount --bind /dev/pts "$WORK_DIR/rootfs/dev/pts"
sudo chroot "$WORK_DIR/rootfs" /bin/sh -eux -c "
  export DEBIAN_FRONTEND=noninteractive
  apt-get update
  apt-get install -y --no-install-recommends $EXTRA_PKGS
"
# 注意：apt 列表/缓存清理推迟到 [2c/9] playwright --with-deps 之后统一做——
#   playwright install --with-deps 要 apt-get install chromium 运行时依赖（libnss3/libatk/
#   libgbm 等 headless_shell 必需），此刻删 /var/lib/apt/lists/* 会让它装依赖失败致烤崩。
# ── headless Chromium 烤入（headless_shell·~90MB）────────────────────────────
# 为什么用 playwright 而不是 apt install chromium-browser：
#   playwright install chromium-headless-shell 只装最小的 headless_shell binary（~90MB），
#   比完整 chromium-browser（~200MB）小 55%；且版本固定在 playwright 验证过的快照，
#   不随系统 apt 仓库版本漂移影响 CDP API 兼容性。
# 安装到 /opt/agentx/browsers（与 browser_state.rs find_chromium_binary 通配路径对应）。
# PLAYWRIGHT_BROWSERS_PATH：覆盖 playwright 默认的 ~/.cache/ms-playwright，
#   确保装到 rootfs 内固定路径，与 agentx-daemon/agentx-gui systemd 单元的运行路径一致。
# 注意：此步需要 build host（宇上）有外网。
# 🔴 国内构建避坑（宇在国内·2026-06-19 踩死）：
#   ① playwright 默认从 storage.googleapis.com 拉 chromium → 被墙节流·连上后零下载永久挂起。
#      → PLAYWRIGHT_DOWNLOAD_HOST 指 npmmirror 国内镜像（npm 包 + chromium 二进制都走国内）。
#   ② playwright@latest 用新的 CfT 路径（builds/cft/<chrome-ver>/）·npmmirror 没镜像该方案 → 404。
#      npmmirror 用老 revision 路径（builds/chromium/<rev>/）·实测有 rev 1155（Chrome 133·100MB）。
#      → 钉 playwright@1.50.1（对应 build v1155·走老路径·npmmirror 确有）。换更新版本前先实测
#        `curl -sI https://cdn.npmmirror.com/binaries/playwright/builds/chromium/<rev>/chromium-headless-shell-linux.zip`
#        确认该 rev 在 npmmirror（200 + application/zip）再升。
echo "=== [2c/9] 烤入 headless Chromium (playwright install chromium-headless-shell) ==="
sudo chroot "$WORK_DIR/rootfs" /bin/sh -eux -c "
  export PLAYWRIGHT_BROWSERS_PATH=/opt/agentx/browsers
  export DEBIAN_FRONTEND=noninteractive
  # 国内镜像（避开被墙的 Google CDN·见上方注释）
  export PLAYWRIGHT_DOWNLOAD_HOST=https://cdn.npmmirror.com/binaries/playwright
  export npm_config_registry=https://registry.npmmirror.com
  # --with-deps：让 playwright 经 apt 装 headless_shell 运行时依赖（libnss3/libatk/libgbm/
  #   libxkbcommon/字体等·chromium 无 X11/Wayland 也要这些底层库才能起）。依赖 [2b/9] 留下的
  #   apt 列表（故 [2b/9] 不再提前删 lists）。
  apt-get update
  npx -y playwright@1.50.1 install --with-deps chromium-headless-shell
  # 烤入完成·统一清 apt 列表/缓存（推迟到此·不影响上面装依赖）
  apt-get clean
  rm -rf /var/lib/apt/lists/*
"
# 卸 bind-mount（reverse·-lf 防 busy）+ 删 policy-rc.d（不留进成品）
for m in dev/pts dev sys proc; do sudo umount -lf "$WORK_DIR/rootfs/$m" 2>/dev/null || true; done
sudo rm -f "$WORK_DIR/rootfs/usr/sbin/policy-rc.d"

echo "=== [3/9] Install agentx binary ==="
sudo install -D -m 755 "$AGENTX_BINARY" "$WORK_DIR/rootfs/usr/local/bin/agentx"
# symlink（规格要求）：/usr/bin/agentx → /usr/local/bin/agentx，PATH 任意位置可达
sudo ln -sf /usr/local/bin/agentx "$WORK_DIR/rootfs/usr/bin/agentx"
# 办公套件总装 API（Wave7·daemon office_mount 经 OFFICE_SUITE_API_BIN/同目录/usr-local-bin 拉起）
if [ -e "$OFFICE_SUITE_API_BINARY" ]; then
  sudo install -D -m 755 "$OFFICE_SUITE_API_BINARY" "$WORK_DIR/rootfs/usr/local/bin/office-suite-api"
  echo "  office-suite-api : 烤入 /usr/local/bin/office-suite-api"
else
  echo "  office-suite-api : [SKIP]（OFFICE_SUITE_API_BINARY 不存在·daemon office_mount 会 warn 不崩）"
fi

# ── 系统使用指南烤入（/opt/agentx/docs/·离线可读·agent 自知能 file.read 它回答"怎么用"）──
# 为什么烤进去：AgentOS X 是 agent-first OS·用户问"怎么用/帮助/这是什么系统"时 agent 读这份
#   指南来答（而非凭空编）；用户也能离线直接看。源 = deploy/os-image-iso/docs/。
sudo install -D -m 644 "$SELF_DIR/docs/AgentOS_X_使用指南.md" \
  "$WORK_DIR/rootfs/opt/agentx/docs/AgentOS_X_使用指南.md"
echo "  使用指南       : 烤入 /opt/agentx/docs/AgentOS_X_使用指南.md"
# 安装+故障排除（post-install 排错可读·公网下载页也用同一份）
if [ -f "$SELF_DIR/docs/AgentOS_X_安装与故障排除.md" ]; then
  sudo install -D -m 644 "$SELF_DIR/docs/AgentOS_X_安装与故障排除.md" \
    "$WORK_DIR/rootfs/opt/agentx/docs/AgentOS_X_安装与故障排除.md"
  echo "  安装+故障排除  : 烤入 /opt/agentx/docs/AgentOS_X_安装与故障排除.md"
fi
# 英文版（照顾外国客户·EN docs for international users）
for endoc in AgentOS_X_user_guide_en.md AgentOS_X_install_and_troubleshooting_en.md; do
  if [ -f "$SELF_DIR/docs/$endoc" ]; then
    sudo install -D -m 644 "$SELF_DIR/docs/$endoc" "$WORK_DIR/rootfs/opt/agentx/docs/$endoc"
    echo "  EN doc         : 烤入 /opt/agentx/docs/$endoc"
  fi
done

# ── 开机欢迎横幅（/etc/issue + /etc/motd·agent-first OS 的开机仪式）──────────────
# 为什么：GUI compositor 起来前，控制台/VNC boot 阶段先显欢迎横幅，有仪式感；登录 shell
#   也显 motd。纯文本·零依赖·不影响 GUI。$AGENTX_VERSION 占位由 OTA/构建注入·此处写固定标识。
sudo tee "$WORK_DIR/rootfs/etc/issue" >/dev/null <<'ISSUE_EOF'

   █████╗  ██████╗ ███████╗███╗   ██╗████████╗ ██████╗ ███████╗  ██╗  ██╗
  ██╔══██╗██╔════╝ ██╔════╝████╗  ██║╚══██╔══╝██╔═══██╗██╔════╝  ╚██╗██╔╝
  ███████║██║  ███╗█████╗  ██╔██╗ ██║   ██║   ██║   ██║███████╗   ╚███╔╝
  ██╔══██║██║   ██║██╔══╝  ██║╚██╗██║   ██║   ██║   ██║╚════██║   ██╔██╗
  ██║  ██║╚██████╔╝███████╗██║ ╚████║   ██║   ╚██████╔╝███████║  ██╔╝ ██╗
  ╚═╝  ╚═╝ ╚═════╝ ╚══════╝╚═╝  ╚═══╝   ╚═╝    ╚═════╝ ╚══════╝  ╚═╝  ╚═╝

  欢迎使用 AgentOS X —— 你的 agent 原生操作系统
  开机即可对我说话，我是你的 agent，有什么需求直接告诉我。
  使用指南：/opt/agentx/docs/AgentOS_X_使用指南.md

ISSUE_EOF
sudo tee "$WORK_DIR/rootfs/etc/motd" >/dev/null <<'MOTD_EOF'

╭──────────────────────────────────────────────────────────────╮
│  AgentOS X  ·  agent 原生操作系统                              │
│                                                                │
│  这台机器的用法很简单：有什么需求，直接对 agent 说。           │
│  联网搜索 / 办公套件 / 记账开票 / 装软件 / 协作开发 —— 都跟我说。│
│  看不懂？问我，或读 /opt/agentx/docs/AgentOS_X_使用指南.md      │
╰──────────────────────────────────────────────────────────────╯

MOTD_EOF
echo "  开机欢迎横幅   : 烤入 /etc/issue + /etc/motd"

echo "=== [4/9] Assemble + bake embedded PG runtime → $ROOTFS_PG_DIR ==="
# assemble_embedded_pg.sh 产出 <target_home>/runtime/pg/{bin,lib,share}；
# 我们让 target_home = rootfs/opt/agentx，直接组装进 rootfs（缺源 PG 时脚本会报错退出）。
sudo mkdir -p "$WORK_DIR/rootfs$ROOTFS_AGENTX_HOME"
if [ -n "$PG_RUNTIME" ]; then
  # 已有预组装产物（PG_RUNTIME 指向含 bin/lib/share 的 runtime/pg 目录）→ 直接拷
  require_file "$PG_RUNTIME/bin/initdb" "预组装 PG (PG_RUNTIME/bin/initdb)"
  sudo mkdir -p "$WORK_DIR/rootfs$ROOTFS_PG_DIR"
  sudo cp -a "$PG_RUNTIME/." "$WORK_DIR/rootfs$ROOTFS_PG_DIR/"
else
  # 现场组装：target_home = rootfs/opt/agentx → 产物落 rootfs/opt/agentx/runtime/pg
  sudo bash "$SELF_DIR/../embedded-pg/assemble_embedded_pg.sh" \
    "$WORK_DIR/rootfs$ROOTFS_AGENTX_HOME" "$PG_MAJOR"
fi

echo "=== [4b/9] Install live system.json (启动 GUI 安装器) ==="
sudo mkdir -p "$WORK_DIR/rootfs/etc/agentx"
sudo cp "$SELF_DIR/system.json" "$WORK_DIR/rootfs/etc/agentx/system.json"

echo "=== [4c/9] Install installed-system systemd units (P0-5a) + enable + set-default ==="
# installed 系统启动链（systemd PID1·区别于 live 的 agentx run-init PID1）：
#   systemd → seatd.service（DRM master）+ systemd-networkd.service（网络）
#          → agentx-gui.service（agentx gui --mode auto：无 firstboot.json 走 firstboot，
#                                配完切 conversation；有则直接 conversation）
#          → agentx-daemon.service（agentx run --foreground：agent 自驱 daemon）
#   agentx.target（Wants gui + daemon）= default.target。
# 单元文件烤进 rootfs /etc/systemd/system/，并在 chroot 内 enable + set-default。
UNIT_SRC="$SELF_DIR/systemd"
UNIT_DST="$WORK_DIR/rootfs/etc/systemd/system"
sudo mkdir -p "$UNIT_DST"
for unit in agentx.target agentx-gui.service agentx-daemon.service agentx-firewall.service seatd.service; do
  require_file "$UNIT_SRC/$unit" "systemd 单元 ($unit)"
  sudo install -D -m 644 "$UNIT_SRC/$unit" "$UNIT_DST/$unit"
done
# chroot 内 enable（建 Wants/Alias 符号链接）+ set-default。
# seatd 若发行版自带同名单元，enable 会优先解析 /lib 下既有单元——以我们烤入的为准（/etc 覆盖 /lib）。
# systemd-networkd / systemd-resolved 是发行版自带单元（systemd 包提供），直接 enable。
sudo chroot "$WORK_DIR/rootfs" /bin/sh -eux -c '
  # seatd -g seat 需要 seat 组存在，否则 seatd 启动即退出（无 /run/seatd.sock）→ GUI libseat 连不上黑屏。
  # debootstrap minbase 不建 seat 组，必须显式建（真机同样需要，非 qemu 限制）。
  groupadd -r seat 2>/dev/null || groupadd seat 2>/dev/null || true
  systemctl enable systemd-networkd.service || true
  systemctl enable systemd-resolved.service || true
  systemctl enable seatd.service
  systemctl enable agentx-gui.service
  systemctl enable agentx-daemon.service
  # T4 基础防火墙：开机先于 networkd 把 default-deny 下到内核（nftables 包已 include）。
  systemctl enable agentx-firewall.service
  systemctl set-default agentx.target
  # GUI 独占 tty1/显示：禁掉 getty 抢 VT（否则屏幕停在文本登录，GUI 拿不到 scanout）。
  systemctl mask getty@tty1.service
  mkdir -p /etc/systemd/logind.conf.d
  printf "[Login]\nNAutoVTs=0\nReserveVT=0\n" > /etc/systemd/logind.conf.d/10-agentx-no-autovt.conf
'
# 注：agentx.target 无 [Install]（无需 enable）；enable gui/daemon 会在 agentx.target.wants/ 建链接，
#     set-default 建 default.target → agentx.target 链接。两者合起来即完整启动编排。

echo "=== [4c2/9] Bake USB 自动挂载（C-6·udev 规则 + systemd-mount 模板 + 挂载脚本）==="
# 插 U 盘 → udev 规则命中 USB+文件系统分区 → SYSTEMD_WANTS 拉起 agentx-usb-mount@<内核名>.service
# → usb-automount.sh 用 systemd-mount 挂到 /media/<卷标>。agent 经 product-agentx usb_storage
# 模块读 /proc/mounts 感知（agent-native）。不引 udisks2 额外 daemon——纯 udev+systemd。
# udev 规则 + 模板服务无需 enable（udev SYSTEMD_WANTS 在插盘时动态拉起实例）。
sudo install -D -m 644 "$SELF_DIR/udev/99-agentx-usb-automount.rules" \
  "$WORK_DIR/rootfs/etc/udev/rules.d/99-agentx-usb-automount.rules"
sudo install -D -m 644 "$SELF_DIR/systemd/agentx-usb-mount@.service" \
  "$WORK_DIR/rootfs/etc/systemd/system/agentx-usb-mount@.service"
sudo install -D -m 755 "$SELF_DIR/usb-automount.sh" \
  "$WORK_DIR/rootfs/usr/local/lib/agentx/usb-automount.sh"

echo "=== [4d/9] Bake NTP timesyncd.conf + enable systemd-timesyncd (T1·系统校时) ==="
# 为什么必须有校时：agentx-daemon（agentx run）对树根做 HMAC 鉴权，树根校验时间戳防重放，
# 容忍窗口仅 ±300s。装机后系统时钟漂移（RTC 不准 / 长期断电 / 虚机无 RTC）一旦超 300s，
# agent 认证直接失败、daemon 自驱循环连不上树根。故 installed 系统开机必须自动 NTP 校时。
# 国内池优先（aliyun + cn.pool.ntp.org），FallbackNTP 用全球池兜底海外/池不可达场景。
# timesyncd 与 agentx.target 启动序不冲突：它是 systemd 自带轻量 SNTP 客户端，
# WantedBy=sysinit.target（系统早期起），networkd 起来即异步校时；不阻塞 gui/daemon 启动。
sudo mkdir -p "$WORK_DIR/rootfs/etc/systemd"
sudo tee "$WORK_DIR/rootfs/etc/systemd/timesyncd.conf" >/dev/null <<'TIMESYNCD_EOF'
# AgentOS X · NTP 时钟同步（T1）
# daemon HMAC 鉴权有 ±300s 时间窗（树根校时间戳防重放），系统时钟漂移会让 agent 认证失败，
# 故 installed 系统必须开机自启校时。国内池优先，全球池兜底。
[Time]
NTP=ntp.aliyun.com cn.pool.ntp.org
FallbackNTP=pool.ntp.org time.cloudflare.com
TIMESYNCD_EOF
# enable systemd-timesyncd（systemd-timesyncd 包提供单元；WantedBy=sysinit.target，开机早期自启）。
sudo chroot "$WORK_DIR/rootfs" /bin/sh -eux -c '
  systemctl enable systemd-timesyncd.service
'

echo "=== [4e/9] Bake 电源 / 笔记本事件处理（C-4/C-5·logind + sleep + system-sleep 钩子）==="
# AgentOS X 是单用户 agent OS，电源 / 合盖 / 待机键的处理由 systemd-logind 直接接管。
# 烤入三件：
#   1. logind 电源 drop-in → /etc/systemd/logind.conf.d/20-agentx-power.conf
#   2. sleep 行为 drop-in → /etc/systemd/sleep.conf.d/20-agentx-sleep.conf
#   3. system-sleep 钩子 → /usr/lib/systemd/system-sleep/agentx-power-event（chmod 755）
PWR_LOGIND_SRC="$UNIT_SRC/logind-power.conf"
PWR_SLEEP_SRC="$UNIT_SRC/sleep.conf"
PWR_HOOK_SRC="$UNIT_SRC/agentx-power-event"
require_file "$PWR_LOGIND_SRC" "logind 电源 drop-in (logind-power.conf)"
require_file "$PWR_SLEEP_SRC"  "sleep 行为 drop-in (sleep.conf)"
require_file "$PWR_HOOK_SRC"   "system-sleep 钩子 (agentx-power-event)"
sudo install -D -m 644 "$PWR_LOGIND_SRC" \
  "$WORK_DIR/rootfs/etc/systemd/logind.conf.d/20-agentx-power.conf"
sudo install -D -m 644 "$PWR_SLEEP_SRC" \
  "$WORK_DIR/rootfs/etc/systemd/sleep.conf.d/20-agentx-sleep.conf"
sudo install -D -m 755 "$PWR_HOOK_SRC" \
  "$WORK_DIR/rootfs/usr/lib/systemd/system-sleep/agentx-power-event"

echo "=== [4e2/9] Bake OTA 验签公钥（B-1 T3·Ed25519·/etc/agentx/ota/pubkeys.ed25519）==="
# 为什么烤公钥：OTA 升级包现状只校 SHA256（防传坏·防不了伪造）。AgentOS X 是 root 接管装机机器
# 的 OS，劫持分发点推一个 SHA256 自洽的恶意包 = 接管全队机器。对策=树根私钥 Ed25519 签 manifest，
# 镜像烤进树根公钥验签，daemon（product-agentx ota_verify.rs）只认树根签的包。
# 契约：地基/文档/对接契约/OTA_RELEASE_SIGN.md（canonical=魔串 agentos-ota-manifest-v1 + 7 字段）。
#
# 文件格式：每行一个标准 base64 Ed25519 公钥（32 raw bytes）·多行=多公钥并存（轮换期新旧并存零中断）·
#           `#` 注释行 / 空行被 ota_verify.rs::parse_pubkeys 忽略。
# 烤入真公钥（契约 §7·树根 2026-06-15 上线交付·公开·非机密）：
#   key_id = ota-2026-06
#   pubkey(base64) = slk2MgMQOLjV0655uME4sndOE3xw2QW0OPT95BS53hk=
# 轮换：未来追加新公钥行（旧+新并存一段），私钥切换后旧行保留 ≥1 发布周期再移除。
# 可覆盖：OTA_PUBKEYS_EXTRA = 额外公钥文件路径（每行一公钥），追加进 pubkeys.ed25519（轮换演练用）。
OTA_PUBKEY_OTA_2026_06="slk2MgMQOLjV0655uME4sndOE3xw2QW0OPT95BS53hk="
OTA_PUBKEYS_EXTRA="${OTA_PUBKEYS_EXTRA:-}"
sudo mkdir -p "$WORK_DIR/rootfs/etc/agentx/ota"
sudo tee "$WORK_DIR/rootfs/etc/agentx/ota/pubkeys.ed25519" >/dev/null <<OTA_PUBKEYS_EOF
# AgentOS X · OTA 升级包 Ed25519 验签公钥（树根签发·镜像验签）
# 契约: 地基/文档/对接契约/OTA_RELEASE_SIGN.md
# 每行一个标准 base64 Ed25519 公钥(32 raw bytes)·多行=轮换并存·#注释/空行忽略
# key_id=ota-2026-06 (树根 2026-06-15 上线交付)
$OTA_PUBKEY_OTA_2026_06
OTA_PUBKEYS_EOF
# 追加轮换演练用额外公钥（如提供）。
if [ -n "$OTA_PUBKEYS_EXTRA" ] && [ -f "$OTA_PUBKEYS_EXTRA" ]; then
  echo "  追加额外 OTA 公钥 ← $OTA_PUBKEYS_EXTRA"
  sudo tee -a "$WORK_DIR/rootfs/etc/agentx/ota/pubkeys.ed25519" >/dev/null < "$OTA_PUBKEYS_EXTRA"
fi
sudo chmod 644 "$WORK_DIR/rootfs/etc/agentx/ota/pubkeys.ed25519"

echo "=== [4e3/9] Bake office license 验签公钥（统一密钥派生·offline verify·/etc/agentx/office/）==="
# ════════════════════════════════════════════════════════════════════════════
# office license 离线验证器（office-suite-core/src/license.rs::verify_license）读
#   /etc/agentx/office/license_pubkeys.json 取嵌镜像公钥（验 WEBSITE/树根 派生签的 license）。
# 格式（OfficePublicKeySet::load_from_json）：{ "keys": [ { "key_id": "anlt/v1/office/license/sign/v<n>",
#   "pubkey_b64": "<标准 base64·32 字节 Ed25519 公钥>" } ] }
# 公钥来源：横切 GET /authn/v1/derived-pubkey?path=anlt/v1/office/license/sign/v<n>（公开·非机密）。
# 可覆盖：OFFICE_LICENSE_PUBKEYS_FILE = 调用方传入的 json 文件（烤前从横切取好）。
# 默认：脚本同目录的 office_license_pubkeys.json（已入库的真公钥 anlt/v1/office/license/sign/v1）。
# fail-closed：默认文件缺失且未传 env → 烤空 {"keys":[]}·无公钥 → verify_license 返 UnknownKeyId
#   → 办公套件锁住（等真公钥烤入或 OTA 下发才解锁·绝不默认放行）。
OFFICE_LICENSE_PUBKEYS_FILE="${OFFICE_LICENSE_PUBKEYS_FILE:-$SELF_DIR/office_license_pubkeys.json}"
sudo mkdir -p "$WORK_DIR/rootfs/etc/agentx/office"
if [ -n "$OFFICE_LICENSE_PUBKEYS_FILE" ] && [ -f "$OFFICE_LICENSE_PUBKEYS_FILE" ]; then
  sudo install -D -m 644 "$OFFICE_LICENSE_PUBKEYS_FILE" \
    "$WORK_DIR/rootfs/etc/agentx/office/license_pubkeys.json"
  echo "  office license 公钥 : 烤入 /etc/agentx/office/license_pubkeys.json ← $OFFICE_LICENSE_PUBKEYS_FILE"
else
  echo '{ "keys": [] }' | sudo tee "$WORK_DIR/rootfs/etc/agentx/office/license_pubkeys.json" >/dev/null
  sudo chmod 644 "$WORK_DIR/rootfs/etc/agentx/office/license_pubkeys.json"
  echo "  [SKIP] OFFICE_LICENSE_PUBKEYS_FILE 未设·烤空 keys（fail-closed·办公套件锁住待真公钥）" >&2
fi

echo "=== [4f/9] Bake 预装件（批次2·A-1 Forge V2 + A-2 Forgejo + 本地服务 PG·空库/空仓出厂）==="
# ════════════════════════════════════════════════════════════════════════════
# 🔴 预装清单 §0 铁律：只烤**空软件**（binary + 单元 + 配置 + 空库初始化脚本），
#    **绝不烤 AgentNet 自己的 Forge 任务数据 / 代码仓**（那是资产·不是出厂内容）。
#    - Forge V2 表结构：forge-api 首启 include_str! 9 migration 自建（空表）。
#    - Forgejo 仓库：首启 migrate 建空表 + 空仓库目录（无任何 .git 导入）。
#    - 本地服务 PG：localsvc-pg-init 首启 initdb 全新空 data dir + CREATE DATABASE 空库。
# 烤入落点：
#    binary    → /opt/agentx/localsvc/bin/{forge-api,forgejo}
#    MCP 源    → /opt/agentx/localsvc/forge-mcp/（纯 node·直跑·零 npm）
#    脚本      → /usr/local/lib/agentx/{localsvc-pg-init.sh,forgejo-firstboot.sh}
#    Forgejo cfg → /etc/agentx/forgejo/app.ini
#    单元      → /etc/systemd/system/agentx-{localsvc-pg-init,localsvc-pg,forge-api,forgejo-init,forgejo}.service
# ════════════════════════════════════════════════════════════════════════════
LOCALSVC_SRC="$SELF_DIR/localsvc"
ROOTFS_LOCALSVC=/opt/agentx/localsvc

# ── 服务运行用户 agentx-svc（非 root·跑 localsvc-pg / forge-api / forgejo）──────────
# debootstrap minbase 无此用户，chroot 内建系统用户 + 数据目录归属。
sudo chroot "$WORK_DIR/rootfs" /bin/sh -eux -c '
  getent group  agentx-svc >/dev/null || groupadd -r agentx-svc
  getent passwd agentx-svc >/dev/null || useradd -r -g agentx-svc -d /var/lib/agentx -s /usr/sbin/nologin agentx-svc
  mkdir -p /var/lib/agentx/localsvc-pg /var/lib/agentx/forgejo /etc/agentx/forgejo
  chown -R agentx-svc:agentx-svc /var/lib/agentx
'

# ── A-1 Forge V2 API binary（宇 host 编·缺则 [SKIP]·draft 容忍·真烤必备）──────────────
if [ -n "$FORGE_API_BINARY" ] && [ -e "$FORGE_API_BINARY" ]; then
  sudo install -D -m 755 "$FORGE_API_BINARY" "$WORK_DIR/rootfs$ROOTFS_LOCALSVC/bin/forge-api"
  echo "  [OK]   forge-api binary 烤入 ← $FORGE_API_BINARY"
else
  echo "  [SKIP] forge-api binary 缺失（FORGE_API_BINARY=$FORGE_API_BINARY）— 宇 host 编后传入路径再真烤" >&2
fi

# ── A-1 Forge V2 MCP（纯 node·烤 .js 源·零 npm 依赖）──────────────────────────────
if [ -n "$FORGE_MCP_SRC" ] && [ -f "$FORGE_MCP_SRC/src/index.js" ]; then
  sudo mkdir -p "$WORK_DIR/rootfs$ROOTFS_LOCALSVC/forge-mcp/src"
  sudo install -D -m 644 "$FORGE_MCP_SRC/package.json" "$WORK_DIR/rootfs$ROOTFS_LOCALSVC/forge-mcp/package.json"
  # 烤 src 下全部 .js（index.js / claude-channel.js / legacy-classification-preview.js）。
  for f in "$FORGE_MCP_SRC"/src/*.js; do
    sudo install -D -m 644 "$f" "$WORK_DIR/rootfs$ROOTFS_LOCALSVC/forge-mcp/src/$(basename "$f")"
  done
  echo "  [OK]   forge-mcp 源烤入 ← $FORGE_MCP_SRC/src/*.js"
else
  echo "  [SKIP] forge-mcp 源缺失（FORGE_MCP_SRC=$FORGE_MCP_SRC）" >&2
fi

# ── A-2 Forgejo Go 单 binary（官方 release·缺则 [SKIP]·draft 容忍·真烤必备）──────────
if [ -n "$FORGEJO_BINARY" ] && [ -e "$FORGEJO_BINARY" ]; then
  sudo install -D -m 755 "$FORGEJO_BINARY" "$WORK_DIR/rootfs$ROOTFS_LOCALSVC/bin/forgejo"
  echo "  [OK]   forgejo binary 烤入 ← $FORGEJO_BINARY"
else
  echo "  [SKIP] forgejo binary 缺失（FORGEJO_BINARY 未设/路径不存在）— 宇上下载官方 release 后传入路径再真烤" >&2
fi

# ── 首启脚本 + Forgejo 配置 ───────────────────────────────────────────────────
sudo install -D -m 755 "$LOCALSVC_SRC/localsvc-pg-init.sh" \
  "$WORK_DIR/rootfs/usr/local/lib/agentx/localsvc-pg-init.sh"
sudo install -D -m 755 "$LOCALSVC_SRC/forgejo-firstboot.sh" \
  "$WORK_DIR/rootfs/usr/local/lib/agentx/forgejo-firstboot.sh"
sudo install -D -m 644 "$LOCALSVC_SRC/forgejo-app.ini" \
  "$WORK_DIR/rootfs/etc/agentx/forgejo/app.ini"

# ── 预装件 systemd 单元烤入 + enable（连内置 PG·随 agentx.target 起）──────────────────
for unit in agentx-localsvc-pg-init.service agentx-localsvc-pg.service \
            agentx-forge-api.service agentx-forgejo-init.service agentx-forgejo.service; do
  require_file "$UNIT_SRC/$unit" "预装件 systemd 单元 ($unit)"
  sudo install -D -m 644 "$UNIT_SRC/$unit" "$UNIT_DST/$unit"
done
sudo chroot "$WORK_DIR/rootfs" /bin/sh -eux -c '
  systemctl enable agentx-localsvc-pg-init.service
  systemctl enable agentx-localsvc-pg.service
  systemctl enable agentx-forge-api.service
  systemctl enable agentx-forgejo-init.service
  systemctl enable agentx-forgejo.service
'

echo "=== [4g/9] Bake 软件生态/网络（H）+ 多用户认证(F) + 外设(G) 底座配置 ==="
# ════════════════════════════════════════════════════════════════════════════
# H-1 flatpak：chroot 内注册 flathub remote（--if-not-exists 幂等），让 agent 经 Shell 能力跑
#     `flatpak install -y flathub <app_id>`（命令由 software_ecosystem::build_flatpak_install_command
#     构造）。只注册 remote·不预装任何 flatpak 应用（出厂干净·按需装）。
# H-2 .desktop 启动器：软件生态目录 /opt/agentx/applications（DESKTOP_DIRS 之一）·出厂建空目录，
#     agent / 安装器后续可往里放自定义 .desktop（scan_desktop_apps 会扫到）。
# H-3 hostapd：烤入空配置模板（注释说明·无 SSID → scan_hotspot_config 视为「未配热点」）。
#     firstboot / 对话用 render_hostapd_conf 生成实际内容写盘后经 Shell 起 hostapd（不预设默认热点）。
# H-4 远端挂载：建挂载根 /mnt（mount -t nfs/cifs、sshfs 的本地挂载点父目录·与 USB 的 /media 区分）。
# F（多用户认证·当前单 operator·做最小可用）+ G（外设：摄像头/打印/扫描）的 OS 侧底座。
# 能力声明在 product-agentx capability.rs::register_device_and_user_capabilities（agent 自知）；
# 这里只把 OS 包就绪后必须的「组归属 / 用户级 service linger」配上，让能力底座真正可用。
# ════════════════════════════════════════════════════════════════════════════
# flathub remote（chroot 内·DNS/网络在 build host 上·--if-not-exists 幂等·失败不阻断 draft）。
sudo chroot "$WORK_DIR/rootfs" /bin/sh -eux -c '
  if command -v flatpak >/dev/null 2>&1; then
    flatpak remote-add --if-not-exists flathub \
      https://dl.flathub.org/repo/flathub.flatpakrepo || true
  fi
  # H-2 软件生态 .desktop 目录（DESKTOP_DIRS 之一·出厂空）。
  mkdir -p /opt/agentx/applications
  # H-4 远端挂载根（agent 经 Shell 能力把 nfs/sshfs/cifs 挂到 /mnt/<name> 下）。
  mkdir -p /mnt
  # 预建 scanner 组（SANE 设备访问组·minbase 可能缺）；video/lp 组由内核 udev / cups 包建，兜底建一遍。
  getent group scanner >/dev/null || groupadd -r scanner || true
  getent group video   >/dev/null || groupadd -r video   || true
  getent group lp      >/dev/null || groupadd -r lp      || true
  # 服务用户 agentx-svc 并入设备组（[4f/9] 已建该用户）：agent 经 agentx-svc 跑 v4l2/lp/scanimage。
  if getent passwd agentx-svc >/dev/null; then
    usermod -aG video,scanner,lp agentx-svc || true
  fi
  # CUPS 打印后台：cups.service 随 cups 包，dbus/socket 激活即可，不强制 enable（按需拉起省资源）。
  # F-2 传统 login 路径：login/PAM 已装；默认仍走对话直入（getty@tty1 在 [4c/9] 已 mask）。
  #   需要传统登录时由 operator 解除 mask——此处仅确保 login/PAM 包就绪，不改默认入口。
  true
'
# H-3 hostapd 空配置模板（与 software_ecosystem::HOSTAPD_CONF_PATH 咬合：/etc/agentx/hostapd/hostapd.conf）。
sudo mkdir -p "$WORK_DIR/rootfs/etc/agentx/hostapd"
sudo tee "$WORK_DIR/rootfs/etc/agentx/hostapd/hostapd.conf" >/dev/null <<'HOSTAPD_EOF'
# AgentOS X · 无线热点 hostapd 配置模板（H-3·出厂未配置）
# 出厂无 SSID → product-agentx::software_ecosystem::scan_hotspot_config 视为「未配热点」。
# 配热点：firstboot / 对话用 render_hostapd_conf 生成实际内容写本文件，再经 gated Shell 能力跑
#   `systemctl start hostapd`（或直接 `hostapd /etc/agentx/hostapd/hostapd.conf`）。
# 不预设默认热点（出厂干净·避免出厂即广播一个固定 SSID 的安全隐患）。
HOSTAPD_EOF

echo "=== [5/9] Build squashfs filesystem ==="
sudo mksquashfs "$WORK_DIR/rootfs" "$WORK_DIR/iso/live/filesystem.squashfs" \
  -comp xz -b 1M -no-exports -no-progress -quiet

echo "=== [6/9] Copy kernel and initrd from rootfs ==="
# initramfs-tools 默认 MODULES=most → initrd 已含 DRM/输入/块设备/ext4/squashfs/vfat 模块；
# live-boot 钩子负责挂载 squashfs。若需精简到 MODULES=dep，必须在 chroot 内显式补 DRM/
# squashfs/ext4/vfat/usb-storage（TODO·当前依赖 most 全量·boot 最稳·体积换可靠）。
KERNEL=$(sudo ls "$WORK_DIR/rootfs/boot/vmlinuz-"* | head -1)
INITRD=$(sudo ls "$WORK_DIR/rootfs/boot/initrd.img-"* | head -1)
sudo cp "$KERNEL" "$WORK_DIR/iso/boot/vmlinuz"
sudo cp "$INITRD" "$WORK_DIR/iso/boot/initrd.img"

echo "=== [7/9] Write GRUB config ==="
sudo cp "$SELF_DIR/grub.cfg" "$WORK_DIR/iso/boot/grub/grub.cfg"

echo "=== [8/9] Build bootable ISO with grub-mkrescue ==="
sudo grub-mkrescue \
  --output="$ISO_OUT" \
  "$WORK_DIR/iso" \
  2>&1

echo "=== [9/9] 自洽性自检（烤进清单·全在硬盘 rootfs/ISO·不依赖外部下载）==="
ROOTFS="$WORK_DIR/rootfs"
CHECK_OK=1
check() {  # check <描述> <路径>
  # -e 会跟随符号链接（绝对目标在 host 上不解析）；用 -L 兜底软链本身存在即算 OK（in-image 正确）。
  if sudo test -e "$2" || sudo test -L "$2"; then
    printf '  [OK]   %-44s %s\n' "$1" "$2"
  else
    printf '  [MISS] %-44s %s\n' "$1" "$2"
    CHECK_OK=0
  fi
}
echo "-- 1. agentx binary --"
check "agentx binary"        "$ROOTFS/usr/local/bin/agentx"
check "agentx symlink"       "$ROOTFS/usr/bin/agentx"
echo "-- 2. 嵌入式 PG runtime（pg_embedded.rs 读 runtime/pg/bin/）--"
check "PG initdb"            "$ROOTFS$ROOTFS_PG_DIR/bin/initdb"
check "PG postgres"         "$ROOTFS$ROOTFS_PG_DIR/bin/postgres"
check "PG pg_ctl"           "$ROOTFS$ROOTFS_PG_DIR/bin/pg_ctl"
check "pgvector vector.so"  "$ROOTFS$ROOTFS_PG_DIR/lib/vector.so"
echo "-- 2b. 中文输入法 librime（gui::rime dlopen·对话中文输入）--"
check "librime.so.1"         "$ROOTFS/usr/lib/x86_64-linux-gnu/librime.so.1"
check "rime 词库 rime-data"  "$ROOTFS/usr/share/rime-data"
check "luna_pinyin_simp"     "$ROOTFS/usr/share/rime-data/luna_pinyin_simp.schema.yaml"
echo "-- 3. 安装器 shell-out 标准工具（install_disk.rs·P0-1）--"
# 工具在不同包里落点不一（/usr/bin /sbin /usr/sbin），用 chroot 内 command -v 探测。
check_tool() {  # check_tool <描述> <basename>
  local found
  found=$(sudo chroot "$ROOTFS" sh -c "command -v $2 2>/dev/null" || true)
  if [ -n "$found" ]; then
    printf '  [OK]   %-44s %s\n' "$1" "$found"
  else
    printf '  [MISS] %-44s (命令 %s 不在 rootfs PATH)\n' "$1" "$2"
    CHECK_OK=0
  fi
}
check_tool "磁盘枚举 lsblk"        lsblk
check_tool "分区 parted"          parted
check_tool "GPT sgdisk"           sgdisk
check_tool "格式化 mkfs.fat"      mkfs.fat
check_tool "格式化 mkfs.ext4"     mkfs.ext4
check_tool "复制 rsync"           rsync
check_tool "解包 unsquashfs"      unsquashfs
check_tool "引导 grub-install"    grub-install
check_tool "EFI efibootmgr"       efibootmgr
check_tool "防火墙 nft (T4)"       nft
# 高级安装 D-1..D-8 工具（install_disk.rs 高级选项·按需 shell-out）
check_tool "加密 cryptsetup (D-1/D-2)"  cryptsetup
check_tool "办公数据静态加密 gocryptfs" gocryptfs
check_tool "FUSE fusermount3"           fusermount3
check_tool "LVM lvcreate (D-5)"         lvcreate
check_tool "LVM pvcreate (D-5)"         pvcreate
check_tool "LVM vgcreate (D-5)"         vgcreate
check_tool "RAID mdadm (D-5)"           mdadm
check_tool "swap mkswap (D-4)"          mkswap
check_tool "双系统 os-prober (D-8)"     os-prober
echo "-- 4. kernel + initrd（ISO /boot）--"
check "ISO vmlinuz"          "$WORK_DIR/iso/boot/vmlinuz"
check "ISO initrd.img"       "$WORK_DIR/iso/boot/initrd.img"
echo "-- 5. live system.json（GUI 安装器入口）--"
check "system.json"          "$ROOTFS/etc/agentx/system.json"
echo "-- 5b. 系统使用指南 + 开机欢迎横幅 --"
check "使用指南"             "$ROOTFS/opt/agentx/docs/AgentOS_X_使用指南.md"
check "开机横幅 /etc/issue"  "$ROOTFS/etc/issue"
check "开机横幅 /etc/motd"   "$ROOTFS/etc/motd"
echo "-- 6. installed 系统 systemd 启动编排（P0-5a）--"
check "seatd binary"         "$ROOTFS/usr/sbin/seatd"
check_tool "seatd 命令"            seatd
check "unit agentx.target"   "$ROOTFS/etc/systemd/system/agentx.target"
check "unit agentx-gui.service"    "$ROOTFS/etc/systemd/system/agentx-gui.service"
check "unit agentx-daemon.service" "$ROOTFS/etc/systemd/system/agentx-daemon.service"
check "unit agentx-firewall.service" "$ROOTFS/etc/systemd/system/agentx-firewall.service"
check "unit seatd.service"   "$ROOTFS/etc/systemd/system/seatd.service"
# default.target → agentx.target（set-default 建的符号链接）。
DEFAULT_LINK=$(sudo readlink "$ROOTFS/etc/systemd/system/default.target" 2>/dev/null || true)
if printf '%s' "$DEFAULT_LINK" | grep -q "agentx.target"; then
  printf '  [OK]   %-44s %s\n' "default.target → agentx.target" "$DEFAULT_LINK"
else
  printf '  [MISS] %-44s (default.target 未指向 agentx.target: %s)\n' "default.target" "${DEFAULT_LINK:-未设置}"
  CHECK_OK=0
fi
# agentx-gui / agentx-daemon enable（agentx.target.wants 下符号链接）。
for w in agentx-gui.service agentx-daemon.service; do
  if sudo test -L "$ROOTFS/etc/systemd/system/agentx.target.wants/$w"; then
    printf '  [OK]   %-44s %s\n' "enabled $w" "agentx.target.wants/$w"
  else
    printf '  [MISS] %-44s (未 enable 到 agentx.target.wants)\n' "$w"
    CHECK_OK=0
  fi
done
# GUI 运行时系统库（host glibc 直编的 GUI binary 动态链接这些）。
for lib in libdrm.so.2 libinput.so.10 libgbm.so.1 libseat.so.1 libvulkan.so.1; do
  if sudo chroot "$ROOTFS" sh -c "ldconfig -p 2>/dev/null | grep -q '$lib'"; then
    printf '  [OK]   %-44s %s\n' "GUI 系统库 $lib" "(ldconfig 可见)"
  else
    printf '  [MISS] %-44s (rootfs 缺 GUI 运行时库)\n' "$lib"
    CHECK_OK=0
  fi
done
echo "-- 6b. 系统校时 NTP（T1·daemon HMAC ±300s 窗口硬依赖）--"
check "timesyncd.conf"       "$ROOTFS/etc/systemd/timesyncd.conf"
# timesyncd.conf 必须含国内池 NTP server（否则校时落空，HMAC 窗口失守）。
if sudo grep -q "ntp.aliyun.com" "$ROOTFS/etc/systemd/timesyncd.conf" 2>/dev/null \
   && sudo grep -q "cn.pool.ntp.org" "$ROOTFS/etc/systemd/timesyncd.conf" 2>/dev/null; then
  printf '  [OK]   %-44s %s\n' "timesyncd NTP 国内池" "ntp.aliyun.com + cn.pool.ntp.org"
else
  printf '  [MISS] %-44s (timesyncd.conf 缺国内池 NTP server)\n' "timesyncd NTP 国内池"
  CHECK_OK=0
fi
# systemd-timesyncd enable（WantedBy=sysinit.target → sysinit.target.wants 下符号链接）。
if sudo test -L "$ROOTFS/etc/systemd/system/sysinit.target.wants/systemd-timesyncd.service"; then
  printf '  [OK]   %-44s %s\n' "enabled systemd-timesyncd" "sysinit.target.wants/systemd-timesyncd.service"
else
  printf '  [MISS] %-44s (systemd-timesyncd 未 enable 到 sysinit.target.wants)\n' "systemd-timesyncd.service"
  CHECK_OK=0
fi

echo "-- 6c. USB 自动挂载（C-6·udev+systemd-mount·agent 经 usb_storage 感知）--"
check "udev 规则"            "$ROOTFS/etc/udev/rules.d/99-agentx-usb-automount.rules"
check "挂载模板服务"          "$ROOTFS/etc/systemd/system/agentx-usb-mount@.service"
check "挂载脚本"             "$ROOTFS/usr/local/lib/agentx/usb-automount.sh"
check_tool "卷标探测 blkid"        blkid
check_tool "挂载点判定 mountpoint"  mountpoint
check_tool "systemd 挂载 systemd-mount" systemd-mount

echo "-- 6d. 电源 / 笔记本事件处理（C-4/C-5·logind + sleep + 钩子 + upower）--"
check "logind 电源 drop-in"  "$ROOTFS/etc/systemd/logind.conf.d/20-agentx-power.conf"
check "sleep 行为 drop-in"   "$ROOTFS/etc/systemd/sleep.conf.d/20-agentx-sleep.conf"
check "system-sleep 钩子"    "$ROOTFS/usr/lib/systemd/system-sleep/agentx-power-event"
if sudo grep -q "HandleLidSwitch=suspend" "$ROOTFS/etc/systemd/logind.conf.d/20-agentx-power.conf" 2>/dev/null \
   && sudo grep -q "HandlePowerKey=suspend" "$ROOTFS/etc/systemd/logind.conf.d/20-agentx-power.conf" 2>/dev/null; then
  printf '  [OK]   %-44s %s\n' "logind 合盖/电源键→suspend" "HandleLidSwitch + HandlePowerKey"
else
  printf '  [MISS] %-44s (logind drop-in 缺合盖/电源键 suspend 处理)\n' "logind 合盖/电源键→suspend"
  CHECK_OK=0
fi
if sudo test -x "$ROOTFS/usr/lib/systemd/system-sleep/agentx-power-event"; then
  printf '  [OK]   %-44s %s\n' "system-sleep 钩子可执行" "0755"
else
  printf '  [MISS] %-44s (钩子非可执行·logind 不会调用)\n' "system-sleep 钩子可执行"
  CHECK_OK=0
fi
check_tool "电源感知 upower"       upower

echo "-- 6d2. OTA 验签公钥（B-1 T3·Ed25519·daemon ota_verify.rs 读）--"
OTA_PUBKEYS_FILE="$ROOTFS/etc/agentx/ota/pubkeys.ed25519"
check "OTA pubkeys 文件"      "$OTA_PUBKEYS_FILE"
# 真公钥（key_id=ota-2026-06）必须在文件里（grep 命中那行 base64）。
if sudo grep -q "slk2MgMQOLjV0655uME4sndOE3xw2QW0OPT95BS53hk=" "$OTA_PUBKEYS_FILE" 2>/dev/null; then
  printf '  [OK]   %-44s %s\n' "OTA 真公钥 ota-2026-06" "(已烤入)"
else
  printf '  [MISS] %-44s (pubkeys.ed25519 缺真公钥·daemon 验不了树根签的包)\n' "OTA 真公钥 ota-2026-06"
  CHECK_OK=0
fi
# 至少一行有效公钥（非注释/非空·标准 base64 解码恰好 32 字节 = Ed25519 公钥长度）。
OTA_VALID_KEYS=$(sudo grep -v -E '^\s*#|^\s*$' "$OTA_PUBKEYS_FILE" 2>/dev/null \
  | while IFS= read -r line; do
      n=$(printf '%s' "$line" | tr -d '[:space:]' | base64 -d 2>/dev/null | wc -c | tr -d ' ')
      [ "$n" = "32" ] && echo "ok"
    done | grep -c ok || true)
if [ "${OTA_VALID_KEYS:-0}" -ge 1 ]; then
  printf '  [OK]   %-44s %s\n' "OTA 公钥有效行(解码=32B)" "$OTA_VALID_KEYS 个"
else
  printf '  [MISS] %-44s (无任一行解码为 32 字节 Ed25519 公钥)\n' "OTA 公钥有效行"
  CHECK_OK=0
fi

echo "-- 6d3. office license 验签公钥（统一密钥派生·offline verify_license 读）--"
OFFICE_PUBKEYS_FILE="$ROOTFS/etc/agentx/office/license_pubkeys.json"
check "office 公钥文件"        "$OFFICE_PUBKEYS_FILE"
# 有效公钥条数（keys[].pubkey_b64 标准 base64 解码恰 32 字节）。0 条 = fail-closed 占位（办公套件锁住·非错·WARN）。
OFFICE_VALID_KEYS=$(sudo grep -oE '"pubkey_b64"[[:space:]]*:[[:space:]]*"[A-Za-z0-9+/=]+"' "$OFFICE_PUBKEYS_FILE" 2>/dev/null \
  | sed -E 's/.*"([A-Za-z0-9+/=]+)"$/\1/' \
  | while IFS= read -r b64; do
      n=$(printf '%s' "$b64" | base64 -d 2>/dev/null | wc -c | tr -d ' ')
      [ "$n" = "32" ] && echo ok
    done | grep -c ok || true)
if [ "${OFFICE_VALID_KEYS:-0}" -ge 1 ]; then
  printf '  [OK]   %-44s %s\n' "office 公钥有效条(解码=32B)" "$OFFICE_VALID_KEYS 个"
else
  printf '  [WARN] %-44s (空·fail-closed·办公套件锁住待真公钥烤入/OTA)\n' "office 公钥有效条"
fi

echo "-- 6e. 预装件（批次2·A-1 Forge V2 + A-2 Forgejo + A-18 CLI·空库/空仓出厂）--"
# binary 软检：缺失只 [WARN] 不阻断（draft·真烤在宇取真 binary 传入再硬验）。
check_soft() {  # check_soft <描述> <路径>（缺失 WARN 不置 CHECK_OK=0）
  if sudo test -e "$2" || sudo test -L "$2"; then
    printf '  [OK]   %-44s %s\n' "$1" "$2"
  else
    printf '  [WARN] %-44s (缺·draft 容忍·真烤需传入 binary)\n' "$1"
  fi
}
check_soft "A-1 forge-api binary"   "$ROOTFS/opt/agentx/localsvc/bin/forge-api"
check_soft "A-2 forgejo binary"     "$ROOTFS/opt/agentx/localsvc/bin/forgejo"
# MCP 源 / 脚本 / 配置 / 单元 = 硬检（仓内自带·必须烤上）。
check "A-1 forge-mcp index.js"      "$ROOTFS/opt/agentx/localsvc/forge-mcp/src/index.js"
check "localsvc-pg-init.sh"         "$ROOTFS/usr/local/lib/agentx/localsvc-pg-init.sh"
check "forgejo-firstboot.sh"        "$ROOTFS/usr/local/lib/agentx/forgejo-firstboot.sh"
check "forgejo app.ini"             "$ROOTFS/etc/agentx/forgejo/app.ini"
check "unit localsvc-pg-init"       "$ROOTFS/etc/systemd/system/agentx-localsvc-pg-init.service"
check "unit localsvc-pg"            "$ROOTFS/etc/systemd/system/agentx-localsvc-pg.service"
check "unit forge-api"             "$ROOTFS/etc/systemd/system/agentx-forge-api.service"
check "unit forgejo-init"          "$ROOTFS/etc/systemd/system/agentx-forgejo-init.service"
check "unit forgejo"               "$ROOTFS/etc/systemd/system/agentx-forgejo.service"
# 预装服务 enable（agentx.target.wants 下符号链接）。
for w in agentx-localsvc-pg.service agentx-forge-api.service agentx-forgejo.service; do
  if sudo test -L "$ROOTFS/etc/systemd/system/agentx.target.wants/$w"; then
    printf '  [OK]   %-44s %s\n' "enabled $w" "agentx.target.wants/$w"
  else
    printf '  [MISS] %-44s (未 enable 到 agentx.target.wants)\n' "$w"
    CHECK_OK=0
  fi
done
# 服务运行用户 agentx-svc 存在。
if sudo chroot "$ROOTFS" getent passwd agentx-svc >/dev/null 2>&1; then
  printf '  [OK]   %-44s %s\n' "服务用户 agentx-svc" "(getent passwd 命中)"
else
  printf '  [MISS] %-44s (chroot 内无 agentx-svc 用户·服务跑不起来)\n' "服务用户 agentx-svc"
  CHECK_OK=0
fi
# A-18 基础 CLI + MCP node 运行时。
check_tool "A-18 git"             git
check_tool "A-18 curl"            curl
check_tool "A-18 jq"              jq
check_tool "A-18 ssh (openssh-client)" ssh
check_tool "A-1 node (MCP 运行时)"  node
# Forgejo app.ini 必须 INSTALL_LOCK=true（跳过 web 安装向导·首启直接服务）。
if sudo grep -q "INSTALL_LOCK = true" "$ROOTFS/etc/agentx/forgejo/app.ini" 2>/dev/null; then
  printf '  [OK]   %-44s %s\n' "forgejo INSTALL_LOCK" "true（跳过安装向导）"
else
  printf '  [MISS] %-44s (app.ini 缺 INSTALL_LOCK=true)\n' "forgejo INSTALL_LOCK"
  CHECK_OK=0
fi

echo "-- 6f. 软件生态/网络（H）+ 多用户认证(F) + 外设(G) 底座 --"
# H-1 flatpak client（agent 经 Shell 能力 flatpak install）。
check_tool "H-1 flatpak"          flatpak
# H-3 hostapd（无线热点 daemon）+ iw（无线网卡查询）。
check_tool "H-3 hostapd"          hostapd
check_tool "H-3 iw"               iw
# H-4 远端挂载 client：nfs（mount.nfs）/ sshfs（FUSE）/ cifs（mount.cifs）。
check_tool "H-4 mount.nfs (nfs-common)" mount.nfs
check_tool "H-4 sshfs"            sshfs
check_tool "H-4 mount.cifs (cifs-utils)" mount.cifs
# H-3 hostapd 空配置模板（与 software_ecosystem::HOSTAPD_CONF_PATH 咬合）。
check "H-3 hostapd.conf 模板"      "$ROOTFS/etc/agentx/hostapd/hostapd.conf"
# H-2 软件生态 .desktop 目录（DESKTOP_DIRS 之一）。
check "H-2 软件生态应用目录"        "$ROOTFS/opt/agentx/applications"
# H-4 远端挂载根目录。
check "H-4 远端挂载根 /mnt"        "$ROOTFS/mnt"
# H-1 flathub remote 已注册（flatpak remotes 命中 flathub·失败 WARN 不阻断·DNS/网络依赖 build host）。
if sudo chroot "$ROOTFS" sh -c "command -v flatpak >/dev/null 2>&1 && flatpak remotes 2>/dev/null | grep -q flathub"; then
  printf '  [OK]   %-44s %s\n' "H-1 flathub remote" "(flatpak remotes 命中)"
else
  printf '  [WARN] %-44s (flathub remote 未注册·build host 无网/DNS 时跳过·真烤在宇带网)\n' "H-1 flathub remote"
fi
# F 多用户认证（当前单 operator·最小可用）：
check_tool "F-1 useradd"          useradd
check_tool "F-1 groupadd"         groupadd
check_tool "F-1 usermod"          usermod
check_tool "F-2 login (传统登录路径·可选)" login
# PAM 运行时库（login/fprintd 依赖）。
if sudo chroot "$ROOTFS" sh -c "ldconfig -p 2>/dev/null | grep -q 'libpam.so'"; then
  printf '  [OK]   %-44s %s\n' "F-2 PAM 运行时库 libpam" "(ldconfig 可见)"
else
  printf '  [MISS] %-44s (rootfs 缺 PAM 运行时库·login 链不全)\n' "F-2 PAM 运行时库 libpam"
  CHECK_OK=0
fi
# F-4 fprintd：D-Bus 激活服务·binary 在 /usr/libexec/fprintd 不在 PATH·故查 dpkg 包装态(非 command -v)·能力占位非上线必需→[WARN] 不阻断自洽。
if sudo chroot "$ROOTFS" sh -c "dpkg -s fprintd >/dev/null 2>&1"; then
  printf '  [OK]   %-44s %s\n' "F-4 fprintd (指纹·能力占位)" "(dpkg 已装·D-Bus 服务 /usr/libexec)"
else
  printf '  [WARN] %-44s (fprintd 未装·指纹能力占位·非阻断)\n' "F-4 fprintd (指纹·能力占位)"
fi
# F-3 锁屏 = GUI 自渲染 compositor 锁屏态（gui crate 内·无独立包·随 agentx binary）；
# F-5 user-services = systemd --user（loginctl enable-linger 由 systemd 自带·下方探 loginctl）。
check_tool "F-5 loginctl (user-services linger)" loginctl
# G 外设能力底座：
check_tool "G-1 摄像头 v4l2-ctl"   v4l2-ctl
check_tool "G-2 打印 lpstat (CUPS)" lpstat
check_tool "G-2 打印 lp (CUPS)"     lp
check_tool "G-3 扫描 scanimage (SANE)" scanimage
# 设备组就绪（v4l2=video / 打印=lp / 扫描=scanner·agent shell-out 访问设备需在组里）。
for grp in video lp scanner; do
  if sudo chroot "$ROOTFS" getent group "$grp" >/dev/null 2>&1; then
    printf '  [OK]   %-44s %s\n' "设备组 $grp" "(getent group 命中)"
  else
    printf '  [MISS] %-44s (缺设备组·agent shell-out 访问设备会权限拒绝)\n' "设备组 $grp"
    CHECK_OK=0
  fi
done
# 服务用户 agentx-svc 在设备组里（[4g/9] usermod -aG video,scanner,lp）。
if sudo chroot "$ROOTFS" sh -c "id -nG agentx-svc 2>/dev/null | grep -qw video && id -nG agentx-svc 2>/dev/null | grep -qw scanner"; then
  printf '  [OK]   %-44s %s\n' "agentx-svc 设备组归属" "(video + scanner + lp)"
else
  printf '  [WARN] %-44s (agentx-svc 未并入全部设备组·按需 usermod 补)\n' "agentx-svc 设备组归属"
fi

echo "-- 6g. headless Chromium（browser.* 工具 + web.search 浏览器路径·开机零配置搜索）--"
# playwright install 把 headless chromium 装到 /opt/agentx/browsers/·各版本命名不同·按从新到旧
# 通配查找（与 browser_state.rs find_chromium_binary 四模式一致）：
#   最新 CfT（chromium_headless_shell-1228+）：chromium_headless_shell-*/chrome-headless-shell-linux64/chrome-headless-shell
#   playwright 1.50.1（下划线目录+老子路径·实测 chromium_headless_shell-1155）：chromium_headless_shell-*/chrome-linux/headless_shell
#   更旧（连字符目录）：chromium-headless-shell-*/chrome-linux/headless_shell
#   完整 chromium 兜底：chromium-*/chrome-linux/chrome
# shell glob 在 rootfs 外（宿主机 chroot 视角）：加 $ROOTFS 前缀查找。
HEADLESS_SHELL_FOUND=""
for f in \
  "$ROOTFS"/opt/agentx/browsers/chromium_headless_shell-*/chrome-headless-shell-linux64/chrome-headless-shell \
  "$ROOTFS"/opt/agentx/browsers/chromium_headless_shell-*/chrome-linux/headless_shell \
  "$ROOTFS"/opt/agentx/browsers/chromium-headless-shell-*/chrome-linux/headless_shell \
  "$ROOTFS"/opt/agentx/browsers/chromium-*/chrome-linux/chrome; do
  if sudo test -f "$f"; then
    HEADLESS_SHELL_FOUND="$f"
    break
  fi
done
if [ -n "$HEADLESS_SHELL_FOUND" ]; then
  printf '  [OK]   %-44s %s\n' "headless_shell binary" "${HEADLESS_SHELL_FOUND#$ROOTFS}"
  # 检查可执行位（需要 755，不然 browser_state.rs spawn 会 permission denied）
  if sudo test -x "$HEADLESS_SHELL_FOUND"; then
    printf '  [OK]   %-44s %s\n' "headless_shell 可执行位" "0755"
  else
    printf '  [MISS] %-44s (headless_shell 不可执行·agentx browser 工具无法启动 Chromium)\n' "headless_shell 可执行位"
    CHECK_OK=0
  fi
else
  printf '  [MISS] %-44s (%s)\n' "headless_shell binary" \
    "$ROOTFS/opt/agentx/browsers/chromium_headless_shell-*/chrome-headless-shell-linux64/chrome-headless-shell"
  CHECK_OK=0
fi
# nodejs 已在 [2b/9] EXTRA_PKGS 装入，playwright 命令行依赖它（再次确认·防止 EXTRA_PKGS 改动遗漏）
check_tool "A-1 node (playwright/MCP 运行时)" node

echo "-- 7. ISO 产物 --"
check "ISO 文件"             "$ISO_OUT"

echo "=== BUILD COMPLETE ==="
ls -lh "$ISO_OUT" 2>/dev/null || true
file "$ISO_OUT" 2>/dev/null || true
if [ "$CHECK_OK" -eq 1 ]; then
  echo "✅ 自洽性自检全通过：所有产物已烤进 ISO/rootfs，boot 不依赖外部下载。"
else
  echo "❌ 自洽性自检有 [MISS] 项（见上）：ISO 不自洽，修复后重构。" >&2
  exit 2
fi
