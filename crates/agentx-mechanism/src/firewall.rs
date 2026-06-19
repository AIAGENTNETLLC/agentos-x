//! T4 网关策略落内核（机制层）：基础 nftables 防火墙。
//!
//! 设计原则：
//! - 机制/策略分离：本模块只把**已声明的防火墙策略数据模型**渲染成 nftables ruleset
//!   并经 `nft -f` 下到内核。策略（放行哪些端口）由上层（interaction/soul/config）决定。
//! - **自有 table 隔离**：只创建/管理 `inet agentx_fw` 这一张表，幂等保证 = 每次 apply
//!   先 `flush`/`delete` 自己的表再整体重建，**绝不触碰其它表**（不动 docker/ufw/系统表）。
//! - 基础策略（首版·已定）：
//!     inbound (input)  : default **drop**；放行 `ct state established,related`、`iif lo`，
//!                        再叠加数据模型里声明的入站放行规则（端口/协议）。
//!     outbound (output): default **accept**（首版不限制出站）。
//!     forward          : default **drop**（本机不是路由器；不转发）。
//! - WireGuard 隧道 = T4 phase2，本版不做。
//!
//! **本机(macOS)只能跑 ruleset 生成的纯函数 + 快照测；真 `nft -f` 下内核必须 Linux（宇/真机）。**
//! apply 走 shell out `nft -f -`（nftables 用户态工具，build-iso --include 已补 nftables 包）。

// ──────────────────────────────────────────
//  数据模型（策略声明）
// ──────────────────────────────────────────

/// 传输层协议（入站放行规则用）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum L4Proto {
    Tcp,
    Udp,
}

impl L4Proto {
    fn nft_keyword(self) -> &'static str {
        match self {
            L4Proto::Tcp => "tcp",
            L4Proto::Udp => "udp",
        }
    }
}

/// 单条入站放行规则：放行到本机某端口的新连接。
/// （established/related 由基础策略统一放行，这里只声明**新入站**该放哪些端口。）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InboundAllow {
    pub proto: L4Proto,
    pub port: u16,
    /// 人类可读说明（注释进 ruleset，便于运维 `nft list ruleset` 时定位）。
    pub comment: String,
}

impl InboundAllow {
    pub fn tcp(port: u16, comment: impl Into<String>) -> Self {
        Self { proto: L4Proto::Tcp, port, comment: comment.into() }
    }
    pub fn udp(port: u16, comment: impl Into<String>) -> Self {
        Self { proto: L4Proto::Udp, port, comment: comment.into() }
    }
}

/// 防火墙策略数据模型（首版）。
///
/// 基础策略（default-deny inbound + established/related + loopback + outbound accept）
/// 是**固定内建**的，不可通过数据模型关掉（安全默认）；数据模型只增量声明额外入站放行。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FirewallPolicy {
    /// 额外的入站放行端口（基础策略之上叠加）。空 = 仅 established/related + lo 可入。
    pub inbound_allows: Vec<InboundAllow>,
}

impl FirewallPolicy {
    /// 自有 table 名（inet 族 = v4+v6 共用，避免重复维护两份）。
    pub const TABLE: &'static str = "agentx_fw";

    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_inbound(mut self, rule: InboundAllow) -> Self {
        self.inbound_allows.push(rule);
        self
    }

    /// 把策略渲染成 nftables ruleset 文本（喂给 `nft -f`）。
    ///
    /// 幂等核心：脚本开头 `table inet agentx_fw {}`（声明，确保存在）+ `delete table inet agentx_fw`
    /// （删旧，若不存在则上一行刚建的空表被删，无副作用）+ 整体重建。
    /// 这样无论之前 table 是否存在、内容如何，apply 后都收敛到本次声明的确定状态，
    /// **且只动 agentx_fw 这一张表**。
    pub fn render_nft_ruleset(&self) -> String {
        let mut s = String::new();
        // ── 幂等前奏：确保自有表存在后整体删除，再重建（只影响 agentx_fw）──────────
        s.push_str("# AgentOS X T4 firewall — managed table: inet agentx_fw (do not edit by hand)\n");
        s.push_str(&format!("table inet {} {{}}\n", Self::TABLE));
        s.push_str(&format!("delete table inet {}\n", Self::TABLE));
        s.push('\n');

        // ── 重建自有表 ──────────────────────────────────────────────
        s.push_str(&format!("table inet {} {{\n", Self::TABLE));

        // input chain：default drop（hook input·priority filter(0)）
        s.push_str("    chain input {\n");
        s.push_str("        type filter hook input priority filter; policy drop;\n");
        s.push_str("        ct state established,related accept comment \"allow established/related\"\n");
        s.push_str("        ct state invalid drop comment \"drop invalid\"\n");
        s.push_str("        iif lo accept comment \"allow loopback\"\n");
        // 数据模型声明的入站放行（新连接）。
        for rule in &self.inbound_allows {
            s.push_str(&format!(
                "        {} dport {} ct state new accept comment \"{}\"\n",
                rule.proto.nft_keyword(),
                rule.port,
                sanitize_comment(&rule.comment),
            ));
        }
        s.push_str("    }\n\n");

        // forward chain：default drop（本机非路由器·不转发）
        s.push_str("    chain forward {\n");
        s.push_str("        type filter hook forward priority filter; policy drop;\n");
        s.push_str("    }\n\n");

        // output chain：default accept（首版不限制出站）
        s.push_str("    chain output {\n");
        s.push_str("        type filter hook output priority filter; policy accept;\n");
        s.push_str("    }\n");

        s.push_str("}\n");
        s
    }
}

/// nft 注释里不能含 `"` / 换行；用空白替换，截断到 nft 注释上限（128 字符保守取 100）。
fn sanitize_comment(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| if c == '"' || c == '\n' || c == '\r' { ' ' } else { c })
        .collect();
    cleaned.chars().take(100).collect()
}

// ──────────────────────────────────────────
//  落内核（apply）
// ──────────────────────────────────────────

#[derive(Debug, thiserror::Error)]
pub enum FirewallError {
    #[error("nft 不可用或执行失败: {0}")]
    NftUnavailable(String),
    #[error("nft 应用 ruleset 失败 (exit {code}): {stderr}")]
    ApplyFailed { code: i32, stderr: String },
    #[error("写入 nft stdin 失败: {0}")]
    Io(String),
}

/// 把策略下到内核（幂等）。shell out `nft -f -`，ruleset 从 stdin 喂入。
///
/// - 幂等：`render_nft_ruleset` 内建「删自有表再重建」，重复调用收敛到同一状态。
/// - 隔离：只动 `inet agentx_fw`，不触碰系统/docker/ufw 等其它表。
/// - 失败原子性：`nft -f` 在单次事务里应用整段 ruleset，语法/规则错会整体回滚，
///   不会留下「半套规则把自己锁死」的中间态。
///
/// **Linux only**：非 Linux（如本机 macOS）直接返回 `NftUnavailable`，避免误以为已落内核。
pub fn apply_firewall_policy(policy: &FirewallPolicy) -> Result<(), FirewallError> {
    let ruleset = policy.render_nft_ruleset();
    apply_ruleset_text(&ruleset)
}

/// 应用任意 nft ruleset 文本（apply_firewall_policy 的底层；测试可注入）。
pub fn apply_ruleset_text(ruleset: &str) -> Result<(), FirewallError> {
    #[cfg(not(target_os = "linux"))]
    {
        let _ = ruleset;
        return Err(FirewallError::NftUnavailable(
            "nft 仅在 Linux 可用（本版只在 installed 系统/宇上落内核）".to_string(),
        ));
    }

    #[cfg(target_os = "linux")]
    {
        use std::io::Write;
        use std::process::Stdio;
        let mut child = std::process::Command::new("nft")
            .arg("-f")
            .arg("-")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| FirewallError::NftUnavailable(e.to_string()))?;

        child
            .stdin
            .as_mut()
            .ok_or_else(|| FirewallError::Io("nft stdin 不可写".to_string()))?
            .write_all(ruleset.as_bytes())
            .map_err(|e| FirewallError::Io(e.to_string()))?;

        let out = child
            .wait_with_output()
            .map_err(|e| FirewallError::NftUnavailable(e.to_string()))?;

        if !out.status.success() {
            return Err(FirewallError::ApplyFailed {
                code: out.status.code().unwrap_or(-1),
                stderr: String::from_utf8_lossy(&out.stderr).trim().to_string(),
            });
        }
        Ok(())
    }
}

// ──────────────────────────────────────────
//  ruleset 生成快照测（纯函数·跨平台可跑）
// ──────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_policy_default_deny_baseline() {
        let rs = FirewallPolicy::new().render_nft_ruleset();
        // 自有表隔离 + 幂等前奏
        assert!(rs.contains("table inet agentx_fw {}"), "应先声明空表确保存在");
        assert!(rs.contains("delete table inet agentx_fw"), "应删旧表后重建（幂等）");
        // input default drop + established/related + loopback
        assert!(
            rs.contains("type filter hook input priority filter; policy drop;"),
            "inbound 必须 default drop"
        );
        assert!(rs.contains("ct state established,related accept"), "必须放行 established/related");
        assert!(rs.contains("iif lo accept"), "必须放行 loopback");
        // forward drop
        assert!(rs.contains("type filter hook forward priority filter; policy drop;"));
        // output accept
        assert!(
            rs.contains("type filter hook output priority filter; policy accept;"),
            "outbound 必须 default accept"
        );
    }

    #[test]
    fn empty_policy_has_no_inbound_dport_rule() {
        let rs = FirewallPolicy::new().render_nft_ruleset();
        assert!(!rs.contains("dport"), "空策略不应放行任何新入站端口");
    }

    #[test]
    fn declared_inbound_allow_is_mapped() {
        let policy = FirewallPolicy::new()
            .with_inbound(InboundAllow::tcp(443, "inbound gateway https"))
            .with_inbound(InboundAllow::udp(51820, "wireguard placeholder"));
        let rs = policy.render_nft_ruleset();
        assert!(
            rs.contains("tcp dport 443 ct state new accept comment \"inbound gateway https\""),
            "TCP 443 放行规则未正确映射:\n{rs}"
        );
        assert!(
            rs.contains("udp dport 51820 ct state new accept comment \"wireguard placeholder\""),
            "UDP 51820 放行规则未正确映射:\n{rs}"
        );
    }

    #[test]
    fn idempotent_render_is_stable() {
        let policy = FirewallPolicy::new().with_inbound(InboundAllow::tcp(8443, "x"));
        // 同一策略多次渲染必须字节级一致（幂等 apply 的前提）。
        assert_eq!(policy.render_nft_ruleset(), policy.render_nft_ruleset());
    }

    #[test]
    fn comment_with_quotes_is_sanitized() {
        let policy = FirewallPolicy::new()
            .with_inbound(InboundAllow::tcp(80, "bad\"quote\nnewline"));
        let rs = policy.render_nft_ruleset();
        // 注释内不得残留裸引号/换行（否则 nft 语法被破坏）。
        assert!(rs.contains("bad quote newline"), "注释未被 sanitize:\n{rs}");
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn apply_on_non_linux_refuses_loudly() {
        // 本机不能误报「已落内核」。
        let err = apply_firewall_policy(&FirewallPolicy::new()).unwrap_err();
        matches!(err, FirewallError::NftUnavailable(_));
    }
}
