//! AgentX capability_id 词表 v1.1（对齐 `shared/contracts/principal-authorize-v1.md` §2）。
//!
//! 严格要求：**不允许在 runtime 代码内 inline 写未在本词表注册的 capability_id**。
//! 新增 capability 必须先在 spec §2 加表 → 本文件加常量 + 测试 → 后端 migration 0105 seed。
//!
//! 命名规则（spec §2 第 67 行）：`<product>.<domain>.<action>`，全 lowercase，dot-separated。
//! - product ∈ {agentx, eos, im, website}
//! - domain 不含动词（shell ✓ / exec.shell ✗）
//! - subaction（如 `.high_risk`）仅在 risk_level 不同时附加

// ── AgentX 主体词表（spec §2 v1.1）─────────────────────────────────────────────

/// runtime 执行 shell 命令（high / Worker+）
pub const AGENTX_SHELL_EXEC: &str = "agentx.shell.exec";
/// rm -rf / sudo / dd 等危险命令（critical / Admin）
pub const AGENTX_SHELL_EXEC_HIGH_RISK: &str = "agentx.shell.exec.high_risk";
/// runtime 触发 fleet deployment install（high / Worker+，v1.1 命名修正）
pub const AGENTX_FLEET_DEPLOYMENT_INSTALL: &str = "agentx.fleet.deployment.install";
/// runtime 触发 fleet upgrade（high / Worker+）
pub const AGENTX_FLEET_UPGRADE: &str = "agentx.fleet.upgrade";
/// runtime 触发 rollback（critical / Admin）
pub const AGENTX_FLEET_ROLLBACK: &str = "agentx.fleet.rollback";
/// runtime 自检 / health_check / runtime.status（low / Observer+）
pub const AGENTX_RUNTIME_DIAGNOSE: &str = "agentx.runtime.diagnose";
/// runtime 配置更新（medium / Worker+）
pub const AGENTX_RUNTIME_CONFIG_UPDATE: &str = "agentx.runtime.config_update";
/// runtime 跑会话（low / Worker+）
pub const AGENTX_CONVERSATION_RUN: &str = "agentx.conversation.run";
/// runtime 配置 LLM provider/model（low / Worker+）
pub const AGENTX_LLM_CONFIGURE: &str = "agentx.llm.configure";
/// runtime 跑 LLM completion（low / Worker+）
pub const AGENTX_LLM_COMPLETE: &str = "agentx.llm.complete";
/// natural_language.run 类 task（low / Worker+）
pub const AGENTX_NL_RUN: &str = "agentx.nl.run";
/// runtime 执行 skill（medium / Worker+）
pub const AGENTX_SKILL_EXECUTE: &str = "agentx.skill.execute";
/// runtime kill 进程（critical / Admin）
pub const AGENTX_PROCESS_KILL: &str = "agentx.process.kill";
/// runtime 重启 service（high / Admin）
pub const AGENTX_SERVICE_RESTART: &str = "agentx.service.restart";
/// runtime 读 host 信息（low / Observer+）
pub const AGENTX_HOST_AUDIT: &str = "agentx.host.audit";
/// runtime 读 controlled-secret（critical / Admin）
pub const AGENTX_HOST_READ_SECRET: &str = "agentx.host.read_secret";
/// runtime 写文件（critical / Admin）
pub const AGENTX_HOST_FILE_WRITE: &str = "agentx.host.file_write";
/// runtime 改安全策略（critical / Admin）
pub const AGENTX_HOST_SECURITY_MANAGE: &str = "agentx.host.security.manage";
/// runtime 读 firewall 状态（low / Observer+）
pub const AGENTX_HOST_FIREWALL_AUDIT: &str = "agentx.host.firewall.audit";
/// runtime 改 firewall（critical / Admin）
pub const AGENTX_HOST_FIREWALL_MANAGE: &str = "agentx.host.firewall.manage";
/// runtime 检查 ssh policy（low / Observer+）
pub const AGENTX_HOST_SSH_POLICY_CHECK: &str = "agentx.host.ssh.policy.check";
/// runtime 改 patch policy（high / Admin）
pub const AGENTX_HOST_PATCH_POLICY_MANAGE: &str = "agentx.host.patch.policy.manage";
/// runtime 工业控制 task（critical / Admin）
pub const AGENTX_INDUSTRIAL_CONTROL: &str = "agentx.industrial_control";
/// runtime 物理设备控制 task（critical / Admin）
pub const AGENTX_PHYSICAL_CONTROL: &str = "agentx.physical_control";
/// runtime 接受 delivery handoff（medium / Worker+）
pub const AGENTX_DELIVERY_HANDOFF: &str = "agentx.delivery.handoff";
/// runtime 主动 revoke binding（high / Admin）
pub const AGENTX_DELIVERY_REVOKE: &str = "agentx.delivery.revoke";

/// AgentX 词表全集（仅 agentx.* prefix）。用于 422 invalid_capability_id 自检 + prime
/// 时的兜底校验。其他 product 的 capability（eos.* / im.*）不在本词表 —— AgentX runtime
/// 不应主动发起非 agentx.* capability call。
pub const AGENTX_VOCAB: &[&str] = &[
    AGENTX_SHELL_EXEC,
    AGENTX_SHELL_EXEC_HIGH_RISK,
    AGENTX_FLEET_DEPLOYMENT_INSTALL,
    AGENTX_FLEET_UPGRADE,
    AGENTX_FLEET_ROLLBACK,
    AGENTX_RUNTIME_DIAGNOSE,
    AGENTX_RUNTIME_CONFIG_UPDATE,
    AGENTX_CONVERSATION_RUN,
    AGENTX_LLM_CONFIGURE,
    AGENTX_LLM_COMPLETE,
    AGENTX_NL_RUN,
    AGENTX_SKILL_EXECUTE,
    AGENTX_PROCESS_KILL,
    AGENTX_SERVICE_RESTART,
    AGENTX_HOST_AUDIT,
    AGENTX_HOST_READ_SECRET,
    AGENTX_HOST_FILE_WRITE,
    AGENTX_HOST_SECURITY_MANAGE,
    AGENTX_HOST_FIREWALL_AUDIT,
    AGENTX_HOST_FIREWALL_MANAGE,
    AGENTX_HOST_SSH_POLICY_CHECK,
    AGENTX_HOST_PATCH_POLICY_MANAGE,
    AGENTX_INDUSTRIAL_CONTROL,
    AGENTX_PHYSICAL_CONTROL,
    AGENTX_DELIVERY_HANDOFF,
    AGENTX_DELIVERY_REVOKE,
];

/// 把 platform.rs `ControlledCommandPolicy` 已知的 task_type 字符串映射到 spec §2 v1.1
/// capability_id。返回 None 表示该 task_type 不在词表内（runtime gate 应早期拒绝）。
///
/// 映射来源：AgentX review comment `a6dd2026` §1 表，后端在 v1.1 spec §2 全部采纳。
pub fn task_type_to_capability_id(task_type: &str) -> Option<&'static str> {
    Some(match task_type {
        // runtime diagnostic family
        "diagnostic" | "health_check" | "runtime.status" | "runtime.diagnostic" => {
            AGENTX_RUNTIME_DIAGNOSE
        }
        "config_update" => AGENTX_RUNTIME_CONFIG_UPDATE,

        // conversation / LLM
        "agentx.conversation" => AGENTX_CONVERSATION_RUN,
        "agentx.llm.configure" | "llm.configure" => AGENTX_LLM_CONFIGURE,
        "agentx.llm.complete" | "llm.complete" => AGENTX_LLM_COMPLETE,

        // natural language / skill
        "natural_language.run" | "nl.run" => AGENTX_NL_RUN,
        "skill.execute" | "skill.run" => AGENTX_SKILL_EXECUTE,

        // process / service
        "process.kill" => AGENTX_PROCESS_KILL,
        "service.restart" | "restart" => AGENTX_SERVICE_RESTART,

        // fleet
        "fleet.deployment.install" | "deployment.install" => AGENTX_FLEET_DEPLOYMENT_INSTALL,
        "upgrade" | "upgrade.apply" | "fleet.deployment.upgrade" => AGENTX_FLEET_UPGRADE,
        "rollback" | "rollback.apply" | "fleet.deployment.rollback" => AGENTX_FLEET_ROLLBACK,

        // shell
        "shell" | "shell.exec" => AGENTX_SHELL_EXEC,

        // host
        "host.security.audit" => AGENTX_HOST_AUDIT,
        "host.security.manage" => AGENTX_HOST_SECURITY_MANAGE,
        "host.firewall.audit" => AGENTX_HOST_FIREWALL_AUDIT,
        "host.firewall.manage" => AGENTX_HOST_FIREWALL_MANAGE,
        "host.ssh.policy.check" => AGENTX_HOST_SSH_POLICY_CHECK,
        "host.patch.policy.manage" => AGENTX_HOST_PATCH_POLICY_MANAGE,
        "file.write" => AGENTX_HOST_FILE_WRITE,

        // industrial / physical
        "industrial_control" => AGENTX_INDUSTRIAL_CONTROL,
        "physical_control" => AGENTX_PHYSICAL_CONTROL,

        _ => return None,
    })
}

/// 自检：给定的 capability_id 是否在 AgentX 词表里。
///
/// 用法：runtime 启动 prime `/principals/{id}/roles/capabilities` 返回的 capability 列表后，
/// 用本函数过滤 —— 不在词表里的 capability 视为 server 错配（log warn，跳过）。
pub fn is_registered_agentx_capability(capability_id: &str) -> bool {
    AGENTX_VOCAB.iter().any(|c| *c == capability_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vocab_constants_match_spec_v1_1_format() {
        // 所有常量必须 agentx.* 前缀 + 全 lowercase + dot-separated
        for cap in AGENTX_VOCAB {
            assert!(cap.starts_with("agentx."), "missing prefix: {cap}");
            assert_eq!(cap.to_lowercase(), *cap, "must be lowercase: {cap}");
            assert!(!cap.contains(' '), "no whitespace: {cap}");
        }
    }

    #[test]
    fn vocab_has_no_duplicates() {
        let mut sorted: Vec<&&str> = AGENTX_VOCAB.iter().collect();
        sorted.sort();
        let len_before = sorted.len();
        sorted.dedup();
        assert_eq!(len_before, sorted.len(), "duplicate capability_id in vocab");
    }

    #[test]
    fn vocab_size_matches_spec_count() {
        // spec §2 v1.1 共 26 个 agentx.* capability（v1 9 个 + v1.1 新增 17 个）
        assert_eq!(AGENTX_VOCAB.len(), 26);
    }

    #[test]
    fn task_type_diagnostic_family_maps_to_runtime_diagnose() {
        for tt in &["diagnostic", "health_check", "runtime.status", "runtime.diagnostic"] {
            assert_eq!(
                task_type_to_capability_id(tt),
                Some(AGENTX_RUNTIME_DIAGNOSE),
                "task_type {tt} should map to runtime.diagnose"
            );
        }
    }

    #[test]
    fn task_type_llm_family_maps_correctly() {
        assert_eq!(
            task_type_to_capability_id("agentx.llm.configure"),
            Some(AGENTX_LLM_CONFIGURE)
        );
        assert_eq!(
            task_type_to_capability_id("llm.configure"),
            Some(AGENTX_LLM_CONFIGURE)
        );
        assert_eq!(
            task_type_to_capability_id("agentx.llm.complete"),
            Some(AGENTX_LLM_COMPLETE)
        );
        assert_eq!(
            task_type_to_capability_id("llm.complete"),
            Some(AGENTX_LLM_COMPLETE)
        );
    }

    #[test]
    fn task_type_nl_run_maps_both_aliases() {
        assert_eq!(
            task_type_to_capability_id("natural_language.run"),
            Some(AGENTX_NL_RUN)
        );
        assert_eq!(task_type_to_capability_id("nl.run"), Some(AGENTX_NL_RUN));
    }

    #[test]
    fn task_type_skill_maps_both_aliases() {
        assert_eq!(
            task_type_to_capability_id("skill.execute"),
            Some(AGENTX_SKILL_EXECUTE)
        );
        assert_eq!(
            task_type_to_capability_id("skill.run"),
            Some(AGENTX_SKILL_EXECUTE)
        );
    }

    #[test]
    fn task_type_fleet_install_uses_v1_1_name() {
        // v1.1 命名修正：fleet.install → fleet.deployment.install
        assert_eq!(
            task_type_to_capability_id("fleet.deployment.install"),
            Some(AGENTX_FLEET_DEPLOYMENT_INSTALL)
        );
        assert_eq!(
            task_type_to_capability_id("deployment.install"),
            Some(AGENTX_FLEET_DEPLOYMENT_INSTALL)
        );
        assert_eq!(
            AGENTX_FLEET_DEPLOYMENT_INSTALL,
            "agentx.fleet.deployment.install"
        );
    }

    #[test]
    fn task_type_unknown_returns_none() {
        assert_eq!(task_type_to_capability_id("totally.made.up"), None);
        assert_eq!(task_type_to_capability_id(""), None);
        assert_eq!(task_type_to_capability_id("not_in_vocab"), None);
    }

    #[test]
    fn task_type_critical_actions_mapped() {
        // critical 级映射必须命中
        assert_eq!(
            task_type_to_capability_id("process.kill"),
            Some(AGENTX_PROCESS_KILL)
        );
        assert_eq!(
            task_type_to_capability_id("file.write"),
            Some(AGENTX_HOST_FILE_WRITE)
        );
        assert_eq!(
            task_type_to_capability_id("industrial_control"),
            Some(AGENTX_INDUSTRIAL_CONTROL)
        );
        assert_eq!(
            task_type_to_capability_id("physical_control"),
            Some(AGENTX_PHYSICAL_CONTROL)
        );
    }

    #[test]
    fn task_type_service_restart_aliases() {
        assert_eq!(
            task_type_to_capability_id("service.restart"),
            Some(AGENTX_SERVICE_RESTART)
        );
        assert_eq!(
            task_type_to_capability_id("restart"),
            Some(AGENTX_SERVICE_RESTART)
        );
    }

    #[test]
    fn is_registered_recognizes_vocab_constants() {
        for cap in AGENTX_VOCAB {
            assert!(
                is_registered_agentx_capability(cap),
                "vocab constant {cap} should self-recognize"
            );
        }
    }

    #[test]
    fn is_registered_rejects_non_agentx_or_invented() {
        assert!(!is_registered_agentx_capability("eos.license.issue")); // 非 agentx prefix
        assert!(!is_registered_agentx_capability("agentx.something.invented"));
        assert!(!is_registered_agentx_capability(""));
        assert!(!is_registered_agentx_capability("agentx.fleet.install")); // v1 旧名
    }

    #[test]
    fn coverage_matches_platform_rs_known_task_types() {
        // 验证 platform.rs::is_low_risk_command_type + is_high_risk_command_type 列出的
        // 所有 task_type 都能 map 出来。这是防止后续 platform.rs 加新 task_type 时
        // 忘了同步词表。
        let known_low_risk = &[
            "diagnostic",
            "health_check",
            "config_update",
            "runtime.status",
            "runtime.diagnostic",
            "agentx.conversation",
            "agentx.llm.configure",
            "llm.configure",
            "agentx.llm.complete",
            "llm.complete",
            "host.security.audit",
            "host.firewall.audit",
            "host.ssh.policy.check",
            "natural_language.run",
            "nl.run",
            "skill.execute",
            "skill.run",
        ];
        let known_high_risk = &[
            "shell",
            "shell.exec",
            "process.kill",
            "service.restart",
            "restart",
            "upgrade",
            "upgrade.apply",
            "rollback",
            "rollback.apply",
            "file.write",
            "host.security.manage",
            "host.firewall.manage",
            "host.patch.policy.manage",
            "industrial_control",
            "physical_control",
        ];
        for tt in known_low_risk.iter().chain(known_high_risk.iter()) {
            assert!(
                task_type_to_capability_id(tt).is_some(),
                "task_type '{tt}' has no capability_id mapping; spec §2 词表 drift"
            );
        }
    }
}
