//! 装盘后端（P0-1）：把 AgentOS X live 系统装进目标硬盘。
//!
//! 纯 Rust 编排 + shell out 标准工具（机制复用，不重造分区/文件系统/引导）。
//! 全部外部工具走 [`std::process::Command`]，解析退出码 + stderr。
//!
//! 安全红线：
//!   - **绝不把 live 启动介质本身列为/接受为安装目标**（枚举阶段过滤 + install 入口二次校验）。
//!   - `AGENTX_INSTALL_DRY_RUN=1`：只打印命令不真写盘（CI/测试用）。
//!   - 每步失败明确 [`DiskInstallError`]，且经 [`MountGuard`] Drop 兜底卸载，不留半挂载。
//!
//! 写盘后端：本模块只暴露物理模型（[`BlockDevice`]，含 `/dev/...` 路径）+ 安装编排。
//!   - `DiskInstaller::install` 通过 `progress_cb` 回调把 (step_name, percent) 回灌给调用方。
//!   - COSMIC 桌面路线下，装盘由 `deploy/desktop-image/install-to-disk.sh` 驱动；本模块提供 Rust 侧编排能力。

use std::path::PathBuf;
use std::process::Command;

// ─── 物理块设备模型（lsblk 解析结果） ────────────────────────────────────────

/// 单个块设备（来自 `lsblk -J -b` 的一个顶层 device 节点）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockDevice {
    /// 设备名（lsblk 的 NAME，如 `sda` / `nvme0n1`），不含 `/dev/` 前缀。
    pub name: String,
    /// 设备节点绝对路径（如 `/dev/sda`）。
    pub path: PathBuf,
    /// 容量（字节，来自 `-b` 输出）。
    pub size_bytes: u64,
    /// 型号字符串（lsblk MODEL，可能为空）。
    pub model: String,
    /// 是否可移动介质（lsblk RM=1，常见于 U 盘 live 介质）。
    pub removable: bool,
    /// 是否只读（lsblk RO=1）。
    pub read_only: bool,
    /// lsblk TYPE（`disk` / `loop` / `rom` 等）。
    pub dev_type: String,
    /// 本设备或其任一子分区是否挂载着 live 根（`/` 或 live 介质典型挂载点）。
    pub hosts_live_root: bool,
}

impl BlockDevice {
    /// 容量换算成 GB（向下取整，展示用）。
    pub fn size_gb(&self) -> u32 {
        (self.size_bytes / 1_000_000_000) as u32
    }

    /// 是否疑似 live 启动介质本身（安全判据：挂载着 live 根 / loop / rom / 只读）。
    ///
    /// 注意：`removable` 单独不足以判 live（普通可移动盘也是合法安装目标），
    /// 因此 removable 只在「同时挂载着 live 根」时才计入；这里只把确定性信号纳入。
    pub fn is_live_medium(&self) -> bool {
        self.hosts_live_root
            || self.read_only
            || self.dev_type == "loop"
            || self.dev_type == "rom"
    }

    /// 是否是合法安装目标：是真实磁盘（type=disk）、非 live、非只读。
    pub fn is_installable(&self) -> bool {
        self.dev_type == "disk" && !self.is_live_medium()
    }

    /// 推导 EFI / root 分区设备路径。
    ///
    /// nvme / mmcblk / loop 这类「名字以数字结尾」的设备分区带 `p` 前缀
    /// （`nvme0n1` → `nvme0n1p1`），普通 sd 设备直接追加数字（`sda` → `sda1`）。
    pub fn partition_path(&self, index: u32) -> PathBuf {
        let last_is_digit = self
            .name
            .chars()
            .last()
            .map(|c| c.is_ascii_digit())
            .unwrap_or(false);
        let sep = if last_is_digit { "p" } else { "" };
        PathBuf::from(format!("/dev/{}{sep}{index}", self.name))
    }
}

// ─── lsblk JSON 解析（不依赖 serde 的手写解析以保持低耦合？→ 用 serde_json） ──

/// lsblk `-J` 顶层结构。
#[derive(Debug, serde::Deserialize)]
struct LsblkRoot {
    #[serde(default)]
    blockdevices: Vec<LsblkNode>,
}

/// lsblk 设备节点（递归含 children=分区）。字段全 Option，缺省容错。
#[derive(Debug, serde::Deserialize)]
struct LsblkNode {
    name: String,
    /// `-b` 下 size 是数字；但部分 util-linux 版本仍输出字符串，故双容。
    #[serde(default, deserialize_with = "de_u64_loose")]
    size: u64,
    #[serde(default)]
    model: Option<String>,
    #[serde(default, rename = "type")]
    dev_type: Option<String>,
    #[serde(default, deserialize_with = "de_bool_loose")]
    rm: bool,
    #[serde(default, deserialize_with = "de_bool_loose")]
    ro: bool,
    #[serde(default)]
    mountpoint: Option<String>,
    #[serde(default)]
    children: Vec<LsblkNode>,
}

/// 宽松 u64 反序列化：接受数字、数字字符串、null。
fn de_u64_loose<'de, D>(d: D) -> Result<u64, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::Deserialize;
    let v = serde_json::Value::deserialize(d)?;
    Ok(match v {
        serde_json::Value::Number(n) => n.as_u64().unwrap_or(0),
        serde_json::Value::String(s) => s.trim().parse().unwrap_or(0),
        _ => 0,
    })
}

/// 宽松 bool 反序列化：接受 bool、`"1"`/`"0"`、`"true"`/`"false"`、数字、null。
fn de_bool_loose<'de, D>(d: D) -> Result<bool, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::Deserialize;
    let v = serde_json::Value::deserialize(d)?;
    Ok(match v {
        serde_json::Value::Bool(b) => b,
        serde_json::Value::Number(n) => n.as_i64().unwrap_or(0) != 0,
        serde_json::Value::String(s) => matches!(s.trim(), "1" | "true" | "TRUE"),
        _ => false,
    })
}

/// live 介质挂载点判据。
///
/// **禁止**把裸 `/` 当成 live：已装系统的 root 分区挂在 `/`，若算 live
/// 会导致「唯一系统盘」被过滤 → GUI 显示 **No disks found**（x.0.3-test 实测）。
/// live 介质特征：`/run/live/*`、`/lib/live/*`、`/cdrom` 等。
fn is_live_mountpoint(mp: &str) -> bool {
    matches!(
        mp,
        "/run/live/medium"
            | "/lib/live/mount/medium"
            | "/lib/live/mount/rootfs"
            | "/cdrom"
            | "/run/live/rootfs"
            | "/run/initramfs/live"
    ) || mp.starts_with("/run/live/")
        || mp.starts_with("/lib/live/")
        || mp.starts_with("/run/initramfs/live")
}

/// 递归判断节点（含其子分区）是否挂载着 live 根。
fn node_hosts_live_root(node: &LsblkNode) -> bool {
    if let Some(mp) = node.mountpoint.as_deref() {
        if is_live_mountpoint(mp) {
            return true;
        }
    }
    node.children.iter().any(node_hosts_live_root)
}

/// 把 lsblk 一个顶层节点折算成 [`BlockDevice`]。
fn node_to_block_device(node: &LsblkNode) -> BlockDevice {
    BlockDevice {
        name: node.name.clone(),
        path: PathBuf::from(format!("/dev/{}", node.name)),
        size_bytes: node.size,
        model: node.model.clone().unwrap_or_default().trim().to_string(),
        removable: node.rm,
        read_only: node.ro,
        dev_type: node.dev_type.clone().unwrap_or_default(),
        hosts_live_root: node_hosts_live_root(node),
    }
}

/// 解析 `lsblk -J -b` 的 JSON 文本为块设备列表（仅顶层 disk 级，过滤分区子节点）。
///
/// 公开供测试用 fixture 注入；生产路径见 [`enumerate_disks`]。
pub fn parse_lsblk_json(json: &str) -> Result<Vec<BlockDevice>, DiskInstallError> {
    let root: LsblkRoot = serde_json::from_str(json)
        .map_err(|e| DiskInstallError::Enumerate(format!("lsblk JSON 解析失败: {e}")))?;
    Ok(root
        .blockdevices
        .iter()
        // 只保留物理磁盘类设备（disk）；loop/rom 等仍纳入以便上层看到「为何不可装」，
        // 但 ram / 无名节点剔除。
        .filter(|n| !n.name.is_empty())
        .map(node_to_block_device)
        .collect())
}

/// 枚举本机块设备（真实路径：shell out `lsblk -J -b -o ...`）。
///
/// 返回**全部** disk 级设备（含 live 介质，由 `is_live_medium()` / `is_installable()` 标记），
/// 让上层 UI 能展示「这块是启动介质、不可选」而非凭空消失。
pub fn enumerate_disks() -> Result<Vec<BlockDevice>, DiskInstallError> {
    let output = Command::new("lsblk")
        .args([
            "-J",
            "-b",
            "-o",
            "NAME,SIZE,MODEL,TYPE,RM,RO,MOUNTPOINT",
        ])
        .output()
        .map_err(|e| DiskInstallError::Enumerate(format!("spawn lsblk: {e}")))?;
    if !output.status.success() {
        return Err(DiskInstallError::Enumerate(format!(
            "lsblk exited {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        )));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    parse_lsblk_json(&text)
}

/// 仅返回可作为安装目标的磁盘（已过滤 live 介质 / 只读 / loop / rom）。
pub fn enumerate_installable_disks() -> Result<Vec<BlockDevice>, DiskInstallError> {
    Ok(enumerate_disks()?
        .into_iter()
        .filter(BlockDevice::is_installable)
        .collect())
}

// ─── 错误类型 ────────────────────────────────────────────────────────────────

#[derive(Debug, thiserror::Error)]
pub enum DiskInstallError {
    #[error("磁盘枚举失败: {0}")]
    Enumerate(String),
    #[error("拒绝安装：目标是 live 启动介质或非法目标 ({0})")]
    RefusedTarget(String),
    #[error("分区失败: {0}")]
    Partition(String),
    #[error("加密失败: {0}")]
    Encrypt(String),
    #[error("RAID 组建失败: {0}")]
    Raid(String),
    #[error("LVM 创建失败: {0}")]
    Lvm(String),
    #[error("swap 配置失败: {0}")]
    Swap(String),
    #[error("crypttab 配置失败: {0}")]
    Crypttab(String),
    #[error("格式化失败: {0}")]
    Mkfs(String),
    #[error("挂载失败: {0}")]
    Mount(String),
    #[error("rootfs 复制失败: {0}")]
    Rootfs(String),
    #[error("生成 fstab 失败: {0}")]
    Fstab(String),
    #[error("引导器安装失败: {0}")]
    Grub(String),
    #[error("清理失败: {0}")]
    Cleanup(String),
    #[error("io 错误: {0}")]
    Io(#[from] std::io::Error),
}

// ─── 安装高级选项（D-1..D-9） ────────────────────────────────────────────────
//
// 安装器 GUI（installer.rs 状态机）把用户在「高级选项」/「自定义分区」页的选择折成
// 本结构，传给 InstallTarget::with_options。所有字段默认即「当前自动布局」
// （GPT EFI 512M + root ext4 占满剩余·非加密·无 swap·无 LVM/RAID·非 Secure Boot·不双系统），
// 这样旧调用点 InstallTarget::new(disk) 行为不变。
//
// 写盘逻辑根据本结构在 step_* 里分支；每项都走 dry-run 可测路径。

/// root 文件系统承载方式（D-3/D-4/D-5 互斥布局选择）。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum RootLayout {
    /// 默认：root 分区直接 ext4（当前行为）。
    #[default]
    Plain,
    /// LVM（D-5）：root 分区作 PV → VG → 一个 root LV（可选 swap LV）。
    Lvm {
        /// 卷组名（默认 `agentx`）。
        vg_name: String,
        /// root LV 名（默认 `root`）。
        root_lv: String,
        /// swap LV 大小（MiB·0=不建 swap LV）。
        swap_mib: u64,
    },
    /// 软 RAID（D-5·服务器场景）：多盘 mdadm 阵列承载 root。
    /// `members` 是参与阵列的**额外**块设备路径（不含主 disk 的 root 分区，
    /// 主 disk root 分区自动作为成员之一）。
    Raid {
        /// RAID 级别（`1`/`0`/`5`/`10` 等·透传给 mdadm `--level`）。
        level: String,
        /// 额外成员设备整盘路径（如 `/dev/sdb`·将取其分区2作成员）。
        members: Vec<PathBuf>,
        /// md 设备名（默认 `/dev/md0`）。
        md_dev: PathBuf,
    },
}

/// 磁盘加密设置（D-1/D-2）。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EncryptionOpts {
    /// 是否对 root 启用 LUKS 加密（D-1）。
    pub enabled: bool,
    /// 解锁口令（首配输入·dry-run 下不落盘只走 `--key-file -` stdin 占位）。
    /// 真模式经 stdin 喂给 cryptsetup，不出现在命令行（防进程表泄漏）。
    pub passphrase: String,
    /// LUKS 映射名（解锁后 `/dev/mapper/<name>`·默认 `agentx-root`）。
    pub mapper_name: String,
}

/// swap 设置（D-4·hibernate 前置）。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum SwapKind {
    /// 不建 swap（默认）。
    #[default]
    None,
    /// 独立 swap 分区（GPT 第 3 分区·typecode 8200）。
    Partition { size_mib: u64 },
    /// root 上的 swapfile（`/swapfile`·大小 MiB）。
    File { size_mib: u64 },
}

/// 安装高级选项聚合（D-1..D-9）。
#[derive(Debug, Clone, Default)]
pub struct InstallOptions {
    /// D-1/D-2：root LUKS 加密。
    pub encryption: EncryptionOpts,
    /// D-3：自定义分区开关（true=尊重 `efi_size_mib`/`swap` 等用户值；
    /// false=纯自动默认布局）。语义层标记，便于 GUI/审计区分「自动 vs 自定义」。
    pub custom_partition: bool,
    /// D-4：swap 方案。
    pub swap: SwapKind,
    /// D-3/D-5：root 承载布局（Plain / LVM / RAID）。
    pub root_layout: RootLayout,
    /// D-7：Secure Boot（shim + 签名内核·grub-install --uefi-secure-boot）。
    pub secure_boot: bool,
    /// D-8：双系统共存（os-prober 探测既有 OS·不 zap 全盘·保留既有分区）。
    /// 注意：开启后分区步骤改为「在空闲空间新建」而非 `--zap-all`，
    /// 调用方须保证 disk 已有空闲空间（GUI 自定义分区页负责）。
    pub dual_boot: bool,
    /// D-9：网络/PXE 安装（netboot 入口·后置最低优先·当前仅记录意图 + 桩）。
    pub netboot: bool,
}

/// D-4 swap 分区场景下 root 分区应留多大（MiB）。
///
/// 当前实现：root 占「整盘 - EFI - swap」。整盘容量从 disk.size_bytes 换算；
/// 为留 GPT 对齐/备份头余量，再保守扣 64MiB。最小保 4096MiB（防超小盘算成负数）。
/// dual_boot 时本函数语义不适用（那条路径不预留固定 root·由 GUI 自定义分区指定），
/// 调用方仅在非 dual_boot + SwapKind::Partition 时使用。
fn root_size_with_swap_reserve(target: &InstallTarget, swap_mib: u64) -> u64 {
    let total_mib = target.disk.size_bytes / 1_048_576; // bytes → MiB
    let reserved = target.efi_size_mib + swap_mib + 64;
    total_mib.saturating_sub(reserved).max(4096)
}

// ─── 安装目标配置 ────────────────────────────────────────────────────────────

/// 安装目标 + 关键路径配置。
#[derive(Debug, Clone)]
pub struct InstallTarget {
    /// 目标磁盘（写盘对象）。
    pub disk: BlockDevice,
    /// 目标 root 挂载点（默认 `/mnt/agentx-target`）。
    pub mount_root: PathBuf,
    /// live 环境中 squashfs 路径（unsquashfs 源）。
    /// 为空时回退 rsync from `/`（live 根复制）。
    pub squashfs_path: Option<PathBuf>,
    /// EFI 分区大小（MiB）。
    pub efi_size_mib: u64,
    /// 安装高级选项（D-1..D-9·默认即当前自动布局）。
    pub options: InstallOptions,
}

impl InstallTarget {
    /// 用默认布局构造（EFI 512MiB + root 剩余·非加密·无 swap·Plain·非 Secure Boot·不双系统）。
    pub fn new(disk: BlockDevice) -> Self {
        Self {
            disk,
            mount_root: PathBuf::from("/mnt/agentx-target"),
            squashfs_path: Some(PathBuf::from("/run/live/medium/live/filesystem.squashfs")),
            efi_size_mib: 512,
            options: InstallOptions::default(),
        }
    }

    /// 带高级选项构造（GUI 高级/自定义分区页 → InstallOptions → 本入口）。
    pub fn with_options(disk: BlockDevice, options: InstallOptions) -> Self {
        let mut t = Self::new(disk);
        t.options = options;
        t
    }

    fn efi_partition(&self) -> PathBuf {
        self.disk.partition_path(1)
    }

    fn root_partition(&self) -> PathBuf {
        self.disk.partition_path(2)
    }

    /// swap 分区（仅 `SwapKind::Partition` 时存在·GPT 第 3 分区）。
    fn swap_partition(&self) -> PathBuf {
        self.disk.partition_path(3)
    }

    fn efi_mount(&self) -> PathBuf {
        self.mount_root.join("boot/efi")
    }

    /// 真正承载 root 文件系统的设备路径（按 encryption / layout 解析）：
    ///   - 加密：`/dev/mapper/<mapper_name>`（解锁后映射）
    ///   - LVM：`/dev/<vg>/<root_lv>`
    ///   - RAID：`md_dev`
    ///   - 否则：root 分区本身
    /// 加密 + LVM 叠加时：LVM 建在解锁后的 mapper 上（LUKS-on-LVM 取 LVM-on-LUKS 简化为后者）。
    fn root_fs_device(&self) -> PathBuf {
        match &self.options.root_layout {
            RootLayout::Lvm { vg_name, root_lv, .. } => {
                PathBuf::from(format!("/dev/{vg_name}/{root_lv}"))
            }
            RootLayout::Raid { md_dev, .. } => md_dev.clone(),
            RootLayout::Plain => {
                if self.options.encryption.enabled {
                    PathBuf::from(format!(
                        "/dev/mapper/{}",
                        self.options.encryption.mapper_name
                    ))
                } else {
                    self.root_partition()
                }
            }
        }
    }

    /// LUKS / LVM / RAID 的「物理底座」分区（在其上建加密/卷组/阵列）。
    /// 默认就是 GPT 第 2 分区（root 分区）。
    fn root_base_partition(&self) -> PathBuf {
        self.root_partition()
    }
}

// ─── 进度回调 ────────────────────────────────────────────────────────────────

/// 安装进度回调：`(step_name, percent 0.0..=100.0)`。
///
/// P0-2 在此回调里把进度 push 进 channel → 转 `InstallerEvent::ProgressTick`。
pub type ProgressCb<'a> = dyn FnMut(&str, f32) + 'a;

// ─── 命令执行抽象（支持 dry-run） ────────────────────────────────────────────

/// 是否处于 dry-run（只打印命令不写盘）。读环境变量 `AGENTX_INSTALL_DRY_RUN=1`。
fn dry_run_enabled() -> bool {
    std::env::var("AGENTX_INSTALL_DRY_RUN")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false)
}

/// 已执行命令的渲染形式（dry-run 下收集，测试断言序列用）。
fn render_cmd(program: &str, args: &[&str]) -> String {
    let mut s = String::from(program);
    for a in args {
        s.push(' ');
        // 简单引用含空格的参数
        if a.contains(' ') {
            s.push('"');
            s.push_str(a);
            s.push('"');
        } else {
            s.push_str(a);
        }
    }
    s
}

// ─── DiskInstaller 主体 ──────────────────────────────────────────────────────

/// 装盘编排器：把 live 系统装进目标磁盘的七步流程。
///
/// 用法（P0-2 后台线程）：
/// ```ignore
/// let target = InstallTarget::new(chosen_disk);
/// let installer = DiskInstaller::new(target);
/// installer.install(&mut |step, pct| {
///     tx.send(InstallerEvent::ProgressTick { percent: pct, stage: step.to_string() }).ok();
/// })?;
/// ```
pub struct DiskInstaller {
    target: InstallTarget,
    dry_run: bool,
    /// dry-run 下记录的命令序列（供测试断言）。
    recorded: Vec<String>,
}

impl DiskInstaller {
    pub fn new(target: InstallTarget) -> Self {
        Self {
            target,
            dry_run: dry_run_enabled(),
            recorded: Vec::new(),
        }
    }

    /// 测试用：强制 dry-run（不读环境变量）。
    pub fn new_dry_run(target: InstallTarget) -> Self {
        Self {
            target,
            dry_run: true,
            recorded: Vec::new(),
        }
    }

    /// dry-run 下已记录的命令序列。
    pub fn recorded_commands(&self) -> &[String] {
        &self.recorded
    }

    /// 执行一条外部命令（统一 dry-run 短路 + stderr 解析）。
    /// `err`：把 stderr 折成对应步骤的 [`DiskInstallError`]。
    fn run(
        &mut self,
        program: &str,
        args: &[&str],
        err: impl Fn(String) -> DiskInstallError,
    ) -> Result<(), DiskInstallError> {
        let rendered = render_cmd(program, args);
        if self.dry_run {
            self.recorded.push(rendered.clone());
            tracing::info!("[install:dry-run] {rendered}");
            return Ok(());
        }
        tracing::info!("[install] {rendered}");
        let output = Command::new(program)
            .args(args)
            .output()
            .map_err(|e| err(format!("spawn {program}: {e}")))?;
        if !output.status.success() {
            return Err(err(format!(
                "{rendered} exited {}: {}",
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        Ok(())
    }

    /// 执行一条外部命令并把 `stdin_data` 喂给它的 stdin（cryptsetup 口令走 stdin 防泄漏）。
    /// dry-run 下只记录命令（**绝不记录口令本身**），不真起进程。
    fn run_with_stdin(
        &mut self,
        program: &str,
        args: &[&str],
        stdin_data: &str,
        err: impl Fn(String) -> DiskInstallError,
    ) -> Result<(), DiskInstallError> {
        let rendered = render_cmd(program, args);
        if self.dry_run {
            // 口令绝不入命令记录；只标注「<<stdin:口令>」让测试可断言「走了 stdin 路径」。
            self.recorded.push(format!("{rendered} <<stdin:口令>"));
            tracing::info!("[install:dry-run] {rendered} (口令经 stdin)");
            return Ok(());
        }
        use std::io::Write;
        use std::process::Stdio;
        tracing::info!("[install] {rendered} (口令经 stdin)");
        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| err(format!("spawn {program}: {e}")))?;
        if let Some(mut sin) = child.stdin.take() {
            sin.write_all(stdin_data.as_bytes())
                .map_err(|e| err(format!("写 {program} stdin: {e}")))?;
            // drop sin → EOF
        }
        let output = child
            .wait_with_output()
            .map_err(|e| err(format!("wait {program}: {e}")))?;
        if !output.status.success() {
            return Err(err(format!(
                "{rendered} exited {}: {}",
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        Ok(())
    }

    /// 执行命令并返回 stdout（blkid 取 UUID 用）。
    fn run_capture(
        &mut self,
        program: &str,
        args: &[&str],
        err: impl Fn(String) -> DiskInstallError,
    ) -> Result<String, DiskInstallError> {
        let rendered = render_cmd(program, args);
        if self.dry_run {
            self.recorded.push(rendered.clone());
            tracing::info!("[install:dry-run] {rendered}");
            // dry-run 下用确定性占位 UUID，保证下游 fstab 渲染路径可走通。
            return Ok(format!("DRY-RUN-UUID-{}", args.last().unwrap_or(&"x")));
        }
        let output = Command::new(program)
            .args(args)
            .output()
            .map_err(|e| err(format!("spawn {program}: {e}")))?;
        if !output.status.success() {
            return Err(err(format!(
                "{rendered} exited {}: {}",
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    }

    /// 七步安装主流程。任一步失败立即返回，挂载经 [`MountGuard`] Drop 兜底卸载。
    pub fn install(&mut self, progress: &mut ProgressCb<'_>) -> Result<(), DiskInstallError> {
        // 安全红线（入口二次校验）：拒绝 live 介质 / 非法目标。
        if !self.target.disk.is_installable() {
            return Err(DiskInstallError::RefusedTarget(format!(
                "{} (live={}, ro={}, type={})",
                self.target.disk.path.display(),
                self.target.disk.is_live_medium(),
                self.target.disk.read_only,
                self.target.disk.dev_type
            )));
        }

        // MountGuard 持有「需要卸载的挂载点」，Drop 时逆序卸载（dry-run 不真卸载）。
        let mut guard = MountGuard::new(self.dry_run);

        progress("准备分区", 0.0);
        self.step_partition()?;
        progress("分区完成", 10.0);

        // D-1/D-2 加密：在 root 底座分区上 luksFormat + open（解锁后映射设备承载下游）。
        self.step_encrypt(progress)?;
        // D-5 RAID：把成员分区组装成 md 阵列（加密与 RAID 不叠加·GUI 互斥）。
        self.step_raid(progress)?;
        // D-5 LVM：在底座（加密映射 / 裸分区）上 pvcreate→vgcreate→lvcreate（含可选 swap LV）。
        self.step_lvm(progress)?;
        progress("存储布局完成", 18.0);

        self.step_mkfs(progress)?;
        progress("格式化完成", 28.0);

        self.step_mount(&mut guard)?;
        progress("挂载完成", 36.0);

        self.step_rootfs(progress)?;
        progress("系统文件复制完成", 78.0);

        // D-4 swap：装盘后建 swap 分区 mkswap / 或 root 上 swapfile（+ /etc/fstab 项·hibernate 前置）。
        self.step_swap(progress)?;
        progress("swap 配置完成", 82.0);

        self.step_fstab()?;
        progress("生成 fstab 完成", 86.0);

        // D-1/D-2：加密系统需写 /etc/crypttab + 触发 initramfs 含 cryptsetup 解锁钩子。
        self.step_crypttab()?;
        progress("加密配置完成", 90.0);

        self.step_grub()?;
        progress("安装引导器完成", 96.0);

        // 收尾：主动卸载（成功路径显式 cleanup，Drop 再兜底）。
        self.step_cleanup(&mut guard)?;
        progress("安装完成", 100.0);

        Ok(())
    }

    // ── 步骤 1：分区（GPT：EFI + root[+swap]） ──────────────────────────────
    //
    // D-8 双系统：dual_boot=true 时**不 zap 全盘**，在既有 GPT 上「在最大空闲段新建」
    //   EFI（若不存在）+ root（+swap）分区，保留既有 OS 分区不动；os-prober 在 grub 步探测。
    //   （此路径要求 disk 已有足够空闲空间，GUI 自定义分区页负责保障。）
    // 否则（默认/自定义自动布局）：zap 全盘重建。
    fn step_partition(&mut self) -> Result<(), DiskInstallError> {
        let dev = self.target.disk.path.to_string_lossy().to_string();
        let efi_end = format!("+{}M", self.target.efi_size_mib);
        let dual = self.target.options.dual_boot;

        if !dual {
            // 干净安装：先 zap 全部既有分区表。
            self.run("sgdisk", &["--zap-all", &dev], DiskInstallError::Partition)?;
            // 分区1：EFI System Partition (ESP)，type EF00。
            self.run(
                "sgdisk",
                &[
                    &format!("--new=1:0:{efi_end}"),
                    "--typecode=1:EF00",
                    "--change-name=1:AGENTX-EFI",
                    &dev,
                ],
                DiskInstallError::Partition,
            )?;
        } else {
            // D-8 双系统：保留既有分区，只在空闲空间新建 ESP（与既有共存固件常已有 ESP，
            // 这里仍显式新建独立 ESP 以隔离 AgentOS 引导项·grub --removable 兼容）。
            // sgdisk --largest-new 在最大空闲段建分区（不指定起止 = 用空闲空间）。
            self.run(
                "sgdisk",
                &[
                    &format!("--new=1:0:{efi_end}"),
                    "--typecode=1:EF00",
                    "--change-name=1:AGENTX-EFI",
                    &dev,
                ],
                DiskInstallError::Partition,
            )?;
        }

        // root 分区（type：加密/LVM/RAID 底座用 8300；纯 root 也 8300）。
        // D-4 swap 分区时 root 留出 swap 大小；否则 root 占满剩余。
        if let SwapKind::Partition { size_mib } = self.target.options.swap {
            // root = 第2分区，留出 swap；swap = 第3分区占满剩余（typecode 8200）。
            self.run(
                "sgdisk",
                &[
                    &format!("--new=2:0:+{}M", root_size_with_swap_reserve(&self.target, size_mib)),
                    "--typecode=2:8300",
                    "--change-name=2:AGENTX-ROOT",
                    &dev,
                ],
                DiskInstallError::Partition,
            )?;
            self.run(
                "sgdisk",
                &[
                    "--new=3:0:0",
                    "--typecode=3:8200",
                    "--change-name=3:AGENTX-SWAP",
                    &dev,
                ],
                DiskInstallError::Partition,
            )?;
        } else {
            // root 占满剩余。
            self.run(
                "sgdisk",
                &[
                    "--new=2:0:0",
                    "--typecode=2:8300",
                    "--change-name=2:AGENTX-ROOT",
                    &dev,
                ],
                DiskInstallError::Partition,
            )?;
        }
        // 通知内核重读分区表。
        self.run("partprobe", &[&dev], DiskInstallError::Partition)?;
        Ok(())
    }

    // ── D-1/D-2 加密：luksFormat + luksOpen（口令经 stdin） ─────────────────
    fn step_encrypt(&mut self, progress: &mut ProgressCb<'_>) -> Result<(), DiskInstallError> {
        if !self.target.options.encryption.enabled {
            return Ok(());
        }
        let base = self.target.root_base_partition().to_string_lossy().to_string();
        let pass = self.target.options.encryption.passphrase.clone();
        let mapper = self.target.options.encryption.mapper_name.clone();
        progress("加密磁盘（LUKS）", 13.0);

        // luksFormat：口令经 stdin（--key-file - 读 stdin），不出现在命令行。
        // --batch-mode 跳过交互确认；LUKS2 默认 header。
        self.run_with_stdin(
            "cryptsetup",
            &["luksFormat", "--type", "luks2", "--batch-mode", "--key-file", "-", &base],
            &pass,
            DiskInstallError::Encrypt,
        )?;
        // luksOpen：解锁映射到 /dev/mapper/<mapper>，口令仍走 stdin。
        self.run_with_stdin(
            "cryptsetup",
            &["open", "--key-file", "-", &base, &mapper],
            &pass,
            DiskInstallError::Encrypt,
        )?;
        Ok(())
    }

    // ── D-5 RAID：mdadm 组装阵列（成员 = 主盘 root 分区 + 额外成员盘的对应分区） ──
    fn step_raid(&mut self, progress: &mut ProgressCb<'_>) -> Result<(), DiskInstallError> {
        let RootLayout::Raid { level, members, md_dev } = &self.target.options.root_layout else {
            return Ok(());
        };
        let level = level.clone();
        let md = md_dev.to_string_lossy().to_string();
        // 成员设备：主盘 root 分区 + 各额外成员盘整盘路径（GUI 已让用户备好同布局成员）。
        let mut member_paths: Vec<String> =
            vec![self.target.root_base_partition().to_string_lossy().to_string()];
        for m in members {
            member_paths.push(m.to_string_lossy().to_string());
        }
        let count = member_paths.len();
        progress("组建 RAID 阵列", 14.0);

        // mdadm --create /dev/md0 --level=1 --raid-devices=N <members...> --run（非交互）。
        let mut args: Vec<String> = vec![
            "--create".into(),
            md.clone(),
            format!("--level={level}"),
            format!("--raid-devices={count}"),
            "--run".into(),
        ];
        args.extend(member_paths);
        let args_ref: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        self.run("mdadm", &args_ref, DiskInstallError::Raid)?;
        Ok(())
    }

    // ── D-5 LVM：pvcreate → vgcreate → lvcreate（root LV + 可选 swap LV） ────
    fn step_lvm(&mut self, progress: &mut ProgressCb<'_>) -> Result<(), DiskInstallError> {
        let RootLayout::Lvm { vg_name, root_lv, swap_mib } = &self.target.options.root_layout else {
            return Ok(());
        };
        let vg = vg_name.clone();
        let rlv = root_lv.clone();
        let swap_mib = *swap_mib;
        // PV 底座：加密时建在解锁后的 mapper 上；否则裸 root 分区。
        let pv = if self.target.options.encryption.enabled {
            format!("/dev/mapper/{}", self.target.options.encryption.mapper_name)
        } else {
            self.target.root_base_partition().to_string_lossy().to_string()
        };
        progress("创建 LVM 卷", 16.0);

        self.run("pvcreate", &["-ff", "-y", &pv], DiskInstallError::Lvm)?;
        self.run("vgcreate", &[&vg, &pv], DiskInstallError::Lvm)?;
        if swap_mib > 0 {
            // 先建固定大小 swap LV。
            let swap_name = format!("{rlv}-swap");
            self.run(
                "lvcreate",
                &["-L", &format!("{swap_mib}M"), "-n", &swap_name, &vg],
                DiskInstallError::Lvm,
            )?;
        }
        // root LV 占满剩余（-l 100%FREE）。
        self.run(
            "lvcreate",
            &["-l", "100%FREE", "-n", &rlv, &vg],
            DiskInstallError::Lvm,
        )?;
        Ok(())
    }

    // ── 步骤 2：mkfs（EFI FAT32 + root ext4·root 设备按 encryption/layout 解析） ──
    fn step_mkfs(&mut self, progress: &mut ProgressCb<'_>) -> Result<(), DiskInstallError> {
        let efi = self.target.efi_partition().to_string_lossy().to_string();
        // root_fs_device：加密→mapper / LVM→/dev/vg/lv / RAID→md / 否则裸分区。
        let root = self.target.root_fs_device().to_string_lossy().to_string();

        progress("格式化 EFI 分区", 22.0);
        self.run(
            "mkfs.fat",
            &["-F32", "-n", "AGENTX-EFI", &efi],
            DiskInstallError::Mkfs,
        )?;
        progress("格式化系统分区", 26.0);
        self.run(
            "mkfs.ext4",
            &["-F", "-L", "AGENTX-ROOT", &root],
            DiskInstallError::Mkfs,
        )?;
        Ok(())
    }

    // ── 步骤 3：挂载（root → mount_root, EFI → mount_root/boot/efi） ─────────
    fn step_mount(&mut self, guard: &mut MountGuard) -> Result<(), DiskInstallError> {
        let root = self.target.root_fs_device().to_string_lossy().to_string();
        let efi = self.target.efi_partition().to_string_lossy().to_string();
        let mount_root = self.target.mount_root.clone();
        let efi_mount = self.target.efi_mount();

        // 创建挂载点（dry-run 下 mkdir 真实创建无害，但为纯净仍短路）。
        if !self.dry_run {
            std::fs::create_dir_all(&mount_root)?;
        }
        self.run(
            "mount",
            &[&root, &mount_root.to_string_lossy()],
            DiskInstallError::Mount,
        )?;
        guard.push(mount_root.clone());

        if !self.dry_run {
            std::fs::create_dir_all(&efi_mount)?;
        }
        self.run(
            "mount",
            &[&efi, &efi_mount.to_string_lossy()],
            DiskInstallError::Mount,
        )?;
        guard.push(efi_mount);
        Ok(())
    }

    // ── 步骤 4：rootfs 复制（unsquashfs 优先，回退 rsync from /） ────────────
    fn step_rootfs(&mut self, progress: &mut ProgressCb<'_>) -> Result<(), DiskInstallError> {
        let mount_root = self.target.mount_root.to_string_lossy().to_string();
        progress("复制系统文件", 45.0);
        match &self.target.squashfs_path {
            Some(sq) if self.dry_run || sq.exists() => {
                let sq = sq.to_string_lossy().to_string();
                // unsquashfs -f -d <target> <squashfs>
                self.run(
                    "unsquashfs",
                    &["-f", "-d", &mount_root, &sq],
                    DiskInstallError::Rootfs,
                )?;
            }
            _ => {
                // 回退：rsync live 根 → target（排除虚拟/挂载目录）。
                self.run(
                    "rsync",
                    &[
                        "-aHAXx",
                        "--exclude=/dev/*",
                        "--exclude=/proc/*",
                        "--exclude=/sys/*",
                        "--exclude=/tmp/*",
                        "--exclude=/run/*",
                        "--exclude=/mnt/*",
                        "--exclude=/media/*",
                        "/",
                        &format!("{mount_root}/"),
                    ],
                    DiskInstallError::Rootfs,
                )?;
            }
        }
        Ok(())
    }

    // ── D-4 swap：分区 mkswap / root 上 swapfile（fstab 项在 step_fstab 一并写） ──
    fn step_swap(&mut self, progress: &mut ProgressCb<'_>) -> Result<(), DiskInstallError> {
        match self.target.options.swap {
            SwapKind::None => Ok(()),
            SwapKind::Partition { .. } => {
                // LVM 场景 swap 走 LV（step_lvm 已建）；这里处理裸 swap 分区。
                if matches!(self.target.options.root_layout, RootLayout::Lvm { .. }) {
                    return Ok(());
                }
                let swap = self.target.swap_partition().to_string_lossy().to_string();
                progress("初始化 swap 分区", 80.0);
                self.run("mkswap", &["-L", "AGENTX-SWAP", &swap], DiskInstallError::Swap)?;
                Ok(())
            }
            SwapKind::File { size_mib } => {
                // root 上 /swapfile（mount_root/swapfile）：fallocate → chmod 600 → mkswap。
                let swapfile = self.target.mount_root.join("swapfile");
                let swapfile_s = swapfile.to_string_lossy().to_string();
                progress("创建 swapfile", 80.0);
                self.run(
                    "fallocate",
                    &["-l", &format!("{size_mib}M"), &swapfile_s],
                    DiskInstallError::Swap,
                )?;
                self.run("chmod", &["600", &swapfile_s], DiskInstallError::Swap)?;
                self.run("mkswap", &[&swapfile_s], DiskInstallError::Swap)?;
                Ok(())
            }
        }
    }

    // ── 步骤 5：fstab（blkid 取 UUID·含 root/efi/swap·加密用 mapper UUID） ──
    fn step_fstab(&mut self) -> Result<(), DiskInstallError> {
        let efi = self.target.efi_partition().to_string_lossy().to_string();
        // root fstab 项指向 root_fs_device（mapper/LV/md/裸分区），与挂载一致。
        let root = self.target.root_fs_device().to_string_lossy().to_string();

        let root_uuid = self.run_capture(
            "blkid",
            &["-s", "UUID", "-o", "value", &root],
            DiskInstallError::Fstab,
        )?;
        let efi_uuid = self.run_capture(
            "blkid",
            &["-s", "UUID", "-o", "value", &efi],
            DiskInstallError::Fstab,
        )?;

        let mut fstab = format!(
            "# /etc/fstab — generated by AgentOS X installer\n\
             UUID={root_uuid} /         ext4 defaults,noatime 0 1\n\
             UUID={efi_uuid} /boot/efi vfat umask=0077        0 2\n"
        );

        // D-4 swap fstab 项（hibernate 前置：resume 由 initramfs/grub resume= 处理·此处建 swap 设备项）。
        match &self.target.options.swap {
            SwapKind::None => {}
            SwapKind::Partition { .. } => {
                let swap_dev = if let RootLayout::Lvm { vg_name, root_lv, .. } =
                    &self.target.options.root_layout
                {
                    format!("/dev/{vg_name}/{root_lv}-swap")
                } else {
                    self.target.swap_partition().to_string_lossy().to_string()
                };
                let swap_uuid = self.run_capture(
                    "blkid",
                    &["-s", "UUID", "-o", "value", &swap_dev],
                    DiskInstallError::Fstab,
                )?;
                fstab.push_str(&format!("UUID={swap_uuid} none swap sw 0 0\n"));
            }
            SwapKind::File { .. } => {
                fstab.push_str("/swapfile none swap sw 0 0\n");
            }
        }

        let fstab_path = self.target.mount_root.join("etc/fstab");
        if self.dry_run {
            self.recorded
                .push(format!("write {} <<EOF\n{fstab}EOF", fstab_path.display()));
            tracing::info!("[install:dry-run] write fstab to {}", fstab_path.display());
            return Ok(());
        }
        if let Some(parent) = fstab_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&fstab_path, fstab)
            .map_err(|e| DiskInstallError::Fstab(format!("写 {}: {e}", fstab_path.display())))?;
        Ok(())
    }

    // ── D-1/D-2 crypttab：加密系统写 /etc/crypttab + 重建 initramfs（含解锁钩子） ──
    fn step_crypttab(&mut self) -> Result<(), DiskInstallError> {
        if !self.target.options.encryption.enabled {
            return Ok(());
        }
        let base = self.target.root_base_partition().to_string_lossy().to_string();
        let mapper = self.target.options.encryption.mapper_name.clone();
        // crypttab 用底座分区 UUID（开机 initramfs 据此找加密分区并提示口令解锁）。
        let base_uuid = self.run_capture(
            "blkid",
            &["-s", "UUID", "-o", "value", &base],
            DiskInstallError::Crypttab,
        )?;
        // <name> UUID=<luks-uuid> none luks（none=开机交互输口令·无 keyfile）。
        let crypttab = format!(
            "# /etc/crypttab — generated by AgentOS X installer\n\
             {mapper} UUID={base_uuid} none luks\n"
        );
        let crypttab_path = self.target.mount_root.join("etc/crypttab");
        if self.dry_run {
            self.recorded.push(format!(
                "write {} <<EOF\n{crypttab}EOF",
                crypttab_path.display()
            ));
            tracing::info!("[install:dry-run] write crypttab to {}", crypttab_path.display());
            // 重建 initramfs（chroot 内 update-initramfs·让 cryptsetup 解锁钩子进 initrd）。
            self.recorded.push(render_cmd(
                "chroot",
                &[&self.target.mount_root.to_string_lossy(), "update-initramfs", "-u"],
            ));
            return Ok(());
        }
        if let Some(parent) = crypttab_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&crypttab_path, crypttab).map_err(|e| {
            DiskInstallError::Crypttab(format!("写 {}: {e}", crypttab_path.display()))
        })?;
        // chroot 重建 initramfs：把 cryptsetup-initramfs 解锁钩子烤进新 initrd，
        // 否则开机内核挂不了加密 root（kernel panic）。
        let root = self.target.mount_root.to_string_lossy().to_string();
        self.run(
            "chroot",
            &[&root, "update-initramfs", "-u"],
            DiskInstallError::Crypttab,
        )?;
        Ok(())
    }

    // ── 步骤 6：grub（grub-install --target=x86_64-efi + grub.cfg） ─────────
    //   D-7 Secure Boot：secure_boot=true 时走 shim + 签名链（--uefi-secure-boot），
    //     与 T3/R2 签名体系留接口（签名内核/grubx64 由签名流水线在 ISO 构建期注入·此处仅装载）。
    //   D-8 双系统：dual_boot=true 时跑 os-prober + grub-mkconfig 探测既有 OS 生成多 menuentry，
    //     不覆盖既有引导（grub --removable 独立 ESP 项）。
    fn step_grub(&mut self) -> Result<(), DiskInstallError> {
        let efi_dir = self.target.efi_mount().to_string_lossy().to_string();
        let boot_dir = self.target.mount_root.join("boot");
        let secure_boot = self.target.options.secure_boot;

        let mut gi_args: Vec<String> = vec![
            "--target=x86_64-efi".into(),
            format!("--efi-directory={efi_dir}"),
            format!("--boot-directory={}", boot_dir.to_string_lossy()),
            "--bootloader-id=AgentOS-X".into(),
            "--removable".into(), // 同时写 /EFI/BOOT/BOOTX64.EFI，兼容无 NVRAM 项的固件
        ];
        if secure_boot {
            // D-7：启用 Secure Boot 签名链（shim → grubx64 → 签名内核）。
            // grub-install --uefi-secure-boot 安装 shim 路径（发行版 shim-signed 提供）。
            gi_args.push("--uefi-secure-boot".into());
        }
        let gi_ref: Vec<&str> = gi_args.iter().map(|s| s.as_str()).collect();
        self.run("grub-install", &gi_ref, DiskInstallError::Grub)?;

        // UEFI 启动项置顶：装完让固件优先从本盘启动——即使安装 U 盘/光盘仍插着也先进已装系统，
        // 免去「必须先拔介质才不会重进安装器」的人工步骤（客户体验：装完直接重启即进系统）。
        // best-effort：legacy BIOS / 无 efivars / efibootmgr 缺失时静默跳过（--removable 写的
        // /EFI/BOOT/BOOTX64.EFI 回退路径仍可引导·只是不保证启动顺序）。ESP = 分区 1。
        let disk_dev = format!("/dev/{}", self.target.disk.name);
        let _ = self.run_capture(
            "efibootmgr",
            &[
                "-c",
                "-d",
                &disk_dev,
                "-p",
                "1",
                "-L",
                "AgentOS X",
                "-l",
                r"\EFI\BOOT\BOOTX64.EFI",
            ],
            DiskInstallError::Grub,
        );

        // 写 grub.cfg：Path B —— root 上 systemd 当 PID1，由 systemd 拉起 agentx daemon。
        // init= 不抢 PID1（保留 systemd 兜底底座），agentx 作为 daemon.service 启动。
        //
        // root= 设备解析（与 fstab/mount 一致）：
        //   - 加密：grub 需先解锁底座（cryptomount），root= 指向 mapper UUID；
        //           kernel cmdline 带 rd.luks.uuid=<底座UUID> 让 initramfs 解锁。
        //   - LVM/RAID/裸：root= 指向 root_fs_device UUID（fstab 用同一 UUID）。
        let root_fs = self.target.root_fs_device().to_string_lossy().to_string();
        let root_uuid = self.run_capture(
            "blkid",
            &["-s", "UUID", "-o", "value", &root_fs],
            DiskInstallError::Grub,
        )?;

        let enc = self.target.options.encryption.enabled;
        // 加密：取底座分区 UUID 供 rd.luks.uuid。
        let luks_cmdline = if enc {
            let base = self.target.root_base_partition().to_string_lossy().to_string();
            let base_uuid = self.run_capture(
                "blkid",
                &["-s", "UUID", "-o", "value", &base],
                DiskInstallError::Grub,
            )?;
            format!(" rd.luks.uuid={base_uuid} cryptdevice=UUID={base_uuid}:{}",
                self.target.options.encryption.mapper_name)
        } else {
            String::new()
        };

        let grub_cfg = format!(
            "# grub.cfg — generated by AgentOS X installer (Path B: systemd PID1 + agentx daemon)\n\
             set timeout=3\n\
             set default=0\n\
             menuentry \"AgentOS X\" {{\n\
             \tsearch --no-floppy --fs-uuid --set=root {root_uuid}\n\
             \tlinux /boot/vmlinuz root=UUID={root_uuid} rw quiet{luks_cmdline}\n\
             \tinitrd /boot/initrd.img\n\
             }}\n"
        );
        let cfg_path = boot_dir.join("grub/grub.cfg");
        if self.dry_run {
            self.recorded
                .push(format!("write {} <<EOF\n{grub_cfg}EOF", cfg_path.display()));
            tracing::info!("[install:dry-run] write grub.cfg to {}", cfg_path.display());
            // D-8 双系统：dry-run 也记录 os-prober + grub-mkconfig（探测既有 OS 追加 menuentry）。
            if self.target.options.dual_boot {
                self.record_dual_boot_probe(&boot_dir);
            }
            return Ok(());
        }
        if let Some(parent) = cfg_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&cfg_path, grub_cfg)
            .map_err(|e| DiskInstallError::Grub(format!("写 {}: {e}", cfg_path.display())))?;

        // 🔴 修复「装完重启掉 grub> 救援」：Ubuntu 签名 grubx64.efi（--removable 经 shim 链装入）
        // 内嵌 prefix 指向 (ESP 分区)/boot/grub，而非 root 分区的 /boot/grub。grub-install 只在
        // ESP 的 /EFI/BOOT/grub.cfg 放了重定向 stub，签名 grub 不读那里 → 找不到配置 → 掉 grub>。
        // 解法：把同样的「按 root UUID 搜索 → set prefix=root/boot/grub → configfile」重定向 stub
        // 也写到 ESP 的 /boot/grub/grub.cfg（= 签名 grub 内嵌 prefix 实际查找的位置），引导链闭合。
        let esp_redirect = format!(
            "search.fs_uuid {root_uuid} root\n\
             set prefix=($root)/boot/grub\n\
             configfile $prefix/grub.cfg\n"
        );
        let esp_grub_cfg = std::path::Path::new(&efi_dir).join("boot/grub/grub.cfg");
        if let Some(parent) = esp_grub_cfg.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&esp_grub_cfg, esp_redirect).map_err(|e| {
            DiskInstallError::Grub(format!("写 ESP grub 重定向 stub {}: {e}", esp_grub_cfg.display()))
        })?;

        // D-8 双系统：chroot 内跑 os-prober + grub-mkconfig 把既有 OS 追加进 grub.cfg
        // （不覆盖既有引导·只追加 AgentOS 之外的探测项）。
        if self.target.options.dual_boot {
            self.run_dual_boot_probe(&boot_dir)?;
        }
        Ok(())
    }

    /// D-8：chroot 内 os-prober + grub-mkconfig 重生成含既有 OS 的 grub.cfg。
    fn run_dual_boot_probe(&mut self, boot_dir: &std::path::Path) -> Result<(), DiskInstallError> {
        let root = self.target.mount_root.to_string_lossy().to_string();
        let cfg = boot_dir.join("grub/grub.cfg").to_string_lossy().to_string();
        // GRUB_DISABLE_OS_PROBER=false 已是 chroot 默认前提；os-prober 探测既有系统，
        // grub-mkconfig 合并生成（既有 OS 追加为额外 menuentry，AgentOS 仍为 default）。
        self.run("chroot", &[&root, "os-prober"], DiskInstallError::Grub)?;
        self.run(
            "chroot",
            &[&root, "grub-mkconfig", "-o", &cfg],
            DiskInstallError::Grub,
        )?;
        Ok(())
    }

    /// dry-run 下记录 D-8 探测命令序列（与 run_dual_boot_probe 对齐·供测试断言）。
    fn record_dual_boot_probe(&mut self, boot_dir: &std::path::Path) {
        let root = self.target.mount_root.to_string_lossy().to_string();
        let cfg = boot_dir.join("grub/grub.cfg").to_string_lossy().to_string();
        self.recorded.push(render_cmd("chroot", &[&root, "os-prober"]));
        self.recorded
            .push(render_cmd("chroot", &[&root, "grub-mkconfig", "-o", &cfg]));
    }

    // ── 步骤 7：cleanup（显式卸载，Drop 再兜底） ────────────────────────────
    fn step_cleanup(&mut self, guard: &mut MountGuard) -> Result<(), DiskInstallError> {
        guard.unmount_all(&mut self.recorded)?;
        Ok(())
    }
}

// ─── MountGuard：挂载点 RAII 兜底卸载 ────────────────────────────────────────

/// 已挂载点栈；Drop 时逆序卸载，保证失败路径不留半挂载。
struct MountGuard {
    mounts: Vec<PathBuf>,
    dry_run: bool,
}

impl MountGuard {
    fn new(dry_run: bool) -> Self {
        Self {
            mounts: Vec::new(),
            dry_run,
        }
    }

    fn push(&mut self, p: PathBuf) {
        self.mounts.push(p);
    }

    /// 显式逆序卸载并清空（成功路径调用）。dry-run 下记录命令。
    fn unmount_all(&mut self, recorded: &mut Vec<String>) -> Result<(), DiskInstallError> {
        while let Some(mp) = self.mounts.pop() {
            let mps = mp.to_string_lossy().to_string();
            if self.dry_run {
                recorded.push(render_cmd("umount", &[&mps]));
                continue;
            }
            let output = Command::new("umount")
                .arg(&mp)
                .output()
                .map_err(|e| DiskInstallError::Cleanup(format!("spawn umount {mps}: {e}")))?;
            if !output.status.success() {
                return Err(DiskInstallError::Cleanup(format!(
                    "umount {mps} 失败: {}",
                    String::from_utf8_lossy(&output.stderr).trim()
                )));
            }
        }
        Ok(())
    }
}

impl Drop for MountGuard {
    fn drop(&mut self) {
        // 兜底：成功路径已 unmount_all 清空，这里只处理失败遗留。
        // 逆序 best-effort 卸载（-l lazy 防 busy），错误只 log 不 panic。
        while let Some(mp) = self.mounts.pop() {
            if self.dry_run {
                continue;
            }
            let _ = Command::new("umount").arg("-l").arg(&mp).output();
            tracing::warn!("[install] MountGuard Drop 兜底卸载 {}", mp.display());
        }
    }
}

// ─── 测试 ────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    /// lsblk -J -b 样本：sda=普通盘可装 / nvme0n1=普通盘可装 / sdb=U盘 live 介质（挂 /run/live/medium）
    /// + loop0=squashfs loop（不可装）+ sr0=rom（不可装）。
    fn lsblk_fixture() -> &'static str {
        r#"{
          "blockdevices": [
            {
              "name": "sda", "size": 512110190592, "model": "Samsung 980 PRO",
              "type": "disk", "rm": false, "ro": false, "mountpoint": null,
              "children": [
                {"name":"sda1","size":536870912,"model":null,"type":"part","rm":false,"ro":false,"mountpoint":null,"children":[]}
              ]
            },
            {
              "name": "nvme0n1", "size": 1024209543168, "model": "WD Black SN850",
              "type": "disk", "rm": false, "ro": false, "mountpoint": null, "children": []
            },
            {
              "name": "sdb", "size": 32010928128, "model": "SanDisk Ultra",
              "type": "disk", "rm": true, "ro": false, "mountpoint": null,
              "children": [
                {"name":"sdb1","size":32000000000,"model":null,"type":"part","rm":true,"ro":false,"mountpoint":"/run/live/medium","children":[]}
              ]
            },
            {
              "name": "loop0", "size": 2000000000, "model": null,
              "type": "loop", "rm": false, "ro": true, "mountpoint": "/run/live/rootfs", "children": []
            },
            {
              "name": "sr0", "size": 0, "model": "QEMU DVD-ROM",
              "type": "rom", "rm": true, "ro": true, "mountpoint": null, "children": []
            }
          ]
        }"#
    }

    #[test]
    fn parse_lsblk_lists_all_devices() {
        let devs = parse_lsblk_json(lsblk_fixture()).unwrap();
        assert_eq!(devs.len(), 5, "5 个顶层块设备");
        let sda = devs.iter().find(|d| d.name == "sda").unwrap();
        assert_eq!(sda.size_bytes, 512110190592);
        assert_eq!(sda.model, "Samsung 980 PRO");
        assert_eq!(sda.path, PathBuf::from("/dev/sda"));
    }

    #[test]
    fn live_medium_excluded_from_installable() {
        let devs = parse_lsblk_json(lsblk_fixture()).unwrap();
        let installable: Vec<_> = devs.iter().filter(|d| d.is_installable()).collect();
        let names: Vec<&str> = installable.iter().map(|d| d.name.as_str()).collect();
        assert!(names.contains(&"sda"), "普通盘可装");
        assert!(names.contains(&"nvme0n1"), "普通 nvme 可装");
        assert!(!names.contains(&"sdb"), "live 介质(挂 /run/live/medium)必须排除");
        assert!(!names.contains(&"loop0"), "loop 不可装");
        assert!(!names.contains(&"sr0"), "rom 不可装");
        assert_eq!(installable.len(), 2);
    }

    #[test]
    fn live_medium_flagged_via_child_mountpoint() {
        let devs = parse_lsblk_json(lsblk_fixture()).unwrap();
        let sdb = devs.iter().find(|d| d.name == "sdb").unwrap();
        assert!(sdb.hosts_live_root, "子分区挂 live 根 → 整盘标 live");
        assert!(sdb.is_live_medium());
        assert!(!sdb.is_installable());
    }

    /// x.0.3-test 回归：已装系统 root 挂在 `/` 时，**不得**整盘当 live 过滤掉
    /// （否则 GUI 唯一系统盘消失 → 「No disks found」）。
    #[test]
    fn root_mount_alone_is_not_live_medium() {
        let json = r#"{
          "blockdevices": [
            {
              "name": "nvme0n1", "size": 512110190592, "model": "SYSTEM DISK",
              "type": "disk", "rm": false, "ro": false, "mountpoint": null,
              "children": [
                {"name":"nvme0n1p1","size":536870912,"model":null,"type":"part","rm":false,"ro":false,"mountpoint":"/boot/efi","children":[]},
                {"name":"nvme0n1p2","size":500000000000,"model":null,"type":"part","rm":false,"ro":false,"mountpoint":"/","children":[]}
              ]
            }
          ]
        }"#;
        let devs = parse_lsblk_json(json).unwrap();
        assert_eq!(devs.len(), 1);
        let d = &devs[0];
        assert!(!d.hosts_live_root, "/  alone must NOT mark live medium");
        assert!(!d.is_live_medium());
        assert!(d.is_installable(), "installed system disk must remain installable for reinstall");
    }

    #[test]
    fn partition_path_naming() {
        let mut sda = parse_lsblk_json(lsblk_fixture())
            .unwrap()
            .into_iter()
            .find(|d| d.name == "sda")
            .unwrap();
        assert_eq!(sda.partition_path(1), PathBuf::from("/dev/sda1"));
        assert_eq!(sda.partition_path(2), PathBuf::from("/dev/sda2"));

        sda.name = "nvme0n1".to_string();
        assert_eq!(sda.partition_path(1), PathBuf::from("/dev/nvme0n1p1"));
        assert_eq!(sda.partition_path(2), PathBuf::from("/dev/nvme0n1p2"));
    }

    #[test]
    fn install_refuses_live_medium_target() {
        let devs = parse_lsblk_json(lsblk_fixture()).unwrap();
        let sdb = devs.into_iter().find(|d| d.name == "sdb").unwrap();
        let mut installer = DiskInstaller::new_dry_run(InstallTarget::new(sdb));
        let mut noop: Box<ProgressCb> = Box::new(|_, _| {});
        let err = installer.install(&mut *noop).unwrap_err();
        assert!(matches!(err, DiskInstallError::RefusedTarget(_)));
    }

    #[test]
    fn dry_run_emits_expected_command_sequence() {
        let devs = parse_lsblk_json(lsblk_fixture()).unwrap();
        let sda = devs.into_iter().find(|d| d.name == "sda").unwrap();
        let mut target = InstallTarget::new(sda);
        // 用一个 live 下不存在的 squashfs 路径，dry-run 仍走 unsquashfs 分支（dry_run 短路 exists 检查）。
        target.squashfs_path = Some(PathBuf::from("/run/live/medium/live/filesystem.squashfs"));
        let mut installer = DiskInstaller::new_dry_run(target);

        let mut ticks: Vec<(String, f32)> = Vec::new();
        {
            let mut cb: Box<ProgressCb> =
                Box::new(|s: &str, p: f32| ticks.push((s.to_string(), p)));
            installer.install(&mut *cb).unwrap();
        }

        let cmds = installer.recorded_commands();
        // 关键命令必须按序出现且不真写盘。
        let joined = cmds.join("\n");
        assert!(joined.contains("sgdisk --zap-all /dev/sda"), "先 zap");
        assert!(joined.contains("--new=1:0:+512M"), "EFI 512M 分区");
        assert!(joined.contains("--typecode=1:EF00"), "EFI typecode");
        assert!(joined.contains("--new=2:0:0"), "root 占满剩余");
        assert!(joined.contains("mkfs.fat -F32"), "EFI FAT32");
        assert!(joined.contains("mkfs.ext4"), "root ext4");
        assert!(joined.contains("mount /dev/sda2"), "挂 root");
        assert!(joined.contains("mount /dev/sda1"), "挂 EFI");
        assert!(joined.contains("unsquashfs"), "unsquashfs rootfs");
        assert!(joined.contains("blkid"), "blkid 取 UUID");
        assert!(joined.contains("grub-install --target=x86_64-efi"), "grub-install");
        assert!(joined.contains("write") && joined.contains("fstab"), "写 fstab");
        assert!(joined.contains("grub.cfg"), "写 grub.cfg");
        assert!(cmds.iter().any(|c| c.starts_with("umount")), "cleanup 卸载");

        // 顺序断言：zap 在 mkfs 之前，mkfs 在 mount 之前，mount 在 grub 之前。
        let pos = |needle: &str| cmds.iter().position(|c| c.contains(needle)).unwrap();
        assert!(pos("--zap-all") < pos("mkfs.fat"));
        assert!(pos("mkfs.ext4") < pos("mount /dev/sda2"));
        assert!(pos("unsquashfs") < pos("grub-install"));

        // 进度回调单调不减、终值 100。
        assert_eq!(ticks.last().unwrap().1, 100.0);
        let mut last = -1.0;
        for (_, p) in &ticks {
            assert!(*p >= last, "进度应单调不减");
            last = *p;
        }
    }

    // ── D-1..D-9 高级选项装盘 dry-run 断言 ──────────────────────────────────

    /// 取 fixture 里的 sda（普通可装盘）。
    fn sda() -> BlockDevice {
        parse_lsblk_json(lsblk_fixture())
            .unwrap()
            .into_iter()
            .find(|d| d.name == "sda")
            .unwrap()
    }

    /// dry-run 跑装盘并返回命令序列（noop 进度回调）。
    fn run_dry(target: InstallTarget) -> Vec<String> {
        let mut installer = DiskInstaller::new_dry_run(target);
        let mut noop: Box<ProgressCb> = Box::new(|_, _| {});
        installer.install(&mut *noop).unwrap();
        installer.recorded_commands().to_vec()
    }

    /// 默认选项（无任何高级特性）行为与旧版一致：无 cryptsetup/lvm/mdadm/mkswap。
    #[test]
    fn default_options_no_advanced_commands() {
        let cmds = run_dry(InstallTarget::new(sda())).join("\n");
        assert!(!cmds.contains("cryptsetup"), "默认不加密");
        assert!(!cmds.contains("lvcreate"), "默认无 LVM");
        assert!(!cmds.contains("mdadm"), "默认无 RAID");
        assert!(!cmds.contains("mkswap"), "默认无 swap");
        assert!(!cmds.contains("os-prober"), "默认非双系统");
        assert!(cmds.contains("sgdisk --zap-all /dev/sda"), "默认 zap 全盘");
        // 默认 root 挂裸分区 sda2。
        assert!(cmds.contains("mkfs.ext4 -F -L AGENTX-ROOT /dev/sda2"));
    }

    /// D-1/D-2 加密：luksFormat + open 走 stdin（口令绝不入命令记录）；
    /// mkfs/mount 指向 /dev/mapper/<name>；写 crypttab + update-initramfs；grub 带 rd.luks.uuid。
    #[test]
    fn encryption_uses_stdin_and_mapper() {
        let mut opts = InstallOptions::default();
        opts.encryption = EncryptionOpts {
            enabled: true,
            passphrase: "super-secret-pass".into(),
            mapper_name: "agentx-root".into(),
        };
        let cmds = run_dry(InstallTarget::with_options(sda(), opts)).join("\n");
        assert!(cmds.contains("cryptsetup luksFormat"), "luksFormat");
        assert!(cmds.contains("cryptsetup open"), "luksOpen");
        assert!(cmds.contains("<<stdin:口令>"), "口令走 stdin 路径标记");
        assert!(!cmds.contains("super-secret-pass"), "口令绝不出现在命令记录里");
        assert!(
            cmds.contains("mkfs.ext4 -F -L AGENTX-ROOT /dev/mapper/agentx-root"),
            "root fs 建在解锁后 mapper 上"
        );
        assert!(cmds.contains("mount /dev/mapper/agentx-root"), "挂 mapper");
        assert!(cmds.contains("crypttab"), "写 crypttab");
        assert!(cmds.contains("update-initramfs -u"), "重建 initramfs 含解锁钩子");
        assert!(cmds.contains("rd.luks.uuid="), "grub cmdline 带 rd.luks.uuid");
    }

    /// D-4 swap 分区：建第 3 分区 8200 + mkswap + fstab swap 项。
    #[test]
    fn swap_partition_creates_third_partition() {
        let mut opts = InstallOptions::default();
        opts.swap = SwapKind::Partition { size_mib: 8192 };
        let cmds = run_dry(InstallTarget::with_options(sda(), opts)).join("\n");
        assert!(cmds.contains("--typecode=3:8200"), "swap 分区 typecode 8200");
        assert!(cmds.contains("--change-name=3:AGENTX-SWAP"));
        assert!(cmds.contains("mkswap -L AGENTX-SWAP /dev/sda3"), "mkswap swap 分区");
        // root 不再占满（留出 swap）→ 第二分区是固定大小 +NM。
        assert!(cmds.contains("--new=2:0:+"), "root 留出 swap 后为固定大小");
        // fstab 含 swap 项。
        let fstab_block = cmds
            .lines()
            .skip_while(|l| !l.contains("fstab"))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(fstab_block.contains("none swap sw"), "fstab 含 swap 项");
    }

    /// D-4 swapfile：fallocate + chmod 600 + mkswap /swapfile + fstab /swapfile 项。
    #[test]
    fn swapfile_creates_root_swapfile() {
        let mut opts = InstallOptions::default();
        opts.swap = SwapKind::File { size_mib: 4096 };
        let cmds = run_dry(InstallTarget::with_options(sda(), opts)).join("\n");
        assert!(cmds.contains("fallocate -l 4096M"), "fallocate swapfile");
        assert!(cmds.contains("chmod 600"), "swapfile 权限 600");
        assert!(cmds.contains("mkswap"), "mkswap swapfile");
        // 仍是两分区（无第 3 分区）。
        assert!(!cmds.contains("--typecode=3:8200"), "swapfile 不建 swap 分区");
        assert!(cmds.contains("/swapfile none swap sw"), "fstab /swapfile 项");
    }

    /// D-5 LVM：pvcreate→vgcreate→lvcreate(root + swap LV)；root fs 建在 /dev/<vg>/<lv>。
    #[test]
    fn lvm_layout_creates_volumes() {
        let mut opts = InstallOptions::default();
        opts.root_layout = RootLayout::Lvm {
            vg_name: "agentx".into(),
            root_lv: "root".into(),
            swap_mib: 8192,
        };
        let cmds = run_dry(InstallTarget::with_options(sda(), opts)).join("\n");
        assert!(cmds.contains("pvcreate -ff -y /dev/sda2"), "PV 建在 root 分区");
        assert!(cmds.contains("vgcreate agentx /dev/sda2"), "VG");
        assert!(cmds.contains("lvcreate -L 8192M -n root-swap agentx"), "swap LV");
        assert!(cmds.contains("lvcreate -l 100%FREE -n root agentx"), "root LV 占满剩余");
        assert!(
            cmds.contains("mkfs.ext4 -F -L AGENTX-ROOT /dev/agentx/root"),
            "root fs 建在 LV 上"
        );
    }

    /// D-5 LVM-on-LUKS：加密 + LVM 叠加，PV 建在解锁后的 mapper 上。
    #[test]
    fn lvm_on_luks_pv_on_mapper() {
        let mut opts = InstallOptions::default();
        opts.encryption = EncryptionOpts {
            enabled: true,
            passphrase: "pw".into(),
            mapper_name: "agentx-root".into(),
        };
        opts.root_layout = RootLayout::Lvm {
            vg_name: "agentx".into(),
            root_lv: "root".into(),
            swap_mib: 0,
        };
        let cmds = run_dry(InstallTarget::with_options(sda(), opts)).join("\n");
        assert!(
            cmds.contains("pvcreate -ff -y /dev/mapper/agentx-root"),
            "PV 建在加密映射上（LVM-on-LUKS）"
        );
        assert!(cmds.contains("mkfs.ext4 -F -L AGENTX-ROOT /dev/agentx/root"));
    }

    /// D-5 RAID：mdadm --create 含主盘 root 分区 + 额外成员；root fs 建在 md 设备。
    #[test]
    fn raid_layout_assembles_array() {
        let mut opts = InstallOptions::default();
        opts.root_layout = RootLayout::Raid {
            level: "1".into(),
            members: vec![PathBuf::from("/dev/sdb")],
            md_dev: PathBuf::from("/dev/md0"),
        };
        let cmds = run_dry(InstallTarget::with_options(sda(), opts)).join("\n");
        assert!(cmds.contains("mdadm --create /dev/md0 --level=1 --raid-devices=2"), "mdadm 双成员");
        assert!(cmds.contains("/dev/sda2"), "主盘 root 分区作成员");
        assert!(cmds.contains("/dev/sdb"), "额外成员盘");
        assert!(cmds.contains("mkfs.ext4 -F -L AGENTX-ROOT /dev/md0"), "root fs 建在 md 上");
    }

    /// D-7 Secure Boot：grub-install 带 --uefi-secure-boot。
    #[test]
    fn secure_boot_passes_grub_flag() {
        let mut opts = InstallOptions::default();
        opts.secure_boot = true;
        let cmds = run_dry(InstallTarget::with_options(sda(), opts)).join("\n");
        assert!(cmds.contains("--uefi-secure-boot"), "Secure Boot 签名链");
        // 默认不带。
        let plain = run_dry(InstallTarget::new(sda())).join("\n");
        assert!(!plain.contains("--uefi-secure-boot"));
    }

    /// D-8 双系统：不 zap 全盘 + 跑 os-prober + grub-mkconfig（保留既有 OS）。
    #[test]
    fn dual_boot_preserves_and_probes() {
        let mut opts = InstallOptions::default();
        opts.dual_boot = true;
        let cmds = run_dry(InstallTarget::with_options(sda(), opts)).join("\n");
        assert!(!cmds.contains("--zap-all"), "双系统不 zap 全盘");
        assert!(cmds.contains("os-prober"), "探测既有 OS");
        assert!(cmds.contains("grub-mkconfig -o"), "重生成含既有 OS 的 grub.cfg");
    }

    /// root_size_with_swap_reserve：整盘 - EFI - swap - 64，最小 4096。
    #[test]
    fn root_size_reserve_math() {
        let target = InstallTarget::new(sda()); // sda = 512110190592 bytes ≈ 488368 MiB
        let total_mib = sda().size_bytes / 1_048_576;
        let r = root_size_with_swap_reserve(&target, 8192);
        assert_eq!(r, total_mib - (512 + 8192 + 64));
        // 超小盘（swap 比盘还大）→ 钳到 4096。
        let mut tiny = sda();
        tiny.size_bytes = 1_048_576 * 1000; // 1000 MiB
        let t = InstallTarget::new(tiny);
        assert_eq!(root_size_with_swap_reserve(&t, 8192), 4096);
    }

    /// 步骤次序：加密 → RAID → LVM → mkfs（在 mount 之前）。
    #[test]
    fn advanced_step_ordering() {
        let mut opts = InstallOptions::default();
        opts.encryption = EncryptionOpts {
            enabled: true,
            passphrase: "pw".into(),
            mapper_name: "agentx-root".into(),
        };
        opts.root_layout = RootLayout::Lvm {
            vg_name: "agentx".into(),
            root_lv: "root".into(),
            swap_mib: 0,
        };
        let cmds = run_dry(InstallTarget::with_options(sda(), opts));
        let pos = |needle: &str| cmds.iter().position(|c| c.contains(needle)).unwrap();
        assert!(pos("cryptsetup luksFormat") < pos("pvcreate"), "先加密后 LVM");
        assert!(pos("pvcreate") < pos("mkfs.ext4"), "先 LVM 后 mkfs");
        assert!(pos("mkfs.ext4") < pos("mount /dev/agentx/root"), "先 mkfs 后挂载");
    }
}

