//! IM ⌘K palette key → backend canonical capability_id 映射（spec §2 + §12 注）。
//!
//! 背景：IM 设计宪法 Article II 把 capability 在前端 palette 用语义化短 ID 暴露
//! （如 `cmd.message.send.quick_compose`、`cmd.fleet.deploy.install`），但
//! `shared/contracts/principal-authorize-v1.md` 的 authorize 端点只接受
//! backend canonical capability_id（如 `agentx.fleet.deployment.install`）。
//!
//! 两边 ID 体系分离：
//! - IM ⌘K key：人类可读、UI 友好、可能频繁改名
//! - backend canonical capability_id：词表稳定、跨产品鉴权决策
//!
//! AgentX runtime **不直接消费 IM ⌘K key**（runtime dispatch 走 task_type → canonical
//! 通过 `capability_vocab::task_type_to_capability_id`）。本模块给 IM 客户端线提供
//! 一份 AgentX 侧权威映射，便于 IM 在跨产品场景下还原 backend canonical id；同时
//! 作为词表 drift 检测的备份（IM alias 表与本表必须保持同步）。
//!
//! **owner**：IM 客户端线维护 IM alias 表。本文件只列 AgentX 这边知道的、可能被
//! IM ⌘K 引用到 agentx.* capability 的对应关系（仅 agentx prefix）。新增映射先在
//! IM `im_capability_alias` 表加 → 本文件加常量 → AgentX side 测试通过。

use super::capability_vocab::*;

/// IM ⌘K key → backend canonical capability_id（只列 agentx.* 部分）。
///
/// 不可变常量数组。如需扩展，新增一行到本数组 + 加一个测试 case。
pub const IM_CMDK_TO_AGENTX_ALIAS: &[(&str, &str)] = &[
    // shell / process
    ("cmd.agentx.shell.run", AGENTX_SHELL_EXEC),
    ("cmd.agentx.shell.run.dangerous", AGENTX_SHELL_EXEC_HIGH_RISK),
    ("cmd.agentx.process.terminate", AGENTX_PROCESS_KILL),
    ("cmd.agentx.service.restart", AGENTX_SERVICE_RESTART),
    // fleet
    ("cmd.fleet.deploy.install", AGENTX_FLEET_DEPLOYMENT_INSTALL),
    ("cmd.fleet.deploy.upgrade", AGENTX_FLEET_UPGRADE),
    ("cmd.fleet.deploy.rollback", AGENTX_FLEET_ROLLBACK),
    // runtime
    ("cmd.agentx.runtime.diagnose", AGENTX_RUNTIME_DIAGNOSE),
    ("cmd.agentx.runtime.config_update", AGENTX_RUNTIME_CONFIG_UPDATE),
    // conversation / LLM
    ("cmd.agentx.chat.run", AGENTX_CONVERSATION_RUN),
    ("cmd.agentx.llm.configure", AGENTX_LLM_CONFIGURE),
    ("cmd.agentx.llm.complete", AGENTX_LLM_COMPLETE),
    // skill / nl.run
    ("cmd.agentx.nl.run", AGENTX_NL_RUN),
    ("cmd.agentx.skill.execute", AGENTX_SKILL_EXECUTE),
    // host
    ("cmd.host.audit", AGENTX_HOST_AUDIT),
    ("cmd.host.secret.read", AGENTX_HOST_READ_SECRET),
    ("cmd.host.file.write", AGENTX_HOST_FILE_WRITE),
    ("cmd.host.security.audit", AGENTX_HOST_AUDIT),
    ("cmd.host.security.manage", AGENTX_HOST_SECURITY_MANAGE),
    ("cmd.host.firewall.audit", AGENTX_HOST_FIREWALL_AUDIT),
    ("cmd.host.firewall.manage", AGENTX_HOST_FIREWALL_MANAGE),
    ("cmd.host.ssh.policy", AGENTX_HOST_SSH_POLICY_CHECK),
    ("cmd.host.patch.policy", AGENTX_HOST_PATCH_POLICY_MANAGE),
    // industrial / physical
    ("cmd.agentx.industrial.run", AGENTX_INDUSTRIAL_CONTROL),
    ("cmd.agentx.physical.run", AGENTX_PHYSICAL_CONTROL),
    // delivery
    ("cmd.agentx.delivery.bind", AGENTX_DELIVERY_HANDOFF),
    ("cmd.agentx.delivery.unbind", AGENTX_DELIVERY_REVOKE),
];

/// 把 IM ⌘K palette key 翻译成 backend canonical capability_id。
///
/// 返回 None 当 key 未注册（IM 端可能新加了 key 但本表 drift；调用方应 log warn
/// 并降级到 IM 端的 alias 表查询）。
pub fn cmdk_to_capability_id(cmdk_key: &str) -> Option<&'static str> {
    IM_CMDK_TO_AGENTX_ALIAS
        .iter()
        .find(|(key, _)| *key == cmdk_key)
        .map(|(_, canonical)| *canonical)
}

/// 反查：某 canonical capability_id 有哪些 IM ⌘K key 指向它。
///
/// 用法：IM 端调试某 capability 鉴权失败时，想知道有几个 widget entry point 可触发。
/// 一个 canonical 可能被多个 cmdk_key 指向（如 cmd.host.audit + cmd.host.security.audit
/// 都指向 AGENTX_HOST_AUDIT）。
pub fn capability_id_to_cmdk_keys(capability_id: &str) -> Vec<&'static str> {
    IM_CMDK_TO_AGENTX_ALIAS
        .iter()
        .filter(|(_, canonical)| *canonical == capability_id)
        .map(|(key, _)| *key)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn forward_mapping_for_known_cmdk_keys() {
        assert_eq!(
            cmdk_to_capability_id("cmd.agentx.shell.run"),
            Some(AGENTX_SHELL_EXEC)
        );
        assert_eq!(
            cmdk_to_capability_id("cmd.fleet.deploy.install"),
            Some(AGENTX_FLEET_DEPLOYMENT_INSTALL)
        );
        assert_eq!(
            cmdk_to_capability_id("cmd.host.secret.read"),
            Some(AGENTX_HOST_READ_SECRET)
        );
    }

    #[test]
    fn forward_mapping_unknown_returns_none() {
        assert_eq!(cmdk_to_capability_id("cmd.totally.invented"), None);
        assert_eq!(cmdk_to_capability_id(""), None);
        // 没有 cmd. 前缀的应当返回 None（IM ⌘K 规约前缀都是 cmd.）
        assert_eq!(cmdk_to_capability_id("agentx.shell.exec"), None);
    }

    #[test]
    fn reverse_mapping_returns_all_aliases() {
        let aliases = capability_id_to_cmdk_keys(AGENTX_HOST_AUDIT);
        // cmd.host.audit + cmd.host.security.audit 都指向 host audit
        assert_eq!(aliases.len(), 2);
        assert!(aliases.contains(&"cmd.host.audit"));
        assert!(aliases.contains(&"cmd.host.security.audit"));
    }

    #[test]
    fn reverse_mapping_unknown_returns_empty() {
        assert!(capability_id_to_cmdk_keys("agentx.never.registered").is_empty());
    }

    #[test]
    fn all_alias_targets_are_in_agentx_vocab() {
        // 防止 alias 表指向不在词表里的 ghost capability
        for (cmdk, canonical) in IM_CMDK_TO_AGENTX_ALIAS {
            assert!(
                is_registered_agentx_capability(canonical),
                "alias '{cmdk}' → '{canonical}' but canonical not in AGENTX_VOCAB"
            );
        }
    }

    #[test]
    fn cmdk_keys_use_consistent_prefix() {
        for (cmdk, _) in IM_CMDK_TO_AGENTX_ALIAS {
            assert!(
                cmdk.starts_with("cmd."),
                "IM ⌘K key '{cmdk}' must start with 'cmd.' (palette convention)"
            );
            assert!(
                !cmdk.contains(' '),
                "IM ⌘K key '{cmdk}' must not contain whitespace"
            );
            assert_eq!(
                cmdk.to_lowercase(),
                *cmdk,
                "IM ⌘K key '{cmdk}' must be lowercase"
            );
        }
    }

    #[test]
    fn no_duplicate_cmdk_keys() {
        let mut seen: HashSet<&str> = HashSet::new();
        for (cmdk, _) in IM_CMDK_TO_AGENTX_ALIAS {
            assert!(
                seen.insert(cmdk),
                "duplicate IM ⌘K key '{cmdk}' in alias table"
            );
        }
    }

    #[test]
    fn alias_table_covers_critical_capabilities() {
        // critical capabilities 必须至少有一个 IM ⌘K 入口（运营介入需要）
        for cap in &[
            AGENTX_PROCESS_KILL,
            AGENTX_HOST_READ_SECRET,
            AGENTX_HOST_FILE_WRITE,
            AGENTX_HOST_SECURITY_MANAGE,
            AGENTX_FLEET_ROLLBACK,
            AGENTX_INDUSTRIAL_CONTROL,
            AGENTX_PHYSICAL_CONTROL,
        ] {
            assert!(
                !capability_id_to_cmdk_keys(cap).is_empty(),
                "critical capability '{cap}' has no IM ⌘K alias — operations 无法触达"
            );
        }
    }
}
