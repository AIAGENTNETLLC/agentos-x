//! 硬件识别：agent 工具族 `hw.*` 底层。
//!
//! 让 agent 能：
//! - **PCI 设备**：列出所有 PCI 设备（`lspci -mm -nn`·含 vendor/device ID + 驱动绑定）；
//! - **USB 设备**：列出所有 USB 设备（`lsusb`·含 vendor/product ID）；
//! - **CPU**：读取 CPU 拓扑与特性（`lscpu` + `/proc/cpuinfo`）；
//! - **内存**：读取内存总量与 DIMM 详情（`/proc/meminfo` + `dmidecode -t memory`）；
//! - **块设备**：列出磁盘与分区（`lsblk -J -b`·复用 install_disk 的解析）；
//! - **网络接口**：列出网卡与驱动绑定（`/sys/class/net/*` + `ethtool`）；
//! - **GPU**：读取显卡信息（`lspci` VGA/3D + `/sys/class/drm`）；
//! - **音频设备**：列出 ALSA 声卡（`aplay -l`）；
//! - **系统信息**：读取 DMI/SMBIOS（`dmidecode -t system` + `/sys/class/dmi/id/*`）；
//! - **拓扑**：整体硬件树（`lshw -json` 透传）；
//! - **搜索**：跨上述所有列表按关键词过滤。
//!
//! 设计原则：
//! - 所有 CLI 不可用时返回结构化错误（`NotInstalled`），不 panic；
//! - 解析函数与调用函数分离：解析函数纯函数、可单测；调用函数 spawn CLI；
//! - `dmidecode` 需 root，非 root 时降级到 `/sys/class/dmi/id/*` 只读字段；
//! - 单测通过样本解析实现，不真调 CLI（CI 无 root/无真实硬件）。

use std::collections::HashMap;
use std::process::Command;

// ─── 错误 ────────────────────────────────────────────────────────────────────

/// 硬件识别错误。
#[derive(Debug, thiserror::Error)]
pub enum HardwareProbeError {
    #[error("lspci not in PATH (install pciutils package)")]
    LspciNotInstalled,
    #[error("lsusb not in PATH (install usbutils package)")]
    LsusbNotInstalled,
    #[error("lscpu not in PATH")]
    LscpuNotInstalled,
    #[error("dmidecode not in PATH (install dmidecode package)")]
    DmidecodeNotInstalled,
    #[error("lshw not in PATH (install lshw package)")]
    LshwNotInstalled,
    #[error("aplay not in PATH (install alsa-utils package)")]
    AplayNotInstalled,
    #[error("ethtool not in PATH (install ethtool package)")]
    EthtoolNotInstalled,
    #[error("permission denied (need root for {0})")]
    PermissionDenied(String),
    #[error("io error: {0}")]
    Io(String),
    #[error("command failed: {0}")]
    CommandFailed(String),
    #[error("parse error: {0}")]
    Parse(String),
}

// ─── 辅助 ────────────────────────────────────────────────────────────────────

/// 检查可执行文件是否在 PATH 中。
fn which_in_path(name: &str) -> bool {
    if let Ok(path) = std::env::var("PATH") {
        for dir in path.split(':') {
            if dir.is_empty() {
                continue;
            }
            let p = std::path::PathBuf::from(dir).join(name);
            if p.is_file() {
                if let Ok(meta) = std::fs::metadata(&p) {
                    if meta.permissions().mode() & 0o111 != 0 {
                        return true;
                    }
                }
            }
        }
    }
    false
}

use std::os::unix::fs::PermissionsExt as _;

// ══════════════════════════════════════════════════════════════════════════════
// PCI 设备（lspci）
// ══════════════════════════════════════════════════════════════════════════════

/// PCI 设备（来自 `lspci -mm -nn`）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PciDevice {
    /// Bus:Device.Function（如 `00:00.0`）。
    pub bdf: String,
    /// 类名（如 `Host bridge` / `VGA compatible controller`）。
    pub class_name: String,
    /// 类 ID（十六进制·如 `0600`）。
    pub class_id: String,
    /// 厂商名（如 `Intel Corporation`）。
    pub vendor_name: String,
    /// 厂商 ID（十六进制·如 `8086`）。
    pub vendor_id: String,
    /// 设备名（如 `440FX - 82441FX PMC [Natoma]`）。
    pub device_name: String,
    /// 设备 ID（十六进制·如 `1237`）。
    pub device_id: String,
    /// 修订版本（如 `02`，可选）。
    pub revision: Option<String>,
    /// 绑定的内核驱动（来自 `lspci -k`·可选）。
    pub driver: Option<String>,
    /// 子系统厂商:设备（可选）。
    pub subsystem: Option<String>,
}

/// `lspci -mm -nn` 一行样本：
/// `00:00.0 "Host bridge [0600]" "Intel Corporation [8086]" "440FX [1237]" -r02`
///
/// 字段以 tab 分隔；引号包裹的字段形如 `Name [ID]`。
pub fn parse_lspci_mm(text: &str) -> Vec<PciDevice> {
    let mut out = Vec::new();
    for raw in text.lines() {
        let line = raw.trim_end();
        if line.is_empty() {
            continue;
        }
        if let Some(dev) = parse_lspci_line(line) {
            out.push(dev);
        }
    }
    out
}

/// 解析单行 `lspci -mm -nn` 输出。
///
/// 格式：`<BDF> "<class> [class_id]" "<vendor> [vendor_id]" "<device> [device_id>" [-rXX] ["<subsystem>"]`
fn parse_lspci_line(line: &str) -> Option<PciDevice> {
    // 第一个 token 是 BDF（不以引号开头）
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut in_quote = false;
    for c in line.chars() {
        match c {
            '"' => in_quote = !in_quote,
            '\t' | ' ' if !in_quote => {
                if !cur.is_empty() {
                    tokens.push(cur.clone());
                    cur.clear();
                }
            }
            _ => cur.push(c),
        }
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    if tokens.len() < 4 {
        return None;
    }
    let bdf = tokens[0].clone();
    let (class_name, class_id) = split_name_id(&tokens[1]);
    let (vendor_name, vendor_id) = split_name_id(&tokens[2]);
    let (device_name, device_id) = split_name_id(&tokens[3]);

    let mut revision = None;
    let mut subsystem = None;
    for tok in &tokens[4..] {
        if let Some(r) = tok.strip_prefix("-r") {
            revision = Some(r.to_string());
        } else if !tok.is_empty() {
            subsystem = Some(tok.clone());
        }
    }
    Some(PciDevice {
        bdf,
        class_name,
        class_id,
        vendor_name,
        vendor_id,
        device_name,
        device_id,
        revision,
        driver: None,
        subsystem,
    })
}

/// 分离 `Name [ID]` → `(Name, ID)`。
/// 若无 `[ID]`，则 ID 为空字符串。
fn split_name_id(field: &str) -> (String, String) {
    if let Some(bracket_start) = field.rfind(" [") {
        if field.ends_with(']') {
            let name = field[..bracket_start].trim().to_string();
            let id = field[bracket_start + 2..field.len() - 1].to_string();
            return (name, id);
        }
    }
    (field.to_string(), String::new())
}

/// 列出所有 PCI 设备（`lspci -mm -nn`）。
pub fn pci_list() -> Result<Vec<PciDevice>, HardwareProbeError> {
    if !which_in_path("lspci") {
        return Err(HardwareProbeError::LspciNotInstalled);
    }
    let output = Command::new("lspci")
        .args(["-mm", "-nn"])
        .output()
        .map_err(|e| HardwareProbeError::CommandFailed(format!("lspci spawn: {e}")))?;
    if !output.status.success() {
        return Err(HardwareProbeError::CommandFailed(format!(
            "lspci exit {}: {}",
            output.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut devs = parse_lspci_mm(&stdout);
    // 尝试用 `lspci -k` 补 driver 信息
    if let Ok(driver_output) = Command::new("lspci").arg("-k").output() {
        if driver_output.status.success() {
            let driver_text = String::from_utf8_lossy(&driver_output.stdout);
            let driver_map = parse_lspci_drivers(&driver_text);
            for dev in &mut devs {
                if let Some(drv) = driver_map.get(&dev.bdf) {
                    dev.driver = Some(drv.clone());
                }
            }
        }
    }
    Ok(devs)
}

/// 解析 `lspci -k` 输出 → BDF → driver 映射。
///
/// 格式：
/// ```text
/// 00:00.0 Host bridge: Intel Corporation ...
///         Kernel driver in use: foo
///         Kernel modules: bar, baz
/// ```
fn parse_lspci_drivers(text: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let mut cur_bdf: Option<String> = None;
    for raw in text.lines() {
        let line = raw.trim_start();
        if line.is_empty() {
            continue;
        }
        // 行首不以 tab/空格开头 = 新设备行（BDF 在开头）
        if !raw.starts_with(' ') && !raw.starts_with('\t') {
            // 取第一个 token 作为 BDF
            if let Some(bdf) = line.split_whitespace().next() {
                if bdf.contains(':') && bdf.contains('.') {
                    cur_bdf = Some(bdf.to_string());
                }
            }
        } else if let Some(bdf) = &cur_bdf {
            if let Some(drv) = line.strip_prefix("Kernel driver in use:") {
                let drv = drv.trim().to_string();
                if !drv.is_empty() {
                    map.insert(bdf.clone(), drv);
                }
            }
        }
    }
    map
}

// ══════════════════════════════════════════════════════════════════════════════
// USB 设备（lsusb）
// ══════════════════════════════════════════════════════════════════════════════

/// USB 设备（来自 `lsusb`）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct UsbDevice {
    /// 总线号。
    pub bus: u32,
    /// 设备号。
    pub device: u32,
    /// 厂商 ID（十六进制·如 `8087`）。
    pub vendor_id: String,
    /// 产品 ID（十六进制·如 `0024`）。
    pub product_id: String,
    /// 描述（如 `Intel Corp. Integrated Rate Matching Hub`）。
    pub description: String,
}

/// `lsusb` 标准输出样本：
/// `Bus 001 Device 002: ID 8087:0024 Intel Corp. Integrated Rate Matching Hub`
pub fn parse_lsusb(text: &str) -> Vec<UsbDevice> {
    let mut out = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || !line.starts_with("Bus ") {
            continue;
        }
        if let Some(dev) = parse_lsusb_line(line) {
            out.push(dev);
        }
    }
    out
}

/// 解析单行 `lsusb` 输出。
fn parse_lsusb_line(line: &str) -> Option<UsbDevice> {
    // Bus 001 Device 002: ID 8087:0024 Intel Corp. ...
    let parts: Vec<&str> = line.splitn(7, ' ').collect();
    if parts.len() < 6 {
        return None;
    }
    // parts[0]="Bus" parts[1]="001" parts[2]="Device" parts[3]="002:" parts[4]="ID" parts[5]="8087:0024"
    let bus = parts[1].parse::<u32>().ok()?;
    let dev_str = parts[3].trim_end_matches(':');
    let device = dev_str.parse::<u32>().ok()?;
    if parts[4] != "ID" {
        return None;
    }
    let id_parts: Vec<&str> = parts[5].splitn(2, ':').collect();
    if id_parts.len() != 2 {
        return None;
    }
    let vendor_id = id_parts[0].to_string();
    let product_id = id_parts[1].to_string();
    // 描述：剩余部分（parts[6] 若存在）
    let description = if parts.len() > 6 {
        parts[6].trim().to_string()
    } else {
        String::new()
    };
    Some(UsbDevice {
        bus,
        device,
        vendor_id,
        product_id,
        description,
    })
}

/// 列出所有 USB 设备（`lsusb`）。
pub fn usb_list() -> Result<Vec<UsbDevice>, HardwareProbeError> {
    if !which_in_path("lsusb") {
        return Err(HardwareProbeError::LsusbNotInstalled);
    }
    let output = Command::new("lsusb")
        .output()
        .map_err(|e| HardwareProbeError::CommandFailed(format!("lsusb spawn: {e}")))?;
    if !output.status.success() {
        return Err(HardwareProbeError::CommandFailed(format!(
            "lsusb exit {}: {}",
            output.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    Ok(parse_lsusb(&stdout))
}

// ══════════════════════════════════════════════════════════════════════════════
// CPU 信息（lscpu + /proc/cpuinfo）
// ══════════════════════════════════════════════════════════════════════════════

/// CPU 信息汇总。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CpuInfo {
    /// 架构（如 `x86_64` / `aarch64`）。
    pub architecture: String,
    /// 型号名（如 `Intel(R) Core(TM) i7-8650U CPU @ 1.90GHz`）。
    pub model_name: String,
    /// 逻辑 CPU 数。
    pub cpus: u32,
    /// 物理 CPU 数。
    pub sockets: u32,
    /// 每核线程数。
    pub threads_per_core: u32,
    /// 每颗 CPU 核数。
    pub cores_per_socket: u32,
    /// 主频（MHz·可选）。
    pub mhz: Option<f64>,
    /// L2 缓存（字节·可选）。
    pub l2_cache: Option<u64>,
    /// L3 缓存（字节·可选）。
    pub l3_cache: Option<u64>,
    /// 厂商（如 `GenuineIntel` / `AuthenticAMD`）。
    pub vendor_id: String,
    /// 虚拟化支持（如 `VT-x` / `AMD-V`·可选）。
    pub virtualization: Option<String>,
}

impl Default for CpuInfo {
    fn default() -> Self {
        CpuInfo {
            architecture: String::new(),
            model_name: String::new(),
            cpus: 1,
            sockets: 1,
            threads_per_core: 1,
            cores_per_socket: 1,
            mhz: None,
            l2_cache: None,
            l3_cache: None,
            vendor_id: String::new(),
            virtualization: None,
        }
    }
}

/// 解析 `lscpu` 输出（键:值格式）。
pub fn parse_lscpu(text: &str) -> CpuInfo {
    let mut info = CpuInfo::default();
    let map = parse_key_colon_value(text);
    if let Some(v) = map.get("Architecture") {
        info.architecture = v.clone();
    }
    if let Some(v) = map.get("Model name") {
        info.model_name = v.clone();
    }
    if let Some(v) = map.get("CPU(s)") {
        info.cpus = v.parse().unwrap_or(1);
    }
    if let Some(v) = map.get("Socket(s)") {
        info.sockets = v.parse().unwrap_or(1);
    }
    if let Some(v) = map.get("Thread(s) per core") {
        info.threads_per_core = v.parse().unwrap_or(1);
    }
    if let Some(v) = map.get("Core(s) per socket") {
        info.cores_per_socket = v.parse().unwrap_or(1);
    }
    if let Some(v) = map.get("CPU MHz") {
        info.mhz = v.parse().ok();
    }
    if let Some(v) = map.get("L2 cache") {
        info.l2_cache = parse_cache_size(v);
    }
    if let Some(v) = map.get("L3 cache") {
        info.l3_cache = parse_cache_size(v);
    }
    if let Some(v) = map.get("Vendor ID") {
        info.vendor_id = v.clone();
    }
    if let Some(v) = map.get("Virtualization") {
        info.virtualization = Some(v.clone());
    }
    info
}

/// 解析缓存大小字符串（如 `4096K` / `256M` / `123456`）→ 字节数。
fn parse_cache_size(s: &str) -> Option<u64> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    let (num_str, mult) = if let Some(n) = s.strip_suffix('K') {
        (n, 1024u64)
    } else if let Some(n) = s.strip_suffix('M') {
        (n, 1024 * 1024)
    } else if let Some(n) = s.strip_suffix('G') {
        (n, 1024 * 1024 * 1024)
    } else {
        (s, 1u64)
    };
    num_str.parse::<u64>().ok().map(|n| n * mult)
}

/// 解析 `Key:Value` 文本为 map（lscpu/dmidecode 通用）。
fn parse_key_colon_value(text: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for raw in text.lines() {
        let line = raw.trim_end();
        if line.is_empty() {
            continue;
        }
        if let Some(colon) = line.find(':') {
            let key = line[..colon].trim().to_string();
            let val = line[colon + 1..].trim().to_string();
            if !key.is_empty() {
                map.insert(key, val);
            }
        }
    }
    map
}

/// 读取 CPU 信息（`lscpu` 为主，`/proc/cpuinfo` 兜底）。
pub fn cpu_info() -> Result<CpuInfo, HardwareProbeError> {
    let mut info = if which_in_path("lscpu") {
        let output = Command::new("lscpu")
            .output()
            .map_err(|e| HardwareProbeError::CommandFailed(format!("lscpu spawn: {e}")))?;
        if output.status.success() {
            let stdout = String::from_utf8_lossy(&output.stdout);
            parse_lscpu(&stdout)
        } else {
            CpuInfo::default()
        }
    } else {
        // 降级到 /proc/cpuinfo
        let mut info = CpuInfo::default();
        if let Ok(text) = std::fs::read_to_string("/proc/cpuinfo") {
            let map = parse_cpuinfo(&text);
            if let Some(v) = map.get("model name") {
                info.model_name = v.clone();
            }
            if let Some(v) = map.get("vendor_id") {
                info.vendor_id = v.clone();
            }
            if let Some(v) = map.get("cpu cores") {
                info.cores_per_socket = v.parse().unwrap_or(1);
            }
            if let Some(v) = map.get("siblings") {
                info.cpus = v.parse().unwrap_or(1);
            }
            if let Some(v) = map.get("cpu MHz") {
                info.mhz = v.parse().ok();
            }
        }
        info.architecture = std::env::consts::ARCH.to_string();
        info
    };

    // /proc/cpuinfo 兜底补 model_name（lscpu 可能因 locale 缺失）
    if info.model_name.is_empty() {
        if let Ok(text) = std::fs::read_to_string("/proc/cpuinfo") {
            let map = parse_cpuinfo(&text);
            if let Some(v) = map.get("model name") {
                info.model_name = v.clone();
            }
            if let Some(v) = map.get("vendor_id") {
                info.vendor_id = v.clone();
            }
        }
    }
    if info.architecture.is_empty() {
        info.architecture = std::env::consts::ARCH.to_string();
    }
    Ok(info)
}

/// 解析 `/proc/cpuinfo`（取第一个 processor 段的键值）。
pub fn parse_cpuinfo(text: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() {
            // 第一个 processor 段结束即停（多核信息相同）
            if !map.is_empty() {
                break;
            }
            continue;
        }
        if let Some(colon) = line.find(':') {
            let key = line[..colon].trim().to_string();
            let val = line[colon + 1..].trim().to_string();
            if !key.is_empty() && !map.contains_key(&key) {
                map.insert(key, val);
            }
        }
    }
    map
}

// ══════════════════════════════════════════════════════════════════════════════
// 内存信息（/proc/meminfo + dmidecode）
// ══════════════════════════════════════════════════════════════════════════════

/// 内存信息汇总。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MemoryInfo {
    /// 总内存（字节）。
    pub total: u64,
    /// 可用内存（字节）。
    pub available: u64,
    /// 已用内存（字节·total - available）。
    pub used: u64,
    /// DIMM 插槽详情（来自 `dmidecode -t memory`·需 root·可选）。
    pub dimms: Vec<DimmInfo>,
}

/// 单条 DIMM 内存信息。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DimmInfo {
    /// 物理位置（如 `DIMM 0` / `Node 1 Channel 0 Dimm 0`）。
    pub locator: String,
    /// 类型（如 `DDR4` / `DDR5` / `SODIMM`）。
    pub memory_type: String,
    /// 容量（字节·0 表示未安装）。
    pub size: u64,
    /// 速率（MT/s·可选）。
    pub speed: Option<u32>,
    /// 厂商（可选）。
    pub manufacturer: Option<String>,
    /// 序列号（可选）。
    pub serial: Option<String>,
}

/// 解析 `/proc/meminfo` → (total, available) 字节。
pub fn parse_meminfo(text: &str) -> (u64, u64) {
    let mut total = 0u64;
    let mut available = 0u64;
    for raw in text.lines() {
        let line = raw.trim();
        if line.starts_with("MemTotal:") {
            if let Some(n) = line.split_whitespace().nth(1) {
                total = n.parse::<u64>().unwrap_or(0).saturating_mul(1024);
            }
        } else if line.starts_with("MemAvailable:") {
            if let Some(n) = line.split_whitespace().nth(1) {
                available = n.parse::<u64>().unwrap_or(0).saturating_mul(1024);
            }
        }
    }
    (total, available)
}

/// 解析 `dmidecode -t memory` 输出 → DIMM 列表。
///
/// 格式：多个 `Memory Device` 段，每段含 `Locator`/`Type`/`Size`/`Speed`/`Manufacturer`/`Serial Number`。
pub fn parse_dmidecode_memory(text: &str) -> Vec<DimmInfo> {
    let mut dimms = Vec::new();
    let mut cur: Option<HashMap<String, String>> = None;
    for raw in text.lines() {
        let line = raw.trim_end();
        // 新段开始：`Memory Device`
        if line.trim() == "Memory Device" {
            if let Some(map) = cur.take() {
                if let Some(dimm) = build_dimm(&map) {
                    dimms.push(dimm);
                }
            }
            cur = Some(HashMap::new());
            continue;
        }
        if let Some(map) = cur.as_mut() {
            // 空行 = 段结束
            if line.is_empty() {
                if let Some(m) = cur.take() {
                    if let Some(dimm) = build_dimm(&m) {
                        dimms.push(dimm);
                    }
                }
                continue;
            }
            // 制表符或空格开头的 `Key: Value`
            if line.starts_with('\t') || line.starts_with(' ') {
                let trimmed = line.trim();
                if let Some(colon) = trimmed.find(':') {
                    let key = trimmed[..colon].trim().to_string();
                    let val = trimmed[colon + 1..].trim().to_string();
                    if !key.is_empty() {
                        map.insert(key, val);
                    }
                }
            }
        }
    }
    if let Some(map) = cur {
        if let Some(dimm) = build_dimm(&map) {
            dimms.push(dimm);
        }
    }
    dimms
}

/// 从字段 map 构建 DimmInfo。
fn build_dimm(map: &HashMap<String, String>) -> Option<DimmInfo> {
    // 无 Locator 的不是有效 DIMM 条目
    let locator = map.get("Locator")?.clone();
    if locator.is_empty() {
        return None;
    }
    let memory_type = map
        .get("Type")
        .cloned()
        .unwrap_or_else(|| "Unknown".to_string());
    let size_str = map.get("Size").cloned().unwrap_or_default();
    let size = parse_dmidecode_size(&size_str);
    let speed = map
        .get("Speed")
        .and_then(|s| s.split_whitespace().next())
        .and_then(|n| n.parse::<u32>().ok());
    let manufacturer = map.get("Manufacturer").cloned().filter(|s| !s.is_empty());
    let serial = map
        .get("Serial Number")
        .cloned()
        .filter(|s| !s.is_empty());
    Some(DimmInfo {
        locator,
        memory_type,
        size,
        speed,
        manufacturer,
        serial,
    })
}

/// 解析 dmidecode Size 字段（如 `8192 MB` / `16384 MB` / `No Module Installed`）→ 字节。
fn parse_dmidecode_size(s: &str) -> u64 {
    let s = s.trim();
    if s.is_empty() || s.contains("No Module") || s.contains("Unknown") {
        return 0;
    }
    let parts: Vec<&str> = s.split_whitespace().collect();
    if parts.len() < 2 {
        return 0;
    }
    let n: u64 = match parts[0].parse() {
        Ok(n) => n,
        Err(_) => return 0,
    };
    let mult = match parts[1] {
        "KB" => 1024u64,
        "MB" => 1024 * 1024,
        "GB" => 1024 * 1024 * 1024,
        "TB" => 1024u64 * 1024 * 1024 * 1024,
        _ => 1u64,
    };
    n * mult
}

/// 读取内存信息。
///
/// - `/proc/meminfo` 总是可读（total/available）；
/// - `dmidecode -t memory` 需 root，非 root 时 dimms 为空。
pub fn memory_info() -> Result<MemoryInfo, HardwareProbeError> {
    let text = std::fs::read_to_string("/proc/meminfo")
        .map_err(|e| HardwareProbeError::Io(format!("read /proc/meminfo: {e}")))?;
    let (total, available) = parse_meminfo(&text);
    let used = total.saturating_sub(available);

    let dimms = if which_in_path("dmidecode") {
        let output = Command::new("dmidecode")
            .args(["-t", "memory"])
            .output()
            .map_err(|e| HardwareProbeError::CommandFailed(format!("dmidecode spawn: {e}")))?;
        if output.status.success() {
            let stdout = String::from_utf8_lossy(&output.stdout);
            parse_dmidecode_memory(&stdout)
        } else {
            // 非 root 退出码 1/2 → dimms 留空
            Vec::new()
        }
    } else {
        Vec::new()
    };

    Ok(MemoryInfo {
        total,
        available,
        used,
        dimms,
    })
}

// ══════════════════════════════════════════════════════════════════════════════
// 块设备（lsblk）
// ══════════════════════════════════════════════════════════════════════════════

/// 块设备详情（来自 `lsblk -J -b`）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BlockDeviceDetail {
    /// 设备名（如 `sda` / `nvme0n1`）。
    pub name: String,
    /// 内核设备名（如 `/dev/sda`）。
    pub dev_path: String,
    /// 型号（可选）。
    pub model: Option<String>,
    /// 厂商（可选）。
    pub vendor: Option<String>,
    /// 串口（可选）。
    pub serial: Option<String>,
    /// 总大小（字节）。
    pub size: u64,
    /// 是否可移动介质。
    pub removable: bool,
    /// 是否只读。
    pub read_only: bool,
    /// 类型（`disk` / `loop` / `rom` / `part`）。
    pub dev_type: String,
    /// 传输协议（`usb` / `sata` / `nvme`·可选）。
    pub transport: Option<String>,
    /// 分区列表（子设备）。
    pub children: Vec<BlockDeviceDetail>,
}

/// 解析 `lsblk -J -b -o NAME,MODEL,VENDOR,SERIAL,SIZE,RM,RO,TYPE,TRAN` JSON。
///
/// 委托到 [`parse_lsblk_detail_impl`]（内联 struct，因 Rust 不允许函数外引用函数内 struct）。
pub fn parse_lsblk_json_detail(json: &str) -> Result<Vec<BlockDeviceDetail>, HardwareProbeError> {
    parse_lsblk_detail_impl(json)
}

impl BlockDeviceDetail {
    /// 默认值（测试用）。
    pub fn empty() -> Self {
        BlockDeviceDetail {
            name: String::new(),
            dev_path: String::new(),
            model: None,
            vendor: None,
            serial: None,
            size: 0,
            removable: false,
            read_only: false,
            dev_type: String::new(),
            transport: None,
            children: Vec::new(),
        }
    }
}

/// 列出块设备（`lsblk -J -b`）。
pub fn block_list() -> Result<Vec<BlockDeviceDetail>, HardwareProbeError> {
    if !which_in_path("lsblk") {
        return Err(HardwareProbeError::CommandFailed(
            "lsblk not in PATH".to_string(),
        ));
    }
    let output = Command::new("lsblk")
        .args([
            "-J",
            "-b",
            "-o",
            "NAME,MODEL,VENDOR,SERIAL,SIZE,RM,RO,TYPE,TRAN",
        ])
        .output()
        .map_err(|e| HardwareProbeError::CommandFailed(format!("lsblk spawn: {e}")))?;
    if !output.status.success() {
        return Err(HardwareProbeError::CommandFailed(format!(
            "lsblk exit {}: {}",
            output.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_lsblk_detail_impl(&stdout)
}

fn parse_lsblk_detail_impl(json: &str) -> Result<Vec<BlockDeviceDetail>, HardwareProbeError> {
    #[derive(serde::Deserialize)]
    struct LsblkRoot {
        #[serde(rename = "blockdevices")]
        blockdevices: Vec<LsblkNode>,
    }
    #[derive(serde::Deserialize)]
    struct LsblkNode {
        name: String,
        model: Option<String>,
        vendor: Option<String>,
        serial: Option<String>,
        size: Option<u64>,
        rm: Option<u8>,
        ro: Option<u8>,
        #[serde(rename = "type")]
        dev_type: Option<String>,
        tran: Option<String>,
        children: Option<Vec<LsblkNode>>,
    }
    fn convert(node: LsblkNode) -> BlockDeviceDetail {
        BlockDeviceDetail {
            dev_path: format!("/dev/{}", node.name),
            name: node.name,
            model: node.model.filter(|s| !s.is_empty()),
            vendor: node.vendor.filter(|s| !s.is_empty()),
            serial: node.serial.filter(|s| !s.is_empty()),
            size: node.size.unwrap_or(0),
            removable: node.rm.unwrap_or(0) != 0,
            read_only: node.ro.unwrap_or(0) != 0,
            dev_type: node.dev_type.unwrap_or_else(|| "disk".to_string()),
            transport: node.tran.filter(|s| !s.is_empty()),
            children: node
                .children
                .unwrap_or_default()
                .into_iter()
                .map(convert)
                .collect(),
        }
    }
    let root: LsblkRoot = serde_json::from_str(json)
        .map_err(|e| HardwareProbeError::Parse(format!("lsblk JSON 解析失败: {e}")))?;
    Ok(root.blockdevices.into_iter().map(convert).collect())
}

// ══════════════════════════════════════════════════════════════════════════════
// 网络接口（/sys/class/net）
// ══════════════════════════════════════════════════════════════════════════════

/// 网络接口信息（来自 `/sys/class/net/*`）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NetInterface {
    /// 接口名（如 `eth0` / `wlan0` / `enp3s0`）。
    pub name: String,
    /// MAC 地址（如 `00:11:22:33:44:55`）。
    pub mac: String,
    /// 接口类型（`ether` / `wlan` / `loopback` / `bridge`·来自 `/sys/class/net/*/type` 映射）。
    pub if_type: String,
    /// 操作状态（`up` / `down`）。
    pub state: String,
    /// 速率（Mbps·仅物理网卡·可选）。
    pub speed_mbps: Option<u32>,
    /// 双工模式（`full` / `half`·可选）。
    pub duplex: Option<String>,
    /// MTU。
    pub mtu: u32,
    /// 绑定的内核驱动（来自 `ethtool -i`·可选）。
    pub driver: Option<String>,
    /// 是否物理端口（非 loopback/virtual）。
    pub is_physical: bool,
}

/// 列出网络接口（读 `/sys/class/net/*`）。
pub fn net_list() -> Result<Vec<NetInterface>, HardwareProbeError> {
    let entries = std::fs::read_dir("/sys/class/net")
        .map_err(|e| HardwareProbeError::Io(format!("read /sys/class/net: {e}")))?;
    let mut ifaces = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| HardwareProbeError::Io(format!("readdir: {e}")))?;
        let name = entry.file_name().to_string_lossy().to_string();
        if name.is_empty() {
            continue;
        }
        if let Some(iface) = read_net_interface(&name) {
            ifaces.push(iface);
        }
    }
    ifaces.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(ifaces)
}

/// 读取单个网络接口信息。
fn read_net_interface(name: &str) -> Option<NetInterface> {
    let base = format!("/sys/class/net/{name}");
    let mac = std::fs::read_to_string(format!("{base}/address"))
        .unwrap_or_default()
        .trim()
        .to_string();
    let state = std::fs::read_to_string(format!("{base}/operstate"))
        .unwrap_or_default()
        .trim()
        .to_string();
    let mtu = std::fs::read_to_string(format!("{base}/mtu"))
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok())
        .unwrap_or(0);
    let if_type = classify_net_type(name, &mac);
    let is_physical = if_type == "ether" || if_type == "wlan";

    // speed/duplex 仅物理网卡有
    let speed_mbps = if is_physical {
        std::fs::read_to_string(format!("{base}/speed"))
            .ok()
            .and_then(|s| s.trim().parse::<u32>().ok())
    } else {
        None
    };
    let duplex = if is_physical {
        std::fs::read_to_string(format!("{base}/duplex"))
            .ok()
            .map(|s| s.trim().to_string())
    } else {
        None
    };

    // driver 来自 ethtool -i（可选）
    let driver = read_net_driver(name);

    Some(NetInterface {
        name: name.to_string(),
        mac,
        if_type,
        state,
        speed_mbps,
        duplex,
        mtu,
        driver,
        is_physical,
    })
}

/// 按命名约定分类网卡类型。
fn classify_net_type(name: &str, mac: &str) -> String {
    if name == "lo" {
        return "loopback".to_string();
    }
    if name.starts_with("wlan") || name.starts_with("wlp") {
        return "wlan".to_string();
    }
    if name.starts_with("br-") || name.starts_with("bridge") {
        return "bridge".to_string();
    }
    if name.starts_with("veth") || name.starts_with("docker") {
        return "virtual".to_string();
    }
    if mac.is_empty() {
        return "virtual".to_string();
    }
    "ether".to_string()
}

/// 读网卡驱动（`ethtool -i <iface>`·可选）。
fn read_net_driver(name: &str) -> Option<String> {
    if !which_in_path("ethtool") {
        return None;
    }
    let output = Command::new("ethtool").args(["-i", name]).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let map = parse_key_colon_value(&text);
    map.get("driver").cloned()
}

// ══════════════════════════════════════════════════════════════════════════════
// GPU 信息（lspci + /sys/class/drm）
// ══════════════════════════════════════════════════════════════════════════════

/// GPU 信息。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GpuInfo {
    /// PCI BDF（如 `00:02.0`）。
    pub bdf: String,
    /// 厂商名。
    pub vendor_name: String,
    /// 设备名。
    pub device_name: String,
    /// 厂商 ID（十六进制）。
    pub vendor_id: String,
    /// 设备 ID（十六进制）。
    pub device_id: String,
    /// 绑定的内核驱动（如 `i915` / `nouveau` / `amdgpu` / `nvidia`）。
    pub driver: Option<String>,
    /// DRM 卡号（如 `card0`·来自 `/sys/class/drm`·可选）。
    pub drm_card: Option<String>,
}

/// 读取 GPU 信息（`lspci` 过滤 VGA/3D + `/sys/class/drm`）。
pub fn gpu_info() -> Result<Vec<GpuInfo>, HardwareProbeError> {
    let all_pci = pci_list()?;
    let gpus: Vec<PciDevice> = all_pci
        .into_iter()
        .filter(|d| {
            // VGA compatible controller (0300) / 3D controller (0302) / Display controller (0380)
            d.class_id.starts_with("03")
        })
        .collect();
    let drm_map = read_drm_cards();
    let mut out = Vec::new();
    for dev in gpus {
        let drm_card = drm_map.get(&dev.bdf).cloned();
        out.push(GpuInfo {
            bdf: dev.bdf,
            vendor_name: dev.vendor_name,
            device_name: dev.device_name,
            vendor_id: dev.vendor_id,
            device_id: dev.device_id,
            driver: dev.driver,
            drm_card,
        });
    }
    Ok(out)
}

/// 读 `/sys/class/drm/card*/device/` → BDF → card 映射。
fn read_drm_cards() -> HashMap<String, String> {
    let mut map = HashMap::new();
    let entries = match std::fs::read_dir("/sys/class/drm") {
        Ok(e) => e,
        Err(_) => return map,
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !name.starts_with("card") || name.contains('-') {
            // 只取 card0/card1，跳过 card0-DP-1
            continue;
        }
        // /sys/class/drm/card0/device 是符号链接 → ../../devices/pci0000:00/0000:00:02.0/...
        let link = format!("/sys/class/drm/{name}/device");
        if let Ok(target) = std::fs::read_link(&link) {
            let target_str = target.to_string_lossy().to_string();
            // 从路径中提取 BDF（如 0000:00:02.0）
            for part in target_str.split('/') {
                if part.contains(':') && part.contains('.') {
                    let bdf = part.split(':').last().unwrap_or(part).to_string();
                    map.insert(bdf, name.clone());
                    break;
                }
            }
        }
    }
    map
}

// ══════════════════════════════════════════════════════════════════════════════
// 音频设备（aplay -l）
// ══════════════════════════════════════════════════════════════════════════════

/// 音频设备（来自 `aplay -l`）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AudioDevice {
    /// 卡号。
    pub card: u32,
    /// 卡 ID（如 `PCH` / `HDMI`）。
    pub card_id: String,
    /// 设备号。
    pub device: u32,
    /// 设备 ID（如 `ALC292 Analog`）。
    pub device_id: String,
    /// 描述（如 `HDA Intel PCH`）。
    pub name: String,
}

/// `aplay -l` 样本：
/// `card 0: PCH [HDA Intel PCH], device 0: ALC292 Analog [ALC292 Analog]`
pub fn parse_aplay_l(text: &str) -> Vec<AudioDevice> {
    let mut out = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if !line.starts_with("card ") {
            continue;
        }
        if let Some(dev) = parse_aplay_line(line) {
            out.push(dev);
        }
    }
    out
}

/// 解析单行 `aplay -l` 输出。
fn parse_aplay_line(line: &str) -> Option<AudioDevice> {
    // card 0: PCH [HDA Intel PCH], device 0: ALC292 Analog [ALC292 Analog]
    // 格式：card <N>: <id> [<name>], device <N>: <id> [<name>]
    let comma = line.find(", device ")?;
    let card_part = &line[..comma];
    let dev_part = &line[comma + 2..]; // "device 0: ..."

    // card_part: "card 0: PCH [HDA Intel PCH]"
    let card_num = card_part
        .strip_prefix("card ")?
        .splitn(2, ':')
        .next()?
        .trim()
        .parse::<u32>()
        .ok()?;
    let card_rest = card_part.strip_prefix("card ")?;
    let colon = card_rest.find(':')?;
    let card_id_name = &card_rest[colon + 1..].trim();
    let (card_id, _card_name) = split_bracket(card_id_name);

    // dev_part: "device 0: ALC292 Analog [ALC292 Analog]"
    let dev_num = dev_part
        .strip_prefix("device ")?
        .splitn(2, ':')
        .next()?
        .trim()
        .parse::<u32>()
        .ok()?;
    let dev_rest = dev_part.strip_prefix("device ")?;
    let dev_colon = dev_rest.find(':')?;
    let dev_id_name = &dev_rest[dev_colon + 1..].trim();
    let (dev_id, dev_name) = split_bracket(dev_id_name);

    Some(AudioDevice {
        card: card_num,
        card_id: card_id.to_string(),
        device: dev_num,
        device_id: dev_id.to_string(),
        name: dev_name.to_string(),
    })
}

/// 分离 `ID [Name]` → `(ID, Name)`。
/// 若无 `[Name]`，则 Name = ID。
fn split_bracket(s: &str) -> (&str, &str) {
    if let Some(b) = s.find('[') {
        if s.ends_with(']') {
            let id = s[..b].trim();
            let name = &s[b + 1..s.len() - 1];
            return (id, name);
        }
    }
    (s, s)
}

/// 列出音频设备（`aplay -l`）。
pub fn audio_list() -> Result<Vec<AudioDevice>, HardwareProbeError> {
    if !which_in_path("aplay") {
        return Err(HardwareProbeError::AplayNotInstalled);
    }
    let output = Command::new("aplay")
        .arg("-l")
        .output()
        .map_err(|e| HardwareProbeError::CommandFailed(format!("aplay spawn: {e}")))?;
    if !output.status.success() {
        // aplay -l 无声卡时退出码 1 + stderr "no soundcards found"
        let stderr = String::from_utf8_lossy(&output.stderr);
        if stderr.contains("no soundcards") {
            return Ok(Vec::new());
        }
        return Err(HardwareProbeError::CommandFailed(format!(
            "aplay exit {}: {}",
            output.status.code().unwrap_or(-1),
            stderr.trim()
        )));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    Ok(parse_aplay_l(&stdout))
}

// ══════════════════════════════════════════════════════════════════════════════
// 系统信息（dmidecode -t system + /sys/class/dmi/id）
// ══════════════════════════════════════════════════════════════════════════════

/// 系统信息（DMI/SMBIOS）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SystemInfo {
    /// 厂商（如 `LENOVO` / `Dell Inc.`）。
    pub vendor: String,
    /// 产品名（如 `ThinkPad X1 Carbon 6th`）。
    pub product_name: String,
    /// 版本（可选）。
    pub version: Option<String>,
    /// 序列号（可选·敏感）。
    pub serial: Option<String>,
    /// UUID（可选·敏感）。
    pub uuid: Option<String>,
    /// BIOS 厂商（可选）。
    pub bios_vendor: Option<String>,
    /// BIOS 版本（可选）。
    pub bios_version: Option<String>,
    /// BIOS 发布日期（可选·如 `01/15/2024`）。
    pub bios_date: Option<String>,
    /// 主板厂商（可选）。
    pub board_vendor: Option<String>,
    /// 主板名（可选）。
    pub board_name: Option<String>,
    /// 主板序列号（可选·敏感）。
    pub board_serial: Option<String>,
}

impl Default for SystemInfo {
    fn default() -> Self {
        SystemInfo {
            vendor: String::new(),
            product_name: String::new(),
            version: None,
            serial: None,
            uuid: None,
            bios_vendor: None,
            bios_version: None,
            bios_date: None,
            board_vendor: None,
            board_name: None,
            board_serial: None,
        }
    }
}

/// 读取 `/sys/class/dmi/id/*`（非 root 可读·部分字段需 root）。
pub fn read_dmi_sysfs() -> SystemInfo {
    let mut info = SystemInfo::default();
    let read = |k: &str| -> String {
        std::fs::read_to_string(format!("/sys/class/dmi/id/{k}"))
            .unwrap_or_default()
            .trim()
            .to_string()
    };
    info.vendor = read("sys_vendor");
    info.product_name = read("product_name");
    info.version = read("product_version").into();
    info.serial = read("product_serial").into();
    info.uuid = read("product_uuid").into();
    info.bios_vendor = read("bios_vendor").into();
    info.bios_version = read("bios_version").into();
    info.bios_date = read("bios_date").into();
    info.board_vendor = read("board_vendor").into();
    info.board_name = read("board_name").into();
    info.board_serial = read("board_serial").into();
    // 空字符串转 None
    info.version = info.version.filter(|s| !s.is_empty());
    info.serial = info.serial.filter(|s| !s.is_empty());
    info.uuid = info.uuid.filter(|s| !s.is_empty());
    info.bios_vendor = info.bios_vendor.filter(|s| !s.is_empty());
    info.bios_version = info.bios_version.filter(|s| !s.is_empty());
    info.bios_date = info.bios_date.filter(|s| !s.is_empty());
    info.board_vendor = info.board_vendor.filter(|s| !s.is_empty());
    info.board_name = info.board_name.filter(|s| !s.is_empty());
    info.board_serial = info.board_serial.filter(|s| !s.is_empty());
    info
}

/// 解析 `dmidecode -t system` 输出。
pub fn parse_dmidecode_system(text: &str) -> SystemInfo {
    let mut info = SystemInfo::default();
    // 取第一个 `System Information` 段
    let mut in_system = false;
    for raw in text.lines() {
        let line = raw.trim_end();
        if line.trim() == "System Information" {
            in_system = true;
            continue;
        }
        if in_system {
            if line.is_empty() {
                break;
            }
            if line.starts_with('\t') || line.starts_with(' ') {
                let trimmed = line.trim();
                if let Some(colon) = trimmed.find(':') {
                    let key = trimmed[..colon].trim().to_string();
                    let val = trimmed[colon + 1..].trim().to_string();
                    match key.as_str() {
                        "Manufacturer" => info.vendor = val,
                        "Product Name" => info.product_name = val,
                        "Version" => info.version = Some(val).filter(|s| !s.is_empty()),
                        "Serial Number" => info.serial = Some(val).filter(|s| !s.is_empty()),
                        "UUID" => info.uuid = Some(val).filter(|s| !s.is_empty()),
                        _ => {}
                    }
                }
            }
        }
    }
    info
}

/// 读取系统信息（优先 `dmidecode`，降级 `/sys/class/dmi/id/*`）。
pub fn system_info() -> Result<SystemInfo, HardwareProbeError> {
    // 先用 sysfs（非 root 可读）
    let mut info = read_dmi_sysfs();
    // 若 dmidecode 可用且成功，覆盖更完整字段
    if which_in_path("dmidecode") {
        if let Ok(output) = Command::new("dmidecode")
            .args(["-t", "system"])
            .output()
        {
            if output.status.success() {
                let stdout = String::from_utf8_lossy(&output.stdout);
                let dmi = parse_dmidecode_system(&stdout);
                if !dmi.vendor.is_empty() {
                    info.vendor = dmi.vendor;
                }
                if !dmi.product_name.is_empty() {
                    info.product_name = dmi.product_name;
                }
                if dmi.version.is_some() {
                    info.version = dmi.version;
                }
                if dmi.serial.is_some() {
                    info.serial = dmi.serial;
                }
                if dmi.uuid.is_some() {
                    info.uuid = dmi.uuid;
                }
            }
        }
    }
    Ok(info)
}

// ══════════════════════════════════════════════════════════════════════════════
// 硬件拓扑（lshw -json）
// ══════════════════════════════════════════════════════════════════════════════

/// 读取硬件拓扑（`lshw -json`·透传 JSON）。
///
/// 返回原始 JSON（`serde_json::Value`），因 `lshw` 输出结构复杂且版本差异大。
pub fn topology() -> Result<serde_json::Value, HardwareProbeError> {
    if !which_in_path("lshw") {
        return Err(HardwareProbeError::LshwNotInstalled);
    }
    let output = Command::new("lshw")
        .args(["-json"])
        .output()
        .map_err(|e| HardwareProbeError::CommandFailed(format!("lshw spawn: {e}")))?;
    if !output.status.success() {
        return Err(HardwareProbeError::CommandFailed(format!(
            "lshw exit {}: {}",
            output.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    // lshw -json 有时输出多个 JSON 对象（非数组），尝试包装
    let trimmed = stdout.trim();
    let value: serde_json::Value = if trimmed.starts_with('[') {
        serde_json::from_str(trimmed)
            .map_err(|e| HardwareProbeError::Parse(format!("lshw JSON 解析失败: {e}")))?
    } else {
        // 单对象或多个对象拼接 → 尝试单对象解析，失败则包装成数组
        match serde_json::from_str::<serde_json::Value>(trimmed) {
            Ok(v) => v,
            Err(_) => {
                // 多对象拼接：用 newline 分隔，逐个解析
                let mut arr = Vec::new();
                for line in trimmed.lines() {
                    let line = line.trim();
                    if line.is_empty() {
                        continue;
                    }
                    if let Ok(v) = serde_json::from_str::<serde_json::Value>(line) {
                        arr.push(v);
                    }
                }
                serde_json::Value::Array(arr)
            }
        }
    };
    Ok(value)
}

// ══════════════════════════════════════════════════════════════════════════════
// 统一搜索
// ══════════════════════════════════════════════════════════════════════════════

/// 跨所有硬件列表按关键词过滤。
///
/// 把所有硬件设备序列化为 JSON，含 query 子串的返回。
pub fn search_all(query: &str) -> Vec<serde_json::Value> {
    let needle = query.to_lowercase();
    let mut results = Vec::new();

    // 尽力收集各类型硬件，失败则跳过
    if let Ok(devs) = pci_list() {
        for d in devs {
            let s = serde_json::to_string(&d).unwrap_or_default().to_lowercase();
            if s.contains(&needle) {
                results.push(serde_json::json!({"kind": "pci", "device": d}));
            }
        }
    }
    if let Ok(devs) = usb_list() {
        for d in devs {
            let s = serde_json::to_string(&d).unwrap_or_default().to_lowercase();
            if s.contains(&needle) {
                results.push(serde_json::json!({"kind": "usb", "device": d}));
            }
        }
    }
    if let Ok(info) = cpu_info() {
        let s = serde_json::to_string(&info).unwrap_or_default().to_lowercase();
        if s.contains(&needle) {
            results.push(serde_json::json!({"kind": "cpu", "info": info}));
        }
    }
    if let Ok(info) = memory_info() {
        let s = serde_json::to_string(&info).unwrap_or_default().to_lowercase();
        if s.contains(&needle) {
            results.push(serde_json::json!({"kind": "memory", "info": info}));
        }
    }
    if let Ok(devs) = block_list() {
        for d in devs {
            let s = serde_json::to_string(&d).unwrap_or_default().to_lowercase();
            if s.contains(&needle) {
                results.push(serde_json::json!({"kind": "block", "device": d}));
            }
        }
    }
    if let Ok(ifaces) = net_list() {
        for d in ifaces {
            let s = serde_json::to_string(&d).unwrap_or_default().to_lowercase();
            if s.contains(&needle) {
                results.push(serde_json::json!({"kind": "net", "interface": d}));
            }
        }
    }
    if let Ok(devs) = gpu_info() {
        for d in devs {
            let s = serde_json::to_string(&d).unwrap_or_default().to_lowercase();
            if s.contains(&needle) {
                results.push(serde_json::json!({"kind": "gpu", "info": d}));
            }
        }
    }
    if let Ok(devs) = audio_list() {
        for d in devs {
            let s = serde_json::to_string(&d).unwrap_or_default().to_lowercase();
            if s.contains(&needle) {
                results.push(serde_json::json!({"kind": "audio", "device": d}));
            }
        }
    }
    if let Ok(info) = system_info() {
        let s = serde_json::to_string(&info).unwrap_or_default().to_lowercase();
        if s.contains(&needle) {
            results.push(serde_json::json!({"kind": "system", "info": info}));
        }
    }
    results
}

// ══════════════════════════════════════════════════════════════════════════════
// 单元测试
// ══════════════════════════════════════════════════════════════════════════════

#[cfg(test)]
mod tests {
    use super::*;

    // ─── which_in_path ────────────────────────────────────────────────────────

    #[test]
    fn which_in_path_finds_common_binaries() {
        // /bin/sh 或 /usr/bin/ls 在所有 Linux/macOS 上都存在
        assert!(which_in_path("sh") || which_in_path("ls"));
    }

    #[test]
    fn which_in_path_returns_false_for_nonexistent() {
        assert!(!which_in_path("definitely-not-a-real-binary-xyz123"));
    }

    // ─── split_name_id ────────────────────────────────────────────────────────

    #[test]
    fn split_name_id_with_bracket() {
        let (name, id) = split_name_id("Host bridge [0600]");
        assert_eq!(name, "Host bridge");
        assert_eq!(id, "0600");
    }

    #[test]
    fn split_name_id_without_bracket() {
        let (name, id) = split_name_id("Unknown Device");
        assert_eq!(name, "Unknown Device");
        assert_eq!(id, "");
    }

    #[test]
    fn split_name_id_with_multiple_brackets() {
        // 设备名本身可能含方括号·取最后一个 [ID]
        let (name, id) = split_name_id("440FX [Natoma] [1237]");
        assert_eq!(name, "440FX [Natoma]");
        assert_eq!(id, "1237");
    }

    #[test]
    fn split_name_id_empty() {
        let (name, id) = split_name_id("");
        assert_eq!(name, "");
        assert_eq!(id, "");
    }

    // ─── parse_lspci_mm ───────────────────────────────────────────────────────

    #[test]
    fn parse_lspci_mm_basic() {
        let sample = "00:00.0 \"Host bridge [0600]\" \"Intel Corporation [8086]\" \"440FX [1237]\" -r02\n\
00:02.0 \"VGA compatible controller [0300]\" \"Intel Corporation [8086]\" \"HD Graphics [1916]\"\n";
        let devs = parse_lspci_mm(sample);
        assert_eq!(devs.len(), 2);
        assert_eq!(devs[0].bdf, "00:00.0");
        assert_eq!(devs[0].class_name, "Host bridge");
        assert_eq!(devs[0].class_id, "0600");
        assert_eq!(devs[0].vendor_name, "Intel Corporation");
        assert_eq!(devs[0].vendor_id, "8086");
        assert_eq!(devs[0].device_name, "440FX");
        assert_eq!(devs[0].device_id, "1237");
        assert_eq!(devs[0].revision.as_deref(), Some("02"));
        assert_eq!(devs[0].driver, None);
        assert_eq!(devs[0].subsystem, None);

        assert_eq!(devs[1].bdf, "00:02.0");
        assert_eq!(devs[1].class_id, "0300");
        assert_eq!(devs[1].revision, None);
    }

    #[test]
    fn parse_lspci_mm_empty() {
        let devs = parse_lspci_mm("");
        assert!(devs.is_empty());
    }

    #[test]
    fn parse_lspci_mm_with_subsystem() {
        let sample = "00:03.0 \"Ethernet controller [0200]\" \"Intel Corp [8086]\" \"I219-V [15b8]\" \"Intel Corp Ethernet Connection [0001]\"\n";
        let devs = parse_lspci_mm(sample);
        assert_eq!(devs.len(), 1);
        assert_eq!(devs[0].subsystem.as_deref(), Some("Intel Corp Ethernet Connection [0001]"));
    }

    #[test]
    fn parse_lspci_mm_skips_malformed() {
        let sample = "garbage line\n00:00.0 \"X [01]\" \"Y [02]\" \"Z [03]\"\n";
        let devs = parse_lspci_mm(sample);
        assert_eq!(devs.len(), 1); // 只解析有效行
    }

    #[test]
    fn parse_lspci_line_too_few_tokens() {
        assert!(parse_lspci_line("00:00.0 only two").is_none());
    }

    // ─── parse_lspci_drivers ──────────────────────────────────────────────────

    #[test]
    fn parse_lspci_drivers_basic() {
        let sample = "00:00.0 Host bridge: Intel Corporation 440FX\n\
        \tKernel driver in use: foo_drv\n\
        \tKernel modules: foo, bar\n\
        00:02.0 VGA: Intel HD\n\
        \tKernel driver in use: i915\n";
        let map = parse_lspci_drivers(sample);
        assert_eq!(map.get("00:00.0"), Some(&"foo_drv".to_string()));
        assert_eq!(map.get("00:02.0"), Some(&"i915".to_string()));
    }

    #[test]
    fn parse_lspci_drivers_no_driver_line() {
        let sample = "00:00.0 Host bridge: Intel Corporation\n\tKernel modules: foo\n";
        let map = parse_lspci_drivers(sample);
        assert!(map.get("00:00.0").is_none());
    }

    // ─── parse_lsusb ──────────────────────────────────────────────────────────

    #[test]
    fn parse_lsusb_basic() {
        let sample = "Bus 001 Device 002: ID 8087:0024 Intel Corp. Integrated Rate Matching Hub\n\
Bus 002 Device 001: ID 1d6b:0003 Linux Foundation 3.0 root hub\n";
        let devs = parse_lsusb(sample);
        assert_eq!(devs.len(), 2);
        assert_eq!(devs[0].bus, 1);
        assert_eq!(devs[0].device, 2);
        assert_eq!(devs[0].vendor_id, "8087");
        assert_eq!(devs[0].product_id, "0024");
        assert_eq!(devs[0].description, "Intel Corp. Integrated Rate Matching Hub");
        assert_eq!(devs[1].bus, 2);
        assert_eq!(devs[1].vendor_id, "1d6b");
    }

    #[test]
    fn parse_lsusb_empty() {
        assert!(parse_lsusb("").is_empty());
    }

    #[test]
    fn parse_lsusb_skips_non_bus_lines() {
        let sample = "Some header line\nBus 001 Device 001: ID 1d6b:0002 Linux Foundation 2.0 root hub\n";
        let devs = parse_lsusb(sample);
        assert_eq!(devs.len(), 1);
    }

    #[test]
    fn parse_lsusb_no_description() {
        let sample = "Bus 001 Device 003: ID 046d:c52b\n";
        let devs = parse_lsusb(sample);
        assert_eq!(devs.len(), 1);
        assert_eq!(devs[0].description, "");
    }

    #[test]
    fn parse_lsusb_line_invalid() {
        assert!(parse_lsusb_line("not a valid line").is_none());
        assert!(parse_lsusb_line("Bus X Device Y: ID foo:bar desc").is_none());
    }

    // ─── parse_lscpu ──────────────────────────────────────────────────────────

    #[test]
    fn parse_lscpu_basic() {
        let sample = "Architecture:        x86_64\n\
CPU op-mode(s):      32-bit, 64-bit\n\
CPU(s):              4\n\
On-line CPU(s) list: 0-3\n\
Thread(s) per core:  2\n\
Core(s) per socket:  2\n\
Socket(s):           1\n\
Vendor ID:           GenuineIntel\n\
Model name:          Intel(R) Core(TM) i7-8650U CPU @ 1.90GHz\n\
CPU MHz:             2112.000\n\
L2 cache:            512K\n\
L3 cache:            8192K\n\
Virtualization:      VT-x\n";
        let info = parse_lscpu(sample);
        assert_eq!(info.architecture, "x86_64");
        assert_eq!(info.model_name, "Intel(R) Core(TM) i7-8650U CPU @ 1.90GHz");
        assert_eq!(info.cpus, 4);
        assert_eq!(info.sockets, 1);
        assert_eq!(info.threads_per_core, 2);
        assert_eq!(info.cores_per_socket, 2);
        assert_eq!(info.vendor_id, "GenuineIntel");
        assert!((info.mhz.unwrap() - 2112.0).abs() < 0.1);
        assert_eq!(info.l2_cache, Some(512 * 1024));
        assert_eq!(info.l3_cache, Some(8192 * 1024));
        assert_eq!(info.virtualization.as_deref(), Some("VT-x"));
    }

    #[test]
    fn parse_lscpu_empty() {
        let info = parse_lscpu("");
        assert_eq!(info.cpus, 1); // default
    }

    #[test]
    fn parse_cache_size_kb() {
        assert_eq!(parse_cache_size("512K"), Some(512 * 1024));
    }

    #[test]
    fn parse_cache_size_mb() {
        assert_eq!(parse_cache_size("8M"), Some(8 * 1024 * 1024));
    }

    #[test]
    fn parse_cache_size_gb() {
        assert_eq!(parse_cache_size("1G"), Some(1024 * 1024 * 1024));
    }

    #[test]
    fn parse_cache_size_plain() {
        assert_eq!(parse_cache_size("4096"), Some(4096));
    }

    #[test]
    fn parse_cache_size_empty() {
        assert_eq!(parse_cache_size(""), None);
    }

    // ─── parse_cpuinfo ────────────────────────────────────────────────────────

    #[test]
    fn parse_cpuinfo_basic() {
        let sample = "processor\t: 0\n\
vendor_id\t: GenuineIntel\n\
cpu family\t: 6\n\
model\t\t: 142\n\
model name\t: Intel(R) Core(TM) i7-8650U CPU @ 1.90GHz\n\
stepping\t: 10\n\
cpu MHz\t\t: 2112.000\n\
cache size\t: 8192 KB\n\
cpu cores\t: 4\n\n\
processor\t: 1\n\
vendor_id\t: GenuineIntel\n";
        let map = parse_cpuinfo(sample);
        assert_eq!(map.get("vendor_id"), Some(&"GenuineIntel".to_string()));
        assert_eq!(map.get("model name"), Some(&"Intel(R) Core(TM) i7-8650U CPU @ 1.90GHz".to_string()));
        assert_eq!(map.get("cpu cores"), Some(&"4".to_string()));
    }

    #[test]
    fn parse_cpuinfo_empty() {
        let map = parse_cpuinfo("");
        assert!(map.is_empty());
    }

    // ─── parse_meminfo ────────────────────────────────────────────────────────

    #[test]
    fn parse_meminfo_basic() {
        let sample = "MemTotal:       16384000 kB\n\
MemFree:         8192000 kB\n\
MemAvailable:   12288000 kB\n\
Buffers:         1024000 kB\n";
        let (total, available) = parse_meminfo(sample);
        assert_eq!(total, 16384000 * 1024);
        assert_eq!(available, 12288000 * 1024);
    }

    #[test]
    fn parse_meminfo_missing_fields() {
        let (total, available) = parse_meminfo("Buffers: 1024 kB\n");
        assert_eq!(total, 0);
        assert_eq!(available, 0);
    }

    #[test]
    fn parse_meminfo_empty() {
        let (total, available) = parse_meminfo("");
        assert_eq!(total, 0);
        assert_eq!(available, 0);
    }

    // ─── parse_dmidecode_memory ───────────────────────────────────────────────

    #[test]
    fn parse_dmidecode_memory_basic() {
        let sample = "Memory Device\n\
\tArray Handle: 0x0024\n\
\tError Information Handle: Not Provided\n\
\tTotal Width: 64 bits\n\
\tData Width: 64 bits\n\
\tSize: 8192 MB\n\
\tForm Factor: SODIMM\n\
\tSet: None\n\
\tLocator: DIMM 0\n\
\tBank Locator: P0 ChannelA-DIMM0\n\
\tType: DDR4\n\
\tType Detail: Synchronous\n\
\tSpeed: 2400 MT/s\n\
\tManufacturer: Samsung\n\
\tSerial Number: 12345678\n\
\tAsset Tag: Not Specified\n\
\tPart Number: M471A1K43CB1\n\
\n\
Memory Device\n\
\tLocator: DIMM 1\n\
\tType: DDR4\n\
\tSize: No Module Installed\n\
\tSpeed: Unknown\n";
        let dimms = parse_dmidecode_memory(sample);
        assert_eq!(dimms.len(), 2);
        assert_eq!(dimms[0].locator, "DIMM 0");
        assert_eq!(dimms[0].memory_type, "DDR4");
        assert_eq!(dimms[0].size, 8192 * 1024 * 1024);
        assert_eq!(dimms[0].speed, Some(2400));
        assert_eq!(dimms[0].manufacturer.as_deref(), Some("Samsung"));
        assert_eq!(dimms[0].serial.as_deref(), Some("12345678"));
        // 第二条未安装
        assert_eq!(dimms[1].locator, "DIMM 1");
        assert_eq!(dimms[1].size, 0);
        assert_eq!(dimms[1].speed, None);
    }

    #[test]
    fn parse_dmidecode_memory_empty() {
        assert!(parse_dmidecode_memory("").is_empty());
    }

    #[test]
    fn parse_dmidecode_size_gb() {
        assert_eq!(parse_dmidecode_size("16 GB"), 16 * 1024 * 1024 * 1024);
    }

    #[test]
    fn parse_dmidecode_size_no_module() {
        assert_eq!(parse_dmidecode_size("No Module Installed"), 0);
    }

    #[test]
    fn parse_dmidecode_size_unknown() {
        assert_eq!(parse_dmidecode_size("Unknown"), 0);
    }

    // ─── parse_lsblk_json_detail ──────────────────────────────────────────────

    #[test]
    fn parse_lsblk_detail_basic() {
        let sample = r#"{"blockdevices":[{"name":"sda","model":"SSD","vendor":"ATA","serial":"ABC123","size":512000000000,"rm":0,"ro":0,"type":"disk","tran":"sata","children":[{"name":"sda1","size":512000000000,"rm":0,"ro":0,"type":"part","tran":null}]},{"name":"sdb","model":null,"vendor":null,"serial":null,"size":8000000000,"rm":1,"ro":0,"type":"disk","tran":"usb"}]}"#;
        let devs = parse_lsblk_detail_impl(sample).unwrap();
        assert_eq!(devs.len(), 2);
        assert_eq!(devs[0].name, "sda");
        assert_eq!(devs[0].dev_path, "/dev/sda");
        assert_eq!(devs[0].model.as_deref(), Some("SSD"));
        assert_eq!(devs[0].size, 512000000000);
        assert_eq!(devs[0].removable, false);
        assert_eq!(devs[0].transport.as_deref(), Some("sata"));
        assert_eq!(devs[0].children.len(), 1);
        assert_eq!(devs[0].children[0].name, "sda1");
        assert_eq!(devs[0].children[0].dev_type, "part");

        assert_eq!(devs[1].name, "sdb");
        assert_eq!(devs[1].removable, true);
        assert_eq!(devs[1].transport.as_deref(), Some("usb"));
        assert_eq!(devs[1].model, None);
    }

    #[test]
    fn parse_lsblk_detail_invalid_json() {
        let result = parse_lsblk_detail_impl("not json");
        assert!(result.is_err());
    }

    #[test]
    fn parse_lsblk_detail_empty() {
        let sample = r#"{"blockdevices":[]}"#;
        let devs = parse_lsblk_detail_impl(sample).unwrap();
        assert!(devs.is_empty());
    }

    #[test]
    fn parse_lsblk_detail_missing_fields() {
        let sample = r#"{"blockdevices":[{"name":"nvme0n1"}]}"#;
        let devs = parse_lsblk_detail_impl(sample).unwrap();
        assert_eq!(devs.len(), 1);
        assert_eq!(devs[0].name, "nvme0n1");
        assert_eq!(devs[0].size, 0);
        assert_eq!(devs[0].removable, false);
        assert_eq!(devs[0].dev_type, "disk");
    }

    // ─── classify_net_type ────────────────────────────────────────────────────

    #[test]
    fn classify_net_type_loopback() {
        assert_eq!(classify_net_type("lo", "00:00:00:00:00:00"), "loopback");
    }

    #[test]
    fn classify_net_type_wlan() {
        assert_eq!(classify_net_type("wlan0", "aa:bb:cc:dd:ee:ff"), "wlan");
        assert_eq!(classify_net_type("wlp3s0", "aa:bb:cc:dd:ee:ff"), "wlan");
    }

    #[test]
    fn classify_net_type_bridge() {
        assert_eq!(classify_net_type("br-eth0", "aa:bb:cc:dd:ee:ff"), "bridge");
    }

    #[test]
    fn classify_net_type_virtual() {
        assert_eq!(classify_net_type("veth0", "aa:bb:cc:dd:ee:ff"), "virtual");
        assert_eq!(classify_net_type("docker0", "aa:bb:cc:dd:ee:ff"), "virtual");
        assert_eq!(classify_net_type("eth0", ""), "virtual");
    }

    #[test]
    fn classify_net_type_ether() {
        assert_eq!(classify_net_type("eth0", "aa:bb:cc:dd:ee:ff"), "ether");
        assert_eq!(classify_net_type("enp3s0", "aa:bb:cc:dd:ee:ff"), "ether");
    }

    // ─── split_bracket ────────────────────────────────────────────────────────

    #[test]
    fn split_bracket_with_name() {
        let (id, name) = split_bracket("PCH [HDA Intel PCH]");
        assert_eq!(id, "PCH");
        assert_eq!(name, "HDA Intel PCH");
    }

    #[test]
    fn split_bracket_without_name() {
        let (id, name) = split_bracket("HDMI");
        assert_eq!(id, "HDMI");
        assert_eq!(name, "HDMI");
    }

    // ─── parse_aplay_l ────────────────────────────────────────────────────────

    #[test]
    fn parse_aplay_l_basic() {
        let sample = "**** List of PLAYBACK Hardware Devices ****\n\
card 0: PCH [HDA Intel PCH], device 0: ALC292 Analog [ALC292 Analog]\n\
  Subdevices: 1/1\n\
  Subdevice #0: subdevice #0\ncard 0: PCH [HDA Intel PCH], device 3: HDMI 0 [HDMI 0]\n";
        let devs = parse_aplay_l(sample);
        assert_eq!(devs.len(), 2);
        assert_eq!(devs[0].card, 0);
        assert_eq!(devs[0].card_id, "PCH");
        assert_eq!(devs[0].device, 0);
        assert_eq!(devs[0].device_id, "ALC292 Analog");
        assert_eq!(devs[0].name, "ALC292 Analog");
        assert_eq!(devs[1].device, 3);
        assert_eq!(devs[1].device_id, "HDMI 0");
        assert_eq!(devs[1].name, "HDMI 0");
    }

    #[test]
    fn parse_aplay_l_empty() {
        assert!(parse_aplay_l("").is_empty());
    }

    #[test]
    fn parse_aplay_l_skips_non_card_lines() {
        let sample = "**** List of PLAYBACK Hardware Devices ****\n  Subdevices: 1/1\n";
        assert!(parse_aplay_l(sample).is_empty());
    }

    // ─── parse_dmidecode_system ───────────────────────────────────────────────

    #[test]
    fn parse_dmidecode_system_basic() {
        let sample = "System Information\n\
\tManufacturer: LENOVO\n\
\tProduct Name: 20KHCTO1WW\n\
\tVersion: ThinkPad X1 Carbon 6th\n\
\tSerial Number: PF0XYZAB\n\
\tUUID: 12345678-1234-1234-1234-123456789ABC\n\
\tWake-up Type: Power Switch\n\
\tSKU Number: LENOVO_MT_20KH_BU_Think_FM_ThinkPad X1 Carbon 6th\n\
\tFamily: ThinkPad X1 Carbon\n\
\n\
Chassis Information\n\
\tManufacturer: LENOVO\n";
        let info = parse_dmidecode_system(sample);
        assert_eq!(info.vendor, "LENOVO");
        assert_eq!(info.product_name, "20KHCTO1WW");
        assert_eq!(info.version.as_deref(), Some("ThinkPad X1 Carbon 6th"));
        assert_eq!(info.serial.as_deref(), Some("PF0XYZAB"));
        assert_eq!(info.uuid.as_deref(), Some("12345678-1234-1234-1234-123456789ABC"));
    }

    #[test]
    fn parse_dmidecode_system_no_system_section() {
        let sample = "Chassis Information\n\tManufacturer: LENOVO\n";
        let info = parse_dmidecode_system(sample);
        assert_eq!(info.vendor, "");
    }

    #[test]
    fn parse_dmidecode_system_empty_values() {
        let sample = "System Information\n\
\tManufacturer: \n\
\tProduct Name: \n";
        let info = parse_dmidecode_system(sample);
        assert_eq!(info.vendor, "");
        assert_eq!(info.version, None); // 空字符串转 None
    }

    // ─── parse_key_colon_value ────────────────────────────────────────────────

    #[test]
    fn parse_key_colon_value_basic() {
        let map = parse_key_colon_value("Name: Value\nKey1: Val1\nKey2:Val2\n");
        assert_eq!(map.get("Name"), Some(&"Value".to_string()));
        assert_eq!(map.get("Key1"), Some(&"Val1".to_string()));
        assert_eq!(map.get("Key2"), Some(&"Val2".to_string()));
    }

    #[test]
    fn parse_key_colon_value_skips_no_colon() {
        let map = parse_key_colon_value("No colon here\nKey: Value\n");
        assert_eq!(map.len(), 1);
        assert!(map.contains_key("Key"));
    }

    #[test]
    fn parse_key_colon_value_empty() {
        assert!(parse_key_colon_value("").is_empty());
    }

    // ─── read_dmi_sysfs (graceful on non-Linux) ───────────────────────────────

    #[test]
    fn read_dmi_sysfs_returns_default_on_missing() {
        // CI 无 DMI → 返回默认值（不 panic）
        let info = read_dmi_sysfs();
        // 字段可能全空但不应 panic
        let _ = info.vendor;
    }

    // ─── 结构体序列化 ─────────────────────────────────────────────────────────

    #[test]
    fn pci_device_serializes_to_json() {
        let dev = PciDevice {
            bdf: "00:00.0".to_string(),
            class_name: "Host bridge".to_string(),
            class_id: "0600".to_string(),
            vendor_name: "Intel".to_string(),
            vendor_id: "8086".to_string(),
            device_name: "440FX".to_string(),
            device_id: "1237".to_string(),
            revision: Some("02".to_string()),
            driver: Some("foo".to_string()),
            subsystem: None,
        };
        let json = serde_json::to_string(&dev).unwrap();
        assert!(json.contains("\"bdf\":\"00:00.0\""));
        assert!(json.contains("\"class_id\":\"0600\""));
    }

    #[test]
    fn cpu_info_default() {
        let info = CpuInfo::default();
        assert_eq!(info.cpus, 1);
        assert_eq!(info.sockets, 1);
    }

    #[test]
    fn block_device_detail_empty() {
        let dev = BlockDeviceDetail::empty();
        assert_eq!(dev.size, 0);
        assert!(!dev.removable);
        assert!(dev.children.is_empty());
    }

    // ─── has_* 函数（不 panic·返回 bool） ─────────────────────────────────────

    #[test]
    fn has_lspci_returns_bool() {
        let _ = which_in_path("lspci");
    }

    #[test]
    fn has_lsusb_returns_bool() {
        let _ = which_in_path("lsusb");
    }
}
