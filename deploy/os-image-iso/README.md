# AgentOS X 可启动 ISO（模型 B·P0-0 全量自洽 + P0-5a installed 启动编排·2026-06-13）

裸机/VM 从 ISO boot。**两段 PID1 语义**（Path B）：
- **live ISO**：内核 `init=…agentx run-init` → **agentx 当 PID1** 跑 GUI 安装器（选盘→装盘→重启）。
- **installed 系统**（装完重启后）：**systemd 当 PID1** → seatd + networkd → `agentx-gui`（自动模式 firstboot/对话）+ `agentx-daemon`（agent 自驱）。

**P0-0 目标**：单个 ISO 把所有产物（agentx binary + 嵌入式 PG + 安装器工具 + kernel/initrd
+ GUI 安装器 manifest + installed 系统 systemd 单元）全烤进去，**boot 后零外部下载依赖**。
**P0-5a**：base 改 Ubuntu noble（glibc 2.39·与宇 host 一致）+ installed 系统 systemd 启动链接通。

> 旧基线（2026-06-06）：已在宇 example-server-01 真构建 + qemu boot 验证 agentx 真当 PID1。
> P0-0 在该主干上做增量扩展（不推翻 debootstrap/mksquashfs/grub-mkrescue 链）。

---

## 1. 目录结构

```
deploy/os-image-iso/
├── build-iso.sh    # 宇一键构建（debootstrap → 烤 binary/PG/工具/systemd单元 → squashfs → grub-mkrescue → 自检）
├── grub.cfg        # GRUB 引导（tty0 GUI + ttyS0 串口调试双菜单·live init= 抢 PID1）
├── system.json     # live 服务清单（boot 即弹 GUI 安装器·非心跳 demo·复制进 rootfs /etc/agentx/）
├── systemd/        # installed 系统单元（P0-5a·烤进 rootfs /etc/systemd/system + chroot enable + set-default）
│   ├── agentx.target          # default.target：Wants gui + daemon
│   ├── agentx-gui.service      # agentx gui --home /opt/agentx --mode auto（firstboot↔对话自动切）
│   ├── agentx-daemon.service   # agentx run --foreground（agent 自驱 daemon）
│   ├── agentx-firewall.service # agentx firewall apply（T4·开机先于 networkd 下 default-deny nftables）
│   └── seatd.service           # DRM master broker（GUI 前置）
└── README.md
deploy/embedded-pg/assemble_embedded_pg.sh   # 嵌入式 PG+pgvector 组装（build-iso 调用）
```

产出 `*.iso` 是构建产物，不入 git（见仓库 .gitignore）。

## 1b. 烤进 ISO 的全量产物（P0-0 自洽清单）

| 产物 | rootfs 落点 | 来源 | 代码咬合点 |
|---|---|---|---|
| agentx binary + symlink | `/usr/local/bin/agentx`（+ `/usr/bin/agentx`）| `AGENTX_BINARY`（宇 build）| PID1 entrypoint |
| 嵌入式 PG+pgvector | `/opt/agentx/runtime/pg/{bin,lib,share}` | `assemble_embedded_pg.sh` 或 `PG_RUNTIME` | `pg_embedded.rs::connect_embedded` 读 `<AGENTX_HOME>/runtime/pg/bin/` |
| 安装器 shell-out 工具 | rootfs PATH | debootstrap `--include` | `install_disk.rs`（P0-1）shell out |
| kernel + initrd | ISO `/boot/{vmlinuz,initrd.img}` | rootfs `linux-image-amd64` + `initramfs-tools` | grub.cfg boot |
| live GUI 安装器 manifest | `/etc/agentx/system.json` | 本目录 system.json | `os_init.rs::ManifestConfig` → run-init |
| NTP 校时配置（T1） | `/etc/systemd/timesyncd.conf` | build-iso.sh 现写（国内池 ntp.aliyun.com + cn.pool.ntp.org）| daemon HMAC ±300s 时间窗（树根防重放）·时钟漂移即认证失败 |

固定 `AGENTX_HOME=/opt/agentx`（live system.json env + PG 装配路径一致）。
安装器 shell-out 工具：`lsblk parted sgdisk mkfs.fat mkfs.ext4 rsync unsquashfs grub-install efibootmgr`。
字体已 `include_bytes!` 进 binary，无需 fonts 资产。

---

## 2. 工具链与架构（实测收敛）

**弃 mkosi**（`Format=disk` 出 `.raw` 不出 ISO·`Format=cdrom` 弱）→ 用 **debootstrap + mksquashfs + grub-mkrescue(xorriso)**，Ubuntu 24.04 宿主上出 ISO 最可靠。

```
宇 host cargo build --release -p agentx-cli        # noble↔noble 同 glibc 2.39·host 直编
    → agentx glibc 动态二进制（GUI 依赖系统库 libdrm/libinput/libgbm/libseat/libvulkan）
    ↓
debootstrap Ubuntu noble minbase rootfs（DISTRO=ubuntu SUITE=noble·可覆盖）
    （--include linux-image-generic + live-boot + systemd-sysv + systemd-resolved
      + systemd-timesyncd（NTP 校时·T1）+ seatd + udev + busybox + 安装器工具 + GUI 运行时库）
    → cp agentx → /usr/local/bin/agentx + cp system.json → /etc/agentx/
    → 烤 systemd/ 单元 → /etc/systemd/system/ + chroot enable + set-default agentx.target
    → mksquashfs rootfs → filesystem.squashfs
    → 摘 vmlinuz + initrd 进 /boot
    → grub-mkrescue 组装 bootable ISO（El Torito）
    ↓
agentx-os.iso

boot 序列：
  [live ISO]   GRUB → vmlinuz+initrd（boot=live 挂 squashfs）
       → init=/usr/local/bin/agentx -- run-init --manifest /etc/agentx/system.json
       → agentx 作为 PID1，run-init 拉 GUI 安装器（选盘→装盘→重启）
  [installed]  装盘后 grub-install 写的引导 → systemd 当 PID1 → agentx.target（default）
       → agentx-firewall.service（先于 networkd 下 default-deny nftables）
       → seatd + systemd-networkd → agentx-gui.service（--mode auto）+ agentx-daemon.service
```

**关键设计**：
- live ISO 用内核 `init=` 让 **agentx 抢占 PID1** 跑安装器（绕过 systemd·实测无 panic·不动）。
- installed 系统由 **systemd 当 PID1**（agentx.target=default.target），systemd 兜底 udev/挂载/
  日志/网络持久化（Path B 不重造），agentx 当用户态灵魂/外壳/daemon。

---

## 3. 宇构建（runbook·只在宇 Linux 执行·本机 macOS 不支持）

```bash
ssh example-server-01
cd ~/agentx-build/产品线/AgentOS\ X/代码     # 注意：AgentOS X 代码树（非旧 AGENT X）

# 1. 构建工具 + ubuntu-keyring + 嵌入式 PG 源（首次·幂等）
sudo apt-get install -y debootstrap ubuntu-keyring squashfs-tools \
    grub-pc-bin grub-efi-amd64-bin xorriso \
    postgresql-16 postgresql-16-pgvector   # assemble_embedded_pg.sh 取源

# 2. host glibc 直编（noble↔noble 同 glibc 2.39·见下 §glibc 铁律）
cargo build --release -p agentx-cli
objdump -T target/release/agentx | grep -o 'GLIBC_[0-9.]*' | sort -V | tail -1   # 应 ≤ 2.39

# 3. 出自洽 ISO（变量化·默认 ubuntu noble）
AGENTX_BINARY="$PWD/target/release/agentx" \
  bash deploy/os-image-iso/build-iso.sh /tmp/agentx-os.iso
# 末尾「烤进清单」自检：binary/PG/工具/kernel+initrd/system.json/systemd单元/GUI库/NTP校时/default.target 全 [OK] 才自洽。
```

### 🔴 glibc 铁律（P0-5a 起 base=Ubuntu noble）

ISO 内 userland = **Ubuntu 24.04 noble（glibc 2.39）**，与宇构建机（Ubuntu 24.04·glibc 2.39）
**同版本系统库**。这样 host 直编的 agentx GUI binary（含 libdrm/libinput/libgbm/libseat/libvulkan
系统库依赖）在 rootfs 里**原生跑**，无需 musl/zigbuild 跨 glibc——避开 GUI 系统库交叉编译。
- **A) host glibc 直编（推荐）**：`cargo build --release -p agentx-cli`，产物 `target/release/agentx`。
- **B) musl 静态（仍合法）**：`--target x86_64-unknown-linux-musl`；但 GUI 动态库链接仍依赖 rootfs 系统库。
- 部署前自检：`objdump -T <binary> | grep -o "GLIBC_[0-9.]*" | sort -V | tail -1` ≤ 2.39。
- 回退 Debian bookworm：`DISTRO=debian SUITE=bookworm bash build-iso.sh`（此时 binary 须按 ≤2.36 编）。

> reqwest 已切 `default-features=false, rustls-tls`，绕开 openssl-sys，musl 静态编译通过；
> rustls 用内置 webpki-roots，不依赖系统证书库（更适合裸机）。

### 变量化覆盖

| 变量 | 含义 | 默认 |
|---|---|---|
| `DISTRO` | base 发行版（ubuntu / debian）| `ubuntu` |
| `SUITE` | 套件（noble / bookworm …）| `noble` |
| `MIRROR` | apt 镜像 | 按 DISTRO（ubuntu archive / debian deb）|
| `AGENTX_BINARY` | agentx release binary 路径（兼容旧 `AGENTX_BIN`）| 宇默认 host 直编产物 `target/release/agentx` |
| `PG_RUNTIME` | 预组装好的 `runtime/pg` 目录（含 bin/lib/share）| 空 → 现场调 assemble_embedded_pg.sh |
| `PG_MAJOR` | 现场组装的 PG 大版本 | 16 |

---

## 3b. installed 系统启动链（P0-5a·systemd PID1）

装盘重启后由 **systemd 当 PID1**，`agentx.target`（= `default.target`，build-iso `set-default`）拉起：

```
systemd (PID1)
  └─ multi-user.target（udev / 挂载 / journald / 网络底座·Path B 兜底）
       ├─ agentx-firewall.service  # T4·oneshot·Before networkd：下 default-deny nftables（inet agentx_fw）
       ├─ seatd.service            # DRM master broker（libseat 后端·GUI 前置）
       ├─ systemd-networkd.service # 网络（firstboot 写的 10-agentx.network 生效）
       └─ agentx.target (default)
            ├─ agentx-gui.service     # agentx gui --home /opt/agentx --mode auto
            │     auto = 探测 /opt/agentx/firstboot.json：
            │       无 → firstboot 三步配置（网络/LLM/身份），内部 Done 后切 conversation
            │       有 → 直接 conversation（对话主入口）
            │     单一常驻 GUI 入口·首启与后续同一 service·无需单独 firstboot.service
            │     Environment: AGENTX_HOME=/opt/agentx + LIBSEAT_BACKEND=seatd
            │     v1 root 运行拿 DRM master（TODO P1 降权 seat 组）；TTYPath=/dev/tty1
            └─ agentx-daemon.service  # agentx run --foreground（agent 自驱 daemon·心跳/记忆/PG 监控）
                  Environment: AGENTX_HOME=/opt/agentx
```

**AGENTX_HOME=/opt/agentx 一致性铁律**：firstboot 写（`FirstbootApplier` 落 `llm.json` /
`firstboot.json`）、daemon 读、gui auto 模式探测、reply 桥读——全部同一 home，单元 `Environment` +
`--home /opt/agentx` + `firstboot_apply::AGENTX_HOME_DEFAULT` 三处对齐。

> **--home 作为 global 参数**：`agentx --home` 已设 `global=true`，故 service 的
> `agentx gui --home /opt/agentx --mode auto` / `agentx run --foreground` 形态（home 在子命令后）合法；
> `env=AGENTX_HOME` 亦兜底（单元 Environment 已设）。

> **auto 模式探测点**：`<home>/firstboot.json`（= `firstboot_apply::FIRSTBOOT_SNAPSHOT_FILE`）。
> firstboot 配完由 `FirstbootApplier::persist_firstboot` 落该文件，下次重启 gui 即走 conversation。

---

## 4. VM 验证（qemu·实测命令）

```bash
qemu-system-x86_64 -m 2G -cdrom /tmp/agentx-os.iso -boot d -no-reboot -nographic
# UEFI 模式加 -bios /usr/share/ovmf/OVMF.fd（sudo apt install ovmf）
```

**验收标准（实测通过证据·2026-06-06 v5.iso 340MB）：** 串口日志出现
```
[agentx] starting as init (PID1) with manifest /etc/agentx/system.json
[agentx-init] booted; running as PID 1
```
agentx 进入 run-init supervisor 循环，VM 不 panic、持续存活。

> ⚠️ PID1 当前是**串口日志间接证据**（qemu 无交互 shell 未跑 `cat /proc/1/comm`）。
> 拿硬证据：ISO 加 `-serial telnet::4444,server,nowait` 从第二终端连进去执行 `cat /proc/1/comm`，
> 或让 system.json spawn 一个 `/bin/sh` 保活后 SSH 进核查。

---

## 5. P0-6 真机验收（宇上真构 ISO + qemu boot·待验清单）

P0-5a 只写了代码/脚本/单元事实（**未在本机编译/构建**）。真验在宇上：

### 构建（宇 example-server-01·Ubuntu 24.04）
1. `cargo build --release -p agentx-cli`（host glibc 直编）；`objdump -T target/release/agentx | grep GLIBC | sort -V | tail -1` ≤ 2.39。
2. `AGENTX_BINARY=$PWD/target/release/agentx bash deploy/os-image-iso/build-iso.sh /tmp/agentx-os.iso`。
3. 自检全 [OK]：尤其新增项 seatd binary / nft (T4 防火墙) / 5 个 systemd 单元 / `default.target → agentx.target` /
   `agentx.target.wants/` 下 gui+daemon enable / 5 个 GUI 系统库 ldconfig 可见。
   - 风险：noble universe 组件（seatd / mesa-vulkan-drivers）需 `--components=main,universe`（已设）；
     若仍 MISS，核 debootstrap 是否拉到 universe，或镜像是否含 universe。

### qemu boot 验（UEFI·有图形）
4. live：`qemu-system-x86_64 -m 4G -enable-kvm -cdrom agentx-os.iso -bios OVMF.fd`
   → 应弹 GUI 安装器（DRM/KMS·seatd 拿 master）。选盘→装盘→重启。
5. installed：装到 qemu 虚拟磁盘后从磁盘 boot（去掉 -cdrom）
   → systemd PID1 起来 → **首启** agentx-gui 走 **firstboot**（无 /opt/agentx/firstboot.json）→
     配网/LLM/身份 → 配完切 conversation；agentx-daemon 起来跑自驱。
   → **再次重启** → agentx-gui 检测到 firstboot.json → 直接 **conversation**。
6. 硬证据：`systemctl status agentx.target agentx-gui agentx-daemon seatd`、
   `systemctl get-default`（= agentx.target）、`journalctl -u agentx-gui`、`cat /proc/1/comm`（=systemd）。
7. NTP 校时（T1）硬证据：`timedatectl`（System clock synchronized: yes / NTP service: active）、
   `systemctl status systemd-timesyncd`（active）、`timedatectl show-timesync`（ServerName/ServerAddress = ntp.aliyun.com 等）。
   时钟同步是 agentx-daemon HMAC 鉴权（±300s 防重放窗口）的硬前置。

### 已知待办 / 风险
- **GUI 拿 DRM master**：v1 root 运行 + seatd。qemu 需 virtio-gpu（DRM 设备）；若无 DRM 设备，GUI 起不来——
  qemu 加 `-vga virtio` 或 `-device virtio-gpu-pci`。降权到 seat 组专用用户 = P1。
- **tty1 抢占**：agentx-gui 设 `TTYPath=/dev/tty1` + `StandardInput=tty`；若与 getty@tty1 冲突，
  需 `systemctl disable getty@tty1`（TODO·真机若 tty 抢输入再补）。
- **seatd 单元重名**：noble seatd 包可能自带 seatd.service；我们烤入的 /etc 单元覆盖 /lib，enable 以 /etc 为准（已注明）。
- **installed grub 引导**：装盘 grub.cfg 由 P0-1/P0-2 `install_disk.rs` 写（systemd PID1·非 agentx run-init）；
  本任务只管 installed 系统单元，未改装盘 grub 写法——需与 P0-1 grub.cfg `init=`/`default` 语义对齐（验收点）。
- **initrd 模块**：依赖 initramfs-tools 默认 `MODULES=most`（全量·boot 最稳·体积换可靠）；`MODULES=dep` 精简需补 DRM/squashfs/ext4/vfat/usb-storage（TODO）。
- live PID1 硬证据：见 §4（telnet serial / SSH 进核查）。
- 参考：容器方案 `deploy/os-image/`（PID1 语义等价·run-init 同代码路径）。
