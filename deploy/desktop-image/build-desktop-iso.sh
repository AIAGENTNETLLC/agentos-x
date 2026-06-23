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

# ── COSMIC build 产物 ────────────────────────────────────────────────────────
COSMIC_BUILD="${COSMIC_BUILD:-/home/agentnet/cosmic-build}"
COSMIC_COMP="$COSMIC_BUILD/cosmic-comp/target/release/cosmic-comp"
COSMIC_PANEL="$COSMIC_BUILD/cosmic-panel/target/release/cosmic-panel"
COSMIC_BG="$COSMIC_BUILD/cosmic-bg/target/release/cosmic-bg"
COSMIC_APPLET="$COSMIC_BUILD/cosmic-applet-agentx-src/target/release/cosmic-applet-agentx"
COSMIC_APPLET_DESKTOP="$COSMIC_BUILD/cosmic-applet-agentx-src/data/net.agentnet.CosmicAppletAgentX.desktop"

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

echo "=== [2b/9] chroot apt 装 GUI 补充包（CJK 字体 / pipewire / nodejs）==="
# fonts-noto-cjk（中文 UI）+ libpipewire(COSMIC screencopy) + mesa-va + nodejs/npm
DESKTOP_PKGS="polkitd fonts-noto-cjk libpipewire-0.3-0 mesa-va-drivers libdisplay-info1 nodejs npm"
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

echo "=== [3b/9] 安装 COSMIC 底座 + applet ==="
sudo install -D -m 755 "$COSMIC_COMP"  "$WORK_DIR/rootfs/usr/bin/cosmic-comp"
sudo install -D -m 755 "$COSMIC_PANEL" "$WORK_DIR/rootfs/usr/bin/cosmic-panel"
sudo install -D -m 755 "$COSMIC_BG"    "$WORK_DIR/rootfs/usr/bin/cosmic-bg"
sudo install -D -m 755 "$COSMIC_APPLET" "$WORK_DIR/rootfs/usr/bin/cosmic-applet-agentx"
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

echo "=== [5/9] COSMIC 会话启动脚本 + panel config ==="
sudo mkdir -p "$WORK_DIR/rootfs/usr/local/lib/agentx"
# panel config writer（加载 AgentX applet 到 top bar·plugins_center 必须 Some([...])）
sudo tee "$WORK_DIR/rootfs/usr/local/lib/agentx/setup-cosmic-panel.sh" >/dev/null <<'PANELEOF'
#!/bin/bash
# 为当前用户写 COSMIC panel 配置，把 AgentX applet 嵌入 top bar 中央。
set -e
CFG=${XDG_CONFIG_HOME:-$HOME/.config}/cosmic
rm -rf "$CFG/com.system76.CosmicPanel" "$CFG/com.system76.CosmicPanel.Panel"
mkdir -p "$CFG/com.system76.CosmicPanel/v1" "$CFG/com.system76.CosmicPanel.Panel/v1"
printf "%s" "[\"Panel\"]" > "$CFG/com.system76.CosmicPanel/v1/entries"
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
printf "%s" "None"           > "$P/plugins_wings"
printf "%s" "true"           > "$P/expand_to_edges"
printf "%s" "4"              > "$P/padding"
printf "%s" "4"              > "$P/spacing"
printf "%s" "true"           > "$P/exclusive_zone"
printf "%s" "None"           > "$P/autohide"
printf "%s" "0"              > "$P/border_radius"
printf "%s" "0"              > "$P/margin"
printf "%s" "1.0"            > "$P/opacity"
PANELEOF
sudo chmod 755 "$WORK_DIR/rootfs/usr/local/lib/agentx/setup-cosmic-panel.sh"

# COSMIC 会话启动脚本：KMS compositor → bg → panel(+applet)。
# 优先用 cosmic-session（若烤入·标准会话编排）；否则手动按序拉起（run-winit-session 同款）。
sudo tee "$WORK_DIR/rootfs/usr/local/lib/agentx/start-cosmic-session.sh" >/dev/null <<'SESSIONEOF'
#!/bin/bash
# AgentOS X COSMIC 桌面会话启动（在 seat0/tty1·真 DRM scanout）。
set -uo pipefail
export XDG_RUNTIME_DIR=${XDG_RUNTIME_DIR:-/run/user/$(id -u)}
mkdir -p "$XDG_RUNTIME_DIR"; chmod 700 "$XDG_RUNTIME_DIR"
export XDG_DATA_DIRS=/usr/local/share:/usr/share
export XDG_SESSION_TYPE=wayland
export COSMIC_BACKEND=kms
export LIBSEAT_BACKEND=${LIBSEAT_BACKEND:-seatd}
export RUST_LOG=${RUST_LOG:-warn}
# panel 加载 applet 的配置
bash /usr/local/lib/agentx/setup-cosmic-panel.sh || true

# 标准会话编排（cosmic-session 拉起 comp/panel/bg/settings-daemon）；缺则手动。
if command -v cosmic-session >/dev/null 2>&1; then
  exec cosmic-session
fi

# ── fallback：手动按序拉起 ──────────────────────────────────────────────────
command -v cosmic-settings-daemon >/dev/null 2>&1 && cosmic-settings-daemon >/tmp/cosmic-sd.log 2>&1 &
/usr/bin/cosmic-comp >/tmp/cosmic-comp.log 2>&1 &
COMP=$!
sleep 4
# 找 compositor 暴露的 wayland socket（排除 lock/renderD/host）
for i in $(seq 1 10); do
  CD=$(ls -t "$XDG_RUNTIME_DIR"/wayland-* 2>/dev/null | grep -vE "lock|renderD|host" | head -1)
  [ -n "$CD" ] && break; sleep 1
done
export WAYLAND_DISPLAY=$(basename "${CD:-wayland-1}")
/usr/bin/cosmic-bg    >/tmp/cosmic-bg.log 2>&1 &
sleep 1
/usr/bin/cosmic-panel >/tmp/cosmic-panel.log 2>&1 &
wait $COMP
SESSIONEOF
sudo chmod 755 "$WORK_DIR/rootfs/usr/local/lib/agentx/start-cosmic-session.sh"
echo "  会话启动脚本 + panel config 烤入"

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
Environment=ROOT_IDENTITY_URL=https://www.aiagentnet.cloud
Environment=AGENTX_PERMISSION_PROFILE=operator_full
Environment=AGENTX_OPERATOR_ALLOWED_TOOLS=*
Environment=ROOT_EOS_URL=https://eos-gating.aiagentnet.cloud
Environment=OFFICE_EOS_THIN_HMAC_KEY_ID=office-eos-thin-v1
Environment=AX_ORG_ID=
Environment=OFFICE_INSTANCE_FINGERPRINT_HASH=
Environment=OFFICE_EOS_THIN_TIMEOUT_MS=5000
EnvironmentFile=-/etc/agentx/eos.env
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
Environment=AGENTX_API_BIND=127.0.0.1:18086
EnvironmentFile=-/etc/agentx/eos.env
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
Environment=DATABASE_URL=postgresql://postgres@/agentx_office?host=/opt/agentx/pg/sock
EnvironmentFile=-/etc/agentx/eos.env
ExecStart=/usr/local/bin/office-suite-api
Restart=on-failure
RestartSec=5
[Install]
WantedBy=multi-user.target
EOF
# agentx-cosmic（桌面会话·graphical.target·tty1）
sudo tee "$UNIT_DST/agentx-cosmic.service" >/dev/null <<'EOF'
[Unit]
Description=AgentOS X COSMIC desktop session (auto-login·seat0)
After=systemd-user-sessions.service seatd.service agentx-daemon.service
Wants=seatd.service
Conflicts=getty@tty1.service
After=getty@tty1.service
[Service]
Type=simple
User=agentx
Group=agentx
PAMName=login
TTYPath=/dev/tty1
TTYReset=yes
TTYVHangup=yes
Environment=XDG_RUNTIME_DIR=/run/user/1000
Environment=HOME=/home/agentx
Environment=LIBSEAT_BACKEND=seatd
ExecStart=/usr/local/lib/agentx/start-cosmic-session.sh
Restart=always
RestartSec=3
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
            -G video,render,input,seat,tty -c "AgentOS X" agentx
  # 自动登录会话用户无需密码（个人桌面·首配走 applet）
  passwd -d agentx || true
  mkdir -p /opt/agentx /opt/agentx/run /opt/agentx/pg /home/agentx
  chown -R agentx:agentx /opt/agentx /home/agentx

  # enable services
  systemctl enable systemd-networkd.service  || true
  systemctl enable systemd-resolved.service  || true
  systemctl enable systemd-timesyncd.service || true
  systemctl enable seatd.service             || true
  systemctl enable agentx-pg-init.service
  systemctl enable agentx-firewall.service
  systemctl enable agentx-daemon.service
  systemctl enable agentx-api.service        || true
  systemctl enable office-suite-api.service  || true
  systemctl enable agentx-cosmic.service

  # 桌面：default.target = graphical.target
  systemctl set-default graphical.target
  # 禁 getty@tty1（agentx-cosmic 独占 tty1 出 scanout）
  systemctl disable getty@tty1.service || true
  systemctl enable getty@ttyS0.service || true
'
for m in dev sys proc; do sudo umount -lf "$WORK_DIR/rootfs/$m" 2>/dev/null || true; done

echo "=== [6c/9] 默认 DHCP 网络 + NTP + 横幅 ==="
sudo mkdir -p "$WORK_DIR/rootfs/etc/systemd/network"
sudo tee "$WORK_DIR/rootfs/etc/systemd/network/10-dhcp-en.network" >/dev/null <<'EOF'
[Match]
Name=en* eth* wl*
[Network]
DHCP=yes
[DHCPv4]
RouteMetric=100
EOF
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

echo "=== [7/9] 打包 squashfs ==="
sudo mksquashfs "$WORK_DIR/rootfs" "$WORK_DIR/iso/live/filesystem.squashfs" \
  -comp xz -b 1M -no-exports -no-progress -quiet

echo "=== [8/9] kernel + initrd + GRUB ==="
KERNEL=$(sudo ls "$WORK_DIR/rootfs/boot/vmlinuz-"* | head -1)
INITRD=$(sudo ls "$WORK_DIR/rootfs/boot/initrd.img-"* | head -1)
sudo cp "$KERNEL" "$WORK_DIR/iso/boot/vmlinuz"
sudo cp "$INITRD" "$WORK_DIR/iso/boot/initrd.img"
sudo tee "$WORK_DIR/iso/boot/grub/grub.cfg" >/dev/null <<'GRUB_EOF'
set default=0
set timeout=5
menuentry "AgentOS X Desktop (COSMIC)" {
    linux /boot/vmlinuz boot=live quiet console=tty0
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
echo "-- COSMIC 底座 + applet --"
check "cosmic-comp"       "$ROOTFS/usr/bin/cosmic-comp"
check "cosmic-panel"      "$ROOTFS/usr/bin/cosmic-panel"
check "cosmic-bg"         "$ROOTFS/usr/bin/cosmic-bg"
check "cosmic-applet-agentx" "$ROOTFS/usr/bin/cosmic-applet-agentx"
check "applet .desktop"   "$ROOTFS/usr/share/applications/net.agentnet.CosmicAppletAgentX.desktop"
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
for u in agentx-cosmic agentx-daemon agentx-pg-init office-suite-api seatd; do
  if sudo test -e "$ROOTFS/etc/systemd/system/$u.service" || sudo test -e "$ROOTFS/usr/lib/systemd/system/$u.service"; then
    printf '  [OK]   %-40s\n' "unit $u"; else printf '  [MISS] %-40s\n' "unit $u"; CHECK_OK=0; fi
done
DEFAULT_LINK=$(sudo readlink "$ROOTFS/etc/systemd/system/default.target" 2>/dev/null || true)
if printf '%s' "$DEFAULT_LINK" | grep -q "graphical.target"; then printf '  [OK]   %-40s\n' "default.target → graphical"; else printf '  [MISS] %-40s (=%s)\n' "default.target → graphical" "${DEFAULT_LINK:-未设}"; CHECK_OK=0; fi
echo "-- 桌面用户 + GUI 系统库 --"
if sudo chroot "$ROOTFS" getent passwd agentx >/dev/null 2>&1; then printf '  [OK]   %-40s\n' "用户 agentx"; else printf '  [MISS] %-40s\n' "用户 agentx"; CHECK_OK=0; fi
check "seatd binary"   "$ROOTFS/usr/sbin/seatd"
check_soft "Xwayland"  "$ROOTFS/usr/bin/Xwayland"
# headless Chromium（browser.*/web.search 硬依赖·路径含版本 rev 故用 glob·防再被丢=搜索不可用）
if sudo sh -c "ls $ROOTFS/opt/agentx/browsers/*/chrome*/headless_shell $ROOTFS/opt/agentx/browsers/*/*/chrome-headless-shell" >/dev/null 2>&1; then printf '  [OK]   %-40s\n' "headless Chromium (browser/web.search)"; else printf '  [MISS] %-40s\n' "headless Chromium (browser/web.search)"; CHECK_OK=0; fi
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
