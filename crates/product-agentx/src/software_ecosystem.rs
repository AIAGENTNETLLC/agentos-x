//! 软件生态 / 网络感知（H·agent-native·系统只读感知 + 经 shell 执行·Linux only·非 Linux 占位）。
//!
//! H-1 第三方包（flatpak）：感知已装的 flatpak 应用（解析 `flatpak list` 输出）；
//!     装包是 Actuate 动作，经现有 Shell 能力 + 安全门执行（本模块只提供命令构造助手 + 解析）。
//! H-2 应用启动器：解析 `.desktop` 文件（freedesktop 标准 + flatpak exports）→ 已装应用列表；
//!     起应用 = agent 经 shell 跑 `Exec=`（或 `flatpak run`），agent-native 用对话起应用。
//! H-3 网络共享 / 热点：感知 hostapd 配置 / networkd 状态（解析 hostapd.conf）；
//!     配热点 = Configure/Actuate 动作，经 firstboot 或对话写 hostapd.conf + 起服务（经 shell）。
//! H-4 大文件 / 网盘：远端挂载助手（nfs / sshfs / cifs）——构造挂载命令 + 解析 `/proc/mounts`
//!     感知已挂的远端共享；挂载 = Actuate 动作经 shell（mount/sshfs），daemon 不直接 syscall mount。
//!
//! 与 [`crate::usb_storage`] / [`crate::dashboard_probe`] 同范式：
//!   - 文本解析（parse_*）是纯函数，喂样本即可单测、跨平台可测；
//!   - 跑命令 / 读文件才是平台动作（Linux only·失败容忍·绝不 panic / 阻塞）。
//!
//! 诚实标注（边界）：
//!   - 「能力可用经 shell」：装 flatpak 包 / 起应用 / 配热点 / 挂远端共享，都是经现有 Shell
//!     能力（安全门 + 审计）跑标准命令，本模块只构造命令字符串 + 解析输出，**不**自建专用面板。
//!   - 「专用感知」：列已装 flatpak / 列 .desktop 应用 / 列已挂远端共享 / 读 hostapd 配置，
//!     是本模块的结构化只读感知（供对话 / dashboard / 自主循环据此感知生态状态）。

use serde::{Deserialize, Serialize};

// ════════════════════════════════════════════════════════════════════════════
// H-1 第三方包（flatpak）
// ════════════════════════════════════════════════════════════════════════════

/// 已装 flatpak 应用快照（agent 可感知）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlatpakApp {
    /// 应用 ID（反向 DNS），如 `org.gnome.gedit`。
    pub app_id: String,
    /// 显示名（无则回退 app_id）。
    pub name: String,
    /// 版本（探测不到为空串）。
    pub version: String,
    /// 分支（如 `stable`·探测不到为空串）。
    pub branch: String,
}

/// 解析 `flatpak list --app --columns=application,name,version,branch` 制表符输出（纯函数）。
///
/// 每行 TAB 分隔：`application\tname\tversion\tbranch`。列缺失时容忍（用空串填）。
/// 跳过空行与表头行（flatpak `--columns` 输出无表头，但容忍带 `Application` 表头的旧格式）。
pub fn parse_flatpak_list(text: &str) -> Vec<FlatpakApp> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim_end();
        if line.is_empty() {
            continue;
        }
        let mut cols = line.split('\t');
        let app_id = cols.next().unwrap_or("").trim().to_string();
        if app_id.is_empty() {
            continue;
        }
        // 跳过可能的表头行（旧 flatpak 带 "Application" 列名）。
        if app_id == "Application" {
            continue;
        }
        let name = cols.next().unwrap_or("").trim().to_string();
        let version = cols.next().unwrap_or("").trim().to_string();
        let branch = cols.next().unwrap_or("").trim().to_string();
        out.push(FlatpakApp {
            name: if name.is_empty() { app_id.clone() } else { name },
            app_id,
            version,
            branch,
        });
    }
    out
}

/// 构造装 flatpak 包的命令（供 agent 经 Shell 能力执行·本模块不直接跑安装）。
///
/// 返回 `flatpak install -y <remote> <app_id>` 形式；remote 默认 `flathub`。
/// 这是「能力可用经 shell」：实际执行走现有 Shell 能力（安全门 + 审计），本函数只构造命令串。
pub fn build_flatpak_install_command(app_id: &str, remote: Option<&str>) -> String {
    let remote = remote.unwrap_or("flathub");
    format!("flatpak install -y {remote} {app_id}")
}

/// 扫描已装 flatpak 应用（Linux：跑 `flatpak list`）。失败 / 无 flatpak → 空列表（容忍）。
#[cfg(target_os = "linux")]
pub fn scan_flatpak_apps() -> Vec<FlatpakApp> {
    let output = std::process::Command::new("flatpak")
        .args([
            "list",
            "--app",
            "--columns=application,name,version,branch",
        ])
        .output();
    match output {
        Ok(out) if out.status.success() => {
            parse_flatpak_list(&String::from_utf8_lossy(&out.stdout))
        }
        _ => Vec::new(),
    }
}

/// 非 Linux 占位（macOS 本机短链编译用·无 flatpak）。
#[cfg(not(target_os = "linux"))]
pub fn scan_flatpak_apps() -> Vec<FlatpakApp> {
    Vec::new()
}

// ════════════════════════════════════════════════════════════════════════════
// H-2 应用启动器（.desktop 解析 + 起应用命令构造）
// ════════════════════════════════════════════════════════════════════════════

/// 已安装应用条目（来自 `.desktop` 文件·freedesktop 标准）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesktopApp {
    /// 应用显示名（`Name=`）。
    pub name: String,
    /// 启动命令（`Exec=`·已去除 freedesktop 字段占位符 `%u` / `%f` 等）。
    pub exec: String,
    /// 是否终端应用（`Terminal=true`）。
    pub terminal: bool,
    /// 是否隐藏（`NoDisplay=true` 或 `Hidden=true`·启动器不展示）。
    pub hidden: bool,
}

/// 标准 `.desktop` 搜索路径（freedesktop + flatpak exports + 本地用户安装）。
pub const DESKTOP_DIRS: &[&str] = &[
    "/usr/share/applications",
    "/usr/local/share/applications",
    "/var/lib/flatpak/exports/share/applications",
    "/opt/agentx/applications",
];

/// 解析单个 `.desktop` 文件文本 → [`DesktopApp`]（纯函数·只看 `[Desktop Entry]` 段）。
///
/// 只在 `Type=Application` 时返回 Some；缺 `Name`/`Exec` 也容忍（用空串），但二者全空返回 None。
/// `Exec=` 里的 freedesktop 字段占位符（`%u %U %f %F %i %c %k` 等单字符 code）被去除。
pub fn parse_desktop_entry(text: &str) -> Option<DesktopApp> {
    let mut in_entry = false;
    let mut name = String::new();
    let mut exec = String::new();
    let mut terminal = false;
    let mut hidden = false;
    let mut is_application = false;
    for raw in text.lines() {
        let line = raw.trim();
        if line.starts_with('[') && line.ends_with(']') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let (key, value) = (key.trim(), value.trim());
        match key {
            "Type" => is_application = value == "Application",
            // 取第一个 Name=（忽略 Name[zh_CN]= 等本地化变体·保持简单）。
            "Name" if name.is_empty() => name = value.to_string(),
            "Exec" if exec.is_empty() => exec = strip_desktop_field_codes(value),
            "Terminal" => terminal = value.eq_ignore_ascii_case("true"),
            "NoDisplay" | "Hidden" => {
                if value.eq_ignore_ascii_case("true") {
                    hidden = true;
                }
            }
            _ => {}
        }
    }
    if !is_application {
        return None;
    }
    if name.is_empty() && exec.is_empty() {
        return None;
    }
    Some(DesktopApp {
        name,
        exec,
        terminal,
        hidden,
    })
}

/// 去除 `.desktop` 的 `Exec=` 字段占位符（freedesktop 规范的 `%` field code）。
///
/// 规范的 field code 是 `%` 后跟单字符（`%u %U %f %F %i %c %k %d %D %n %N %v %m`）；
/// `%%` 转义成字面 `%`。去掉这些占位符后多余空格折叠。
fn strip_desktop_field_codes(exec: &str) -> String {
    let mut out = String::with_capacity(exec.len());
    let mut chars = exec.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '%' {
            match chars.peek() {
                Some('%') => {
                    out.push('%');
                    chars.next();
                }
                Some(_) => {
                    // 跳过 field code 字符。
                    chars.next();
                }
                None => {}
            }
        } else {
            out.push(c);
        }
    }
    // 折叠空格 + trim。
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// 扫描已安装的 `.desktop` 应用（Linux：遍历 [`DESKTOP_DIRS`]）。失败 → 空列表（容忍）。
///
/// 默认过滤掉 `hidden` 应用（启动器不展示）；调用方需全量可自行收集后保留。
#[cfg(target_os = "linux")]
pub fn scan_desktop_apps() -> Vec<DesktopApp> {
    let mut out = Vec::new();
    for dir in DESKTOP_DIRS {
        let entries = match std::fs::read_dir(dir) {
            Ok(e) => e,
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("desktop") {
                continue;
            }
            if let Ok(text) = std::fs::read_to_string(&path) {
                if let Some(app) = parse_desktop_entry(&text) {
                    if !app.hidden {
                        out.push(app);
                    }
                }
            }
        }
    }
    out
}

/// 非 Linux 占位（macOS 本机短链编译用·无 freedesktop .desktop）。
#[cfg(not(target_os = "linux"))]
pub fn scan_desktop_apps() -> Vec<DesktopApp> {
    Vec::new()
}

// ════════════════════════════════════════════════════════════════════════════
// H-3 网络共享 / 热点（hostapd 配置感知 + 配置命令构造）
// ════════════════════════════════════════════════════════════════════════════

/// 无线热点（hostapd）配置快照（agent 可感知·不含明文密码）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HotspotConfig {
    /// 承载网卡（`interface=`）。
    pub interface: String,
    /// SSID（`ssid=`）。
    pub ssid: String,
    /// 信道（`channel=`）。
    pub channel: String,
    /// 是否设了密码（`wpa_passphrase=` 存在·**不回传明文密码**·只回是否启用加密）。
    pub secured: bool,
}

/// 标准 hostapd 配置路径（build-iso 烤入空模板·firstboot / 对话写实际值）。
pub const HOSTAPD_CONF_PATH: &str = "/etc/agentx/hostapd/hostapd.conf";

/// 解析 hostapd.conf 文本 → [`HotspotConfig`]（纯函数·`key=value` 行·`#` 注释）。
///
/// 安全：`wpa_passphrase` / `wpa_psk` 只用来判 `secured`，**绝不**把明文带进快照。
pub fn parse_hostapd_conf(text: &str) -> HotspotConfig {
    let mut cfg = HotspotConfig {
        interface: String::new(),
        ssid: String::new(),
        channel: String::new(),
        secured: false,
    };
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let (key, value) = (key.trim(), value.trim());
        match key {
            "interface" => cfg.interface = value.to_string(),
            "ssid" => cfg.ssid = value.to_string(),
            "channel" => cfg.channel = value.to_string(),
            "wpa_passphrase" | "wpa_psk" => {
                if !value.is_empty() {
                    cfg.secured = true;
                }
            }
            _ => {}
        }
    }
    cfg
}

/// 生成一份 hostapd.conf 文本（供 firstboot / 对话写盘后经 shell 起 hostapd·本模块不写盘）。
///
/// WPA2-PSK 模式（最常用）。passphrase 需 8..=63 字符（hostapd 约束）；空 passphrase → 开放网络。
/// 这是「能力可用经 shell」：写盘 + 起服务走现有 Shell 能力，本函数只产配置内容。
pub fn render_hostapd_conf(interface: &str, ssid: &str, channel: &str, passphrase: &str) -> String {
    let mut conf = String::new();
    conf.push_str("# AgentOS X · 无线热点 hostapd 配置（H-3·firstboot / 对话生成）\n");
    conf.push_str(&format!("interface={interface}\n"));
    conf.push_str("driver=nl80211\n");
    conf.push_str(&format!("ssid={ssid}\n"));
    conf.push_str("hw_mode=g\n");
    conf.push_str(&format!("channel={channel}\n"));
    conf.push_str("auth_algs=1\n");
    if passphrase.is_empty() {
        // 开放网络（无加密）。
        conf.push_str("wmm_enabled=1\n");
    } else {
        conf.push_str("wpa=2\n");
        conf.push_str(&format!("wpa_passphrase={passphrase}\n"));
        conf.push_str("wpa_key_mgmt=WPA-PSK\n");
        conf.push_str("rsn_pairwise=CCMP\n");
        conf.push_str("wmm_enabled=1\n");
    }
    conf
}

/// 读取并感知当前热点配置（Linux：读 [`HOSTAPD_CONF_PATH`]）。无文件 → None（未配热点）。
#[cfg(target_os = "linux")]
pub fn scan_hotspot_config() -> Option<HotspotConfig> {
    let text = std::fs::read_to_string(HOSTAPD_CONF_PATH).ok()?;
    let cfg = parse_hostapd_conf(&text);
    // ssid 为空视为未配置。
    if cfg.ssid.is_empty() {
        None
    } else {
        Some(cfg)
    }
}

/// 非 Linux 占位。
#[cfg(not(target_os = "linux"))]
pub fn scan_hotspot_config() -> Option<HotspotConfig> {
    None
}

// ════════════════════════════════════════════════════════════════════════════
// H-4 大文件 / 网盘（远端挂载助手 + 已挂感知）
// ════════════════════════════════════════════════════════════════════════════

/// 远端共享类型（H-4）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteShareKind {
    /// NFS（`mount -t nfs`）。
    Nfs,
    /// SSHFS（`sshfs` FUSE）。
    Sshfs,
    /// CIFS / SMB（`mount -t cifs`）。
    Cifs,
}

impl RemoteShareKind {
    /// `/proc/mounts` 里对应的 fstype 串（识别已挂远端共享用）。
    pub fn fstype(&self) -> &'static str {
        match self {
            RemoteShareKind::Nfs => "nfs",
            RemoteShareKind::Sshfs => "fuse.sshfs",
            RemoteShareKind::Cifs => "cifs",
        }
    }
}

/// 已挂载的远端共享快照（agent 可感知）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteMount {
    /// 远端源，如 `192.0.2.10:/export` / `user@host:/path` / `//host/share`。
    pub source: String,
    /// 本地挂载点，如 `/mnt/nfs-data`。
    pub mount_point: String,
    /// 共享类型。
    pub kind: RemoteShareKind,
}

/// 远端挂载根目录（约定挂到 `/mnt/<name>` 下·与 USB 的 `/media/` 区分）。
pub const REMOTE_MOUNT_ROOT: &str = "/mnt/";

/// 解析 `/proc/mounts` 文本 → 已挂的远端共享列表（纯函数·只认 nfs/sshfs/cifs fstype）。
///
/// 与 [`crate::usb_storage::parse_media_mounts`] 同手法但按 fstype 筛远端共享，不限挂载点根。
pub fn parse_remote_mounts(text: &str) -> Vec<RemoteMount> {
    let mut out = Vec::new();
    for line in text.lines() {
        let mut fields = line.split_whitespace();
        let (Some(source), Some(mount_raw), Some(fstype)) =
            (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let kind = match fstype {
            "nfs" | "nfs4" => RemoteShareKind::Nfs,
            "fuse.sshfs" => RemoteShareKind::Sshfs,
            "cifs" | "smb3" => RemoteShareKind::Cifs,
            _ => continue,
        };
        out.push(RemoteMount {
            source: unescape_proc_mount(source),
            mount_point: unescape_proc_mount(mount_raw),
            kind,
        });
    }
    out
}

/// 还原 `/proc/mounts` octal 转义（与 usb_storage 同约定·`\040`→空格 等）。
fn unescape_proc_mount(s: &str) -> String {
    if !s.contains('\\') {
        return s.to_string();
    }
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 3 < bytes.len() {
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

/// 构造远端挂载命令（供 agent 经 Shell 能力执行·本模块不直接挂载）。
///
/// 这是「能力可用经 shell」：实际挂载走现有 Shell 能力（安全门 + 审计），本函数只构造命令串。
/// 挂载点目录需调用方先 `mkdir -p`（命令里已含）。
pub fn build_remote_mount_command(
    kind: RemoteShareKind,
    source: &str,
    mount_point: &str,
) -> String {
    let mkdir = format!("mkdir -p {mount_point}");
    let mount = match kind {
        RemoteShareKind::Nfs => format!("mount -t nfs {source} {mount_point}"),
        RemoteShareKind::Sshfs => format!("sshfs {source} {mount_point}"),
        RemoteShareKind::Cifs => format!("mount -t cifs {source} {mount_point}"),
    };
    format!("{mkdir} && {mount}")
}

/// 扫描已挂载的远端共享（Linux：读 `/proc/mounts`）。失败 → 空列表（容忍）。
#[cfg(target_os = "linux")]
pub fn scan_remote_mounts() -> Vec<RemoteMount> {
    match std::fs::read_to_string("/proc/mounts") {
        Ok(text) => parse_remote_mounts(&text),
        Err(_) => Vec::new(),
    }
}

/// 非 Linux 占位。
#[cfg(not(target_os = "linux"))]
pub fn scan_remote_mounts() -> Vec<RemoteMount> {
    Vec::new()
}

// ════════════════════════════════════════════════════════════════════════════
// 软件生态总快照（供对话 / dashboard / 自主循环一把感知）
// ════════════════════════════════════════════════════════════════════════════

/// 软件生态 / 网络总快照（H-1..H-4 感知聚合）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EcosystemSnapshot {
    pub flatpak_apps: Vec<FlatpakApp>,
    pub desktop_apps: Vec<DesktopApp>,
    pub hotspot: Option<HotspotConfig>,
    pub remote_mounts: Vec<RemoteMount>,
}

/// 采集软件生态总快照（Linux：聚合四项扫描·失败容忍）。
pub fn scan_ecosystem() -> EcosystemSnapshot {
    EcosystemSnapshot {
        flatpak_apps: scan_flatpak_apps(),
        desktop_apps: scan_desktop_apps(),
        hotspot: scan_hotspot_config(),
        remote_mounts: scan_remote_mounts(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── H-1 flatpak ──────────────────────────────────────────────────────────
    const FLATPAK_SAMPLE: &str = "\
org.gnome.gedit\tText Editor\t44.1\tstable
org.mozilla.firefox\tFirefox\t126.0\tstable
io.bare.app\t\t\t";

    #[test]
    fn parses_flatpak_list() {
        let apps = parse_flatpak_list(FLATPAK_SAMPLE);
        assert_eq!(apps.len(), 3);
        assert_eq!(apps[0].app_id, "org.gnome.gedit");
        assert_eq!(apps[0].name, "Text Editor");
        assert_eq!(apps[0].version, "44.1");
        assert_eq!(apps[0].branch, "stable");
        // 缺名回退 app_id。
        assert_eq!(apps[2].name, "io.bare.app");
    }

    #[test]
    fn flatpak_skips_header_and_blank() {
        let apps = parse_flatpak_list("Application\tName\tVersion\tBranch\n\norg.x.y\tY\t1\tstable\n");
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].app_id, "org.x.y");
    }

    #[test]
    fn builds_flatpak_install_command() {
        assert_eq!(
            build_flatpak_install_command("org.gnome.gedit", None),
            "flatpak install -y flathub org.gnome.gedit"
        );
        assert_eq!(
            build_flatpak_install_command("com.x.Y", Some("myremote")),
            "flatpak install -y myremote com.x.Y"
        );
    }

    // ── H-2 .desktop ─────────────────────────────────────────────────────────
    const DESKTOP_SAMPLE: &str = "\
[Desktop Entry]
Type=Application
Name=Text Editor
Name[zh_CN]=文本编辑器
Exec=gedit %U
Terminal=false
";

    #[test]
    fn parses_desktop_entry() {
        let app = parse_desktop_entry(DESKTOP_SAMPLE).unwrap();
        assert_eq!(app.name, "Text Editor");
        // field code %U 被去除。
        assert_eq!(app.exec, "gedit");
        assert!(!app.terminal);
        assert!(!app.hidden);
    }

    #[test]
    fn desktop_non_application_returns_none() {
        let text = "[Desktop Entry]\nType=Directory\nName=Folder\n";
        assert!(parse_desktop_entry(text).is_none());
    }

    #[test]
    fn desktop_hidden_flag_parsed() {
        let text = "[Desktop Entry]\nType=Application\nName=Hidden App\nExec=x\nNoDisplay=true\n";
        let app = parse_desktop_entry(text).unwrap();
        assert!(app.hidden);
    }

    #[test]
    fn desktop_only_reads_desktop_entry_group() {
        // [Desktop Action ...] 段里的 Name/Exec 不应覆盖主段。
        let text = "\
[Desktop Entry]
Type=Application
Name=Main
Exec=main-bin %f
[Desktop Action new]
Name=New Window
Exec=main-bin --new
";
        let app = parse_desktop_entry(text).unwrap();
        assert_eq!(app.name, "Main");
        assert_eq!(app.exec, "main-bin");
    }

    #[test]
    fn strips_field_codes_and_keeps_literal_percent() {
        assert_eq!(strip_desktop_field_codes("foo %u --bar %%baz"), "foo --bar %baz");
        assert_eq!(strip_desktop_field_codes("app %F %i"), "app");
    }

    // ── H-3 hostapd ──────────────────────────────────────────────────────────
    const HOSTAPD_SAMPLE: &str = "\
# comment
interface=wlan0
ssid=AgentOS-Hotspot
hw_mode=g
channel=6
wpa_passphrase=supersecret
";

    #[test]
    fn parses_hostapd_conf_without_leaking_password() {
        let cfg = parse_hostapd_conf(HOSTAPD_SAMPLE);
        assert_eq!(cfg.interface, "wlan0");
        assert_eq!(cfg.ssid, "AgentOS-Hotspot");
        assert_eq!(cfg.channel, "6");
        assert!(cfg.secured);
        // 结构里没有任何明文密码字段（编译期保证·此处确认 secured 仅为 bool）。
        let json = serde_json::to_string(&cfg).unwrap();
        assert!(!json.contains("supersecret"), "明文密码绝不入快照");
    }

    #[test]
    fn renders_secured_and_open_hostapd_conf() {
        let secured = render_hostapd_conf("wlan0", "MyNet", "6", "password123");
        assert!(secured.contains("interface=wlan0"));
        assert!(secured.contains("ssid=MyNet"));
        assert!(secured.contains("wpa=2"));
        assert!(secured.contains("wpa_passphrase=password123"));

        let open = render_hostapd_conf("wlan0", "OpenNet", "1", "");
        assert!(!open.contains("wpa=2"), "空密码 → 开放网络");
        assert!(!open.contains("wpa_passphrase"));
    }

    // ── H-4 远端挂载 ───────────────────────────────────────────────────────────
    const MOUNTS_SAMPLE: &str = "\
/dev/sda2 / ext4 rw,relatime 0 0
192.0.2.10:/export /mnt/nfs-data nfs rw,relatime 0 0
user@host:/home /mnt/ssh\\040share fuse.sshfs rw,nosuid,nodev 0 0
//fileserver/share /mnt/smb cifs rw 0 0
tmpfs /run tmpfs rw 0 0
";

    #[test]
    fn parses_remote_mounts_by_fstype() {
        let mounts = parse_remote_mounts(MOUNTS_SAMPLE);
        assert_eq!(mounts.len(), 3, "只收 nfs/sshfs/cifs·排除 ext4/tmpfs");
        assert_eq!(mounts[0].kind, RemoteShareKind::Nfs);
        assert_eq!(mounts[0].source, "192.0.2.10:/export");
        assert_eq!(mounts[0].mount_point, "/mnt/nfs-data");
        assert_eq!(mounts[1].kind, RemoteShareKind::Sshfs);
        // octal 转义还原。
        assert_eq!(mounts[1].mount_point, "/mnt/ssh share");
        assert_eq!(mounts[2].kind, RemoteShareKind::Cifs);
    }

    #[test]
    fn builds_remote_mount_commands() {
        assert_eq!(
            build_remote_mount_command(RemoteShareKind::Nfs, "192.0.2.10:/x", "/mnt/x"),
            "mkdir -p /mnt/x && mount -t nfs 192.0.2.10:/x /mnt/x"
        );
        assert_eq!(
            build_remote_mount_command(RemoteShareKind::Sshfs, "u@h:/p", "/mnt/p"),
            "mkdir -p /mnt/p && sshfs u@h:/p /mnt/p"
        );
        assert_eq!(
            build_remote_mount_command(RemoteShareKind::Cifs, "//h/s", "/mnt/s"),
            "mkdir -p /mnt/s && mount -t cifs //h/s /mnt/s"
        );
    }

    #[test]
    fn remote_share_kind_fstype_matches_proc() {
        assert_eq!(RemoteShareKind::Nfs.fstype(), "nfs");
        assert_eq!(RemoteShareKind::Sshfs.fstype(), "fuse.sshfs");
        assert_eq!(RemoteShareKind::Cifs.fstype(), "cifs");
    }

    // ── 总快照 ─────────────────────────────────────────────────────────────────
    #[test]
    fn ecosystem_snapshot_serde_roundtrip() {
        let snap = EcosystemSnapshot {
            flatpak_apps: parse_flatpak_list(FLATPAK_SAMPLE),
            desktop_apps: vec![parse_desktop_entry(DESKTOP_SAMPLE).unwrap()],
            hotspot: Some(parse_hostapd_conf(HOSTAPD_SAMPLE)),
            remote_mounts: parse_remote_mounts(MOUNTS_SAMPLE),
        };
        let json = serde_json::to_string(&snap).unwrap();
        let back: EcosystemSnapshot = serde_json::from_str(&json).unwrap();
        assert_eq!(snap, back);
    }
}
