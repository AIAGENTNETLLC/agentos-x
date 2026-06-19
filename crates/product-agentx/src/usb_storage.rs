//! USB 可移动存储感知（agent-native·系统只读·Linux only·非 Linux 占位）。
//!
//! C-6：插入 U 盘后由 udev 规则 + systemd-mount 自动挂到 `/media/<label>`（见
//! `deploy/os-image-iso/udev/99-agentx-usb-automount.rules` +
//! `deploy/os-image-iso/systemd/agentx-usb-mount@.service`）。本模块让 **agent 能感知**
//! 当前已挂载的可移动存储：扫描 `/proc/mounts`，筛出挂在 `/media/` 下的挂载点，组装成
//! 结构化快照供自主循环 / 对话 / dashboard 据此感知「插了哪些 U 盘、挂在哪、剩多少空间」。
//!
//! 与 [`crate::dashboard_probe`] 同范式：
//!   - `/proc/mounts` 文本解析（[`parse_media_mounts`]）是纯函数，喂样本即可单测、跨平台可测；
//!   - 文件读取 + statvfs 容量探测才是平台动作（Linux only·失败容忍·绝不 panic / 阻塞）。
//!
//! 系统只读：只 read `/proc/mounts` 与 statvfs，绝不写系统状态；挂载/卸载由 systemd-mount 负责，
//! daemon 不直接 mount（保持职责分离·挂载逻辑在 ISO 烤入的 udev+systemd 层）。

use serde::{Deserialize, Serialize};

/// 自动挂载根目录（与 udev 规则 + systemd-mount 约定一致）。
pub const MEDIA_ROOT: &str = "/media/";

/// 单个可移动存储设备快照（agent 可感知）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsbStorageDevice {
    /// 块设备节点，如 `/dev/sdb1`。
    pub device: String,
    /// 挂载点，如 `/media/MYUSB`。
    pub mount_point: String,
    /// 文件系统类型，如 `vfat` / `exfat` / `ext4`。
    pub fstype: String,
    /// 卷标（取自挂载点 basename·udev 用 ID_FS_LABEL 命名目录）。
    pub label: String,
    /// 是否只读挂载（mount option 含 `ro`）。
    pub read_only: bool,
    /// 总容量字节（statvfs 探测·None = 探测不到）。
    pub total_bytes: Option<u64>,
    /// 可用容量字节（statvfs 探测·None = 探测不到）。
    pub available_bytes: Option<u64>,
}

/// 解析 `/proc/mounts` 文本 → 挂在 `/media/` 下的可移动存储设备列表（纯函数·不读文件·不探容量）。
///
/// `/proc/mounts` 每行格式（空格分隔）：`device mount_point fstype options dump pass`。
/// 挂载点里的空格被转义成 `\040`（octal·内核约定），需还原。
/// 只收挂载点以 `/media/` 开头的条目（即 udev+systemd 自动挂载的 U 盘），排除系统/伪文件系统。
/// `total_bytes` / `available_bytes` 在此恒为 None（容量探测是平台动作，由 [`scan_usb_storage`] 填）。
pub fn parse_media_mounts(text: &str) -> Vec<UsbStorageDevice> {
    let mut out = Vec::new();
    for line in text.lines() {
        let mut fields = line.split_whitespace();
        let (Some(device), Some(mount_raw), Some(fstype), Some(options)) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let mount_point = unescape_mount(mount_raw);
        if !mount_point.starts_with(MEDIA_ROOT) || mount_point == MEDIA_ROOT {
            continue;
        }
        // 卷标 = 挂载点 basename（udev 以 ID_FS_LABEL 命名目录·无标签时回退设备名）。
        let label = mount_point
            .rsplit('/')
            .next()
            .filter(|s| !s.is_empty())
            .unwrap_or("")
            .to_string();
        // mount option 以逗号分隔；首项通常是 ro/rw。
        let read_only = options.split(',').any(|o| o == "ro");
        out.push(UsbStorageDevice {
            device: unescape_mount(device),
            mount_point,
            fstype: fstype.to_string(),
            label,
            read_only,
            total_bytes: None,
            available_bytes: None,
        });
    }
    out
}

/// 还原 `/proc/mounts` 里的 octal 转义（`\040`→空格、`\011`→tab、`\012`→换行、`\134`→反斜杠）。
fn unescape_mount(s: &str) -> String {
    if !s.contains('\\') {
        return s.to_string();
    }
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 3 < bytes.len() {
            // \ddd 三位八进制
            let oct = &s[i + 1..i + 4];
            if let Ok(code) = u8::from_str_radix(oct, 8) {
                out.push(code as char);
                i += 4;
                continue;
            }
        }
        out.push(bytes[i] as char);
        i += 1;
    }
    out
}

/// 扫描当前已自动挂载的可移动存储（Linux：读 `/proc/mounts` + statvfs 探容量）。
///
/// agent 调此感知「现在插了哪些 U 盘、挂在哪、剩多少空间」。读失败 → 返回空列表（容忍·不 panic）。
#[cfg(target_os = "linux")]
pub fn scan_usb_storage() -> Vec<UsbStorageDevice> {
    let text = match std::fs::read_to_string("/proc/mounts") {
        Ok(t) => t,
        Err(_) => return Vec::new(),
    };
    let mut devices = parse_media_mounts(&text);
    for d in &mut devices {
        if let Some((total, avail)) = statvfs_capacity(&d.mount_point) {
            d.total_bytes = Some(total);
            d.available_bytes = Some(avail);
        }
    }
    devices
}

/// 非 Linux 占位（macOS 本机短链编译用·不挂载也无 /media）。
#[cfg(not(target_os = "linux"))]
pub fn scan_usb_storage() -> Vec<UsbStorageDevice> {
    Vec::new()
}

/// statvfs 容量探测 → (total_bytes, available_bytes)。与 dashboard_probe 同手法。
#[cfg(target_os = "linux")]
fn statvfs_capacity(mount: &str) -> Option<(u64, u64)> {
    use std::ffi::CString;
    let path = CString::new(mount).ok()?;
    // SAFETY: libc::statvfs 写入栈上 zeroed struct；path 是合法 C 字符串。
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::statvfs(path.as_ptr(), &mut stat) };
    if rc != 0 {
        return None;
    }
    let frsize = stat.f_frsize as u64;
    let total = stat.f_blocks as u64 * frsize;
    let avail = stat.f_bavail as u64 * frsize;
    Some((total, avail))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\
sysfs /sys sysfs rw,nosuid,nodev,noexec,relatime 0 0
proc /proc proc rw,nosuid,nodev,noexec,relatime 0 0
/dev/sda2 / ext4 rw,relatime 0 0
/dev/sdb1 /media/MYUSB vfat rw,nosuid,nodev,relatime,uid=1000 0 0
/dev/sdc1 /media/Backup\\040Disk exfat ro,nosuid,nodev,relatime 0 0
tmpfs /run tmpfs rw,nosuid,nodev 0 0
";

    #[test]
    fn parses_only_media_mounts() {
        let devs = parse_media_mounts(SAMPLE);
        assert_eq!(devs.len(), 2, "只收 /media/ 下两条·排除 /、/sys、/proc、/run");
        assert_eq!(devs[0].device, "/dev/sdb1");
        assert_eq!(devs[0].mount_point, "/media/MYUSB");
        assert_eq!(devs[0].fstype, "vfat");
        assert_eq!(devs[0].label, "MYUSB");
        assert!(!devs[0].read_only);
    }

    #[test]
    fn unescapes_label_with_space() {
        let devs = parse_media_mounts(SAMPLE);
        assert_eq!(devs[1].mount_point, "/media/Backup Disk");
        assert_eq!(devs[1].label, "Backup Disk");
        assert_eq!(devs[1].fstype, "exfat");
        assert!(devs[1].read_only, "options 含 ro → read_only");
    }

    #[test]
    fn capacity_is_none_in_pure_parse() {
        let devs = parse_media_mounts(SAMPLE);
        assert!(devs[0].total_bytes.is_none());
        assert!(devs[0].available_bytes.is_none());
    }

    #[test]
    fn bare_media_root_is_not_a_device() {
        // /media 本身（无子目录）不算 U 盘。
        let devs = parse_media_mounts("tmpfs /media tmpfs rw 0 0\n");
        assert!(devs.is_empty());
    }

    #[test]
    fn serde_roundtrip() {
        let devs = parse_media_mounts(SAMPLE);
        let json = serde_json::to_string(&devs).unwrap();
        let back: Vec<UsbStorageDevice> = serde_json::from_str(&json).unwrap();
        assert_eq!(devs, back);
    }
}
