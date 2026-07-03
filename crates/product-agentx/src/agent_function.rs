//! Agent 职能类型（B1 协调底座基础词汇）。
//!
//! 与既有两个轴**正交**，不要混淆：
//! - [`crate::registration::AgentRole`] = **权限级别**（Worker/Observer/Admin/Delegate）。
//! - [`crate::persona::AgentPersona::role`] = **自由文本人设角色**（如 "工程助理"，喂 LLM 提示）。
//! - `AgentFunction`（本模块）= **强类型职能**（客服/财务/HR…），用于：
//!   ① 一个 daemon 内多职能 agent 进程的身份与多实例区分（B1）；
//!   ② 职能 → 能力包映射（B5）；③ Forge 主动调度按职能路由任务（B1）。
//!
//! 一个财务 agent 可以是 Worker 也可以是 Admin 权限——职能与权限是两件事，故分两个轴。

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// Agent 职能类型（一人公司操作系统的「职能 AI 员工」工种）。
///
/// C-2：派生 `JsonSchema` + `ToSchema` 以便作为 `OrgBinding.function` 字段类型
/// （OrgBinding 自身派生这两者，字段类型必须 also-derive）。
/// B-1：派生 `Hash` 以便作为 `HashSet<AgentFunction>` 元素（FleetRoster.functions_offered）。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AgentFunction {
    /// 运营 — 项目/任务自驱推进、团队总调度。
    Operations,
    /// 财务 — 记账/开票/报税/排付款（不动钱·只做文书·人工点头）。
    Finance,
    /// 客服 — 咨询应答/工单受理/客户跟进。
    CustomerService,
    /// 营销 — 内容/社媒/获客线索。
    Marketing,
    /// 行政 — 日程/文档/审批/杂事。
    Administration,
    /// 招聘 — 筛简历/约面试/跟进候选人。
    Recruiting,
    /// 通用助理（默认·未声明职能时）。
    General,
    /// 自定义职能（用户自定义工种·携带名称）。
    Custom(String),
}

impl Default for AgentFunction {
    fn default() -> Self {
        AgentFunction::General
    }
}

impl AgentFunction {
    /// 稳定职能码（snake_case·线格式/调度路由/能力包键的稳定标识·不随显示语言变）。
    /// 自定义职能返回 `custom:<名称规范化>`。
    pub fn code(&self) -> String {
        match self {
            AgentFunction::Operations => "operations".to_string(),
            AgentFunction::Finance => "finance".to_string(),
            AgentFunction::CustomerService => "customer_service".to_string(),
            AgentFunction::Marketing => "marketing".to_string(),
            AgentFunction::Administration => "administration".to_string(),
            AgentFunction::Recruiting => "recruiting".to_string(),
            AgentFunction::General => "general".to_string(),
            AgentFunction::Custom(name) => format!("custom:{}", normalize_custom(name)),
        }
    }

    /// 中文显示名（UI/日志友好）。
    pub fn display_zh(&self) -> String {
        match self {
            AgentFunction::Operations => "运营".to_string(),
            AgentFunction::Finance => "财务".to_string(),
            AgentFunction::CustomerService => "客服".to_string(),
            AgentFunction::Marketing => "营销".to_string(),
            AgentFunction::Administration => "行政".to_string(),
            AgentFunction::Recruiting => "招聘".to_string(),
            AgentFunction::General => "通用助理".to_string(),
            AgentFunction::Custom(name) => name.trim().to_string(),
        }
    }

    /// 大小写不敏感解析（认中文名、英文 code、英文别名）。未知非空值落 `Custom`，空值落 `General`。
    pub fn from_str_ci(value: &str) -> Self {
        let v = value.trim();
        if v.is_empty() {
            return AgentFunction::General;
        }
        match v.to_ascii_lowercase().as_str() {
            "operations" | "ops" | "运营" => AgentFunction::Operations,
            "finance" | "财务" | "记账" => AgentFunction::Finance,
            "customer_service" | "customer-service" | "cs" | "support" | "客服" => {
                AgentFunction::CustomerService
            }
            "marketing" | "营销" | "市场" => AgentFunction::Marketing,
            "administration" | "admin_func" | "行政" => AgentFunction::Administration,
            "recruiting" | "recruitment" | "hr" | "招聘" => AgentFunction::Recruiting,
            "general" | "通用" | "通用助理" | "助理" => AgentFunction::General,
            _ => {
                // custom:xxx 前缀剥离；否则整串作自定义职能名。
                let name = v.strip_prefix("custom:").unwrap_or(v);
                AgentFunction::Custom(name.trim().to_string())
            }
        }
    }

    /// 是否为内建职能（非自定义）。
    pub fn is_builtin(&self) -> bool {
        !matches!(self, AgentFunction::Custom(_))
    }

    /// 全部内建职能（建团队/UI 列举用·不含 General 与 Custom）。
    pub fn builtin_workforce() -> Vec<AgentFunction> {
        vec![
            AgentFunction::Operations,
            AgentFunction::Finance,
            AgentFunction::CustomerService,
            AgentFunction::Marketing,
            AgentFunction::Administration,
            AgentFunction::Recruiting,
        ]
    }
}

/// 自定义职能名规范化为稳定码片段（小写·非字母数字→下划线·折叠连续下划线）。
fn normalize_custom(name: &str) -> String {
    let mut out = String::new();
    let mut prev_us = false;
    for ch in name.trim().to_ascii_lowercase().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
            prev_us = false;
        } else if !prev_us {
            out.push('_');
            prev_us = true;
        }
    }
    out.trim_matches('_').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_is_stable_snake_case() {
        assert_eq!(AgentFunction::Finance.code(), "finance");
        assert_eq!(AgentFunction::CustomerService.code(), "customer_service");
        assert_eq!(AgentFunction::default().code(), "general");
    }

    #[test]
    fn parse_recognizes_zh_en_aliases() {
        assert_eq!(AgentFunction::from_str_ci("财务"), AgentFunction::Finance);
        assert_eq!(AgentFunction::from_str_ci("HR"), AgentFunction::Recruiting);
        assert_eq!(AgentFunction::from_str_ci("Support"), AgentFunction::CustomerService);
        assert_eq!(AgentFunction::from_str_ci("  "), AgentFunction::General);
    }

    #[test]
    fn unknown_value_becomes_custom() {
        let f = AgentFunction::from_str_ci("法务顾问 X");
        assert!(matches!(f, AgentFunction::Custom(_)));
        assert!(!f.is_builtin());
        // custom code 规范化稳定
        assert_eq!(AgentFunction::from_str_ci("Legal Ops").code(), "custom:legal_ops");
    }

    #[test]
    fn custom_prefix_is_stripped_on_parse() {
        assert_eq!(
            AgentFunction::from_str_ci("custom:数据分析"),
            AgentFunction::Custom("数据分析".to_string())
        );
    }

    #[test]
    fn serde_roundtrip_builtin() {
        let f = AgentFunction::Marketing;
        let j = serde_json::to_string(&f).unwrap();
        assert_eq!(j, "\"marketing\"");
        let back: AgentFunction = serde_json::from_str(&j).unwrap();
        assert_eq!(back, f);
    }

    #[test]
    fn builtin_workforce_six_functions() {
        let w = AgentFunction::builtin_workforce();
        assert_eq!(w.len(), 6);
        assert!(w.iter().all(|f| f.is_builtin()));
        assert!(!w.contains(&AgentFunction::General));
    }
}
