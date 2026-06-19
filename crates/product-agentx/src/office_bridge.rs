//! 办公套件能力 → agent 能力自知桥接（AgentOS X 镜像·daemon 集成）。
//!
//! 目标（任务 ①「agent 能力自知」）：让 daemon 开机即把**全套办公能力**（审批 / HR / 日历 /
//! 文档 / 项目 / 表单 / BI / 邮件 / 开票 / 记账 / 合同 / Forge 任务·代码）注册进
//! [`crate::capability::CapabilityBootstrap`] 的 agent 工具目录——agent 一启动 `list_capabilities`
//! 即可枚举自知"我有这些办公能力"，并能经 office-suite-api（本地 HTTP·见 `office_suite_api_endpoint`）
//! 或 MCP 调用。
//!
//! # 设计纪律
//! - **声明来源单一**：办公能力的「真值」由各 office-* crate 的 `register_*_capabilities` 纯声明
//!   函数填进 [`office_suite_core::OfficeCapabilityRegistry`]（同一份注册表 office-suite-api 也用），
//!   本模块只做 **office 描述符 → product CapabilityDescriptor** 的范式翻译，不重造能力清单。
//! - **不引业务执行**：本桥接只搬「能力存在 + 怎么调（endpoint/handler_kind）」，不在 product-agentx
//!   里跑办公业务逻辑（执行在 office-suite-api 进程 / MCP），避免 daemon crate 膨胀与职责越界。
//! - **诚实标记**：每条桥接能力的 `binding.handler_kind = "office.suite_api"`、`command_type=None`
//!   （不引入新 CommandType 变体），`resource_budget.transport` 指向 office-suite-api endpoint；
//!   approval_required 的能力（如开票 / 记账 / 合同状态）走 Guarded + 审批证据要求。

use crate::capability::{
    CapabilityBinding, CapabilityBootstrap, CapabilityCategory, CapabilityDescriptor,
    CapabilityError, CapabilityType,
};
use crate::command::{ActionClass, SafetyLevel};
use crate::command::CommandType;
use crate::manifest::RuntimeProfileMetadata;
use crate::capability::CapabilitySafetyDeclaration;
use chrono::Utc;
use office_suite_core::{OfficeCapability, OfficeCapabilityCategory, OfficeCapabilityRegistry};

/// office-suite-api 本地端点（agent 调用办公能力的默认入口·与 office-suite-api 默认 bind 一致）。
/// 可由 `OFFICE_SUITE_API_BASE_URL` 覆盖（daemon 挂载时按实际 bind 注入）。
pub const OFFICE_SUITE_API_DEFAULT_BASE_URL: &str = "http://127.0.0.1:18090";

/// 读 office-suite-api base url（环境变量覆盖默认）。
pub fn office_suite_api_endpoint() -> String {
    std::env::var("OFFICE_SUITE_API_BASE_URL")
        .unwrap_or_else(|_| OFFICE_SUITE_API_DEFAULT_BASE_URL.to_string())
}

/// 构造「全办公能力」注册表：调各 office-* crate 的 register_*_capabilities 填进同一注册表，
/// 外加 Forge（任务 / 代码 / 文档）声明（无独立 office-forge crate·本桥接直接声明 agent 自知）。
///
/// 任一 crate 注册失败（id 重复 / 空）直接上抛——宁可开机暴露契约冲突，不静默吞。
pub fn build_office_capability_registry() -> Result<OfficeCapabilityRegistry, CapabilityError> {
    let mut reg = OfficeCapabilityRegistry::new();
    let map_err = |e: office_suite_core::OfficeCapabilityError| {
        CapabilityError::ToolRegistrationFailed(format!("office capability register: {e}"))
    };

    office_approval::register_approval_capabilities(&mut reg).map_err(map_err)?;
    office_hr::register_hr_capabilities(&mut reg).map_err(map_err)?;
    office_calendar::register_calendar_capabilities(&mut reg).map_err(map_err)?;
    office_docs::register_docs_capabilities(&mut reg).map_err(map_err)?;
    office_project::register_project_capabilities(&mut reg).map_err(map_err)?;
    office_form::register_form_capabilities(&mut reg).map_err(map_err)?;
    office_bi::register_bi_capabilities(&mut reg).map_err(map_err)?;
    office_mail::register_mail_capabilities(&mut reg).map_err(map_err)?;
    office_fapiao::register_fapiao_capabilities(&mut reg).map_err(map_err)?;
    office_finance::register_finance_capabilities(&mut reg).map_err(map_err)?;
    office_ledger::register_contract_capabilities(&mut reg).map_err(map_err)?;
    register_forge_capabilities(&mut reg).map_err(map_err)?;

    Ok(reg)
}

/// Forge（任务 / 代码 / 文档）能力声明（无独立 office-forge crate·本桥接直接声明 agent 自知）。
/// 经 office-suite-api 转调本地 Forge（ISO 镜像内置）。
fn register_forge_capabilities(
    reg: &mut OfficeCapabilityRegistry,
) -> Result<(), office_suite_core::OfficeCapabilityError> {
    let cat = OfficeCapabilityCategory::Forge;
    reg.register(OfficeCapability::new(
        "office.forge.task.manage",
        cat,
        "Forge 任务：开 / 讨论 / 提交 / 接受 / 拒绝 / 关闭任务",
    ))?;
    reg.register(OfficeCapability::new(
        "office.forge.task.query",
        cat,
        "Forge 查询：按条件查任务 / 收件箱",
    ))?;
    reg.register(OfficeCapability::new(
        "office.forge.code.commit",
        cat,
        "Forge 代码：关联代码提交到任务",
    ))?;
    Ok(())
}

/// 把一条 office 能力翻译成 product CapabilityDescriptor（范式对齐 capability.rs 其余 register_*）。
///
/// - capability_type = Tool（agent 工具目录可枚举）
/// - category：approval_required → Configure（受控写）；否则 Communicate（多为软件协作动作）
/// - safety：approval_required → Guarded + 防篡改 + 确定性日志（写审计）；否则 Standard 只读范式
/// - binding.handler_kind = "office.suite_api"，command_type=None（不引入新 CommandType）
fn office_to_descriptor(cap: &OfficeCapability, base_url: &str) -> CapabilityDescriptor {
    let approval = cap.approval_required;
    let category = if approval {
        CapabilityCategory::Configure
    } else {
        CapabilityCategory::Communicate
    };
    let safety = CapabilitySafetyDeclaration {
        action_class: ActionClass::LocalRuntime,
        safety_level: if approval {
            SafetyLevel::Guarded
        } else {
            SafetyLevel::Standard
        },
        approval_required: approval,
        physical_interlock_required: false,
        emergency_stop_required: false,
        offline_safe_state_required: false,
        tamper_evidence_required: approval,
        deterministic_log_required: approval,
    };
    let evidence_requirements = if approval {
        vec![
            "policy_decision".to_string(),
            "office_receipt".to_string(),
            "audit_evidence".to_string(),
        ]
    } else {
        vec!["office_receipt".to_string()]
    };
    CapabilityDescriptor {
        capability_id: cap.id.clone(),
        name: cap.id.clone(),
        capability_type: CapabilityType::Tool,
        version: "1.0.0".to_string(),
        description: cap.description.clone(),
        source_path: None,
        enabled: true,
        loaded_at: Some(Utc::now()),
        category,
        runtime_profile: RuntimeProfileMetadata::l3_full_agent_runtime(),
        safety,
        resource_budget: Some(serde_json::json!({
            "risk_level": if approval { "L2" } else { "L1" },
            "office_category": cap.category.as_str(),
            "free_shell_generalization": "forbidden",
            "plaintext_secret_allowed": false,
        })),
        transport: Some(serde_json::json!({
            // agent 调用面：office-suite-api 本地 HTTP（或后续 MCP 适配）。
            "office_suite_api": base_url,
            "invoke_kind": "office_suite_api",
        })),
        binding: Some(CapabilityBinding {
            capability_id: cap.id.clone(),
            // 不引入新 CommandType 变体（不动 agentx-soul 枚举）：办公能力执行在 office-suite-api。
            handler_kind: "office.suite_api".to_string(),
            command_type: None::<CommandType>,
            tool_id: Some(cap.id.clone()),
            safety_aware: true,
            registered_at: Utc::now(),
        }),
        evidence_requirements,
    }
}

/// 任务 ① 落地：把全套办公能力注册进 agent 能力目录（开机自知）。
///
/// daemon 启动编排调用此函数——之后 `bootstrap.list_capabilities()` 即含全部办公能力，
/// agent 规划时可枚举"我有审批 / HR / 日历 / 文档 / 项目 / 表单 / BI / 邮件 / 开票 / 记账 /
/// 合同 / Forge 任务·代码 能力"。返回注册成功的能力条数。
pub fn register_office_capabilities_into_agent(
    bootstrap: &mut CapabilityBootstrap,
) -> Result<usize, CapabilityError> {
    let registry = build_office_capability_registry()?;
    let base_url = office_suite_api_endpoint();
    let mut count = 0usize;
    for cap in registry.list() {
        bootstrap.register_capability(office_to_descriptor(cap, &base_url))?;
        count += 1;
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_covers_all_office_domains() {
        let reg = build_office_capability_registry().expect("build office registry");
        // 12 个业务域（含 Forge）全有能力·agent 自知边界覆盖。
        for cat in [
            OfficeCapabilityCategory::Approval,
            OfficeCapabilityCategory::Hr,
            OfficeCapabilityCategory::Calendar,
            OfficeCapabilityCategory::Docs,
            OfficeCapabilityCategory::Project,
            OfficeCapabilityCategory::Form,
            OfficeCapabilityCategory::Bi,
            OfficeCapabilityCategory::Mail,
            OfficeCapabilityCategory::Fapiao,
            OfficeCapabilityCategory::Finance,
            OfficeCapabilityCategory::Contract,
            OfficeCapabilityCategory::Forge,
        ] {
            assert!(
                !reg.by_category(cat).is_empty(),
                "office domain {:?} must declare at least one capability",
                cat
            );
        }
    }

    #[test]
    fn bridges_into_agent_capability_catalog() {
        let dir = tempfile::tempdir().unwrap();
        let mut bootstrap = CapabilityBootstrap::new(dir.path().to_path_buf());
        let n = register_office_capabilities_into_agent(&mut bootstrap).expect("bridge office caps");
        assert!(n >= 12, "expected at least one cap per domain, got {n}");
        // agent 自知：能力目录里能枚举到办公能力（按 id 前缀 office.*）。
        let caps = bootstrap.list_capabilities();
        assert_eq!(caps.len(), n);
        assert!(caps.iter().any(|c| c.capability_id == "office.approval.submit"));
        assert!(caps.iter().any(|c| c.capability_id.starts_with("office.forge.")));
        // 高风险办公能力（开票 / 记账 / 合同状态）应带审批 + 审计证据要求。
        let issue = caps
            .iter()
            .find(|c| c.capability_id == "office.fapiao.invoice.issue")
            .expect("fapiao issue capability");
        assert!(issue.safety.approval_required);
        assert!(issue
            .evidence_requirements
            .iter()
            .any(|e| e == "audit_evidence"));
        // 调用面：transport 指向 office-suite-api endpoint，handler_kind=office.suite_api。
        let binding = issue.binding.as_ref().unwrap();
        assert_eq!(binding.handler_kind, "office.suite_api");
        assert!(binding.command_type.is_none());
    }
}
