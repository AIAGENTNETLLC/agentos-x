//! `target_resource` URI builder（对齐 `shared/contracts/principal-authorize-v1.md` §3 v1.1）。
//!
//! Spec §3 v1.1 定义三种合法形态：
//!
//! 1. **Org-scoped + fleet**：`org:<org_no>/fleet:<fleet_id>/agent:<agent_id>`（paid+ tier 标准形态）
//! 2. **Org-scoped 无 fleet**：`org:<org_no>/agent:<agent_id>`（free tier 单机；fleet 段省略，**不**用 `_none` 占位）
//! 3. **Host-local**：`host:<agent_id>`（仅限白名单 capability_id；与 org/fleet 上下文无关）
//!
//! 服务端 parser 必须 tolerant：缺段视为 None；非白名单 capability 用 `host:` 形态 → 422
//! `target_resource_invalid_for_capability`。

use super::capability_vocab::{
    AGENTX_HOST_AUDIT, AGENTX_HOST_FIREWALL_AUDIT, AGENTX_HOST_READ_SECRET,
    AGENTX_HOST_SSH_POLICY_CHECK, AGENTX_RUNTIME_CONFIG_UPDATE, AGENTX_RUNTIME_DIAGNOSE,
};

/// Spec §3 v1.1 host-local 白名单 6 项。
///
/// 这些 capability 与 org/fleet 上下文无关（runtime 自检 / host 读写），用 `host:<agent_id>`
/// 形态可减少 cache key 维度。非白名单 capability 用 `host:` 形态 → 后端 422 拒绝。
pub const HOST_LOCAL_WHITELIST: &[&str] = &[
    AGENTX_RUNTIME_DIAGNOSE,
    AGENTX_RUNTIME_CONFIG_UPDATE,
    AGENTX_HOST_AUDIT,
    AGENTX_HOST_FIREWALL_AUDIT,
    AGENTX_HOST_SSH_POLICY_CHECK,
    AGENTX_HOST_READ_SECRET,
];

/// 构造 `target_resource` URI。
///
/// 选择形态的优先级（v1.1 spec §3）：
/// 1. capability 在 `HOST_LOCAL_WHITELIST` → `host:<agent_id>`
/// 2. `fleet_id` 为 Some → `org:<org_no>/fleet:<fleet_id>/agent:<agent_id>`
/// 3. `fleet_id` 为 None → `org:<org_no>/agent:<agent_id>`（fleet 段省略）
///
/// 返回 `Err(BuildError)` 当：
/// - `agent_id` 为空
/// - 非 host-local 形态时 `org_no` 为空
pub fn build_target_resource(
    capability_id: &str,
    org_no: Option<&str>,
    fleet_id: Option<&str>,
    agent_id: &str,
) -> Result<String, BuildError> {
    if agent_id.trim().is_empty() {
        return Err(BuildError::MissingAgentId);
    }

    if is_host_local_capability(capability_id) {
        return Ok(format!("host:{}", agent_id));
    }

    let org = org_no
        .filter(|s| !s.trim().is_empty())
        .ok_or(BuildError::MissingOrgId)?;

    match fleet_id.filter(|s| !s.trim().is_empty()) {
        Some(fleet) => Ok(format!("org:{}/fleet:{}/agent:{}", org, fleet, agent_id)),
        None => Ok(format!("org:{}/agent:{}", org, agent_id)),
    }
}

/// 检查 capability 是否在 host-local 白名单内。
pub fn is_host_local_capability(capability_id: &str) -> bool {
    HOST_LOCAL_WHITELIST.iter().any(|c| *c == capability_id)
}

/// `build_target_resource` 失败原因。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BuildError {
    #[error("agent_id is required and must be non-empty")]
    MissingAgentId,
    #[error("org_no is required for non-host-local capability")]
    MissingOrgId,
}

#[cfg(test)]
mod tests {
    use super::super::capability_vocab::*;
    use super::*;

    #[test]
    fn full_form_with_org_and_fleet() {
        let result = build_target_resource(
            AGENTX_SHELL_EXEC,
            Some("org_abc"),
            Some("fleet_xyz"),
            "agin-tencent-01",
        )
        .unwrap();
        assert_eq!(result, "org:org_abc/fleet:fleet_xyz/agent:agin-tencent-01");
    }

    #[test]
    fn org_only_form_when_fleet_is_none() {
        let result =
            build_target_resource(AGENTX_SHELL_EXEC, Some("org_abc"), None, "agin-free-01").unwrap();
        assert_eq!(result, "org:org_abc/agent:agin-free-01");
        // 不应出现 _none 占位
        assert!(!result.contains("_none"));
        assert!(!result.contains("fleet:"));
    }

    #[test]
    fn org_only_form_when_fleet_is_empty_string() {
        // free tier 时 session.fleet_id 可能是 Some("") 而非 None；同样视为缺省
        let result =
            build_target_resource(AGENTX_SHELL_EXEC, Some("org_abc"), Some(""), "agin-x").unwrap();
        assert_eq!(result, "org:org_abc/agent:agin-x");
    }

    #[test]
    fn host_local_form_for_runtime_diagnose() {
        let result = build_target_resource(
            AGENTX_RUNTIME_DIAGNOSE,
            Some("org_abc"),  // 应被忽略
            Some("fleet_xy"), // 应被忽略
            "agin-host-01",
        )
        .unwrap();
        assert_eq!(result, "host:agin-host-01");
        assert!(!result.contains("org:"));
        assert!(!result.contains("fleet:"));
    }

    #[test]
    fn host_local_form_for_all_whitelist_capabilities() {
        for cap in HOST_LOCAL_WHITELIST {
            let result =
                build_target_resource(cap, Some("org"), Some("fleet"), "agin-x").unwrap();
            assert!(
                result.starts_with("host:agin-x"),
                "{cap} should produce host: form, got {result}"
            );
        }
    }

    #[test]
    fn host_local_works_without_org_and_fleet() {
        // 因为 host-local 不需要 org，所以即使 org=None 也应成功
        let result =
            build_target_resource(AGENTX_HOST_AUDIT, None, None, "agin-standalone").unwrap();
        assert_eq!(result, "host:agin-standalone");
    }

    #[test]
    fn missing_agent_id_returns_error() {
        let err =
            build_target_resource(AGENTX_SHELL_EXEC, Some("org"), Some("fleet"), "").unwrap_err();
        assert_eq!(err, BuildError::MissingAgentId);

        let err =
            build_target_resource(AGENTX_HOST_AUDIT, None, None, "   ").unwrap_err();
        assert_eq!(err, BuildError::MissingAgentId);
    }

    #[test]
    fn missing_org_id_for_non_host_local_returns_error() {
        let err =
            build_target_resource(AGENTX_SHELL_EXEC, None, None, "agin-x").unwrap_err();
        assert_eq!(err, BuildError::MissingOrgId);

        let err =
            build_target_resource(AGENTX_FLEET_UPGRADE, Some(""), Some("fleet"), "agin-x")
                .unwrap_err();
        assert_eq!(err, BuildError::MissingOrgId);
    }

    #[test]
    fn unknown_capability_id_defaults_to_org_form() {
        // 未在 host-local 白名单内的 capability_id 走 org+fleet 形态；
        // 即使 capability_id 本身不在 AGENTX_VOCAB 也照样构造（runtime 自己捕获时
        // 已经过 capability_vocab 自检，target_resource builder 只负责 URI 形状）
        let result = build_target_resource(
            "some.unregistered.cap",
            Some("org"),
            Some("fleet"),
            "agin-x",
        )
        .unwrap();
        assert_eq!(result, "org:org/fleet:fleet/agent:agin-x");
    }

    #[test]
    fn host_local_whitelist_matches_spec_v1_1() {
        // spec §3 v1.1 列了 6 项 host-local 白名单
        assert_eq!(HOST_LOCAL_WHITELIST.len(), 6);
        for cap in &[
            "agentx.runtime.diagnose",
            "agentx.runtime.config_update",
            "agentx.host.audit",
            "agentx.host.firewall.audit",
            "agentx.host.ssh.policy.check",
            "agentx.host.read_secret",
        ] {
            assert!(
                is_host_local_capability(cap),
                "{cap} should be in host-local whitelist"
            );
        }
    }

    #[test]
    fn host_local_rejects_non_whitelist_capabilities() {
        // critical capability 即使带 host 含义也不在白名单（必须走 org+fleet）
        assert!(!is_host_local_capability(AGENTX_HOST_SECURITY_MANAGE));
        assert!(!is_host_local_capability(AGENTX_HOST_FIREWALL_MANAGE));
        assert!(!is_host_local_capability(AGENTX_HOST_FILE_WRITE));
        assert!(!is_host_local_capability(AGENTX_SHELL_EXEC));
        assert!(!is_host_local_capability(""));
        assert!(!is_host_local_capability("agentx.host.anything"));
    }

    #[test]
    fn build_is_deterministic_for_same_inputs() {
        let a = build_target_resource(
            AGENTX_FLEET_DEPLOYMENT_INSTALL,
            Some("org"),
            Some("fleet"),
            "agin",
        )
        .unwrap();
        let b = build_target_resource(
            AGENTX_FLEET_DEPLOYMENT_INSTALL,
            Some("org"),
            Some("fleet"),
            "agin",
        )
        .unwrap();
        assert_eq!(a, b);
        // 该确定性是 cache key sha256 哈希的前提
    }
}
