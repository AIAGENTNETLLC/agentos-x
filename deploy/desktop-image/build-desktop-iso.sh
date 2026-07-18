#!/bin/bash
# AgentOS X 桌面版（COSMIC）可装机 ISO 构建脚本
#
# 目标：烤出可 U 盘/裸金属 boot 的 COSMIC 桌面 ISO。
#   底座  = COSMIC（cosmic-comp compositor + cosmic-panel + cosmic-bg + XWayland）
#   灵魂  = cosmic-applet-agentx（嵌 panel·agent 对话侧栏 popup）+ agentx daemon
#   办公  = office-suite-api（本机内置自包含 PG）
#   应用  = COSMIC 自带（cosmic-session/settings/files/term/launcher·build 到才烤）
#   装盘  = install-to-disk.sh（GPT/ESP/grub UEFI·桌面 graphical.target）
#
# 区别于已废弃的 os-image-iso/build-iso.sh（手搓自渲染 compositor 路线）：
#   本脚本走 COSMIC 成熟底座，agent 只做 panel applet（机制复用·灵魂自研）。
#
# ════════════════════════════════════════════════════════════════════════════
# 烤入内容：
#   1. agentx daemon binary（headless·COSMIC 接管 GUI·agentx 只做 runtime）
#   2. agentx-api binary（applet 对话 IPC·127.0.0.1:18086 /api/v1/ax/chat）
#   3. office-suite-api binary（办公套件·127.0.0.1:18200）
#   4. COSMIC 底座 binary：cosmic-comp / cosmic-panel / cosmic-bg
#   5. cosmic-applet-agentx + 其 .desktop（X-CosmicApplet=true）
#   6. COSMIC 自带应用（cosmic-session/settings-daemon/launcher/files/term/settings·存在才烤）
#   7. 嵌入式 PG runtime（自包含 bundle·assemble_embedded_pg.sh）→ /opt/agentx/runtime/pg
#   8. systemd units：seatd + agentx-cosmic（桌面会话）+ daemon + pg-init + firewall + office-api
#   9. COSMIC 会话启动脚本 + panel config（加载 applet）
#  10. install-to-disk.sh 裸盘装盘器 + autoinstall 守卫
#  11. OTA / office license 验签公钥
#  12. kernel + initrd → ISO /boot；末尾自检
# ════════════════════════════════════════════════════════════════════════════
#
# glibc：ISO userland = Ubuntu noble (glibc 2.39)，与宇 build host 同版本。
# 仅在 Linux（宇 example-server-01·Ubuntu 24.04）执行；本机 macOS 不支持。
#
# 前置（宇）：
#   apt install debootstrap squashfs-tools grub-pc-bin grub-efi-amd64-bin xorriso ubuntu-keyring
#   apt install postgresql-16 postgresql-16-pgvector libpq-dev   # assemble_embedded_pg.sh 取源
#   COSMIC binary 已 build 在 $COSMIC_BUILD（默认 ~/cosmic-build）
#   agentx/agentx-api/office-suite-api 已 build 在 $BUILD_DIR/target/release
# 用法：bash build-desktop-iso.sh [输出ISO路径]   （默认 /tmp/agentx-desktop.iso）
set -euo pipefail

SELF_DIR="$(cd "$(dirname "$0")" && pwd)"
WORK_DIR=/tmp/agentx-desktop-iso-work
ISO_OUT=${1:-/tmp/agentx-desktop.iso}

DISTRO="${DISTRO:-ubuntu}"
SUITE="${SUITE:-noble}"
MIRROR="${MIRROR:-http://mirrors.aliyun.com/ubuntu}"
KEYRING_PKG="ubuntu-keyring"
KERNEL_PKG="linux-image-generic"

# ── binary 源路径 ────────────────────────────────────────────────────────────
BUILD_DIR="${BUILD_DIR:-/home/agentnet/agentos-x-build}"
AGENTX_BINARY="${AGENTX_BINARY:-$BUILD_DIR/target/release/agentx}"
AGENTX_API_BINARY="${AGENTX_API_BINARY:-$BUILD_DIR/target/release/agentx-api}"
OFFICE_SUITE_API_BINARY="${OFFICE_SUITE_API_BINARY:-$BUILD_DIR/target/release/office-suite-api}"
# AgentNet IM Desktop full client (Claude-level shell · SPEC 2026-07-15)
IM_DESKTOP_APP_BINARY="${IM_DESKTOP_APP_BINARY:-$BUILD_DIR/target/release/agentnet-im-app}"
DESKTOP_PREINSTALL_DIR="${DESKTOP_PREINSTALL_DIR:-$SELF_DIR/../desktop-preinstall}"

# ── 可选：Forge V2 / Forgejo 二进制（A-1/A-2·未提供则跳过） ────────────────────
FORGE_API_BINARY="${FORGE_API_BINARY:-}"
FORGEJO_BINARY="${FORGEJO_BINARY:-}"

# ── COSMIC build 产物 ────────────────────────────────────────────────────────
COSMIC_BUILD="${COSMIC_BUILD:-/home/agentnet/cosmic-build}"
COSMIC_COMP="$COSMIC_BUILD/cosmic-comp/target/release/cosmic-comp"
COSMIC_PANEL="$COSMIC_BUILD/cosmic-panel/target/release/cosmic-panel"
COSMIC_BG="$COSMIC_BUILD/cosmic-bg/target/release/cosmic-bg"
COSMIC_APPLET="$COSMIC_BUILD/cosmic-applet-agentx-src/target/release/cosmic-applet-agentx"
COSMIC_APPLET_DESKTOP="$COSMIC_BUILD/cosmic-applet-agentx-src/data/net.agentnet.CosmicAppletAgentX.desktop"
# WP-D1.3b：agent 常驻右侧栏（cosmic-applet-agentx 同 crate 第二 bin·与 applet 同 target/release 目录）。
COSMIC_SIDEBAR="$(dirname "$COSMIC_APPLET")/cosmic-agentx-sidebar"

# ── 嵌入式 PG ────────────────────────────────────────────────────────────────
PG_RUNTIME="${PG_RUNTIME:-}"
PG_MAJOR="${PG_MAJOR:-16}"

ROOTFS_AGENTX_HOME=/opt/agentx
ROOTFS_PG_DIR="$ROOTFS_AGENTX_HOME/runtime/pg"

require_file() { [ -e "$1" ] || { echo "ERR: 缺少 $2 → $1" >&2; exit 1; }; }

echo "=== [0/9] 前置校验 ==="
require_file "$AGENTX_BINARY"    "agentx daemon binary (AGENTX_BINARY)"
require_file "$COSMIC_COMP"      "cosmic-comp (COSMIC_BUILD)"
require_file "$COSMIC_PANEL"     "cosmic-panel"
require_file "$COSMIC_BG"        "cosmic-bg"
require_file "$COSMIC_APPLET"    "cosmic-applet-agentx"
echo "  agentx daemon    : $AGENTX_BINARY"
echo "  agentx-api       : ${AGENTX_API_BINARY}（缺则 [SKIP]）"
echo "  office-suite-api : ${OFFICE_SUITE_API_BINARY}（缺则 [SKIP]）"
if [ -n "$FORGE_API_BINARY" ] && [ -e "$FORGE_API_BINARY" ]; then echo "  forge-api        : $FORGE_API_BINARY"; else echo "  forge-api        : [SKIP]（未配 FORGE_API_BINARY）"; fi
if [ -n "$FORGEJO_BINARY" ] && [ -e "$FORGEJO_BINARY" ]; then echo "  forgejo          : $FORGEJO_BINARY"; else echo "  forgejo          : [SKIP]（未配 FORGEJO_BINARY）"; fi
echo "  cosmic-comp      : $COSMIC_COMP"
echo "  cosmic-applet    : $COSMIC_APPLET"
echo "  ISO 输出         : $ISO_OUT"

echo "=== [1/9] 清理工作目录 ==="
for m in rootfs/dev/pts rootfs/dev rootfs/sys rootfs/proc; do
  sudo umount -lf "$WORK_DIR/$m" 2>/dev/null || true
done
sudo rm -rf "$WORK_DIR"
mkdir -p "$WORK_DIR"/iso/{boot/grub,live}

echo "=== [2/9] debootstrap $DISTRO $SUITE（含 COSMIC GUI 运行时系统库）==="
# 桌面版保留 GUI 运行时：seatd(DRM master broker) + libinput + wayland + xkbcommon +
# gbm/drm + vulkan/mesa(GPU 渲染) + pixman + fontconfig + xwayland(跑标准 X 应用)。
sudo debootstrap \
  --variant=minbase \
  --components=main,universe \
  --include="$KERNEL_PKG",initramfs-tools,live-boot,live-boot-initramfs-tools,systemd-sysv,udev,busybox,dbus,systemd-resolved,systemd-timesyncd,nftables,util-linux,parted,gdisk,dosfstools,e2fsprogs,rsync,squashfs-tools,efibootmgr,grub2-common,grub-efi-amd64-bin,grub-pc-bin,ca-certificates,git,curl,jq,openssh-client,openssh-server,passwd,login,libpam-modules,libpam-runtime,seatd,libseat1,libinput10,libwayland-client0,libwayland-cursor0,libwayland-egl1,libwayland-server0,libxkbcommon0,libgbm1,libdrm2,libvulkan1,mesa-vulkan-drivers,libgl1-mesa-dri,libegl1,libegl-mesa0,libgles2,libpixman-1-0,fontconfig,fonts-noto-core,xwayland,libxcb1 \
  "$SUITE" "$WORK_DIR/rootfs" \
  "$MIRROR"

echo "=== [2b/9] chroot apt 装 GUI 补充包（CJK 字体 / pipewire / nodejs / 托盘后端）==="
# fonts-noto-cjk（中文 UI）+ libpipewire(COSMIC screencopy) + mesa-va + nodejs/npm
# + 顶栏右翼托盘后端：network-manager(网络托盘+WiFi) / pipewire+pipewire-pulse+wireplumber(音量托盘)
#   / bluez(蓝牙托盘)。缺则对应 applet 出图标却无数据/不可控。
# + wpasupplicant / wireless-tools / iw：C-2 Wi-Fi 配网后端（NetworkManager keyfile + wpa_supplicant
#   认证）及首配扫描周边 SSID 所需。
# + wl-clipboard / xclip / libnotify-bin：E-1 剪贴板、E-2 桌面通知的 agent 工具依赖。
# + wlr-randr / x11-xserver-utils：E-3 HiDPI/缩放、E-4 多显示器、E-5 热插拔的 agent 可调用面。
# + wireguard / wireguard-tools：H-5 集群网络骨干（wg / wg-quick CLI）。
# + hostapd / dnsmasq / iw：H-3 网络共享/热点（agent 可调用 hostapd 配置生成 + up/down）。
# + rclone / curl：H-4 大文件/网盘（rclone 远端挂载 + curl 直传）。
# + pamtester：F-2 PAM 凭据验证（agent 调 `pamtester <service> <user> authenticate`
#   密码经 stdin 传入·loginctl 由 systemd-sysv 已提供·用于 list-sessions/show-session）。
# fcitx5 + chinese-addons：中文输入法（Desktop 产品面）
# linux-firmware + ubuntu-drivers-common：驱动闭环（与 Server 同）
# zenity = firstboot 三卡对话框；sudo = agentx 经 privileged-settings 提权改网络/SSH
DESKTOP_PKGS="polkitd sudo zenity fonts-noto-cjk libpipewire-0.3-0 mesa-va-drivers libdisplay-info1 nodejs npm network-manager wpasupplicant wireless-tools iw wl-clipboard xclip libnotify-bin wlr-randr x11-xserver-utils pipewire pipewire-pulse wireplumber bluez wireguard wireguard-tools hostapd dnsmasq rclone curl pamtester desktop-file-utils snapd flatpak pciutils usbutils lshw dmidecode alsa-utils ethtool kmod cups cups-client sane-utils v4l-utils ffmpeg fprintd libfprint-2-2 linux-firmware ubuntu-drivers-common fcitx5 fcitx5-chinese-addons fcitx5-frontend-gtk4 fcitx5-frontend-gtk3 fcitx5-frontend-qt5 im-config"
sudo tee "$WORK_DIR/rootfs/usr/sbin/policy-rc.d" >/dev/null <<'POLICYEOF'
#!/bin/sh
exit 101
POLICYEOF
sudo chmod 755 "$WORK_DIR/rootfs/usr/sbin/policy-rc.d"
sudo mount --bind /proc    "$WORK_DIR/rootfs/proc"
sudo mount --bind /sys     "$WORK_DIR/rootfs/sys"
sudo mount --bind /dev     "$WORK_DIR/rootfs/dev"
sudo mount --bind /dev/pts "$WORK_DIR/rootfs/dev/pts"
sudo chroot "$WORK_DIR/rootfs" /bin/sh -eux -c "
  export DEBIAN_FRONTEND=noninteractive
  export npm_config_registry=https://registry.npmmirror.com
  printf 'Acquire::Retries \"6\";\n' > /etc/apt/apt.conf.d/80-retries
  apt-get update
  n=0; until apt-get install -y --no-install-recommends --fix-missing $DESKTOP_PKGS; do
    n=\$((n+1)); [ \$n -ge 5 ] && echo apt-install-failed-after-5-retries && exit 100
    echo apt install retry \$n after mirror flake, sleep 10s; sleep 10; apt-get update || true
  done
  # headless Chromium（browser.* + web.search 零配置搜索·两版功能对等必装·playwright@1.50.1 钉版本·
  #   npmmirror 国内镜像绕被墙 Google CDN·--with-deps 经 apt 装运行时依赖故须在删 apt lists 前）
  export PLAYWRIGHT_BROWSERS_PATH=/opt/agentx/browsers
  export PLAYWRIGHT_DOWNLOAD_HOST=https://cdn.npmmirror.com/binaries/playwright
  npx -y playwright@1.50.1 install --with-deps chromium-headless-shell
  apt-get clean
  rm -rf /var/lib/apt/lists/*
"
for m in dev/pts dev sys proc; do sudo umount -lf "$WORK_DIR/rootfs/$m" 2>/dev/null || true; done
sudo rm -f "$WORK_DIR/rootfs/usr/sbin/policy-rc.d"

echo "=== [3/9] 安装 agentx / office binary ==="
sudo install -D -m 755 "$AGENTX_BINARY" "$WORK_DIR/rootfs/usr/local/bin/agentx"
sudo ln -sf /usr/local/bin/agentx "$WORK_DIR/rootfs/usr/bin/agentx"
echo "  agentx daemon 烤入 /usr/local/bin/agentx"
if [ -e "$AGENTX_API_BINARY" ]; then
  sudo install -D -m 755 "$AGENTX_API_BINARY" "$WORK_DIR/rootfs/usr/local/bin/agentx-api"
  echo "  agentx-api 烤入 /usr/local/bin/agentx-api"
else echo "  [SKIP] agentx-api 缺失" >&2; fi
if [ -e "$OFFICE_SUITE_API_BINARY" ]; then
  sudo install -D -m 755 "$OFFICE_SUITE_API_BINARY" "$WORK_DIR/rootfs/usr/local/bin/office-suite-api"
  echo "  office-suite-api 烤入 /usr/local/bin/office-suite-api"
else echo "  [SKIP] office-suite-api 缺失" >&2; fi

# A-1/A-2：Forge V2 / Forgejo 可选烤入（未提供二进制则跳过，ISO 仍可出）
if [ -n "$FORGE_API_BINARY" ] && [ -e "$FORGE_API_BINARY" ]; then
  sudo install -D -m 755 "$FORGE_API_BINARY" "$WORK_DIR/rootfs/usr/local/bin/forge-api"
  echo "  forge-api 烤入 /usr/local/bin/forge-api"
else echo "  [SKIP] forge-api 未配（FORGE_API_BINARY 空或不存在）" >&2; fi
if [ -n "$FORGEJO_BINARY" ] && [ -e "$FORGEJO_BINARY" ]; then
  sudo install -D -m 755 "$FORGEJO_BINARY" "$WORK_DIR/rootfs/usr/local/bin/forgejo"
  echo "  forgejo 烤入 /usr/local/bin/forgejo"
else echo "  [SKIP] forgejo 未配（FORGEJO_BINARY 空或不存在）" >&2; fi

echo "=== [3im] 安装 AgentNet IM Desktop（完整客户端 + 启动器）==="
# SPEC Claude-level IM: full agentnet-im-app required; HTML alone is not DoD.
if [ ! -x "$IM_DESKTOP_APP_BINARY" ] && [ -x "$DESKTOP_PREINSTALL_DIR/usr/bin/agentnet-im-app" ]; then
  IM_DESKTOP_APP_BINARY="$DESKTOP_PREINSTALL_DIR/usr/bin/agentnet-im-app"
fi
if [ -x "$IM_DESKTOP_APP_BINARY" ] && [ -x "$DESKTOP_PREINSTALL_DIR/install-im-desktop.sh" ]; then
  sudo bash "$DESKTOP_PREINSTALL_DIR/install-im-desktop.sh" "$WORK_DIR/rootfs" "$IM_DESKTOP_APP_BINARY"
  echo "  AgentNet IM Desktop 烤入 /usr/bin/agentnet-im-app + launcher"
else
  echo "  [FAIL] IM Desktop full client missing → set IM_DESKTOP_APP_BINARY or stage desktop-preinstall/usr/bin/agentnet-im-app" >&2
  echo "         build on 宇: clients/linux-desktop cargo build -p im-desktop-app --release" >&2
  exit 1
fi

echo "=== [3b/9] 安装 COSMIC 底座 + applet ==="
sudo install -D -m 755 "$COSMIC_COMP"  "$WORK_DIR/rootfs/usr/bin/cosmic-comp"
sudo install -D -m 755 "$COSMIC_PANEL" "$WORK_DIR/rootfs/usr/bin/cosmic-panel"
sudo install -D -m 755 "$COSMIC_BG"    "$WORK_DIR/rootfs/usr/bin/cosmic-bg"
sudo install -D -m 755 "$COSMIC_APPLET" "$WORK_DIR/rootfs/usr/bin/cosmic-applet-agentx"
# WP-D1.3b：agent 常驻右侧栏（layer-shell·开机自启常驻右侧）。缺则 build 失败（产品签名件）。
if [ -x "$COSMIC_SIDEBAR" ]; then
  sudo install -D -m 755 "$COSMIC_SIDEBAR" "$WORK_DIR/rootfs/usr/bin/cosmic-agentx-sidebar"
  # XDG autostart：cosmic-session 启动时自动拉起常驻侧栏。
  sudo install -D -m 644 /dev/stdin \
    "$WORK_DIR/rootfs/etc/xdg/autostart/cosmic-agentx-sidebar.desktop" <<'SIDEBARDESKTOP'
[Desktop Entry]
Type=Application
Name=AgentX 侧栏
Name[en]=AgentX Sidebar
Comment=AgentX agent 对话常驻侧栏
Exec=cosmic-agentx-sidebar
X-GNOME-Autostart-enabled=true
OnlyShowIn=COSMIC;
SIDEBARDESKTOP
  echo "  cosmic-agentx-sidebar 烤入 + XDG autostart"
else
  echo "  [FAIL] cosmic-agentx-sidebar 缺失（产品签名件·先 build cosmic-applet-agentx 出两 bin）→ $COSMIC_SIDEBAR" >&2
  exit 1
fi
# DRM master 兜底（SSH/无 VT ownership 时 cosmic-comp 直接 IOCTL_SET_MASTER 需 cap_sys_admin·
# 真物理 VT boot 经 seatd/logind 本可拿 master，此 setcap 为通用兜底·wm 验证配方）
sudo setcap cap_sys_admin+ep "$WORK_DIR/rootfs/usr/bin/cosmic-comp" 2>/dev/null || \
  echo "  [WARN] setcap cosmic-comp 失败（live 内 seatd 仍可经 VT 拿 master）" >&2
# applet .desktop（X-CosmicApplet=true·panel 据此发现）
if [ -e "$COSMIC_APPLET_DESKTOP" ]; then
  sudo install -D -m 644 "$COSMIC_APPLET_DESKTOP" \
    "$WORK_DIR/rootfs/usr/share/applications/net.agentnet.CosmicAppletAgentX.desktop"
  echo "  applet .desktop 烤入"
else echo "  [WARN] applet .desktop 缺失（panel 可能发现不到 applet）" >&2; fi

# FINAL 图 02：首启向导（配网 / SSH / 对话三卡 · done flag）
if [ -f "$DESKTOP_PREINSTALL_DIR/usr/local/bin/agentos-x-firstboot" ]; then
  sudo install -D -m 755 "$DESKTOP_PREINSTALL_DIR/usr/local/bin/agentos-x-firstboot" \
    "$WORK_DIR/rootfs/usr/local/bin/agentos-x-firstboot"
  if [ -f "$DESKTOP_PREINSTALL_DIR/etc/xdg/autostart/agentos-x-firstboot.desktop" ]; then
    sudo install -D -m 644 \
      "$DESKTOP_PREINSTALL_DIR/etc/xdg/autostart/agentos-x-firstboot.desktop" \
      "$WORK_DIR/rootfs/etc/xdg/autostart/agentos-x-firstboot.desktop"
  fi
  echo "  agentos-x-firstboot 烤入 + XDG autostart"
else
  echo "  [WARN] agentos-x-firstboot 脚本缺失" >&2
fi

# 特权助手 + sudoers（agentx 用户经 sudo -n 改网络/SSH；解决 agentx-api User=agentx 无写 /etc）
PRIV_HELPER_SRC="$SELF_DIR/privileged-settings.sh"
SUDOERS_SRC="$SELF_DIR/sudoers-agentos-x-settings"
if [ -f "$PRIV_HELPER_SRC" ]; then
  sudo install -D -m 755 "$PRIV_HELPER_SRC" \
    "$WORK_DIR/rootfs/usr/local/lib/agentos-x/privileged-settings"
  echo "  privileged-settings 烤入 /usr/local/lib/agentos-x/privileged-settings"
else
  echo "  [FAIL] privileged-settings.sh 缺失 → $PRIV_HELPER_SRC" >&2
  exit 1
fi
if [ -f "$SUDOERS_SRC" ]; then
  sudo install -D -m 440 "$SUDOERS_SRC" \
    "$WORK_DIR/rootfs/etc/sudoers.d/99-agentos-x-settings"
  # sudoers must be root:root 0440
  sudo chown root:root "$WORK_DIR/rootfs/etc/sudoers.d/99-agentos-x-settings" 2>/dev/null || true
  echo "  sudoers 99-agentos-x-settings 烤入"
else
  echo "  [FAIL] sudoers-agentos-x-settings 缺失" >&2
  exit 1
fi

# Brand continuous-knot → hicolor app icon（applet .desktop Icon=net.agentnet.CosmicAppletAgentX）
MARK_SRC=""
for cand in \
  "$SELF_DIR/../brand/desktop/mark-flat-512.png" \
  "$COSMIC_BUILD/cosmic-applet-agentx-src/data/icons/net.agentnet.CosmicAppletAgentX.png" \
  "$BUILD_DIR/apps/cosmic-applet-agentx/data/icons/net.agentnet.CosmicAppletAgentX.png"
do
  if [ -f "$cand" ]; then MARK_SRC="$cand"; break; fi
done
if [ -n "$MARK_SRC" ]; then
  sudo install -D -m 644 "$MARK_SRC" \
    "$WORK_DIR/rootfs/usr/share/icons/hicolor/512x512/apps/net.agentnet.CosmicAppletAgentX.png"
  sudo install -D -m 644 "$MARK_SRC" \
    "$WORK_DIR/rootfs/usr/share/pixmaps/net.agentnet.CosmicAppletAgentX.png"
  # also under brand path (MOTD already references)
  sudo mkdir -p "$WORK_DIR/rootfs/usr/share/agentos-x/brand/desktop"
  sudo install -D -m 644 "$MARK_SRC" \
    "$WORK_DIR/rootfs/usr/share/agentos-x/brand/desktop/mark-flat-512.png"
  echo "  brand mark-flat → hicolor + pixmaps + brand/desktop"
else
  echo "  [WARN] mark-flat-512.png 未找到，applet 品牌位可能空槽" >&2
fi

echo "=== [3c/9] 安装 COSMIC 自带应用 ==="
# WP-D1：核心桌面应用「必烤」——缺则 build 失败（不静默出残缺桌面）。
#   传统桌面为主需要：会话/设置守护/启动器/文件管理器/终端/设置中心。
# 附属应用保持 best-effort（app-library 应用网格 / greeter 登录·桌面 auto-login 可无 greeter）。
COSMIC_APPS_REQUIRED="cosmic-session cosmic-settings-daemon cosmic-launcher cosmic-files cosmic-term cosmic-settings"
COSMIC_APPS_OPTIONAL="cosmic-app-library cosmic-greeter"
COSMIC_APPS_PRESENT=""
COSMIC_APPS_MISSING_REQUIRED=""
install_cosmic_app() {
  local app="$1"
  local bin
  bin=$(find "$COSMIC_BUILD/$app/target/release" -maxdepth 1 -name "$app" -type f 2>/dev/null | head -1 || true)
  if [ -n "$bin" ] && [ -x "$bin" ]; then
    sudo install -D -m 755 "$bin" "$WORK_DIR/rootfs/usr/bin/$app"
    COSMIC_APPS_PRESENT="$COSMIC_APPS_PRESENT $app"
    echo "  [OK]   $app → /usr/bin/$app"
    return 0
  fi
  return 1
}
for app in $COSMIC_APPS_REQUIRED; do
  install_cosmic_app "$app" || COSMIC_APPS_MISSING_REQUIRED="$COSMIC_APPS_MISSING_REQUIRED $app"
done
for app in $COSMIC_APPS_OPTIONAL; do
  install_cosmic_app "$app" || echo "  [SKIP] $app 未 build（附属·桌面可不含·跳过）"
done
if [ -n "$COSMIC_APPS_MISSING_REQUIRED" ]; then
  echo "  [FAIL] 核心桌面应用缺失:$COSMIC_APPS_MISSING_REQUIRED" >&2
  echo "         这些是「传统桌面为主」必需件·缺了桌面不完整。" >&2
  echo "         先在 \$COSMIC_BUILD（=$COSMIC_BUILD）下 build 它们再重烤 ISO。" >&2
  exit 1
fi

echo "=== [3d/9] 安装 COSMIC 系统 applet（顶栏左/中/右三区 + Dock 必需）==="
# panel 要发现并加载托盘 applet，必须烤入对应 binary（/usr/bin）+ .desktop（/usr/share/applications）。
# 这些是顶栏托盘（网络/音量/蓝牙/电量/时间/工作区/通知/输入法/电源）+ Dock(app-list) 的必需件，
# 缺则 panel 上空有占位却没图标 → 桌面残缺。故全部「必烤」（缺则 [FAIL] + exit 1）。
#
# binary 名 vs 目录名差异：applet 目录多为 cosmic-applet-<x>（binary 同名），
#   但 cosmic-app-list 目录=cosmic-app-list、binary=cosmic-app-list（非 cosmic-applet-app-list）。
# 故：binary 用 find 在 cosmic-applets/target/release 按 binary 名找；
#     .desktop 用 glob 在各 applet data/ 下找 com.system76.*.desktop（net.agentnet.* 已在 [3b] 烤）。
COSMIC_APPLETS_SRC="$COSMIC_BUILD/cosmic-applets"
COSMIC_APPLETS_RELEASE="$COSMIC_APPLETS_SRC/target/release"
# 必装 binary 清单（顶栏托盘 + Dock 必需）
COSMIC_SYS_APPLETS="cosmic-app-list cosmic-applet-workspaces cosmic-applet-status-area cosmic-applet-input-sources cosmic-applet-network cosmic-applet-bluetooth cosmic-applet-audio cosmic-applet-battery cosmic-applet-notifications cosmic-applet-time cosmic-applet-power"
COSMIC_SYS_APPLETS_MISSING=""
for applet in $COSMIC_SYS_APPLETS; do
  bin=$(find "$COSMIC_APPLETS_RELEASE" -maxdepth 1 -name "$applet" -type f 2>/dev/null | head -1 || true)
  if [ -n "$bin" ] && [ -x "$bin" ]; then
    sudo install -D -m 755 "$bin" "$WORK_DIR/rootfs/usr/bin/$applet"
    echo "  [OK]   $applet binary → /usr/bin/$applet"
  else
    COSMIC_SYS_APPLETS_MISSING="$COSMIC_SYS_APPLETS_MISSING $applet"
    echo "  [FAIL] $applet binary 未在 $COSMIC_APPLETS_RELEASE 下找到" >&2
  fi
done
# .desktop（X-CosmicApplet=true·panel 据此发现）：在各 applet 子目录 data/ 下找 com.system76.*.desktop
COSMIC_APPLET_DESKTOPS=$(find "$COSMIC_APPLETS_SRC" -path "*/data/com.system76.*.desktop" -type f 2>/dev/null || true)
if [ -n "$COSMIC_APPLET_DESKTOPS" ]; then
  for desk in $COSMIC_APPLET_DESKTOPS; do
    sudo install -D -m 644 "$desk" "$WORK_DIR/rootfs/usr/share/applications/$(basename "$desk")"
    echo "  [OK]   $(basename "$desk") → /usr/share/applications/"
  done
else
  echo "  [FAIL] 未在 $COSMIC_APPLETS_SRC 各 applet data/ 下找到任何 com.system76.*.desktop" >&2
  COSMIC_SYS_APPLETS_MISSING="$COSMIC_SYS_APPLETS_MISSING (no-.desktop)"
fi
if [ -n "$COSMIC_SYS_APPLETS_MISSING" ]; then
  echo "  [FAIL] COSMIC 系统 applet 缺失:$COSMIC_SYS_APPLETS_MISSING" >&2
  echo "         这些是顶栏托盘 + Dock 必需件·缺则 panel 三区/托盘残缺。" >&2
  echo "         先在 \$COSMIC_BUILD/cosmic-applets（=$COSMIC_APPLETS_SRC）下 cargo build --release 全部 applet 再重烤。" >&2
  exit 1
fi

echo "=== [4/9] 嵌入式 PG runtime（自包含 bundle）→ $ROOTFS_PG_DIR ==="
sudo mkdir -p "$WORK_DIR/rootfs$ROOTFS_AGENTX_HOME"
if [ -n "$PG_RUNTIME" ]; then
  require_file "$PG_RUNTIME/usr/lib/postgresql/$PG_MAJOR/bin/initdb" "预组装 PG"
  sudo mkdir -p "$WORK_DIR/rootfs$ROOTFS_PG_DIR"
  sudo cp -a "$PG_RUNTIME/." "$WORK_DIR/rootfs$ROOTFS_PG_DIR/"
else
  sudo bash "$SELF_DIR/../embedded-pg/assemble_embedded_pg.sh" \
    "$WORK_DIR/rootfs$ROOTFS_AGENTX_HOME" "$PG_MAJOR"
fi

# AGPK mature-OS: official sample packages + catalog + preinstall catalog (Spec v2.1 P6)
echo "=== [4b] AGPK samples + catalog + preinstall-catalog → $ROOTFS_AGENTX_HOME/agpk ==="
AGPK_SAMPLES_SRC="${AGPK_SAMPLES_SRC:-$SELF_DIR/../agpk-samples}"
AGPK_CATALOG_SRC="${AGPK_CATALOG_SRC:-$SELF_DIR/../agpk-catalog}"
AGPK_PREINSTALL_SRC="${AGPK_PREINSTALL_SRC:-$SELF_DIR/../preinstall-catalog.json}"
sudo mkdir -p "$WORK_DIR/rootfs$ROOTFS_AGENTX_HOME/agpk/samples" \
  "$WORK_DIR/rootfs$ROOTFS_AGENTX_HOME/agpk/catalog.d"
if [ -d "$AGPK_SAMPLES_SRC" ]; then
  sudo cp -a "$AGPK_SAMPLES_SRC/." "$WORK_DIR/rootfs$ROOTFS_AGENTX_HOME/agpk/samples/"
fi
if [ -d "$AGPK_CATALOG_SRC" ]; then
  sudo cp -a "$AGPK_CATALOG_SRC/." "$WORK_DIR/rootfs$ROOTFS_AGENTX_HOME/agpk/catalog.d/"
fi
if [ -f "$AGPK_PREINSTALL_SRC" ]; then
  sudo cp -a "$AGPK_PREINSTALL_SRC" "$WORK_DIR/rootfs$ROOTFS_AGENTX_HOME/agpk/preinstall-catalog.json"
fi

echo "=== [5/9] COSMIC 会话启动脚本 + panel config ==="
sudo mkdir -p "$WORK_DIR/rootfs/usr/local/lib/agentx"
# panel config writer（加载 AgentX applet 到 top bar·plugins_center 必须 Some([...])）
sudo tee "$WORK_DIR/rootfs/usr/local/lib/agentx/setup-cosmic-panel.sh" >/dev/null <<'PANELEOF'
#!/bin/bash
# 为当前用户写 COSMIC panel 配置（宇真机验证通过的版本）：
#   顶栏 Panel：左翼=app-list/工作区，中央=AgentX applet，右翼=系统托盘（输入法/网络/蓝牙/音量/电量/通知/时间/电源）
#   底部 Dock：居中 app-list，圆角悬浮。
# cosmic-config：每 key 一文件，写到用户 ~/.config/cosmic。
set -e
CFG=${XDG_CONFIG_HOME:-$HOME/.config}/cosmic
rm -rf "$CFG/com.system76.CosmicPanel" "$CFG/com.system76.CosmicPanel.Panel" "$CFG/com.system76.CosmicPanel.Dock"
mkdir -p "$CFG/com.system76.CosmicPanel/v1" "$CFG/com.system76.CosmicPanel.Panel/v1" "$CFG/com.system76.CosmicPanel.Dock/v1"

# 两面板都登记
printf "%s" "[\"Panel\", \"Dock\"]" > "$CFG/com.system76.CosmicPanel/v1/entries"

# ── 顶栏 Panel ───────────────────────────────────────────────────────────────
P="$CFG/com.system76.CosmicPanel.Panel/v1"
printf "%s" "\"Panel\""      > "$P/name"
printf "%s" "Top"            > "$P/anchor"
printf "%s" "false"          > "$P/anchor_gap"
printf "%s" "Top"            > "$P/layer"
printf "%s" "OnDemand"       > "$P/keyboard_interactivity"
printf "%s" "L"              > "$P/size"
printf "%s" "All"            > "$P/output"
printf "%s" "ThemeDefault"   > "$P/background"
printf "%s" "Some([\"net.agentnet.CosmicAppletAgentX\"])" > "$P/plugins_center"
printf "%s" "Some(([\"com.system76.CosmicAppList\", \"com.system76.CosmicAppletWorkspaces\"], [\"com.system76.CosmicAppletStatusArea\", \"com.system76.CosmicAppletInputSources\", \"com.system76.CosmicAppletNetwork\", \"com.system76.CosmicAppletBluetooth\", \"com.system76.CosmicAppletAudio\", \"com.system76.CosmicAppletBattery\", \"com.system76.CosmicAppletNotifications\", \"com.system76.CosmicAppletTime\", \"com.system76.CosmicAppletPower\"]))" > "$P/plugins_wings"
printf "%s" "true"           > "$P/expand_to_edges"
printf "%s" "4"              > "$P/padding"
printf "%s" "4"              > "$P/spacing"
printf "%s" "true"           > "$P/exclusive_zone"
printf "%s" "None"           > "$P/autohide"
printf "%s" "0"              > "$P/border_radius"
printf "%s" "0"              > "$P/margin"
printf "%s" "1.0"            > "$P/opacity"

# ── 底部 Dock ────────────────────────────────────────────────────────────────
D="$CFG/com.system76.CosmicPanel.Dock/v1"
printf "%s" "\"Dock\""       > "$D/name"
printf "%s" "Bottom"         > "$D/anchor"
printf "%s" "true"           > "$D/anchor_gap"
printf "%s" "Top"            > "$D/layer"
printf "%s" "XL"             > "$D/size"
printf "%s" "All"            > "$D/output"
printf "%s" "ThemeDefault"   > "$D/background"
printf "%s" "OnDemand"       > "$D/keyboard_interactivity"
printf "%s" "Some([\"com.system76.CosmicAppList\"])" > "$D/plugins_center"
printf "%s" "None"           > "$D/plugins_wings"
printf "%s" "false"          > "$D/expand_to_edges"
printf "%s" "8"              > "$D/padding"
printf "%s" "8"              > "$D/spacing"
printf "%s" "true"           > "$D/exclusive_zone"
printf "%s" "None"           > "$D/autohide"
printf "%s" "16"             > "$D/border_radius"
printf "%s" "8"              > "$D/margin"
printf "%s" "0.9"            > "$D/opacity"
PANELEOF
sudo chmod 755 "$WORK_DIR/rootfs/usr/local/lib/agentx/setup-cosmic-panel.sh"

# ── 品牌资源（Brand Pack v1.0 · monorepo delivery/agentnet-brand-pack 投影）────────
BRAND_DIR="$SELF_DIR/../brand"
BRAND_ROOTFS="$WORK_DIR/rootfs/usr/share/agentos-x/brand"
sudo mkdir -p "$BRAND_ROOTFS/desktop" "$BRAND_ROOTFS/server"
if [[ -d "$BRAND_DIR/desktop" ]]; then
  sudo cp -a "$BRAND_DIR/desktop/." "$BRAND_ROOTFS/desktop/"
  echo "  桌面品牌资源 → /usr/share/agentos-x/brand/desktop/"
fi
if [[ -d "$BRAND_DIR/server" ]]; then
  sudo cp -a "$BRAND_DIR/server/." "$BRAND_ROOTFS/server/"
  echo "  服务器线条稿品牌资源 → /usr/share/agentos-x/brand/server/"
fi

# ── 壁纸：优先 Brand Pack 桌面壁纸；否则 ImageMagick 渐变兜底 ──────────────────
WALLPAPER_DIR="$WORK_DIR/rootfs/usr/share/backgrounds/agentos-x"
sudo mkdir -p "$WALLPAPER_DIR"
if [[ -f "$BRAND_DIR/desktop/wallpaper.png" ]]; then
  sudo cp "$BRAND_DIR/desktop/wallpaper.png" "$WALLPAPER_DIR/wallpaper.png"
  echo "  壁纸 Brand Pack → /usr/share/backgrounds/agentos-x/wallpaper.png"
elif command -v convert >/dev/null 2>&1; then
  sudo convert -size 2560x1440 gradient:'#1D1D1F-#0071E3' "$WALLPAPER_DIR/wallpaper.png"
  echo "  壁纸渐变 PNG 生成 → /usr/share/backgrounds/agentos-x/wallpaper.png"
else
  echo "  [FAIL] 无 Brand Pack 壁纸且 ImageMagick(convert) 未安装" >&2
  exit 1
fi
# install banner for live session / firstboot
if [[ -f "$BRAND_DIR/desktop/install-banner.png" ]]; then
  sudo cp "$BRAND_DIR/desktop/install-banner.png" "$WORK_DIR/rootfs/usr/share/agentos-x/install-banner.png"
fi
# MOTD / issue branding (Apple-like quiet product name)
sudo tee "$WORK_DIR/rootfs/etc/motd" >/dev/null <<'MOTD'
AgentOS X Desktop
AgentNet · Enterprise AI Agent Communication OS

SSH (product default · change after first login):
  ssh agentx@<this-host-ip>   password: agentx
  ssh root@<this-host-ip>     password: agentx
  service: enabled at boot (ssh.service)

Brand mark: /usr/share/agentos-x/brand/desktop/mark-flat-512.png
MOTD



# bg config writer（写 ~/.config/cosmic/com.system76.CosmicBackground·指向上面那张壁纸）
sudo tee "$WORK_DIR/rootfs/usr/local/lib/agentx/setup-cosmic-bg.sh" >/dev/null <<'BGEOF'
#!/bin/bash
# 为当前用户写 COSMIC 桌面壁纸配置（指向 build 时生成的渐变 PNG·替死黑）。
set -e
CFG=${XDG_CONFIG_HOME:-$HOME/.config}/cosmic
rm -rf "$CFG/com.system76.CosmicBackground"
mkdir -p "$CFG/com.system76.CosmicBackground/v1"
B="$CFG/com.system76.CosmicBackground/v1"
printf "%s" "true"    > "$B/same-on-all"
printf "%s" "[All]"   > "$B/backgrounds"
printf "%s" '(output: "all", source: Path("/usr/share/backgrounds/agentos-x/wallpaper.png"), filter_by_theme: false, rotation_frequency: 3600, filter_method: Lanczos, scaling_mode: Zoom, sampling_method: Alphanumeric)' > "$B/all"
BGEOF
sudo chmod 755 "$WORK_DIR/rootfs/usr/local/lib/agentx/setup-cosmic-bg.sh"

# COSMIC 会话启动脚本：默认手动 cosmic-comp 路径（systemd User= 下可靠）
# AGENTX_COSMIC_USE_SESSION=1 才尝试 cosmic-session。
sudo tee "$WORK_DIR/rootfs/usr/local/lib/agentx/start-cosmic-session.sh" >/dev/null <<'SESSIONEOF'
#!/bin/bash
# AgentOS X COSMIC desktop session — KMS on seat0/tty1
# Default path = manual compositor (reliable under systemd User= auto-login).
set -uo pipefail

LOGDIR="${AGENTX_COSMIC_LOGDIR:-/var/log/agentx-cosmic}"
mkdir -p "$LOGDIR" 2>/dev/null || LOGDIR=/tmp
LOG="$LOGDIR/session.log"
exec > >(tee -a "$LOG") 2>&1
echo "[cosmic] ===== start $(date -Is) pid=$$ uid=$(id -u) groups=$(id -Gn) ====="
echo "[cosmic] tty=$(tty 2>/dev/null || true) XDG_SESSION_ID=${XDG_SESSION_ID:-} XDG_VTNR=${XDG_VTNR:-}"

export HOME="${HOME:-/home/agentx}"
UID_NUM="$(id -u)"
export XDG_RUNTIME_DIR="${XDG_RUNTIME_DIR:-/run/user/${UID_NUM}}"
mkdir -p "$XDG_RUNTIME_DIR" "$HOME/.config" "$HOME/.local/share" "$HOME/.cache"
chmod 700 "$XDG_RUNTIME_DIR"
export XDG_CONFIG_HOME="${XDG_CONFIG_HOME:-$HOME/.config}"
export XDG_DATA_HOME="${XDG_DATA_HOME:-$HOME/.local/share}"
export XDG_CACHE_HOME="${XDG_CACHE_HOME:-$HOME/.cache}"
export XDG_DATA_DIRS="/usr/local/share:/usr/share${XDG_DATA_DIRS:+:$XDG_DATA_DIRS}"
export XDG_CURRENT_DESKTOP="${XDG_CURRENT_DESKTOP:-COSMIC}"
export XDG_SESSION_TYPE=wayland
export XDG_SESSION_CLASS=user
export XDG_SESSION_DESKTOP=COSMIC
export COSMIC_BACKEND="${COSMIC_BACKEND:-kms}"
export RUST_LOG="${RUST_LOG:-info}"
export WGPU_POWER_PREF="${WGPU_POWER_PREF:-low}"
export WGPU_BACKEND="${WGPU_BACKEND:-gl}"

if command -v chvt >/dev/null 2>&1; then
  chvt 1 2>/dev/null || true
fi

_wait_drm() {
  local i
  for i in $(seq 1 45); do
    if [ -e /dev/dri/card0 ] || [ -e /dev/dri/renderD128 ]; then
      echo "[cosmic] DRM ready (try=$i): $(ls -la /dev/dri 2>/dev/null | tr '\n' ' ')"
      return 0
    fi
    if [ "$i" = "1" ] || [ "$i" = "5" ] || [ "$i" = "15" ]; then
      modprobe virtio_gpu 2>/dev/null || true
      modprobe virtio-gpu 2>/dev/null || true
      modprobe drm 2>/dev/null || true
      udevadm settle --timeout=3 2>/dev/null || true
    fi
    sleep 1
  done
  echo "[cosmic] WARN: no /dev/dri after 45s"
  return 1
}
_wait_drm || true

if [ -z "${LIBSEAT_BACKEND:-}" ]; then
  if [ -n "${XDG_SESSION_ID:-}" ] || [ -S /run/systemd/private ]; then
    export LIBSEAT_BACKEND=logind
  else
    export LIBSEAT_BACKEND=seatd
  fi
fi
echo "[cosmic] LIBSEAT_BACKEND=$LIBSEAT_BACKEND COSMIC_BACKEND=$COSMIC_BACKEND"

_sw=0
[ -n "${AGENTX_FORCE_SW_RENDER:-}" ] && _sw=1
if [ ! -e /dev/dri/card0 ] && [ ! -e /dev/dri/renderD128 ]; then
  _sw=1
fi
if [ "$_sw" = 1 ]; then
  export LIBGL_ALWAYS_SOFTWARE=1
  export GALLIUM_DRIVER=llvmpipe
  export MESA_GL_VERSION_OVERRIDE=3.3
  export MESA_GLSL_VERSION_OVERRIDE=330
  export WGPU_BACKEND=gl
  for icd in /usr/share/vulkan/icd.d/lvp_icd*.json; do
    [ -f "$icd" ] && export VK_ICD_FILENAMES="$icd" && break
  done
  echo "[cosmic] software render enabled"
else
  unset LIBGL_ALWAYS_SOFTWARE GALLIUM_DRIVER MESA_GL_VERSION_OVERRIDE MESA_GLSL_VERSION_OVERRIDE || true
  if [ -f /usr/share/vulkan/icd.d/virtio_icd.x86_64.json ]; then
    export VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/virtio_icd.x86_64.json
  fi
  echo "[cosmic] hardware/virtio GL path"
fi

if [ -z "${DBUS_SESSION_BUS_ADDRESS:-}" ] && command -v dbus-launch >/dev/null 2>&1; then
  eval "$(dbus-launch --sh-syntax 2>/dev/null)" || true
fi

if [ -x /usr/local/lib/agentx/setup-cosmic-panel.sh ]; then
  bash /usr/local/lib/agentx/setup-cosmic-panel.sh || true
fi
if [ -x /usr/local/lib/agentx/setup-cosmic-bg.sh ]; then
  bash /usr/local/lib/agentx/setup-cosmic-bg.sh || true
fi

# cosmic-session needs full user systemd — OFF by default (was exit 101 under auto-login)
if [ "${AGENTX_COSMIC_USE_SESSION:-0}" = "1" ] \
   && command -v cosmic-session >/dev/null 2>&1 \
   && [ -z "${AGENTX_COSMIC_MANUAL:-}" ]; then
  echo "[cosmic] trying cosmic-session"
  exec cosmic-session
fi

echo "[cosmic] manual path: cosmic-comp + bg + panel"

if command -v cosmic-notifications >/dev/null 2>&1; then
  cosmic-notifications >"$LOGDIR/cosmic-notifications.log" 2>&1 &
fi
if command -v cosmic-settings-daemon >/dev/null 2>&1; then
  cosmic-settings-daemon >"$LOGDIR/cosmic-settings-daemon.log" 2>&1 &
fi
systemctl --user start pipewire.socket pipewire pipewire-pulse wireplumber 2>/dev/null || true

if [ ! -x /usr/bin/cosmic-comp ]; then
  echo "[cosmic] FATAL: /usr/bin/cosmic-comp missing" >&2
  exit 1
fi

/usr/bin/cosmic-comp >"$LOGDIR/cosmic-comp.log" 2>&1 &
COMP=$!
echo "[cosmic] cosmic-comp pid=$COMP"

WAYLAND_SOCK=""
for i in $(seq 1 30); do
  if ! kill -0 "$COMP" 2>/dev/null; then
    echo "[cosmic] FATAL: cosmic-comp exited early"
    tail -n 80 "$LOGDIR/cosmic-comp.log" 2>/dev/null || true
    wait "$COMP" || true
    exit 1
  fi
  for cand in "$XDG_RUNTIME_DIR"/wayland-?; do
    if [ -S "$cand" ]; then
      WAYLAND_SOCK="$cand"
      break
    fi
  done
  [ -n "$WAYLAND_SOCK" ] && break
  sleep 1
done

if [ -z "$WAYLAND_SOCK" ]; then
  echo "[cosmic] FATAL: no wayland socket after 30s"
  tail -n 80 "$LOGDIR/cosmic-comp.log" 2>/dev/null || true
  kill "$COMP" 2>/dev/null || true
  wait "$COMP" 2>/dev/null || true
  exit 1
fi

export WAYLAND_DISPLAY
WAYLAND_DISPLAY="$(basename "$WAYLAND_SOCK")"
echo "[cosmic] WAYLAND_DISPLAY=$WAYLAND_DISPLAY sock=$WAYLAND_SOCK"

if [ -x /usr/bin/cosmic-bg ]; then
  /usr/bin/cosmic-bg >"$LOGDIR/cosmic-bg.log" 2>&1 &
fi
sleep 1
if [ -x /usr/bin/cosmic-panel ]; then
  /usr/bin/cosmic-panel >"$LOGDIR/cosmic-panel.log" 2>&1 &
fi
if [ -x /usr/bin/cosmic-agentx-sidebar ]; then
  /usr/bin/cosmic-agentx-sidebar >"$LOGDIR/cosmic-agentx-sidebar.log" 2>&1 &
fi
# Applet in panel via setup-cosmic-panel; also ensure agentx applet process if standalone
if [ -x /usr/bin/cosmic-applet-agentx ]; then
  /usr/bin/cosmic-applet-agentx >"$LOGDIR/cosmic-applet-agentx.log" 2>&1 &
fi

echo "[cosmic] session up — waiting on cosmic-comp"
wait "$COMP"
rc=$?
echo "[cosmic] cosmic-comp exited rc=$rc"
exit "$rc"
SESSIONEOF
sudo chmod 755 "$WORK_DIR/rootfs/usr/local/lib/agentx/start-cosmic-session.sh"

# DRM wait + failure recovery helpers
sudo tee "$WORK_DIR/rootfs/usr/local/lib/agentx/wait-drm.sh" >/dev/null <<'WAITDRMEOF'
#!/bin/bash
set -uo pipefail
for i in $(seq 1 45); do
  if [ -e /dev/dri/card0 ] || [ -e /dev/dri/renderD128 ]; then
    exit 0
  fi
  modprobe virtio_gpu 2>/dev/null || true
  udevadm settle --timeout=2 2>/dev/null || true
  sleep 1
done
echo "[wait-drm] WARN: no DRM nodes" >&2
exit 0
WAITDRMEOF
sudo chmod 755 "$WORK_DIR/rootfs/usr/local/lib/agentx/wait-drm.sh"

sudo tee "$WORK_DIR/rootfs/usr/local/lib/agentx/cosmic-session-failed.sh" >/dev/null <<'FAILEOF'
#!/bin/bash
set -uo pipefail
LOG=/var/log/agentx-cosmic/failure.log
mkdir -p /var/log/agentx-cosmic 2>/dev/null || true
{
  echo "[cosmic-failed] $(date -Is) RESULT=${SERVICE_RESULT:-?} EXIT=${EXIT_CODE:-?}"
} >>"$LOG" 2>&1
if systemctl is-failed --quiet agentx-cosmic.service 2>/dev/null; then
  systemctl unmask getty@tty1.service 2>/dev/null || true
  systemctl enable getty@tty1.service 2>/dev/null || true
  systemctl start getty@tty1.service 2>/dev/null || true
fi
exit 0
FAILEOF
sudo chmod 755 "$WORK_DIR/rootfs/usr/local/lib/agentx/cosmic-session-failed.sh"

# PAM for seat
sudo tee "$WORK_DIR/rootfs/etc/pam.d/agentx-cosmic" >/dev/null <<'PAMEOF'
#%PAM-1.0
auth     sufficient pam_permit.so
account  sufficient pam_permit.so
password sufficient pam_permit.so
session  required   pam_unix.so nullok
session  optional   pam_systemd.so
PAMEOF

echo "  会话启动脚本 + panel config + DRM wait 烤入"

echo "=== [5b/9] pg-init.sh（自包含 bundle·与 pg_embedded.rs 咬合）==="
sudo tee "$WORK_DIR/rootfs/usr/local/lib/agentx/pg-init.sh" >/dev/null <<'PGINIT_EOF'
#!/usr/bin/env bash
set -euo pipefail
AGENTX_HOME="${AGENTX_HOME:-/opt/agentx}"
PG_DATA="$AGENTX_HOME/pg/data"
PG_MARKER="$AGENTX_HOME/pg/.initialized"
PG_ROOT="${AGENTX_HOME}/runtime/pg"
PG_BIN=""
for d in "$PG_ROOT"/usr/lib/postgresql/*/bin; do [[ -x "$d/postgres" ]] && PG_BIN="$d"; done
[[ -n "$PG_BIN" ]] || { echo "[pg-init] ERR: 找不到嵌入式 PG bin" >&2; exit 1; }
PG_PKGLIB="$(dirname "$PG_BIN")/lib"
export LD_LIBRARY_PATH="$PG_ROOT/runtimelibs:$PG_PKGLIB${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
[[ -f "$PG_MARKER" ]] && { echo "[pg-init] 已初始化，跳过"; exit 0; }
echo "[pg-init] initdb $PG_DATA..."
mkdir -p "$PG_DATA"
"$PG_BIN/initdb" -D "$PG_DATA" --username=postgres --encoding=UTF8 --locale=C --auth=trust
PG_SOCKET_DIR="$(dirname "$PG_DATA")/sock"; mkdir -p "$PG_SOCKET_DIR"
"$PG_BIN/pg_ctl" start -w -t 30 -D "$PG_DATA" -o "-c listen_addresses='' -c unix_socket_directories=$PG_SOCKET_DIR"
"$PG_BIN/createdb" -h "$PG_SOCKET_DIR" -U postgres agentx_mem    2>/dev/null || true
"$PG_BIN/createdb" -h "$PG_SOCKET_DIR" -U postgres agentx_office 2>/dev/null || true
"$PG_BIN/pg_ctl" stop -m fast -D "$PG_DATA"
touch "$PG_MARKER"; echo "[pg-init] 完成"
PGINIT_EOF
sudo chmod 755 "$WORK_DIR/rootfs/usr/local/lib/agentx/pg-init.sh"

# 装盘器 + autoinstall 守卫
sudo install -D -m 755 "$SELF_DIR/install-to-disk.sh" \
  "$WORK_DIR/rootfs/usr/local/lib/agentx/install-to-disk.sh"
sudo tee "$WORK_DIR/rootfs/usr/local/lib/agentx/autoinstall-guard.sh" >/dev/null <<'AIEOF'
#!/usr/bin/env bash
set -uo pipefail
CMDLINE="$(cat /proc/cmdline 2>/dev/null || true)"; DISK=""
for tok in $CMDLINE; do case "$tok" in agentx.autoinstall=*) DISK="${tok#agentx.autoinstall=}";; esac; done
[[ -z "$DISK" ]] && exit 0
echo "[autoinstall] 装盘 → ${DISK}"
if /usr/local/lib/agentx/install-to-disk.sh "$DISK"; then
  echo "[autoinstall] 成功·3s 后 poweroff（移除 ISO 从磁盘启动）"; sleep 3; systemctl poweroff
else echo "[autoinstall][ERR] 失败·保留 live 排查"; fi
AIEOF
sudo chmod 755 "$WORK_DIR/rootfs/usr/local/lib/agentx/autoinstall-guard.sh"

echo "=== [6/9] systemd units ==="
UNIT_DST="$WORK_DIR/rootfs/etc/systemd/system"
sudo mkdir -p "$UNIT_DST"
# agentx-pg-init
sudo tee "$UNIT_DST/agentx-pg-init.service" >/dev/null <<'EOF'
[Unit]
Description=AgentOS X embedded PG init (idempotent)
After=local-fs.target
Before=agentx-daemon.service office-suite-api.service
[Service]
Type=oneshot
RemainAfterExit=yes
Environment=AGENTX_HOME=/opt/agentx
User=agentx
Group=agentx
ExecStart=/usr/local/lib/agentx/pg-init.sh
StandardOutput=journal+console
StandardError=journal+console
[Install]
WantedBy=multi-user.target
EOF
# agentx-firewall（nftables·loopback 服务保护·最小放行）
sudo tee "$UNIT_DST/agentx-firewall.service" >/dev/null <<'EOF'
[Unit]
Description=AgentOS X firewall (nftables baseline)
After=network-pre.target
Before=network.target
[Service]
Type=oneshot
RemainAfterExit=yes
ExecStart=/usr/sbin/nft -f /etc/agentx/nftables.conf
ExecStartPost=/bin/sh -c 'true'
[Install]
WantedBy=multi-user.target
EOF
# agentx-daemon
sudo tee "$UNIT_DST/agentx-daemon.service" >/dev/null <<'EOF'
[Unit]
Description=AgentOS X agent self-driving daemon (desktop)
After=network-online.target agentx-pg-init.service
Wants=network-online.target
[Service]
Type=simple
User=agentx
Group=agentx
Environment=AGENTX_HOME=/opt/agentx
Environment=AGENTX_NETWORK_BACKEND=network_manager
# AGIN / 树根身份：公网走 api.agentnet.ink/identity（www 营销站无 jwks）
Environment=ROOT_IDENTITY_URL=https://api.agentnet.ink/identity
# Office 权益 facts 基址（ROOT_ENTITLEMENT）；与 IM/API 同出口
Environment=AGENTX_TREE_ROOT_BASE=https://api.agentnet.ink
# 主账号登录 IM account-login（im.aiagentnet.cloud DNS 已废）
Environment=AGENTX_IM_API_BASE=https://api.agentnet.ink
Environment=AGENTX_PERMISSION_PROFILE=operator_full
Environment=AGENTX_OPERATOR_ALLOWED_TOOLS=*
# EOS 产品已退役：不再烤入死域 eos-gating.aiagentnet.cloud
Environment=AX_ORG_ID=
Environment=OFFICE_INSTANCE_FINGERPRINT_HASH=
Environment=AGPK_SHARE_SOURCES_URL=https://api.agentnet.ink/share/v1/agpk/sources
EnvironmentFile=-/etc/agentx/eos.env
EnvironmentFile=-/etc/agentx/market.env
EnvironmentFile=-/etc/agentx/root.env
ExecStart=/usr/local/bin/agentx run --foreground --restart-policy on_failure
Restart=always
RestartSec=3
[Install]
WantedBy=multi-user.target
EOF
# agentx-api（applet IPC·127.0.0.1:18086）
sudo tee "$UNIT_DST/agentx-api.service" >/dev/null <<'EOF'
[Unit]
Description=AgentOS X agentx-api (applet chat IPC·loopback)
After=agentx-daemon.service
Wants=agentx-daemon.service
[Service]
Type=simple
User=agentx
Group=agentx
Environment=AGENTX_HOME=/opt/agentx
# 代码读 AGENTX_API_BIND_ADDR；兼容旧名一并写
Environment=AGENTX_API_BIND_ADDR=127.0.0.1:18086
Environment=AGENTX_API_BIND=127.0.0.1:18086
# Desktop 默认 NetworkManager（与 NM 托盘一致；apply 经 privileged-settings 提权）
Environment=AGENTX_NETWORK_BACKEND=network_manager
Environment=AGENTX_TREE_ROOT_BASE=https://api.agentnet.ink
Environment=AGENTX_IM_API_BASE=https://api.agentnet.ink
Environment=ROOT_IDENTITY_URL=https://api.agentnet.ink/identity
Environment=AGPK_SHARE_SOURCES_URL=https://api.agentnet.ink/share/v1/agpk/sources
EnvironmentFile=-/etc/agentx/eos.env
EnvironmentFile=-/etc/agentx/market.env
EnvironmentFile=-/etc/agentx/root.env
ExecStart=/usr/local/bin/agentx-api
Restart=on-failure
RestartSec=3
[Install]
WantedBy=multi-user.target
EOF
# office-suite-api
sudo tee "$UNIT_DST/office-suite-api.service" >/dev/null <<'EOF'
[Unit]
Description=AgentOS X office suite local API (desktop)
After=agentx-daemon.service agentx-pg-init.service
Wants=agentx-daemon.service
[Service]
Type=simple
User=agentx
Group=agentx
Environment=AGENTX_HOME=/opt/agentx
Environment=OFFICE_SUITE_API_BIND=127.0.0.1:18200
Environment=OFFICE_SUITE_API_BIND_ADDR=127.0.0.1:18200
Environment=DATABASE_URL=postgresql://postgres@/agentx_office?host=/opt/agentx/pg/sock
Environment=AGENTX_TREE_ROOT_BASE=https://api.agentnet.ink
Environment=AGENTX_IM_API_BASE=https://api.agentnet.ink
EnvironmentFile=-/etc/agentx/eos.env
EnvironmentFile=-/etc/agentx/root.env
ExecStart=/usr/local/bin/office-suite-api
Restart=on-failure
RestartSec=5
[Install]
WantedBy=multi-user.target
EOF
# A-1 forge-api（本机 127.0.0.1:18120·未烤入二进制时 unit 存在但不启用）
sudo tee "$UNIT_DST/forge-api.service" >/dev/null <<'EOF'
[Unit]
Description=AgentNet Forge V2 API (loopback)
After=agentx-pg-init.service
Wants=agentx-pg-init.service
ConditionPathExists=/usr/local/bin/forge-api
[Service]
Type=simple
User=agentx
Group=agentx
Environment=FORGE_API_BIND=127.0.0.1:18120
Environment=FORGE_API_DATABASE_URL=postgresql://postgres@/agentx_forge?host=/opt/agentx/pg/sock
EnvironmentFile=-/etc/agentx/forge.env
ExecStart=/usr/local/bin/forge-api
Restart=on-failure
RestartSec=5
[Install]
WantedBy=multi-user.target
EOF
# A-2 forgejo（未烤入二进制时 unit 存在但不启用）
sudo tee "$UNIT_DST/forgejo.service" >/dev/null <<'EOF'
[Unit]
Description=AgentNet Forgejo code repository (loopback)
After=network-online.target
Wants=network-online.target
ConditionPathExists=/usr/local/bin/forgejo
[Service]
Type=simple
User=agentx
Group=agentx
Environment=FORGEJO_WORK_DIR=/opt/agentx/forgejo
Environment=FORGEJO_CUSTOM=/opt/agentx/forgejo/custom
EnvironmentFile=-/etc/agentx/forgejo.env
ExecStart=/usr/local/bin/forgejo web
Restart=on-failure
RestartSec=5
[Install]
WantedBy=multi-user.target
EOF
# C-6：USB 可移动存储自动挂载单元（udev 触发·systemd-mount 挂到 /media/<label>）
sudo tee "$UNIT_DST/agentx-usb-mount@.service" >/dev/null <<'EOF'
[Unit]
Description=AgentOS X USB automount for /dev/%i
BindsTo=dev-%i.device
After=dev-%i.device

[Service]
Type=oneshot
RemainAfterExit=yes
ExecStart=/bin/sh -c 'LABEL=$(/sbin/blkid -s LABEL -o value /dev/%i || true); TARGET="/media/${LABEL:-%i}"; /bin/mkdir -p "$TARGET" && /usr/bin/systemd-mount --no-block --options=nodev,nosuid --discover /dev/%i "$TARGET"'
ExecStop=/bin/sh -c 'LABEL=$(/sbin/blkid -s LABEL -o value /dev/%i || true); TARGET="/media/${LABEL:-%i}"; /usr/bin/systemd-umount "$TARGET" || true; /bin/rmdir "$TARGET" 2>/dev/null || true'
EOF
sudo install -D -m 644 "$SELF_DIR/udev/99-agentx-usb-automount.rules" \
  "$WORK_DIR/rootfs/etc/udev/rules.d/99-agentx-usb-automount.rules"
echo "  USB 自动挂载 udev rule + systemd unit 烤入"
# OS 系统维生闭环（与 server 同语义 · timer 备份 + daemon 内周期）
if [[ -f "$SELF_DIR/systemd/agentx-housekeep.service" ]]; then
  sudo install -D -m 644 "$SELF_DIR/systemd/agentx-housekeep.service" \
    "$UNIT_DST/agentx-housekeep.service"
  sudo install -D -m 644 "$SELF_DIR/systemd/agentx-housekeep.timer" \
    "$UNIT_DST/agentx-housekeep.timer"
  echo "  agentx-housekeep.service + .timer 烤入"
fi
# agentx-cosmic（桌面会话·graphical.target·tty1 · 不依赖 agentx-daemon）
sudo tee "$UNIT_DST/agentx-cosmic.service" >/dev/null <<'EOF'
[Unit]
Description=AgentOS X COSMIC desktop session (auto-login seat0/tty1)
After=systemd-user-sessions.service systemd-logind.service seatd.service dbus.service local-fs.target
Wants=seatd.service systemd-logind.service dbus.service
Conflicts=getty@tty1.service
After=getty@tty1.service
ConditionPathExists=/usr/local/lib/agentx/start-cosmic-session.sh

[Service]
Type=simple
User=agentx
Group=agentx
SupplementaryGroups=video render input seat tty
PAMName=agentx-cosmic
TTYPath=/dev/tty1
TTYReset=yes
TTYVHangup=yes
TTYVTDisallocate=yes
WorkingDirectory=/home/agentx
Environment=HOME=/home/agentx
Environment=XDG_RUNTIME_DIR=/run/user/1000
Environment=XDG_SESSION_TYPE=wayland
Environment=XDG_SESSION_CLASS=user
Environment=XDG_SESSION_DESKTOP=COSMIC
Environment=XDG_CURRENT_DESKTOP=COSMIC
Environment=LIBSEAT_BACKEND=logind
Environment=COSMIC_BACKEND=kms
Environment=WGPU_BACKEND=gl
Environment=RUST_LOG=info
Environment=AGENTX_COSMIC_MANUAL=1
Environment=AGENTX_COSMIC_USE_SESSION=0
Environment=AGENTX_COSMIC_LOGDIR=/var/log/agentx-cosmic
# + prefix = run pre as root even with User=agentx
ExecStartPre=+/usr/local/lib/agentx/wait-drm.sh
ExecStartPre=+/bin/mkdir -p /run/user/1000 /var/log/agentx-cosmic
ExecStartPre=+/bin/chown agentx:agentx /run/user/1000 /var/log/agentx-cosmic
ExecStartPre=+/bin/chmod 700 /run/user/1000
ExecStart=/usr/bin/dbus-run-session -- /usr/local/lib/agentx/start-cosmic-session.sh
ExecStopPost=-/usr/local/lib/agentx/cosmic-session-failed.sh
Restart=on-failure
RestartSec=2
StartLimitIntervalSec=120
StartLimitBurst=30
KillMode=control-group
TimeoutStopSec=15
StandardOutput=journal
StandardError=journal
UtmpMode=user
UtmpIdentifier=tty1

[Install]
WantedBy=graphical.target
EOF

# autoinstall unit
sudo tee "$UNIT_DST/agentx-autoinstall.service" >/dev/null <<'EOF'
[Unit]
Description=AgentOS X autoinstall (cmdline agentx.autoinstall·else no-op)
DefaultDependencies=no
After=systemd-udev-settle.service local-fs.target
Wants=systemd-udev-settle.service
Before=agentx-pg-init.service agentx-daemon.service
ConditionKernelCommandLine=agentx.autoinstall
[Service]
Type=oneshot
ExecStart=/usr/local/lib/agentx/autoinstall-guard.sh
StandardOutput=journal+console
StandardError=journal+console
[Install]
WantedBy=multi-user.target
EOF

# nftables baseline（loopback 全通·in 默认 drop 放行 established+ssh）
sudo mkdir -p "$WORK_DIR/rootfs/etc/agentx"
sudo tee "$WORK_DIR/rootfs/etc/agentx/nftables.conf" >/dev/null <<'EOF'
table inet filter {
  chain input {
    type filter hook input priority 0; policy drop;
    iif "lo" accept
    ct state established,related accept
    tcp dport 22 accept
    ip protocol icmp accept
    ip6 nexthdr icmpv6 accept
  }
  chain forward { type filter hook forward priority 0; policy drop; }
  chain output  { type filter hook output  priority 0; policy accept; }
}
EOF

echo "=== [6b/9] 创建用户 + enable services + graphical.target ==="
sudo mount --bind /proc "$WORK_DIR/rootfs/proc"
sudo mount --bind /sys  "$WORK_DIR/rootfs/sys"
sudo mount --bind /dev  "$WORK_DIR/rootfs/dev"
sudo chroot "$WORK_DIR/rootfs" /bin/sh -eux -c '
  # 服务账户 agentx（daemon/office-api·也是桌面会话用户·uid 1000）
  # seat 组必须在 useradd 之前创建（useradd -G seat 需组存在）
  getent group seat  >/dev/null || groupadd -r seat
  getent group  agentx >/dev/null || groupadd -g 1000 agentx
  getent passwd agentx >/dev/null || \
    useradd -u 1000 -g agentx -m -d /home/agentx -s /bin/bash \
            -G video,render,input,seat,tty,sudo -c "AgentOS X" agentx
  # ── SSH 产品铁律（kent 真机验收）：装完即可远程 · 固定账号密码 · 禁止「空密码/禁 root 密码」坑用户 ──
  # 默认（公开写进装机横幅 / 运维文档）：
  #   用户 agentx  密码 agentx
  #   用户 root    密码 agentx
  #   SSH 开机自启 · 密码登录开 · root 可用密码（内网首装/救援）
  echo "root:agentx" | chpasswd
  echo "agentx:agentx" | chpasswd
  usermod -U root || true
  usermod -U agentx || true
  # 覆盖 Ubuntu 默认 prohibit-password / 未 enable sshd（printf 避免 chroot -c 嵌套引号炸）
  mkdir -p /etc/ssh/sshd_config.d
  printf "%s\n" \
    "# AgentOS X Desktop · product remote access" \
    "PasswordAuthentication yes" \
    "KbdInteractiveAuthentication yes" \
    "PermitRootLogin yes" \
    "PubkeyAuthentication yes" \
    "UsePAM yes" \
    > /etc/ssh/sshd_config.d/99-agentos-x-ssh.conf
  chmod 644 /etc/ssh/sshd_config.d/99-agentos-x-ssh.conf
  # Debian/Ubuntu 单元名多为 ssh.service
  systemctl enable ssh.service 2>/dev/null || systemctl enable sshd.service 2>/dev/null || true
  mkdir -p /opt/agentx /opt/agentx/run /opt/agentx/pg /home/agentx
  chown -R agentx:agentx /opt/agentx /home/agentx

  # enable services
  # 网络：桌面用 NetworkManager（WiFi/网络托盘 applet 后端·cosmic-applet-network 依赖它）。
  #   与 systemd-networkd 二选一——同时跑两者抢同一网卡会冲突，故 NetworkManager 全面接管，
  #   禁用 systemd-networkd（及 [6c/9] 的 .network DHCP 文件由 NM 自带 DHCP 取代）。
  systemctl disable systemd-networkd.service || true
  systemctl enable  NetworkManager.service   || true
  systemctl enable systemd-resolved.service  || true
  systemctl enable systemd-timesyncd.service || true
  # 蓝牙托盘后端（cosmic-applet-bluetooth 依赖 bluetooth.service / bluez）
  systemctl enable bluetooth.service         || true
  # 音量托盘后端 pipewire/pipewire-pulse/wireplumber 是 user 服务（--user），
  #   COSMIC 桌面会话内由用户 systemd 自起，无需在 system 层 enable。
  systemctl enable seatd.service             || true
  systemctl enable agentx-pg-init.service
  # 桌面默认：agentx-firewall 空策略 = input drop，会干掉 SSH:22。
  # 产品要求装完即可远程 → Desktop 不默认拉起 deny-all 防火墙；要收紧用设置页/CLI 再 apply。
  systemctl disable agentx-firewall.service 2>/dev/null || true
  systemctl mask agentx-firewall.service 2>/dev/null || true
  systemctl enable agentx-daemon.service
  systemctl enable agentx-api.service        || true
  systemctl enable office-suite-api.service  || true
  systemctl enable agentx-housekeep.timer    || true
  # A-1/A-2：forge-api / forgejo 若二进制存在则启用（ConditionPathExists 兜底）
  systemctl enable forge-api.service         || true
  systemctl enable forgejo.service           || true
  systemctl enable agentx-cosmic.service
  # SSH：产品默认远程入口（与上面 sshd_config.d 配套）
  systemctl enable ssh.service 2>/dev/null || systemctl enable sshd.service 2>/dev/null || true

  # 桌面：default.target = graphical.target
  systemctl set-default graphical.target
  # 禁 getty@tty1（agentx-cosmic 独占 tty1 出 scanout）
  systemctl disable getty@tty1.service || true
  systemctl enable getty@ttyS0.service || true
'
for m in dev sys proc; do sudo umount -lf "$WORK_DIR/rootfs/$m" 2>/dev/null || true; done

echo "=== [6b2/9] 中文输入法 fcitx5 环境 + 自启 + whisper 模型目录 ==="
# 输入法（Desktop only）：Wayland/X11 IM 模块 + fcitx5 用户自启
sudo mkdir -p "$WORK_DIR/rootfs/etc/environment.d" \
  "$WORK_DIR/rootfs/etc/xdg/autostart" \
  "$WORK_DIR/rootfs/opt/agentx/models/whisper" \
  "$WORK_DIR/rootfs/opt/agentx/bin"
sudo tee "$WORK_DIR/rootfs/etc/environment.d/99-agentos-fcitx5.conf" >/dev/null <<'EOF'
GTK_IM_MODULE=fcitx
QT_IM_MODULE=fcitx
XMODIFIERS=@im=fcitx
SDL_IM_MODULE=fcitx
EOF
sudo tee "$WORK_DIR/rootfs/etc/xdg/autostart/fcitx5.desktop" >/dev/null <<'EOF'
[Desktop Entry]
Name=Fcitx 5
Comment=AgentOS X Chinese input method
Exec=fcitx5 -d
Icon=fcitx
Terminal=false
Type=Application
Categories=System;Utility;
X-GNOME-AutoRestart=true
X-GNOME-Autostart-Notify=false
EOF
# 默认输入法配置提示（用户可再在托盘切换）
sudo tee "$WORK_DIR/rootfs/etc/profile.d/agentos-ime.sh" >/dev/null <<'EOF'
# AgentOS X Desktop IME
export GTK_IM_MODULE="${GTK_IM_MODULE:-fcitx}"
export QT_IM_MODULE="${QT_IM_MODULE:-fcitx}"
export XMODIFIERS="${XMODIFIERS:-@im=fcitx}"
EOF
sudo chmod 644 "$WORK_DIR/rootfs/etc/profile.d/agentos-ime.sh"
sudo chmod 755 "$WORK_DIR/rootfs/opt/agentx/models/whisper"

# NM out-of-box ethernet: Ubuntu leaves en* unmanaged via 10-globally-managed-devices.conf
sudo mkdir -p "$WORK_DIR/rootfs/etc/NetworkManager/conf.d"
sudo tee "$WORK_DIR/rootfs/etc/NetworkManager/conf.d/10-agentos-managed-ethernet.conf" >/dev/null <<'NMEOF'
[keyfile]
unmanaged-devices=
[ifupdown]
managed=true
[connection]
autoconnect=true
autoconnect-retries=0
ipv4.method=auto
ipv4.dns-priority=100
NMEOF
# neutralize distro unmanaged ethernet default if present
if [ -f "$WORK_DIR/rootfs/usr/lib/NetworkManager/conf.d/10-globally-managed-devices.conf" ]; then
  sudo tee "$WORK_DIR/rootfs/etc/NetworkManager/conf.d/10-globally-managed-devices.conf" >/dev/null <<'NMEOF'
# AgentOS X: override distro — manage all ethernet for DHCP OOB
[keyfile]
unmanaged-devices=
NMEOF
fi

echo "=== [6c/9] 默认 DHCP 网络（NetworkManager 接管）+ NTP + 横幅 ==="
# 网络已由 NetworkManager 全面接管（[6b/9] 启用 NM·禁用 systemd-networkd）：
#   NM 自带 DHCP·有线插上即连·WiFi 经 cosmic-applet-network 选网。
#   不再写 systemd-networkd 的 .network（networkd 已禁·该文件不会生效），避免双管网卡冲突。
sudo tee "$WORK_DIR/rootfs/etc/systemd/timesyncd.conf" >/dev/null <<'EOF'
[Time]
NTP=ntp.aliyun.com cn.pool.ntp.org
FallbackNTP=pool.ntp.org time.cloudflare.com
EOF

echo "=== [6d/9] OTA + office license 公钥 ==="
sudo mkdir -p "$WORK_DIR/rootfs/etc/agentx/ota" "$WORK_DIR/rootfs/etc/agentx/office"
sudo tee "$WORK_DIR/rootfs/etc/agentx/ota/pubkeys.ed25519" >/dev/null <<'EOF'
# key_id=ota-2026-06
slk2MgMQOLjV0655uME4sndOE3xw2QW0OPT95BS53hk=
EOF
OFFICE_LICENSE_PUBKEYS_FILE="${OFFICE_LICENSE_PUBKEYS_FILE:-$SELF_DIR/../os-image-iso/office_license_pubkeys.json}"
if [ -f "$OFFICE_LICENSE_PUBKEYS_FILE" ]; then
  sudo install -D -m 644 "$OFFICE_LICENSE_PUBKEYS_FILE" \
    "$WORK_DIR/rootfs/etc/agentx/office/license_pubkeys.json"
else
  echo '{ "keys": [] }' | sudo tee "$WORK_DIR/rootfs/etc/agentx/office/license_pubkeys.json" >/dev/null
fi

# A-17：share 应用市场 + AGPK 公网软件源（出厂默认 · 可被环境覆盖）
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

sudo tee "$WORK_DIR/rootfs/etc/agentx/market.env" >/dev/null <<'EOF'
# AgentOS X 默认从 AgentNet share 发现可装 AGPK 软件源（只元数据；包从登记的下载源拉）
AGPK_SHARE_SOURCES_URL=https://api.agentnet.ink/share/v1/agpk/sources
# 设为空可关闭公网发现（仅本机 catalog.d / 预装）
# AGPK_SHARE_SOURCES_URL=
# AGENTOSX_MARKET_ENDPOINT=https://share-market.example/mcp
# AGENTOSX_MARKET_AUTH=Bearer <token>
EOF
sudo chmod 644 "$WORK_DIR/rootfs/etc/agentx/market.env"

# 树根 Office facts + IM + AGIN 出厂默认（与 human_session / ROOT_ENTITLEMENT 对齐）
# 禁止烤入 FACTS 服务 token：登录后用 operator JWT 查 facts（kent 定）。
sudo tee "$WORK_DIR/rootfs/etc/agentx/root.env" >/dev/null <<'EOF'
# 公网后端出口（IM account-login / root-commercial/facts / device+session）
AGENTX_TREE_ROOT_BASE=https://api.agentnet.ink
AGENTX_IM_API_BASE=https://api.agentnet.ink
# AGIN 身份（nginx /identity → agent-identity :18130）
ROOT_IDENTITY_URL=https://api.agentnet.ink/identity
# 不烤入 AGENTX_ROOT_FACTS_TOKEN：facts Bearer = 主账号 operator JWT
EOF
sudo chmod 644 "$WORK_DIR/rootfs/etc/agentx/root.env"
echo "  /etc/agentx/root.env 已烤入（无 FACTS 服务 token）"

# H-5/H-3/H-4：集群网络方案配置占位目录
# wireguard/<iface>.conf + hotspot/<ssid>.conf + storage/<name>.conf
# 均按需创建·未配置时 agent 工具返回 NotConfigured·不阻塞启动
sudo mkdir -p "$WORK_DIR/rootfs/etc/agentx/cluster/wireguard" \
             "$WORK_DIR/rootfs/etc/agentx/cluster/hotspot" \
             "$WORK_DIR/rootfs/etc/agentx/cluster/storage"
sudo tee "$WORK_DIR/rootfs/etc/agentx/cluster/README" >/dev/null <<'EOF'
# AgentOS X 集群网络方案配置目录
#
# wireguard/<iface>.conf  — wg-quick 接口配置（H-5）
# hotspot/<ssid>.conf     — hostapd + dnsmasq 热点配置（H-3）
# storage/<name>.conf     — rclone 远端挂载配置（H-4）
#
# 未配置时 agent 工具返回 NotConfigured；配置后 agent 可调用对应工具启用。
EOF
sudo chmod -R 755 "$WORK_DIR/rootfs/etc/agentx/cluster"

# H-1：AppImage 系统级目录（agent install 默认 dest 之一）
# 用户级 ~/Applications 在用户首登时由 COSMIC/桌面会话创建。
sudo mkdir -p "$WORK_DIR/rootfs/opt/appimages"
sudo chmod 755 "$WORK_DIR/rootfs/opt/appimages"

echo "=== [7/9] 打包 squashfs ==="
sudo mksquashfs "$WORK_DIR/rootfs" "$WORK_DIR/iso/live/filesystem.squashfs" \
  -comp xz -b 1M -no-exports -no-progress -quiet

echo "=== [8/9] kernel + initrd + GRUB ==="
KERNEL=$(sudo ls "$WORK_DIR/rootfs/boot/vmlinuz-"* | head -1)
INITRD=$(sudo ls "$WORK_DIR/rootfs/boot/initrd.img-"* | head -1)
sudo cp "$KERNEL" "$WORK_DIR/iso/boot/vmlinuz"
sudo cp "$INITRD" "$WORK_DIR/iso/boot/initrd.img"
# GRUB splash (Brand Pack desktop mark · Apple-like boot image)
if [[ -f "$BRAND_DIR/desktop/grub-splash.png" ]]; then
  sudo cp "$BRAND_DIR/desktop/grub-splash.png" "$WORK_DIR/iso/boot/grub/splash.png"
  echo "  GRUB splash → /boot/grub/splash.png"
fi
sudo tee "$WORK_DIR/iso/boot/grub/grub.cfg" >/dev/null <<'GRUB_EOF'
set default=0
set timeout=5
# Brand splash (PNG · gfxterm); falls back to text if video/png missing
if loadfont unicode ; then true ; fi
insmod all_video
insmod gfxterm
insmod png
set gfxmode=auto
terminal_output gfxterm
if background_image /boot/grub/splash.png ; then
  set color_normal=white/black
  set color_highlight=black/light-gray
else
  set color_normal=cyan/black
  set color_highlight=black/cyan
fi
menuentry "AgentOS X Desktop (COSMIC)" {
    linux /boot/vmlinuz boot=live quiet splash console=tty0
    initrd /boot/initrd.img
}
menuentry "AgentOS X Desktop (安全图形·nomodeset)" {
    linux /boot/vmlinuz boot=live nomodeset console=tty0
    initrd /boot/initrd.img
}
menuentry "AgentOS X — 装到本机磁盘 (autoinstall·清空目标盘)" {
    linux /boot/vmlinuz boot=live console=tty0 console=ttyS0,115200n8 agentx.autoinstall=auto
    initrd /boot/initrd.img
}
GRUB_EOF

echo "=== [9/9] grub-mkrescue 烤 ISO ==="
sudo grub-mkrescue --output="$ISO_OUT" "$WORK_DIR/iso" 2>&1

# ════════════════════ 自检 ════════════════════
echo ""
echo "=== 自洽性自检 ==="
ROOTFS="$WORK_DIR/rootfs"
CHECK_OK=1
check() { if sudo test -e "$2" || sudo test -L "$2"; then printf '  [OK]   %-40s %s\n' "$1" "$2"; else printf '  [MISS] %-40s %s\n' "$1" "$2"; CHECK_OK=0; fi; }
check_soft() { if sudo test -e "$2"; then printf '  [OK]   %-40s\n' "$1"; else printf '  [WARN] %-40s (缺·非阻断)\n' "$1"; fi; }

echo "-- agentx / office binary --"
check "agentx daemon"     "$ROOTFS/usr/local/bin/agentx"
check_soft "agentx-api"   "$ROOTFS/usr/local/bin/agentx-api"
check_soft "office-suite-api" "$ROOTFS/usr/local/bin/office-suite-api"
echo "-- Forge / 市场（可选·二进制提供时启用）--"
check_soft "forge-api"    "$ROOTFS/usr/local/bin/forge-api"
check_soft "forgejo"      "$ROOTFS/usr/local/bin/forgejo"
check_soft "market config" "$ROOTFS/etc/agentx/market.env"
check "root.env (tree/im/identity)" "$ROOTFS/etc/agentx/root.env"
if sudo grep -q 'AGENTX_TREE_ROOT_BASE=https://api.agentnet.ink' "$ROOTFS/etc/agentx/root.env" \
  && sudo grep -q 'AGENTX_IM_API_BASE=https://api.agentnet.ink' "$ROOTFS/etc/agentx/root.env" \
  && sudo grep -q 'ROOT_IDENTITY_URL=https://api.agentnet.ink/identity' "$ROOTFS/etc/agentx/root.env"; then
  printf '  [OK]   %-40s\n' "root.env api.agentnet.ink triad"
else
  printf '  [MISS] %-40s\n' "root.env api.agentnet.ink triad"
  CHECK_OK=0
fi
# 只查 Environment= 赋值行，勿匹配注释（注释会写「im.aiagentnet.cloud 已废」）
if sudo grep -E '^Environment=.*(eos-gating\.aiagentnet\.cloud|im\.aiagentnet\.cloud|ROOT_IDENTITY_URL=https://www\.aiagentnet\.cloud)' \
  "$ROOTFS/etc/systemd/system/agentx-daemon.service" 2>/dev/null | grep -q .; then
  printf '  [MISS] %-40s\n' "daemon Environment= has dead/wrong public URLs"
  CHECK_OK=0
else
  printf '  [OK]   %-40s\n' "daemon Environment= public URLs"
fi
if sudo grep -q 'AGENTX_TREE_ROOT_BASE=https://api.agentnet.ink' "$ROOTFS/etc/systemd/system/agentx-daemon.service" \
  && sudo grep -q 'AGENTX_IM_API_BASE=https://api.agentnet.ink' "$ROOTFS/etc/systemd/system/agentx-daemon.service"; then
  printf '  [OK]   %-40s\n' "daemon TREE_ROOT+IM unit env"
else
  printf '  [MISS] %-40s\n' "daemon TREE_ROOT+IM unit env"
  CHECK_OK=0
fi
echo "-- COSMIC 底座 + applet --"
check "cosmic-comp"       "$ROOTFS/usr/bin/cosmic-comp"
check "cosmic-panel"      "$ROOTFS/usr/bin/cosmic-panel"
check "cosmic-bg"         "$ROOTFS/usr/bin/cosmic-bg"
check "cosmic-applet-agentx" "$ROOTFS/usr/bin/cosmic-applet-agentx"
check "applet .desktop"   "$ROOTFS/usr/share/applications/net.agentnet.CosmicAppletAgentX.desktop"
echo "-- COSMIC 系统 applet（顶栏托盘 + Dock·全必烤）--"
for applet in $COSMIC_SYS_APPLETS; do check "$applet" "$ROOTFS/usr/bin/$applet"; done
echo "-- 壁纸 + bg config --"
check "wallpaper.png"     "$ROOTFS/usr/share/backgrounds/agentos-x/wallpaper.png"
check "setup-cosmic-bg.sh" "$ROOTFS/usr/local/lib/agentx/setup-cosmic-bg.sh"
echo "-- COSMIC 自带应用（present=$COSMIC_APPS_PRESENT / 核心缺失=$COSMIC_APPS_MISSING_REQUIRED）--"
for app in $COSMIC_APPS_PRESENT; do check_soft "$app" "$ROOTFS/usr/bin/$app"; done
echo "-- 嵌入式 PG 自包含 bundle --"
PG_BIN_DIR="$ROOTFS$ROOTFS_PG_DIR/usr/lib/postgresql/$PG_MAJOR/bin"
check "PG initdb"    "$PG_BIN_DIR/initdb"
check "PG postgres"  "$PG_BIN_DIR/postgres"
check "PG postgres.bki" "$ROOTFS$ROOTFS_PG_DIR/usr/share/postgresql/$PG_MAJOR/postgres.bki"
check "PG vector.so" "$ROOTFS$ROOTFS_PG_DIR/usr/lib/postgresql/$PG_MAJOR/lib/vector.so"
if [ -d "$ROOTFS$ROOTFS_PG_DIR/runtimelibs" ] && [ "$(sudo ls "$ROOTFS$ROOTFS_PG_DIR/runtimelibs" 2>/dev/null | wc -l)" -gt 0 ]; then
  printf '  [OK]   %-40s (%s 个)\n' "PG runtimelibs" "$(sudo ls "$ROOTFS$ROOTFS_PG_DIR/runtimelibs" | wc -l | tr -d ' ')"
else printf '  [MISS] %-40s\n' "PG runtimelibs"; CHECK_OK=0; fi
echo "-- 会话脚本 + systemd --"
check "start-cosmic-session.sh" "$ROOTFS/usr/local/lib/agentx/start-cosmic-session.sh"
check "setup-cosmic-panel.sh"   "$ROOTFS/usr/local/lib/agentx/setup-cosmic-panel.sh"
check "pg-init.sh"              "$ROOTFS/usr/local/lib/agentx/pg-init.sh"
check "install-to-disk.sh"     "$ROOTFS/usr/local/lib/agentx/install-to-disk.sh"
check "usb-automount udev rule" "$ROOTFS/etc/udev/rules.d/99-agentx-usb-automount.rules"
check "usb-automount unit template" "$ROOTFS/etc/systemd/system/agentx-usb-mount@.service"
for u in agentx-cosmic agentx-daemon agentx-pg-init office-suite-api seatd; do
  if sudo test -e "$ROOTFS/etc/systemd/system/$u.service" || sudo test -e "$ROOTFS/usr/lib/systemd/system/$u.service"; then
    printf '  [OK]   %-40s\n' "unit $u"; else printf '  [MISS] %-40s\n' "unit $u"; CHECK_OK=0; fi
done
DEFAULT_LINK=$(sudo readlink "$ROOTFS/etc/systemd/system/default.target" 2>/dev/null || true)
if printf '%s' "$DEFAULT_LINK" | grep -q "graphical.target"; then printf '  [OK]   %-40s\n' "default.target → graphical"; else printf '  [MISS] %-40s (=%s)\n' "default.target → graphical" "${DEFAULT_LINK:-未设}"; CHECK_OK=0; fi
echo "-- 桌面用户 + GUI 系统库 --"
if sudo chroot "$ROOTFS" getent passwd agentx >/dev/null 2>&1; then printf '  [OK]   %-40s\n' "用户 agentx"; else printf '  [MISS] %-40s\n' "用户 agentx"; CHECK_OK=0; fi
echo "-- SSH 产品默认（装完可远程）--"
check "sshd_config.d/99-agentos-x-ssh.conf" "$ROOTFS/etc/ssh/sshd_config.d/99-agentos-x-ssh.conf"
if sudo test -f "$ROOTFS/etc/ssh/sshd_config.d/99-agentos-x-ssh.conf" \
  && sudo grep -q 'PermitRootLogin yes' "$ROOTFS/etc/ssh/sshd_config.d/99-agentos-x-ssh.conf" \
  && sudo grep -q 'PasswordAuthentication yes' "$ROOTFS/etc/ssh/sshd_config.d/99-agentos-x-ssh.conf"; then
  printf '  [OK]   %-40s\n' "SSH password+root allowed"
else
  printf '  [MISS] %-40s\n' "SSH password+root allowed"
  CHECK_OK=0
fi
# wants/enabled 符号链接（Debian: ssh.service）
if sudo test -L "$ROOTFS/etc/systemd/system/multi-user.target.wants/ssh.service" \
  || sudo test -L "$ROOTFS/etc/systemd/system/multi-user.target.wants/sshd.service" \
  || sudo test -e "$ROOTFS/etc/systemd/system/ssh.service" \
  || sudo test -e "$ROOTFS/lib/systemd/system/ssh.service"; then
  printf '  [OK]   %-40s\n' "ssh unit present/enabled wants"
else
  # enable 在 chroot 可能只写 wants；缺则仍标 MISS
  if sudo ls "$ROOTFS/etc/systemd/system/multi-user.target.wants/" 2>/dev/null | grep -qE '^ssh'; then
    printf '  [OK]   %-40s\n' "ssh enabled under multi-user.wants"
  else
    printf '  [MISS] %-40s\n' "ssh enabled under multi-user.wants"
    CHECK_OK=0
  fi
fi
check "seatd binary"   "$ROOTFS/usr/sbin/seatd"
check_soft "Xwayland"  "$ROOTFS/usr/bin/Xwayland"
echo "-- 网络后端（C-2 Wi-Fi / 有线）--"
check "NetworkManager"  "$ROOTFS/usr/sbin/NetworkManager"
check "wpa_supplicant"  "$ROOTFS/sbin/wpa_supplicant"
check_soft "iw"         "$ROOTFS/usr/bin/iw"
check_soft "wireless-tools" "$ROOTFS/sbin/iwconfig"
echo "-- 桌面体验（E-1 剪贴板 / E-2 通知）--"
check "wl-copy"         "$ROOTFS/usr/bin/wl-copy"
check "wl-paste"        "$ROOTFS/usr/bin/wl-paste"
check_soft "xclip"      "$ROOTFS/usr/bin/xclip"
check "notify-send"     "$ROOTFS/usr/bin/notify-send"
echo "-- 显示器感知与控制（E-3/E-4/E-5）--"
check "wlr-randr"       "$ROOTFS/usr/bin/wlr-randr"
check "xrandr"          "$ROOTFS/usr/bin/xrandr"
echo "-- 多窗口/工作区（E-6）--"
check "cosmic-comp"                "$ROOTFS/usr/bin/cosmic-comp"
check "cosmic-applet-workspaces"   "$ROOTFS/usr/bin/cosmic-applet-workspaces"
check_soft "Xwayland"              "$ROOTFS/usr/bin/Xwayland"
echo "-- 基础 CLI 集（A-18）--"
check "git"   "$ROOTFS/usr/bin/git"
check "curl"  "$ROOTFS/usr/bin/curl"
check "jq"    "$ROOTFS/usr/bin/jq"
check "ssh"   "$ROOTFS/usr/bin/ssh"
check "rsync" "$ROOTFS/usr/bin/rsync"
echo "-- 用户/组管理（F-1）--"
check "useradd" "$ROOTFS/usr/sbin/useradd"
check "userdel" "$ROOTFS/usr/sbin/userdel"
check "usermod" "$ROOTFS/usr/sbin/usermod"
check "groupadd" "$ROOTFS/usr/sbin/groupadd"
check "gpasswd" "$ROOTFS/usr/bin/gpasswd"
check "chpasswd" "$ROOTFS/usr/sbin/chpasswd"
check "passwd"   "$ROOTFS/usr/bin/passwd"
echo "-- 用户级 services（F-5）--"
# systemctl 由 systemd-sysv 提供（已在 debootstrap --include 列表内）。
# agent 通过 `systemctl --user` 渲染/安装/启停 ~/.config/systemd/user/*.service。
check "systemctl"   "$ROOTFS/usr/bin/systemctl"
echo "-- 用户登录 / PAM（F-2）--"
# pamtester：agent 调用 PAM 栈验证凭据（密码经 stdin，不进命令行）。
# loginctl：agent 列出/查询活跃登录会话（由 systemd-sysv 提供）。
# /etc/pam.d/：PAM 服务配置目录（base 包提供，agent 可读取/渲染各服务配置）。
# /etc/login.defs：登录策略（shadow-utils 提供，agent 可读取 UID 范围/密码策略/umask）。
check        "pamtester"     "$ROOTFS/usr/bin/pamtester"
check        "loginctl"      "$ROOTFS/usr/bin/loginctl"
check        "PAM 服务目录"  "$ROOTFS/etc/pam.d"
check_soft   "login.defs"    "$ROOTFS/etc/login.defs"
echo "-- 应用启动器（H-2 COSMIC 集成）--"
# /usr/share/applications：XDG .desktop 文件默认搜索路径（agent 的 app.list/search/launch 走这里）。
# update-desktop-database：desktop-file-utils 提供，刷新 .desktop 索引缓存 mimeinfo.cache（agent 列应用更高效）。
# desktop-file-validate：可选，校验 .desktop 文件格式（agent 渲染新 .desktop 时可调）。
check        "XDG applications 目录"  "$ROOTFS/usr/share/applications"
check        "update-desktop-database" "$ROOTFS/usr/bin/update-desktop-database"
check_soft   "desktop-file-validate"   "$ROOTFS/usr/bin/desktop-file-validate"
echo "-- 第三方包管理（H-1 snap/flatpak/AppImage）--"
# snap：snapd 守护进程 + snap CLI（agent 调 `snap list --json` / `snap install` / `snap remove`）。
# flatpak：flatpak CLI（agent 调 `flatpak list` / `flatpak install -y flathub <id>` / `flatpak uninstall -y`）。
# AppImage 无 daemon（agent 直接管理 .AppImage 文件）— 仅需 ~/Applications 目录存在（用户首登时创建）。
# /opt/appimages：系统级 AppImage 标准目录（agent install 默认 dest 之一）。
check        "snap CLI"               "$ROOTFS/usr/bin/snap"
check_soft   "snapd 守护进程"          "$ROOTFS/lib/systemd/system/snapd.service"
check        "flatpak CLI"            "$ROOTFS/usr/bin/flatpak"
check_soft   "AppImage 系统目录"      "$ROOTFS/opt/appimages"
echo "-- 硬件识别（hw.* 工具族依赖）--"
# hw.*：让 agent 能识别 PCI/USB/CPU/内存/GPU/音频/系统/网卡硬件。
# lspci（pciutils）：PCI 设备枚举（vendor/device/class/driver 绑定）。
# lsusb（usbutils）：USB 设备枚举（vendor/product ID）。
# lshw：整体硬件拓扑（JSON 输出）。
# dmidecode：DMI/SMBIOS（系统型号/序列号/BIOS·需 root）。
# aplay（alsa-utils）：ALSA 声卡枚举。
# ethtool：网卡驱动绑定查询（`ethtool -i <iface>`）。
check        "lspci (pciutils)"       "$ROOTFS/usr/bin/lspci"
check        "lsusb (usbutils)"       "$ROOTFS/usr/bin/lsusb"
check        "lshw"                   "$ROOTFS/usr/bin/lshw"
check        "dmidecode"              "$ROOTFS/usr/sbin/dmidecode"
check        "aplay (alsa-utils)"     "$ROOTFS/usr/bin/aplay"
check_soft   "ethtool"                "$ROOTFS/usr/sbin/ethtool"
echo "-- 驱动管理（driver.* 工具族依赖）--"
# driver.*：让 agent 能加载/卸载内核模块、绑定/解绑设备到驱动、查 firmware 状态、读 dmesg。
# lsmod/modprobe/rmmod/modinfo（kmod 包）：内核模块管理。
#   kmod 通常由 systemd 依赖拉入，但 ISO 自检必须显式验证（缺则 driver.list/load/unload/info 全部不可用）。
# dmesg（util-linux·已在 debootstrap --include 中）：内核日志读取（driver.dmesg）。
# sysfs（/sys/bus/*/drivers/*/bind|unbind）：driver.bind/unbind·运行时由内核自动挂载，无需额外包。
# firmware 加载（/sys/class/firmware/*）：由 kernel firmware_class 子系统提供，linux-image-generic 已含。
check        "lsmod (kmod)"           "$ROOTFS/usr/bin/lsmod"
# kmod 包装：modprobe 在 /usr/sbin（非 /usr/bin）·勿再假 MISS
check        "modprobe (kmod)"        "$ROOTFS/usr/sbin/modprobe"
check        "rmmod (kmod)"           "$ROOTFS/usr/sbin/rmmod"
check        "modinfo (kmod)"         "$ROOTFS/usr/sbin/modinfo"
check        "dmesg (util-linux)"     "$ROOTFS/usr/bin/dmesg"
echo "-- 锁屏与自动登录（screen.* 工具族依赖）--"
# screen.*：让 agent 能锁屏/解锁会话、配置自动登录、设置空闲超时。
# loginctl（systemd-sysv·已在 debootstrap --include）：会话锁屏/解锁/激活/终止。
# greetd（可选·COSMIC 默认 greeter）：screen.autologin 配置目标。
#   cosmic-greeter 基于 greetd，若 COSMIC_APPS_OPTIONAL 中的 cosmic-greeter 已烤入则 greetd 配置可用。
# systemd-logind 配置目录（/etc/systemd/logind.conf.d/）：screen.idle_timeout 写入目标·运行时创建。
check        "loginctl (systemd)"     "$ROOTFS/usr/bin/loginctl"
check_soft   "greetd 配置目录"        "$ROOTFS/etc/greetd"
check_soft   "GDM 配置目录"           "$ROOTFS/etc/gdm3"
check_soft   "SDDM 配置目录"          "$ROOTFS/etc/sddm"
check_soft   "LightDM 配置目录"       "$ROOTFS/etc/lightdm"
check_soft   "systemd-logind 配置目录" "$ROOTFS/etc/systemd/logind.conf.d"
echo "-- CUPS 打印服务（printer.* 工具族依赖）--"
# printer.*：让 agent 能列出/添加/移除/设默认打印机、打印文件、取消作业、查询队列与 CUPS 状态。
# cups（cups-daemon 抽到）：CUPS 调度器（cupsd）。
# cups-client（lpstat/lp/cancel）：查询/打印/取消 CLI。
# lpadmin：打印机管理 CLI（cups-client 包内含）。
# system-config-printer-udev（可选·热插拔自动识别）：USB 打印机 udev 规则。
check        "cupsd (cups)"           "$ROOTFS/usr/sbin/cupsd"
check        "lpstat (cups-client)"   "$ROOTFS/usr/bin/lpstat"
check        "lpadmin (cups-client)"  "$ROOTFS/usr/sbin/lpadmin"
check        "lp (cups-client)"       "$ROOTFS/usr/bin/lp"
check        "cancel (cups-client)"   "$ROOTFS/usr/bin/cancel"
echo "-- SANE 扫描服务（scanner.* 工具族依赖）--"
# scanner.*：让 agent 能列出扫描设备、查询参数、扫描文件、批量扫描。
# sane-utils：scanimage CLI + SANE 后端（epson/hp/canon/...）。
# libsane-common：SANE 共享库与配置。
# /etc/sane.d/：SANE 后端配置目录（dll.conf/net.conf/...）。
check        "scanimage (sane-utils)" "$ROOTFS/usr/bin/scanimage"
check_soft   "SANE 配置目录"         "$ROOTFS/etc/sane.d"
echo "-- 摄像头服务（camera.* 工具族依赖）--"
# camera.*：让 agent 能列出摄像头、查询格式/分辨率/帧率、查询/设置参数、抓帧、录制视频。
# v4l-utils（v4l2-ctl）：V4L2 设备查询与控制 CLI。
# ffmpeg：视频抓帧与录制（-f v4l2 -frames:v 1 / -t <duration>）。
# /dev/video0+：内核 V4L2 设备节点（运行时由内核 + udev 创建）。
check        "v4l2-ctl (v4l-utils)"   "$ROOTFS/usr/bin/v4l2-ctl"
check        "ffmpeg"                 "$ROOTFS/usr/bin/ffmpeg"
echo "-- 生物识别服务（bio.* 工具族依赖）--"
# bio.*：让 agent 能列出/验证/录入/删除用户指纹、查询 fprintd 服务状态。
# fprintd：freedesktop D-Bus 指纹服务 + CLI（fprintd-list/verify/enroll/delete）。
# libfprint-2-2：fprintd 底层指纹库（设备驱动 + 比对算法）。
# systemctl：查 fprintd 服务 is-active（systemd-sysv 已提供）。
check        "fprintd-list (fprintd)" "$ROOTFS/usr/bin/fprintd-list"
check        "fprintd-verify"         "$ROOTFS/usr/bin/fprintd-verify"
check        "fprintd-enroll"         "$ROOTFS/usr/bin/fprintd-enroll"
check        "fprintd-delete"         "$ROOTFS/usr/bin/fprintd-delete"
check_soft   "libfprint-2-2"         "$ROOTFS/usr/lib/x86_64-linux-gnu/libfprint-2.so.2"
echo "-- 裸进程控制（process.* 工具族依赖）--"
# process.*：让 agent 能列出/查询/查找/杀/树/资源/cgroup/top 裸进程。
# kill：procps-ng 提供（Ubuntu 默认装·进程信号发送）。
# /proc：内核自动挂载（runtime 必有·ISO build 时 rootfs 未 boot 故不检 /proc 目录）。
# 解析 /proc/<pid>/{status,stat,cmdline,io,cgroup} 不依赖外部 CLI·最可靠跨发行版。
check        "kill (procps-ng)"       "$ROOTFS/bin/kill"
echo "-- 投影层推送服务（projection.* 工具族依赖）--"
# projection.*：让 agent 能向人类投影层推送渲染内容并收集反馈（Wave 7 T-PROJ-1）。
# 7 工具：projection.push/checkpoint/render/request_review/cancel_review/list_pending/status。
# 纯 Rust 文件 I/O（无外部 CLI 依赖）：checkpoint 持久化到 <storage_dir>/projections/<id>.json。
# storage_dir 由 agentx daemon 运行时注入（ISO build 时不存在·不检目录）。
# submit_feedback 为非工具方法（由 agentx-api HTTP 端点调用·人类→agent 方向）。
# T-PROJ-2：agentx-api 新增 4 个 HTTP 端点（/projection/pending, /{id}, /{id}/feedback, /notify）
#   + 复用 /push SSE 通道广播 checkpoint/feedback 事件信封·侧栏 parse_push_event 分发。
echo "  [INFO] projection.* = pure Rust (no external CLI) — skip file check"
echo "  [INFO] projection IPC (T-PROJ-2) = agentx-api HTTP endpoints — check agentx-api binary above"
echo "-- 状态回滚点（state.* 工具族·T-STATE-1）--"
# state.*：让 agent 能保存/恢复/列出/删除/对比状态检查点（Wave 7 T-STATE-1）。
# 5 工具：state.checkpoint.save/restore/list/delete/diff。
# 纯 Rust 文件 I/O：检查点持久化到 <storage_dir>/state_checkpoints/<id>.json。
echo "  [INFO] state.* = pure Rust (no external CLI) — skip file check"
echo "-- 审计链（audit.* 工具族·T-EVID-1）--"
# audit.*：让 agent 能记录/验证/查询 SHA-256 审计链（Wave 7 T-EVID-1）。
# 4 工具：audit.record/verify/query/stats。append-only JSONL + prev_hash/current_hash 链。
echo "  [INFO] audit.* = pure Rust (no external CLI) — skip file check"
echo "-- 动态重规划（plan.* 工具族·T-PLAN-1）--"
# plan.*：让 agent 能对执行计划做动态重规划（Wave 7 T-PLAN-1）。
# 5 工具：plan.replan/adjust/insert/remove/replace。纯 Rust 内存数据结构操作。
echo "  [INFO] plan.* = pure Rust (no external CLI) — skip file check"
echo "-- 任务打断（task.* 工具族·T-RUN-1）--"
# task.*：让 agent 能取消/中止/暂停/恢复/查询任务（Wave 7 T-RUN-1）。
# 5 工具：task.cancel/abort/pause/resume/status。纯 Rust + Arc<Mutex> 线程安全。
echo "  [INFO] task.* = pure Rust (no external CLI) — skip file check"
echo "-- 纠偏自动记忆固化（preference.* 工具族·T-MEM-1）--"
# preference.*：让 agent 能记录/查询/删除用户偏好规则（Wave 7 T-MEM-1）。
# 4 工具：preference.set/get/list/delete。纯 Rust 文件 I/O。
echo "  [INFO] preference.* = pure Rust (no external CLI) — skip file check"
echo "-- 能力组合查询（capability.* 工具族·T-CAP-1）--"
# capability.*：让 agent 能查询/组合/列举能力模板（Wave 7 T-CAP-1）。
# 4 工具：capability.find/list_templates/compose/capability_graph。纯 Rust 内存数据结构。
echo "  [INFO] capability.* = pure Rust (no external CLI) — skip file check"
echo "-- LLM 辅助能力组合规划（capability.plan.* 工具族·T-CAP-2）--"
# capability.plan.*：让 agent 能让 LLM 辅助规划能力组合（Wave 7 T-CAP-2）。
# 2 工具：capability.plan.from_natural_language / capability.plan.validate。
# 纯 Rust + LLM 调用（经 RuntimeShell 既有 LLM 客户端）+ schema 校验防幻觉。
echo "  [INFO] capability.plan.* = pure Rust + LLM (no external CLI) — skip file check"
echo "-- 独立意图解析器（intent.* 工具族·T-NL-1）--"
# intent.*：让 agent 能从自然语言文本解析意图（Wave 7 T-NL-1）。
# 2 工具：intent.parse / intent.list_entities。纯 Rust 规则式（22 action × 21 entity）。
echo "  [INFO] intent.* = pure Rust (no external CLI) — skip file check"
echo "-- 语音输入通道（voice.* 工具族·T-NL-2）--"
# voice.*：让 agent 能启动/停止语音监听并转写文本（Wave 7 T-NL-2）。
# 2 工具：voice.listen / voice.stop。Rust + whisper.cpp 集成框架（运行时按需加载模型）。
# ISO 不预装 whisper 模型（首用下载·避免 ISO 膨胀）·agent 工具未配置时返回 NotConfigured。
echo "  [INFO] voice.* = pure Rust + whisper.cpp (runtime optional) — skip file check"
check_soft "whisper model dir" "$ROOTFS/opt/agentx/models/whisper"
check_soft "fcitx5" "$ROOTFS/usr/bin/fcitx5"
check_soft "linux-firmware dir" "$ROOTFS/lib/firmware"
check_soft "ubuntu-drivers" "$ROOTFS/usr/bin/ubuntu-drivers"
echo "-- 手势输入通道（gesture.* 工具族·T-NL-3）--"
# gesture.*：让 agent 能识别手势并映射到意图（Wave 7 T-NL-3）。
# 3 工具：gesture.recognize / gesture.to_intent / gesture.list_mappings。
# 纯 Rust + 12 手势变体 + 11 默认映射。摄像头帧捕获由运行时 VideoCapture 设备提供。
echo "  [INFO] gesture.* = pure Rust (no external CLI) — skip file check"
echo "-- 集群网络方案（H-5 WireGuard / H-3 热点 / H-4 网盘）--"
check "wg"            "$ROOTFS/usr/bin/wg"
check "wg-quick"      "$ROOTFS/usr/bin/wg-quick"
check_soft "hostapd"  "$ROOTFS/usr/sbin/hostapd"
check_soft "dnsmasq"  "$ROOTFS/usr/sbin/dnsmasq"
check_soft "rclone"   "$ROOTFS/usr/bin/rclone"
check_soft "cluster config dir" "$ROOTFS/etc/agentx/cluster"
# headless Chromium（browser.*/web.search 硬依赖·路径含版本 rev 故用 glob·防再被丢=搜索不可用）
# OR 语义：playwright@1.50 路径 = */chrome*/headless_shell；旧路径 = */chrome-headless-shell。任一存在即 OK。
if sudo sh -c "ls $ROOTFS/opt/agentx/browsers/*/chrome*/headless_shell 2>/dev/null || ls $ROOTFS/opt/agentx/browsers/*/*/chrome-headless-shell 2>/dev/null" >/dev/null 2>&1; then printf '  [OK]   %-40s\n' "headless Chromium (browser/web.search)"; else printf '  [MISS] %-40s\n' "headless Chromium (browser/web.search)"; CHECK_OK=0; fi
echo "-- kernel + ISO --"
check "ISO vmlinuz" "$WORK_DIR/iso/boot/vmlinuz"
check "ISO 文件"    "$ISO_OUT"

echo ""
echo "=== BUILD COMPLETE ==="
ls -lh "$ISO_OUT" 2>/dev/null || true
file "$ISO_OUT" 2>/dev/null || true
echo "COSMIC 自带应用：present=[$COSMIC_APPS_PRESENT ] 核心缺失=[$COSMIC_APPS_MISSING_REQUIRED ]（核心缺失非空则 build 已在 [3c/9] 失败）"
echo ""
if [ "$CHECK_OK" -eq 1 ]; then
  echo "✅ 自检全通过：COSMIC 桌面 ISO 就绪。"
else
  echo "❌ 自检有 [MISS]（见上）：修复后重烤。" >&2; exit 2
fi
