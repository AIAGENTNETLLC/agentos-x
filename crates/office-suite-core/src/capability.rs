//! 办公能力注册骨架。
//!
//! 让 agent **自知**自己拥有哪些办公能力（审批/HR/日历/文档/项目/表单/财税/记账/Forge…）。
//! 对齐 product-agentx `capability.rs` 的"agent 自知"理念：办公能力是 agent 可调用的动作集，
//! 注册后 agent 可在规划时枚举、自知边界。
//!
//! 本批次只建注册表 + 描述符骨架；具体能力的 handler / 安全门 / 调用执行是后续批次的事。

use std::collections::BTreeMap;
use thiserror::Error;

/// 办公能力分类（按业务域·对齐施工方案 §1 模块盘点）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum OfficeCapabilityCategory {
    /// 审批（多步 / 模板 / 幂等）。
    Approval,
    /// HR（部门 / 员工 / 考勤 / 请假）。
    Hr,
    /// 招聘（职位 / 候选人 / 面试 / offer / 录用转入职）。
    Recruiting,
    /// 客服（工单 / 客户档案 / 满意度 / SLA·知识库复用 docs）。
    CustomerService,
    /// 统一资产库（文件 / 设备 / 许可证 / 凭证引用登记检索）。
    Asset,
    /// 日历会议（会议室冲突 / 纪要）。
    Calendar,
    /// 文档知识库。
    Docs,
    /// 项目 / OKR / 绩效。
    Project,
    /// 表单 / 低代码。
    Form,
    /// 财税（开票 / 收票 / 红冲）。
    Fapiao,
    /// 财务 / 记账。
    Finance,
    /// 合同。
    Contract,
    /// BI / 报表（数据集 / 指标聚合 / 仪表板 / 公告）。
    Bi,
    /// 邮件（消费 MAIL 契约发审批通知 / 会议邀请 / 系统通知 + 查邮箱·薄客户端不重造邮件语义）。
    Mail,
    /// 治理审计（审计事件 / 合规记录 / 治理策略·EOS 退役后重裁·device/fleet 已砸）。
    Governance,
    /// 组织成员（最小成员名册·人和 agent 平等·credentials 归树根·不持）。
    Org,
    /// Forge 任务 / 代码 / 文档。
    Forge,
}

impl OfficeCapabilityCategory {
    /// 稳定 snake_case 名（写审计 / 注册 key 用，改名会断链）。
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Approval => "approval",
            Self::Hr => "hr",
            Self::Recruiting => "recruiting",
            Self::CustomerService => "customerservice",
            Self::Asset => "asset",
            Self::Calendar => "calendar",
            Self::Docs => "docs",
            Self::Project => "project",
            Self::Form => "form",
            Self::Fapiao => "fapiao",
            Self::Finance => "finance",
            Self::Contract => "contract",
            Self::Bi => "bi",
            Self::Mail => "mail",
            Self::Governance => "governance",
            Self::Org => "org",
            Self::Forge => "forge",
        }
    }
}

/// 单条办公能力描述符（agent 自知用）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfficeCapability {
    /// 全局唯一能力 id（如 `office.approval.submit`）。
    pub id: String,
    /// 业务分类。
    pub category: OfficeCapabilityCategory,
    /// 人类可读描述（中文·agent 规划时展示）。
    pub description: String,
    /// 是否需要审批门（高风险动作·如财税开票·后续批次接安全门）。
    pub approval_required: bool,
    /// 是否免费能力面（标记用 · L0 全开后不再用于 gating）。
    ///
    /// **L0 全开（2026-08-04）**：dispatch 门已移除 gating 阻断——所有注册能力均放行，
    /// `free_tier` 不再决定是否可用。此字段保留作元数据标记（标识数据导出类能力），
    /// 供未来恢复 L1 分档时复用。
    ///
    /// 历史语义（L1 分档时期）：`true` = 不受 gating 门限制，任何付费状态可调用。
    pub free_tier: bool,
}

impl OfficeCapability {
    /// 构造一条能力描述符。
    pub fn new(
        id: impl Into<String>,
        category: OfficeCapabilityCategory,
        description: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            category,
            description: description.into(),
            approval_required: false,
            free_tier: false,
        }
    }

    /// 标记为需要审批门（链式）。
    pub fn with_approval_required(mut self) -> Self {
        self.approval_required = true;
        self
    }

    /// 标记为免费能力面（链式 · P1：数据导出免费化）。
    ///
    /// 标记后此能力不受 gating 门限制，未付费也能调用。
    pub fn with_free_tier(mut self) -> Self {
        self.free_tier = true;
        self
    }
}

/// 能力注册错误。
#[derive(Debug, Error)]
pub enum OfficeCapabilityError {
    #[error("capability id already registered: {0}")]
    DuplicateId(String),
    #[error("capability id must not be empty")]
    EmptyId,
}

/// 办公能力注册表。agent 启动时各 office-* 模块向此表注册自己的能力，
/// agent 即可枚举自知（list / by_category）。
#[derive(Debug, Default)]
pub struct OfficeCapabilityRegistry {
    by_id: BTreeMap<String, OfficeCapability>,
}

impl OfficeCapabilityRegistry {
    /// 新建空注册表。
    pub fn new() -> Self {
        Self::default()
    }

    /// 注册一条能力（id 必须非空且唯一）。
    pub fn register(&mut self, cap: OfficeCapability) -> Result<(), OfficeCapabilityError> {
        if cap.id.trim().is_empty() {
            return Err(OfficeCapabilityError::EmptyId);
        }
        if self.by_id.contains_key(&cap.id) {
            return Err(OfficeCapabilityError::DuplicateId(cap.id));
        }
        self.by_id.insert(cap.id.clone(), cap);
        Ok(())
    }

    /// 枚举全部已注册能力（agent 自知用·按 id 排序稳定）。
    pub fn list(&self) -> Vec<&OfficeCapability> {
        self.by_id.values().collect()
    }

    /// 按分类筛选能力。
    pub fn by_category(&self, category: OfficeCapabilityCategory) -> Vec<&OfficeCapability> {
        self.by_id
            .values()
            .filter(|c| c.category == category)
            .collect()
    }

    /// 按 id 取能力。
    pub fn get(&self, id: &str) -> Option<&OfficeCapability> {
        self.by_id.get(id)
    }

    /// 已注册能力数量。
    pub fn len(&self) -> usize {
        self.by_id.len()
    }

    /// 是否为空。
    pub fn is_empty(&self) -> bool {
        self.by_id.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn register_and_enumerate() {
        let mut reg = OfficeCapabilityRegistry::new();
        assert!(reg.is_empty());
        reg.register(OfficeCapability::new(
            "office.approval.submit",
            OfficeCapabilityCategory::Approval,
            "提交一条审批流程",
        ))
        .unwrap();
        reg.register(
            OfficeCapability::new(
                "office.fapiao.issue",
                OfficeCapabilityCategory::Fapiao,
                "开具发票",
            )
            .with_approval_required(),
        )
        .unwrap();
        assert_eq!(reg.len(), 2);
        // agent 自知：枚举返回稳定按 id 排序
        let ids: Vec<&str> = reg.list().iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, vec!["office.approval.submit", "office.fapiao.issue"]);
        // 高风险能力标记
        assert!(reg.get("office.fapiao.issue").unwrap().approval_required);
        assert!(!reg.get("office.approval.submit").unwrap().approval_required);
    }

    #[test]
    fn register_rejects_duplicate_and_empty() {
        let mut reg = OfficeCapabilityRegistry::new();
        reg.register(OfficeCapability::new(
            "office.hr.leave",
            OfficeCapabilityCategory::Hr,
            "请假申请",
        ))
        .unwrap();
        let dup = reg
            .register(OfficeCapability::new(
                "office.hr.leave",
                OfficeCapabilityCategory::Hr,
                "重复",
            ))
            .unwrap_err();
        assert!(matches!(dup, OfficeCapabilityError::DuplicateId(_)));
        let empty = reg
            .register(OfficeCapability::new(
                "  ",
                OfficeCapabilityCategory::Hr,
                "空 id",
            ))
            .unwrap_err();
        assert!(matches!(empty, OfficeCapabilityError::EmptyId));
    }

    #[test]
    fn by_category_filters() {
        let mut reg = OfficeCapabilityRegistry::new();
        reg.register(OfficeCapability::new(
            "office.hr.leave",
            OfficeCapabilityCategory::Hr,
            "请假",
        ))
        .unwrap();
        reg.register(OfficeCapability::new(
            "office.hr.attendance",
            OfficeCapabilityCategory::Hr,
            "考勤",
        ))
        .unwrap();
        reg.register(OfficeCapability::new(
            "office.docs.create",
            OfficeCapabilityCategory::Docs,
            "新建文档",
        ))
        .unwrap();
        assert_eq!(reg.by_category(OfficeCapabilityCategory::Hr).len(), 2);
        assert_eq!(reg.by_category(OfficeCapabilityCategory::Docs).len(), 1);
        assert_eq!(OfficeCapabilityCategory::Fapiao.as_str(), "fapiao");
    }

    #[test]
    fn free_tier_flag_default_false_and_chain_setter() {
        // 默认 free_tier=false（付费能力）
        let cap = OfficeCapability::new(
            "office.approval.submit",
            OfficeCapabilityCategory::Approval,
            "提交审批",
        );
        assert!(!cap.free_tier, "默认 free_tier 必须为 false");

        // 链式标记为免费能力面（数据导出）
        let export_cap = OfficeCapability::new(
            "office.export.invoices",
            OfficeCapabilityCategory::Finance,
            "导出发票数据",
        )
        .with_free_tier();
        assert!(
            export_cap.free_tier,
            "with_free_tier 后 free_tier 必须为 true"
        );
        assert!(
            !export_cap.approval_required,
            "free_tier 与 approval_required 独立"
        );
    }
}
