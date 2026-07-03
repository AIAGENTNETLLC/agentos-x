//! H-5 / H-3 / H-4：集群网络方案底层。
//!
//! 设计目标：让 AgentOS X 节点能加入集群网络，并提供接入侧与共享存储能力。
//!
//! - **H-5 WireGuard VPN**：集群网络骨干。`wg` + `wg-quick` CLI，配置落
//!   `/etc/agentx/cluster/wireguard/<iface>.conf`。密钥生成走 `wg genkey` / `wg pubkey`。
//! - **H-3 网络共享/热点**：接入侧。`hostapd` + `dnsmasq` 配置生成，落
//!   `/etc/agentx/cluster/hotspot/<ssid>.conf`。真机网卡由 NetworkBackend 抽象接管，
//!   这里只产出配置 + up/down 控制。
//! - **H-4 大文件/网盘**：集群共享存储。`rclone` 配置 + mount，落
//!   `/etc/agentx/cluster/storage/<name>.conf`。外部网盘契约未到时返回 NotConfigured。
//!
//! 设计原则（与 desktop_env 一致）：
//! - 只依赖常见发行版 CLI（wg / wg-quick / hostapd / dnsmasq / rclone），不绑 GUI 库。
//! - 失败返回结构化错误，不 panic。
//! - 单测通过配置解析/生成 + mock 命令样本实现，不真调系统命令。

use std::process::Command;

// ─── H-5 WireGuard VPN ───────────────────────────────────────────────────────

/// WireGuard 接口配置（wg-quick INI 格式）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct WireGuardInterface {
    /// 接口名，如 `wg0`。
    pub name: String,
    /// 本机私钥（base64）。
    pub private_key: String,
    /// 监听端口，如 `51820`。
    pub listen_port: u16,
    /// 本机隧道地址，如 `10.10.0.1/24`。
    pub address: String,
    /// 对端列表。
    pub peers: Vec<WireGuardPeer>,
    /// 可选 MTU。
    pub mtu: Option<u16>,
}

/// WireGuard 对端配置。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct WireGuardPeer {
    /// 对端公钥（base64）。
    pub public_key: String,
    /// 对端外网端点 `host:port`（与本机同子网时可为空）。
    pub endpoint: Option<String>,
    /// 允许的 CIDR 列表，如 `["10.10.0.0/24", "192.168.1.0/24"]`。
    pub allowed_ips: Vec<String>,
    /// 可选预共享密钥（base64）。
    pub preshared_key: Option<String>,
    /// 可选 keepalive 秒数。
    pub keepalive: Option<u16>,
}

/// WireGuard 操作错误。
#[derive(Debug, thiserror::Error)]
pub enum WireGuardError {
    #[error("wireguard tooling not installed (need `wg` and `wg-quick` in PATH)")]
    NotInstalled,
    #[error("wg command failed: {0}")]
    CommandFailed(String),
    #[error("wg produced invalid utf-8")]
    InvalidUtf8,
    #[error("invalid key: {0}")]
    InvalidKey(String),
    #[error("invalid config: {0}")]
    InvalidConfig(String),
}

/// 生成 WireGuard 密钥对 `(private_key, public_key)`，均 base64。
///
/// 调 `wg genkey` 拿私钥，再 `echo <priv> | wg pubkey` 拿公钥。
pub fn generate_keypair() -> Result<(String, String), WireGuardError> {
    if !has_command("wg") {
        return Err(WireGuardError::NotInstalled);
    }
    let priv_out = Command::new("wg")
        .arg("genkey")
        .output()
        .map_err(|e| WireGuardError::CommandFailed(format!("wg genkey: {e}")))?;
    if !priv_out.status.success() {
        return Err(WireGuardError::CommandFailed(format!(
            "wg genkey exited {:?}: {}",
            priv_out.status,
            String::from_utf8_lossy(&priv_out.stderr)
        )));
    }
    let private_key = String::from_utf8(priv_out.stdout)
        .map_err(|_| WireGuardError::InvalidUtf8)?
        .trim()
        .to_string();
    let mut pub_out = Command::new("wg")
        .arg("pubkey")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| WireGuardError::CommandFailed(format!("wg pubkey spawn: {e}")))?;
    {
        use std::io::Write as _;
        let mut stdin = pub_out.stdin.take().ok_or_else(|| {
            WireGuardError::CommandFailed("wg pubkey stdin unavailable".to_string())
        })?;
        stdin
            .write_all(format!("{private_key}\n").as_bytes())
            .map_err(|e| WireGuardError::CommandFailed(format!("wg pubkey stdin: {e}")))?;
    }
    let pub_out = pub_out
        .wait_with_output()
        .map_err(|e| WireGuardError::CommandFailed(format!("wg pubkey wait: {e}")))?;
    if !pub_out.status.success() {
        return Err(WireGuardError::CommandFailed(format!(
            "wg pubkey exited {:?}: {}",
            pub_out.status,
            String::from_utf8_lossy(&pub_out.stderr)
        )));
    }
    let public_key = String::from_utf8(pub_out.stdout)
        .map_err(|_| WireGuardError::InvalidUtf8)?
        .trim()
        .to_string();
    Ok((private_key, public_key))
}

/// 把接口配置序列化为 wg-quick INI 格式字符串。
pub fn render_config(iface: &WireGuardInterface) -> String {
    let mut s = String::new();
    s.push_str("[Interface]\n");
    s.push_str(&format!("PrivateKey = {}\n", iface.private_key));
    s.push_str(&format!("Address = {}\n", iface.address));
    s.push_str(&format!("ListenPort = {}\n", iface.listen_port));
    if let Some(mtu) = iface.mtu {
        s.push_str(&format!("MTU = {mtu}\n"));
    }
    for peer in &iface.peers {
        s.push_str("\n[Peer]\n");
        s.push_str(&format!("PublicKey = {}\n", peer.public_key));
        if let Some(ref ep) = peer.endpoint {
            s.push_str(&format!("Endpoint = {ep}\n"));
        }
        if !peer.allowed_ips.is_empty() {
            s.push_str(&format!("AllowedIPs = {}\n", peer.allowed_ips.join(", ")));
        }
        if let Some(ref psk) = peer.preshared_key {
            s.push_str(&format!("PresharedKey = {psk}\n"));
        }
        if let Some(ka) = peer.keepalive {
            s.push_str(&format!("PersistentKeepalive = {ka}\n"));
        }
    }
    s
}

/// 启用 WireGuard 接口（`wg-quick up <iface>`）。
pub fn bring_up(interface: &str) -> Result<(), WireGuardError> {
    if !has_command("wg-quick") {
        return Err(WireGuardError::NotInstalled);
    }
    run_status("wg-quick", &["up", interface])
}

/// 停用 WireGuard 接口（`wg-quick down <iface>`）。
pub fn bring_down(interface: &str) -> Result<(), WireGuardError> {
    if !has_command("wg-quick") {
        return Err(WireGuardError::NotInstalled);
    }
    run_status("wg-quick", &["down", interface])
}

/// 接口运行状态快照。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct WireGuardStatus {
    pub interface: String,
    pub public_key: String,
    pub listen_port: Option<u16>,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
    pub peers: Vec<PeerStatus>,
}

/// 单个对端运行状态。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PeerStatus {
    pub public_key: String,
    pub endpoint: Option<String>,
    pub allowed_ips: Vec<String>,
    pub latest_handshake_secs_ago: Option<u64>,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
}

/// 查询接口状态（`wg show <iface>`）并解析。
pub fn status(interface: &str) -> Result<WireGuardStatus, WireGuardError> {
    if !has_command("wg") {
        return Err(WireGuardError::NotInstalled);
    }
    let out = Command::new("wg")
        .arg("show")
        .arg(interface)
        .output()
        .map_err(|e| WireGuardError::CommandFailed(format!("wg show: {e}")))?;
    if !out.status.success() {
        return Err(WireGuardError::CommandFailed(format!(
            "wg show exited {:?}: {}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        )));
    }
    let text = String::from_utf8(out.stdout).map_err(|_| WireGuardError::InvalidUtf8)?;
    parse_wg_show(interface, &text)
}

/// 解析 `wg show <iface>` 输出为结构化状态。
pub fn parse_wg_show(interface: &str, text: &str) -> Result<WireGuardStatus, WireGuardError> {
    let mut public_key = String::new();
    let mut listen_port: Option<u16> = None;
    let mut rx_bytes: u64 = 0;
    let mut tx_bytes: u64 = 0;
    let mut peers: Vec<PeerStatus> = Vec::new();
    let mut current_peer: Option<PeerStatus> = None;

    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with("peer:") {
            if let Some(p) = current_peer.take() {
                peers.push(p);
            }
            current_peer = Some(PeerStatus {
                public_key: line["peer:".len()..].trim().to_string(),
                endpoint: None,
                allowed_ips: Vec::new(),
                latest_handshake_secs_ago: None,
                rx_bytes: 0,
                tx_bytes: 0,
            });
            continue;
        }
        let (key, val) = match line.split_once(':') {
            Some((k, v)) => (k.trim(), v.trim()),
            None => continue,
        };
        match key {
            "public key" if current_peer.is_none() => {
                public_key = val.to_string();
            }
            "listening port" if current_peer.is_none() => {
                listen_port = val.parse().ok();
            }
            "rx" if current_peer.is_none() => {
                rx_bytes = parse_bytes(val);
            }
            "tx" if current_peer.is_none() => {
                tx_bytes = parse_bytes(val);
            }
            "endpoint" => {
                if let Some(p) = current_peer.as_mut() {
                    p.endpoint = Some(val.to_string());
                }
            }
            "allowed ips" => {
                if let Some(p) = current_peer.as_mut() {
                    p.allowed_ips = val.split(',').map(|s| s.trim().to_string()).collect();
                }
            }
            "latest handshake" => {
                if let Some(p) = current_peer.as_mut() {
                    p.latest_handshake_secs_ago = parse_handshake_secs(val);
                }
            }
            "transfer" => {
                if let Some(p) = current_peer.as_mut() {
                    if let Some((rx, tx)) = parse_transfer(val) {
                        p.rx_bytes = rx;
                        p.tx_bytes = tx;
                    }
                }
            }
            _ => {}
        }
    }
    if let Some(p) = current_peer.take() {
        peers.push(p);
    }
    Ok(WireGuardStatus {
        interface: interface.to_string(),
        public_key,
        listen_port,
        rx_bytes,
        tx_bytes,
        peers,
    })
}

fn parse_bytes(s: &str) -> u64 {
    // `123456 B` 或 `12.34 KiB`
    let parts: Vec<&str> = s.split_whitespace().collect();
    if parts.is_empty() {
        return 0;
    }
    let n: f64 = parts[0].parse().unwrap_or(0.0);
    let unit = parts.get(1).copied().unwrap_or("B");
    let mult = match unit {
        "B" => 1.0,
        "KiB" => 1024.0,
        "MiB" => 1024.0 * 1024.0,
        "GiB" => 1024.0 * 1024.0 * 1024.0,
        "TiB" => 1024.0_f64.powi(4),
        _ => 1.0,
    };
    (n * mult) as u64
}

fn parse_handshake_secs(s: &str) -> Option<u64> {
    // `4 minutes, 12 seconds ago` → 252
    let mut total: u64 = 0;
    for part in s.split(',') {
        let part = part.trim();
        let toks: Vec<&str> = part.split_whitespace().collect();
        if toks.len() < 2 {
            continue;
        }
        let n: u64 = toks[0].parse().unwrap_or(0);
        let unit = toks[1].trim_end_matches('s');
        total += match unit {
            "second" | "seconds" => n,
            "minute" | "minutes" => n * 60,
            "hour" | "hours" => n * 3600,
            "day" | "days" => n * 86400,
            "week" | "weeks" => n * 604800,
            _ => 0,
        };
    }
    if total == 0 && !s.contains("0") {
        None
    } else {
        Some(total)
    }
}

fn parse_transfer(s: &str) -> Option<(u64, u64)> {
    // `12.34 KiB received, 56.78 KiB sent`
    let parts: Vec<&str> = s.split(',').collect();
    if parts.len() != 2 {
        return None;
    }
    let rx = parse_bytes(parts[0].trim());
    let tx = parse_bytes(parts[1].trim());
    Some((rx, tx))
}

// ─── H-3 网络共享 / 热点 ─────────────────────────────────────────────────────

/// 热点配置（hostapd + dnsmasq）。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct HotspotConfig {
    pub ssid: String,
    /// WPA2-PSK 密码（≥8 字节）。
    pub passphrase: String,
    /// 网卡接口名，如 `wlan0`。
    pub interface: String,
    /// 信道（1-13 for 2.4GHz, 36-165 for 5GHz）。
    pub channel: u8,
    /// 本机网关地址，如 `192.168.42.1`。
    pub gateway: String,
    /// DHCP 起止范围。
    pub dhcp_range_start: String,
    pub dhcp_range_end: String,
}

/// 热点操作错误。
#[derive(Debug, thiserror::Error)]
pub enum HotspotError {
    #[error("hostapd not installed")]
    NotInstalled,
    #[error("invalid config: {0}")]
    InvalidConfig(String),
    #[error("hostapd command failed: {0}")]
    CommandFailed(String),
}

/// 渲染 hostapd.conf 内容。
pub fn render_hostapd_conf(cfg: &HotspotConfig) -> Result<String, HotspotError> {
    if cfg.ssid.is_empty() {
        return Err(HotspotError::InvalidConfig("ssid is empty".to_string()));
    }
    if cfg.passphrase.len() < 8 {
        return Err(HotspotError::InvalidConfig(
            "passphrase must be >= 8 chars".to_string(),
        ));
    }
    if cfg.channel == 0 {
        return Err(HotspotError::InvalidConfig("channel is 0".to_string()));
    }
    Ok(format!(
        "interface={iface}\ndriver=nl80211\nssid={ssid}\nhw_mode=g\nchannel={chan}\n\
         wmm_enabled=0\nmacaddr_acl=0\nauth_algs=1\nignore_broadcast_ssid=0\n\
         wpa=2\nwpa_passphrase={psk}\nwpa_key_mgmt=WPA-PSK\n\
         rsn_pairwise=CCMP\n",
        iface = cfg.interface,
        ssid = cfg.ssid,
        chan = cfg.channel,
        psk = cfg.passphrase,
    ))
}

/// 渲染 dnsmasq.conf 内容（DHCP + DNS 转发）。
pub fn render_dnsmasq_conf(cfg: &HotspotConfig) -> String {
    format!(
        "interface={iface}\ndhcp-range={start},{end},12h\ndhcp-option=3,{gw}\n\
         dhcp-option=6,{gw}\nserver=8.8.8.8\nserver=8.8.4.4\n",
        iface = cfg.interface,
        start = cfg.dhcp_range_start,
        end = cfg.dhcp_range_end,
        gw = cfg.gateway,
    )
}

// ─── H-4 大文件 / 网盘 ───────────────────────────────────────────────────────

/// 网盘挂载配置（rclone remote）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StorageMount {
    /// 挂载名（rclone remote name），如 `cluster-shared`。
    pub name: String,
    /// 远端类型，如 `webdav` / `s3` / `sftp`。
    pub remote_type: String,
    /// 挂载点本地路径，如 `/mnt/cluster/shared`。
    pub mount_point: String,
    /// 远端 URL / endpoint。
    pub endpoint: Option<String>,
    /// 用户名（如适用）。
    pub user: Option<String>,
    /// 是否只读。
    pub read_only: bool,
}

/// 网盘操作错误。
#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    #[error("rclone not installed")]
    NotInstalled,
    #[error("not configured (set AGENTOSX_CLUSTER_STORAGE_CONFIG or /etc/agentx/cluster/storage/)")]
    NotConfigured,
    #[error("invalid config: {0}")]
    InvalidConfig(String),
    #[error("rclone command failed: {0}")]
    CommandFailed(String),
}

/// 渲染 rclone remote 配置段（INI 格式）。
pub fn render_rclone_conf(mount: &StorageMount) -> Result<String, StorageError> {
    if mount.name.is_empty() {
        return Err(StorageError::InvalidConfig("name is empty".to_string()));
    }
    if mount.mount_point.is_empty() {
        return Err(StorageError::InvalidConfig("mount_point is empty".to_string()));
    }
    let mut s = format!("[{}]\ntype = {}\n", mount.name, mount.remote_type);
    if let Some(ref ep) = mount.endpoint {
        s.push_str(&format!("url = {ep}\n"));
    }
    if let Some(ref u) = mount.user {
        s.push_str(&format!("user = {u}\n"));
    }
    Ok(s)
}

/// 挂载网盘（`rclone mount <name>: <mount_point>`）。
pub fn mount_storage(mount: &StorageMount) -> Result<(), StorageError> {
    if !has_command("rclone") {
        return Err(StorageError::NotInstalled);
    }
    let mut cmd = Command::new("rclone");
    cmd.arg("mount")
        .arg(format!("{}:", mount.name))
        .arg(&mount.mount_point)
        .arg("--daemon")
        .arg("--allow-other");
    if mount.read_only {
        cmd.arg("--read-only");
    }
    let out = cmd
        .output()
        .map_err(|e| StorageError::CommandFailed(format!("rclone mount: {e}")))?;
    if !out.status.success() {
        return Err(StorageError::CommandFailed(format!(
            "rclone mount exited {:?}: {}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        )));
    }
    Ok(())
}

/// 卸载网盘（`fusermount -u <mount_point>` 或 `umount`）。
pub fn unmount_storage(mount_point: &str) -> Result<(), StorageError> {
    let tool = if has_command("fusermount") {
        "fusermount"
    } else {
        "umount"
    };
    let arg = if tool == "fusermount" { "-u" } else { "" };
    let mut cmd = Command::new(tool);
    if !arg.is_empty() {
        cmd.arg(arg);
    }
    cmd.arg(mount_point);
    let out = cmd
        .output()
        .map_err(|e| StorageError::CommandFailed(format!("{tool}: {e}")))?;
    if !out.status.success() {
        return Err(StorageError::CommandFailed(format!(
            "{tool} exited {:?}: {}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        )));
    }
    Ok(())
}

// ─── 公共 helper ─────────────────────────────────────────────────────────────

fn has_command(name: &str) -> bool {
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in path_var.split(':') {
            if dir.is_empty() {
                continue;
            }
            let candidate = std::path::Path::new(dir).join(name);
            if candidate.exists() {
                return true;
            }
        }
    }
    // 兜底：常见安装位置
    std::path::Path::new("/usr/bin").join(name).exists()
        || std::path::Path::new("/usr/sbin").join(name).exists()
        || std::path::Path::new("/usr/local/bin").join(name).exists()
        || std::path::Path::new("/usr/local/sbin").join(name).exists()
}

fn run_status(tool: &str, args: &[&str]) -> Result<(), WireGuardError> {
    let status = Command::new(tool)
        .args(args)
        .status()
        .map_err(|e| WireGuardError::CommandFailed(format!("{tool}: {e}")))?;
    if !status.success() {
        return Err(WireGuardError::CommandFailed(format!(
            "{tool} exited {status:?}"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── WireGuard 配置渲染 ────────────────────────────────────────────────────

    #[test]
    fn render_config_includes_interface_and_peers() {
        let iface = WireGuardInterface {
            name: "wg0".to_string(),
            private_key: "privbase64".to_string(),
            listen_port: 51820,
            address: "10.10.0.1/24".to_string(),
            mtu: Some(1420),
            peers: vec![WireGuardPeer {
                public_key: "peerpub".to_string(),
                endpoint: Some("203.0.113.5:51820".to_string()),
                allowed_ips: vec!["10.10.0.2/32".to_string()],
                preshared_key: None,
                keepalive: Some(25),
            }],
        };
        let conf = render_config(&iface);
        assert!(conf.contains("[Interface]"));
        assert!(conf.contains("PrivateKey = privbase64"));
        assert!(conf.contains("Address = 10.10.0.1/24"));
        assert!(conf.contains("ListenPort = 51820"));
        assert!(conf.contains("MTU = 1420"));
        assert!(conf.contains("[Peer]"));
        assert!(conf.contains("PublicKey = peerpub"));
        assert!(conf.contains("Endpoint = 203.0.113.5:51820"));
        assert!(conf.contains("AllowedIPs = 10.10.0.2/32"));
        assert!(conf.contains("PersistentKeepalive = 25"));
    }

    #[test]
    fn render_config_with_preshared_key() {
        let iface = WireGuardInterface {
            name: "wg1".to_string(),
            private_key: "k".to_string(),
            listen_port: 51821,
            address: "10.10.1.1/24".to_string(),
            mtu: None,
            peers: vec![WireGuardPeer {
                public_key: "pk".to_string(),
                endpoint: None,
                allowed_ips: vec!["10.10.1.0/24".to_string()],
                preshared_key: Some("psk".to_string()),
                keepalive: None,
            }],
        };
        let conf = render_config(&iface);
        assert!(conf.contains("PresharedKey = psk"));
        assert!(!conf.contains("MTU"));
    }

    #[test]
    fn render_config_no_peers() {
        let iface = WireGuardInterface {
            name: "wg2".to_string(),
            private_key: "k".to_string(),
            listen_port: 51822,
            address: "10.10.2.1/24".to_string(),
            mtu: None,
            peers: vec![],
        };
        let conf = render_config(&iface);
        assert!(!conf.contains("[Peer]"));
    }

    // ── wg show 解析 ──────────────────────────────────────────────────────────

    #[test]
    fn parse_wg_show_with_one_peer() {
        let sample = r#"
interface: wg0
  public key: abc123base64
  private key: (hidden)
  listening port: 51820

peer: peerpubkey1
  endpoint: 203.0.113.5:51820
  allowed ips: 10.10.0.2/32
  latest handshake: 1 minute, 30 seconds ago
  transfer: 1.20 KiB received, 3.40 KiB sent
"#;
        let status = parse_wg_show("wg0", sample).unwrap();
        assert_eq!(status.interface, "wg0");
        assert_eq!(status.public_key, "abc123base64");
        assert_eq!(status.listen_port, Some(51820));
        assert_eq!(status.peers.len(), 1);
        let p = &status.peers[0];
        assert_eq!(p.public_key, "peerpubkey1");
        assert_eq!(p.endpoint.as_deref(), Some("203.0.113.5:51820"));
        assert_eq!(p.allowed_ips, vec!["10.10.0.2/32".to_string()]);
        assert_eq!(p.latest_handshake_secs_ago, Some(90));
        assert_eq!(p.rx_bytes, 1228); // 1.20 * 1024
        assert_eq!(p.tx_bytes, 3481); // 3.40 * 1024
    }

    #[test]
    fn parse_wg_show_no_peers() {
        let sample = r#"
interface: wg0
  public key: abc123base64
  private key: (hidden)
  listening port: 51820
"#;
        let status = parse_wg_show("wg0", sample).unwrap();
        assert_eq!(status.peers.len(), 0);
        assert_eq!(status.listen_port, Some(51820));
    }

    #[test]
    fn parse_wg_show_multiple_peers() {
        let sample = r#"
interface: wg0
  public key: abc123base64
  listening port: 51820

peer: peer1
  endpoint: 1.2.3.4:51820
  allowed ips: 10.10.0.2/32
  latest handshake: 4 minutes, 12 seconds ago
  transfer: 5.00 MiB received, 2.00 MiB sent

peer: peer2
  endpoint: 5.6.7.8:51820
  allowed ips: 10.10.0.3/32, 192.168.1.0/24
  latest handshake: 1 hour, 0 minutes, 0 seconds ago
  transfer: 100.00 MiB received, 50.00 MiB sent
"#;
        let status = parse_wg_show("wg0", sample).unwrap();
        assert_eq!(status.peers.len(), 2);
        assert_eq!(status.peers[0].latest_handshake_secs_ago, Some(252));
        assert_eq!(status.peers[1].latest_handshake_secs_ago, Some(3600));
        assert_eq!(status.peers[1].allowed_ips.len(), 2);
    }

    #[test]
    fn parse_bytes_handles_units() {
        assert_eq!(parse_bytes("0 B"), 0);
        assert_eq!(parse_bytes("1024 B"), 1024);
        assert_eq!(parse_bytes("1.00 KiB"), 1024);
        assert_eq!(parse_bytes("2.50 MiB"), 2_621_440);
        assert_eq!(parse_bytes("1.00 GiB"), 1_073_741_824);
    }

    #[test]
    fn parse_handshake_secs_aggregates() {
        assert_eq!(parse_handshake_secs("1 minute, 30 seconds ago"), Some(90));
        assert_eq!(parse_handshake_secs("4 minutes, 12 seconds ago"), Some(252));
        assert_eq!(parse_handshake_secs("1 hour, 0 minutes, 0 seconds ago"), Some(3600));
        assert_eq!(parse_handshake_secs("2 days ago"), Some(172800));
    }

    // ── 热点配置渲染 ───────────────────────────────────────────────────────────

    #[test]
    fn render_hostapd_conf_valid() {
        let cfg = HotspotConfig {
            ssid: "AgentNet-Cluster".to_string(),
            passphrase: "password123".to_string(),
            interface: "wlan0".to_string(),
            channel: 6,
            gateway: "192.168.42.1".to_string(),
            dhcp_range_start: "192.168.42.10".to_string(),
            dhcp_range_end: "192.168.42.50".to_string(),
        };
        let conf = render_hostapd_conf(&cfg).unwrap();
        assert!(conf.contains("interface=wlan0"));
        assert!(conf.contains("ssid=AgentNet-Cluster"));
        assert!(conf.contains("channel=6"));
        assert!(conf.contains("wpa_passphrase=password123"));
        assert!(conf.contains("wpa=2"));
        assert!(conf.contains("rsn_pairwise=CCMP"));
    }

    #[test]
    fn render_hostapd_conf_rejects_short_passphrase() {
        let cfg = HotspotConfig {
            ssid: "x".to_string(),
            passphrase: "short".to_string(),
            interface: "wlan0".to_string(),
            channel: 6,
            gateway: "192.168.42.1".to_string(),
            dhcp_range_start: "192.168.42.10".to_string(),
            dhcp_range_end: "192.168.42.50".to_string(),
        };
        assert!(render_hostapd_conf(&cfg).is_err());
    }

    #[test]
    fn render_dnsmasq_conf_has_dhcp_range() {
        let cfg = HotspotConfig {
            ssid: "x".to_string(),
            passphrase: "password123".to_string(),
            interface: "wlan0".to_string(),
            channel: 6,
            gateway: "192.168.42.1".to_string(),
            dhcp_range_start: "192.168.42.10".to_string(),
            dhcp_range_end: "192.168.42.50".to_string(),
        };
        let conf = render_dnsmasq_conf(&cfg);
        assert!(conf.contains("interface=wlan0"));
        assert!(conf.contains("dhcp-range=192.168.42.10,192.168.42.50,12h"));
        assert!(conf.contains("dhcp-option=3,192.168.42.1"));
        assert!(conf.contains("server=8.8.8.8"));
    }

    // ── 网盘配置渲染 ───────────────────────────────────────────────────────────

    #[test]
    fn render_rclone_conf_webdav() {
        let mount = StorageMount {
            name: "cluster-shared".to_string(),
            remote_type: "webdav".to_string(),
            mount_point: "/mnt/cluster/shared".to_string(),
            endpoint: Some("https://storage.cluster.local/remote.php/dav/files/admin".to_string()),
            user: Some("admin".to_string()),
            read_only: false,
        };
        let conf = render_rclone_conf(&mount).unwrap();
        assert!(conf.contains("[cluster-shared]"));
        assert!(conf.contains("type = webdav"));
        assert!(conf.contains("url = https://storage.cluster.local"));
        assert!(conf.contains("user = admin"));
    }

    #[test]
    fn render_rclone_conf_s3() {
        let mount = StorageMount {
            name: "offsite-backup".to_string(),
            remote_type: "s3".to_string(),
            mount_point: "/mnt/backup".to_string(),
            endpoint: Some("https://s3.amazonaws.com".to_string()),
            user: None,
            read_only: true,
        };
        let conf = render_rclone_conf(&mount).unwrap();
        assert!(conf.contains("[offsite-backup]"));
        assert!(conf.contains("type = s3"));
        assert!(!conf.contains("user ="));
    }

    #[test]
    fn render_rclone_conf_rejects_empty_name() {
        let mount = StorageMount {
            name: "".to_string(),
            remote_type: "webdav".to_string(),
            mount_point: "/mnt/x".to_string(),
            endpoint: None,
            user: None,
            read_only: false,
        };
        assert!(render_rclone_conf(&mount).is_err());
    }

    #[test]
    fn has_command_finds_known_tool() {
        // ls 应该在所有 POSIX 系统上存在
        assert!(has_command("ls"));
    }

    #[test]
    fn has_command_misses_unknown_tool() {
        assert!(!has_command("definitely-not-a-real-tool-xyz-123"));
    }
}
