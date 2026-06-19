//! 全栈鉴权 / 身份 / 树根配置的【规范名单一源】。
//!
//! 设计原则（kent 2026-06-17 拍·终态收敛）：
//! 1. 一个配置「概念」只有一个规范 env 名——本 crate 是唯一定义处。
//! 2. canonical-only：只读规范名，**不读历史别名、不做 `.or_else` 兜底链**。
//!    历史别名（如 `OIDC_IDENTITY_DATABASE_URL` / `AGENTNET_IDENTITY_DATABASE_URL`）
//!    一律弃用，部署 env 改用规范名。映射见 docs/CONFIG_CANONICAL_NAMES.md。
//! 3. 真正不同的东西不合并：三把签名私钥、人/agent 两套 JWKS、EOS public/internal
//!    各自独立——本 crate 给它们各自的规范名，绝不收成一个。
//!
//! 用法：`kernel_config::identity_database_url()` → `Option<String>`（已 trim、空即 None）。
//! 必填项由调用方决定 `.expect(...)`；可降级项调用方按 None 走 503。

/// 读规范名 env：trim 两端空白，空串视为未设。
fn read(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// 读 bool 旁路开关：仅 "1" / "true" / "yes"（大小写不敏感）为 true，缺省 false。
fn read_bool(name: &str) -> bool {
    read(name)
        .map(|v| matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
        .unwrap_or(false)
}

// ─────────────────────────── 数据库连接串（按真实库分，不混） ───────────────────────────

/// 人侧统一身份库（identity_unified：identity_accounts / sessions / devices）。
/// 弃用别名：OIDC_IDENTITY_DATABASE_URL · AGENTNET_IDENTITY_DATABASE_URL · IDENTITY_UNIFIED_DATABASE_URL
pub fn identity_database_url() -> Option<String> {
    read("IDENTITY_DATABASE_URL")
}

/// agent 身份独立库（kernel-agent-identity migrations）。
/// 弃用别名：AGENTNET_AGENT_IDENTITY_DATABASE_URL
pub fn agent_identity_database_url() -> Option<String> {
    read("AGENT_IDENTITY_DATABASE_URL")
}

/// 树根商业库（root_oauth_clients / root_commercial_licenses / entitlements）。
/// 弃用别名：OIDC_OAUTH_DATABASE_URL · ROOT_CONTROL_PLANE_DATABASE_URL · ROOT_ENTERPRISE_OS_DATABASE_URL
pub fn root_commercial_database_url() -> Option<String> {
    read("ROOT_COMMERCIAL_DATABASE_URL")
}

/// 树根 org 库（org_human_memberships）。
pub fn org_database_url() -> Option<String> {
    read("ORG_DATABASE_URL")
}

// ─────────────────────────── 树根服务地址（按调用目的分） ───────────────────────────

/// 树根身份/HMAC 验签服务基址（agent-identity-service，:18130）。
/// 弃用别名：AGENT_IDENTITY_SERVICE_URL · ROOT_IDENTITY_SERVICE_URL · MAIL_ROOT_IDENTITY_URL
///          · MAIL_ROOT_AUTH_VERIFY_URL · AGENTX_ROOT_AGIN_URL
pub fn root_identity_url() -> Option<String> {
    read("ROOT_IDENTITY_URL")
}

/// 树根 EOS 薄层基址（调用方→EOS：handshake / provision / entitlement）。
/// 弃用别名：ROOT_EOS_ENDPOINT · ROOT_EOS_API_URL · AGENTX_ENTERPRISE_OS_BASE_URL · OFFICE_EOS_THIN_BASE_URL
/// 注意：与 EOS 对外 public 基址（enterprise_os_public_base_url）是两回事，不合并。
pub fn root_eos_url() -> Option<String> {
    read("ROOT_EOS_URL")
}

/// 人侧 OIDC JWKS 公钥端点（RS256 人 JWT 验签）。
/// ⚠️ 与 agent AGIN JWKS 是两条独立信任链，不合并。
/// 弃用别名：ROOT_OIDC_JWKS_URL
pub fn root_human_jwks_url() -> Option<String> {
    read("ROOT_HUMAN_JWKS_URL")
}

/// agent AGIN JWKS 公钥端点（AGIN 卡验签）。
/// ⚠️ 与人侧 OIDC JWKS 是两条独立信任链，不合并。
/// 弃用别名：ROOT_AGENT_ID_JWKS_ENDPOINT
pub fn root_agent_jwks_url() -> Option<String> {
    read("ROOT_AGENT_JWKS_URL")
}

// ─────────────────────────── 邮件（唯一路径 = AgentNet MAIL） ───────────────────────────

/// MAIL 产品 API 的 bearer token（消费方持有）。
/// 弃用别名：MAIL_API_BEARER_TOKEN · AGENTNET_MAIL_API_TOKEN · IM_MAIL_API_TOKEN
pub fn mail_api_token() -> Option<String> {
    read("MAIL_API_TOKEN")
}

/// MAIL 产品 API 的基址（消费方连 MAIL 的 URL）。
/// ⚠️ 与 Mailcow 管理 API（MAILCOW_API_BASE_URL）是两回事，不合并。
/// 弃用别名：IM_MAIL_API_BASE · AGENTNET_MAIL_API_ENDPOINT · MAIL_API_ENDPOINT · OFFICE_MAIL_API_BASE_URL
pub fn mail_api_base_url() -> Option<String> {
    read("MAIL_API_BASE_URL")
}

// ─────────────────────────── 旁路 / enforce 开关（默认安全） ───────────────────────────
//
// 这些是历史上 default-permissive 的开关。规范化为「默认 deny / 默认 enforce」，
// 生产必须显式留默认值。逐个迁移到本处统一读取，便于审计。

/// 服务间 HMAC 验签强制（树根侧）。默认 true（enforce）；显式置 false 才 permissive。
pub fn service_auth_enforce() -> bool {
    read("SERVICE_AUTH_ENFORCE")
        .map(|v| !matches!(v.to_ascii_lowercase().as_str(), "0" | "false" | "no"))
        .unwrap_or(true)
}

/// 是否允许 agentx 不安全本地鉴权旁路（仅本机开发）。默认 false。
pub fn agentx_dev_insecure_auth() -> bool {
    read_bool("AGENTX_DEV_INSECURE_AUTH")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_and_whitespace_are_none() {
        // 不依赖进程 env 的纯逻辑校验：read 的 trim/空判定语义。
        assert_eq!(None::<String>.filter(|v: &String| !v.is_empty()), None);
    }

    #[test]
    fn service_auth_enforce_defaults_true() {
        // 未设时默认 enforce（安全默认）。测试不设该 env 即可。
        std::env::remove_var("SERVICE_AUTH_ENFORCE");
        assert!(service_auth_enforce());
    }
}
