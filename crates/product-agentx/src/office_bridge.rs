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
use crate::capability_registry::{
    CapabilityDescriptor as SearchCapabilityDescriptor, CapabilityPermission, CapabilityRegistry,
    CapabilitySource as SearchCapabilitySource,
};
use crate::command::{ActionClass, SafetyLevel};
use crate::command::CommandType;
use crate::manifest::RuntimeProfileMetadata;
use crate::capability::CapabilitySafetyDeclaration;
use crate::agent_function::AgentFunction;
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
    office_recruiting::register_recruiting_capabilities(&mut reg).map_err(map_err)?;
    office_customerservice::register_customerservice_capabilities(&mut reg).map_err(map_err)?;
    office_asset::register_asset_capabilities(&mut reg).map_err(map_err)?;
    office_governance::register_governance_capabilities(&mut reg).map_err(map_err)?;
    office_org::register_org_capabilities(&mut reg).map_err(map_err)?;
    office_mailbox::register_mailbox_capabilities(&mut reg).map_err(map_err)?;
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

// ───────────────────────────────────────────────────────────────────────────
// B3/B4：办公能力 → 可检索能力注册表（capability_registry）
//
// 与上面的 `register_office_capabilities_into_agent`（旧 CapabilityBootstrap·让 agent
// **枚举自知** binding/safety 重描述符）正交：这里把办公能力翻译成 `capability_registry`
// 的**富检索描述符**（说明书/技能卡·source=Office），让职能 agent **按任务检索发现**
// 办公能力（设计文档 §4.4「按任务检索」+ §4.3「职能 → 能力包」）。
// ───────────────────────────────────────────────────────────────────────────

/// office 能力分类 → 适用职能（设计文档 §4.3「职能 → 能力包」）。
///
/// 空 Vec = **通用**（对所有职能可见·见 [`SearchCapabilityDescriptor::visible_to`]）——
/// 文档/表单/邮件/Forge 任务·代码跨职能，故留空（绝不用 `vec![General]`：那只对 General
/// 职能可见，反而把通用能力关进单一职能）。
fn office_category_functions(cat: OfficeCapabilityCategory) -> Vec<AgentFunction> {
    use OfficeCapabilityCategory as C;
    match cat {
        C::Approval => vec![AgentFunction::Administration],
        C::Hr => vec![AgentFunction::Recruiting, AgentFunction::Administration],
        C::Recruiting => vec![AgentFunction::Recruiting],
        C::CustomerService => vec![AgentFunction::CustomerService],
        C::Asset => vec![AgentFunction::Administration],
        C::Governance => vec![AgentFunction::Administration],
        C::Org => vec![AgentFunction::Administration],
        C::Mailbox => vec![AgentFunction::Administration],
        C::Calendar => vec![AgentFunction::Administration],
        C::Docs => vec![],
        C::Project => vec![AgentFunction::Operations],
        C::Form => vec![],
        C::Fapiao => vec![AgentFunction::Finance],
        C::Finance => vec![AgentFunction::Finance],
        C::Contract => vec![AgentFunction::Finance, AgentFunction::Administration],
        C::Bi => vec![AgentFunction::Operations, AgentFunction::Finance],
        C::Mail => vec![],
        C::Forge => vec![],
    }
}

/// office 能力分类 → 中文检索关键词（补 english id 之外的中文同义词·助中文按任务检索）。
fn office_category_keyword(cat: OfficeCapabilityCategory) -> &'static str {
    use OfficeCapabilityCategory as C;
    match cat {
        C::Approval => "审批",
        C::Hr => "人力人事",
        C::Recruiting => "招聘职位候选人面试offer",
        C::CustomerService => "客服工单客户满意度sla",
        C::Asset => "资产库设备许可证凭证登记",
        C::Governance => "治理审计合规策略",
        C::Org => "组织成员名册角色",
        C::Mailbox => "邮箱申请审批账号",
        C::Calendar => "日历会议日程",
        C::Docs => "文档知识库",
        C::Project => "项目绩效okr",
        C::Form => "表单",
        C::Fapiao => "发票财税开票",
        C::Finance => "财务记账",
        C::Contract => "合同",
        C::Bi => "报表数据看板",
        C::Mail => "邮件",
        C::Forge => "任务代码",
    }
}

/// office 能力的检索权限级别（注册表元数据·真门仍在执行侧 office-suite-api / 审批门）。
///
/// approval_required → Approval；只读类（查询/列表/汇总/报表）→ Low；其余业务写 → Operator。
fn office_search_permission(cap: &OfficeCapability) -> CapabilityPermission {
    if cap.approval_required {
        return CapabilityPermission::Approval;
    }
    const READ_MARKERS: &[&str] = &[
        "query", "list", "search", "summary", "get", "report", "view", "read", "detail",
    ];
    let lc = cap.id.to_ascii_lowercase();
    if READ_MARKERS.iter().any(|m| lc.contains(m)) {
        CapabilityPermission::Low
    } else {
        CapabilityPermission::Operator
    }
}

/// 把一条 office 能力翻译成**可检索**富能力描述（capability_registry 描述符）。
fn office_to_search_descriptor(cap: &OfficeCapability) -> SearchCapabilityDescriptor {
    // 检索关键词 = id 各 english 片段（去 "office" 前缀）+ 分类 english 名 + 分类中文词。
    let mut keywords: Vec<String> = cap
        .id
        .split('.')
        .filter(|s| !s.is_empty() && *s != "office")
        .map(|s| s.to_string())
        .collect();
    keywords.push(cap.category.as_str().to_string());
    keywords.push(office_category_keyword(cap.category).to_string());
    SearchCapabilityDescriptor {
        functions: office_category_functions(cap.category),
        keywords,
        when_to_use: cap.description.clone(),
        ..SearchCapabilityDescriptor::new(
            &cap.id,
            &cap.id,
            &cap.description,
            SearchCapabilitySource::Office,
            office_search_permission(cap),
        )
    }
}

/// B3/B4 落地：把全套办公能力登记进**可检索能力注册表**，职能 agent 即可按任务检索办公能力。
///
/// 与 [`register_office_capabilities_into_agent`]（旧 Bootstrap·agent 枚举自知）正交互补。
/// 返回**新增**登记数（同 id 覆盖不计·与 [`CapabilityRegistry::register`] 语义一致）。
pub fn register_office_into_search_registry(
    reg: &mut CapabilityRegistry,
) -> Result<usize, CapabilityError> {
    let office_reg = build_office_capability_registry()?;
    let mut count = 0usize;
    for cap in office_reg.list() {
        if reg.register(office_to_search_descriptor(cap)) {
            count += 1;
        }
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
            OfficeCapabilityCategory::Recruiting,
            OfficeCapabilityCategory::CustomerService,
            OfficeCapabilityCategory::Asset,
            OfficeCapabilityCategory::Governance,
            OfficeCapabilityCategory::Org,
            OfficeCapabilityCategory::Mailbox,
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

    #[test]
    fn office_caps_searchable_in_registry() {
        let mut reg = CapabilityRegistry::new();
        let n = register_office_into_search_registry(&mut reg).expect("seed office search registry");
        assert!(n >= 12, "至少每域一条·got {n}");
        assert_eq!(reg.len(), n);
        // 全部来源标 Office。
        assert!(reg.list().iter().all(|c| c.source == SearchCapabilitySource::Office));
        // 按任务检索：中文/english 关键词都能命中办公能力。
        assert!(reg.search("审批").iter().any(|c| c.id.starts_with("office.approval.")));
        assert!(reg.search("发票").iter().any(|c| c.id.starts_with("office.fapiao.")));
        assert!(!reg.search("forge").is_empty());
    }

    #[test]
    fn office_search_permission_and_functions_mapped() {
        let mut reg = CapabilityRegistry::new();
        register_office_into_search_registry(&mut reg).unwrap();
        // 开票=高危→Approval。
        let issue = reg
            .get("office.fapiao.invoice.issue")
            .expect("fapiao issue");
        assert_eq!(issue.permission, CapabilityPermission::Approval);
        // 财税能力归 Finance 职能包；客服职能看不到（除非通用）。
        assert!(issue.functions.contains(&AgentFunction::Finance));
        let cs_ids: Vec<String> = reg
            .for_function(&AgentFunction::CustomerService)
            .iter()
            .map(|c| c.id.clone())
            .collect();
        assert!(
            !cs_ids.contains(&"office.fapiao.invoice.issue".to_string()),
            "财税限财务·客服不应看到开票"
        );
        // 文档/邮件/Forge=通用(functions 空)→任何职能都能检索到。
        let forge_visible_to_cs = reg
            .for_function(&AgentFunction::CustomerService)
            .iter()
            .any(|c| c.id.starts_with("office.forge."));
        assert!(forge_visible_to_cs, "Forge 任务·代码应通用对所有职能可见");
    }

    #[test]
    fn office_search_permission_heuristic() {
        // 只读类→Low；业务写→Operator；approval_required→Approval。
        let q = OfficeCapability::new("office.x.query", OfficeCapabilityCategory::Hr, "查");
        assert_eq!(office_search_permission(&q), CapabilityPermission::Low);
        let w = OfficeCapability::new("office.x.create", OfficeCapabilityCategory::Hr, "建");
        assert_eq!(office_search_permission(&w), CapabilityPermission::Operator);
        let a = OfficeCapability::new("office.x.issue", OfficeCapabilityCategory::Fapiao, "开")
            .with_approval_required();
        assert_eq!(office_search_permission(&a), CapabilityPermission::Approval);
    }
}
