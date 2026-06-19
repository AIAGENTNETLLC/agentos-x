//! capability-registry — share 骨架 ①：能力目录 / 注册（备案不审批）。
//!
//! 形状权威：`横切共享平台/文档/SHARE_PRODUCT_DEFINITION_AND_BOUNDARY.md §1.2` +
//! `SHARE_REBUILD_SKELETON_2026_06_07.md §3①`。
//!
//! share = 统一能力接口层：每个产品的 API 按**四象限**（工具 tool / 资源 resource /
//! 能力 capability / 事件 event）统一建模。本 crate 是这些能力接口的**注册表/市场**：
//! 任何参与者（产品/agent/连接器/外部服务）**声明**其能力 → 即被发现、调用、交易、组装。
//!
//! 边界铁律（[[reference_share_is_capability_interface_layer]]）：
//! - **备案不审批**：自由贸易港境内关外，登记即可流通；越关（身份/计费/权利）才找树根海关。
//! - **位置透明**：record 不绑死「在哪/什么协议」；`bindings` 声明多绑定（HTTP/MCP/总线/webhook），
//!   绑定层吃掉位置，registry 只持能力接口契约本身。
//! - **不复制业务**：record 是**声明/视图**（schema + policy + 委托指针），执行委托回产品
//!   （`ExecutionDelegation`，类比 agent-capability 的 `DELEGATED_TO_<PRODUCT>_API`）。registry
//!   绝不在 share 侧执行、缓存业务状态、重实现产品逻辑。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// 活供给池（live supply index）：声明目录 → 被回路读写的世界状态（器官⑤供给登记）。
pub mod supply;
pub use supply::{SupplyIndex, SupplyInstance};

/// 四象限：share §1.2 的能力接口分类。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CapabilityKind {
    /// 可调用能力 + 入参/出参 schema（动作/写）。
    Tool,
    /// 可寻址、可读、可查询的数据（读）。
    Resource,
    /// 声明出来、可被发现、policy 门控的抽象能力。
    Capability,
    /// 产品已确认的过去式事实，经总线绑定广播。
    Event,
}

/// 一个能力可暴露的多种传输绑定（同一能力模型，多绑定；消费方说哪个都行）。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "transport", rename_all = "snake_case")]
pub enum Binding {
    /// HTTP 绑定（给产品/服务调）：method + 路径模板。
    Http { method: String, path: String },
    /// MCP 绑定（给 agent 调）：JSON-RPC tool/resource 名。
    Mcp { name: String },
    /// 总线绑定（事实/事件广播）：Kafka topic（canonical = 事件码首段）。
    Bus { topic: String },
    /// 入站 webhook 绑定（如支付履约入口）。
    Webhook { path: String },
}

/// 执行委托：share 不执行业务，声明执行落在哪个产品的哪个绑定。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionDelegation {
    /// 目标产品（owner）：eos / ecc / agentx / mail / im …。
    pub product: String,
    /// 委托指针（人读 + 机器可路由），如 `POST /api/v1/agentx/runtimes`。
    pub target: String,
}

/// 能力计价（备案信息，不在此结算；结算走 settlement + kernel-payment）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Pricing {
    /// `free` / `metered` / `fixed` / `quote`。
    pub model: String,
    /// 人读说明（如 "0.01 USD / call"）；权威计价由产品/连接器返回。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// 能力健康（discovery 排序 / broker 路由参考）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Health {
    Healthy,
    Degraded,
    Down,
    /// 仅声明、provider 未上线（默认）。
    Declared,
}

impl Default for Health {
    fn default() -> Self {
        Health::Declared
    }
}

/// 一条能力记录 = share 能力接口契约的注册条目。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapabilityRecord {
    /// 全局能力 id，如 `eos.org.create` / `ecc.order.create` / `mail.outbound.requested`。
    pub id: String,
    pub kind: CapabilityKind,
    /// provider = 声明并拥有该能力的产品/连接器。
    pub provider: String,
    /// 一句话语义。
    pub summary: String,
    /// 入参 JSON Schema（tool/resource query）；event/capability 可空。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_schema: Option<serde_json::Value>,
    /// 出参 JSON Schema。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_schema: Option<serde_json::Value>,
    /// policy 门控的 capability_id（kernel-policy）；越关裁决在产品侧/树根，registry 只登记。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy_capability_id: Option<String>,
    /// 多传输绑定。
    #[serde(default)]
    pub bindings: Vec<Binding>,
    /// 执行委托（tool/resource）；event 类无（总线广播）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delegation: Option<ExecutionDelegation>,
    #[serde(default)]
    pub pricing: Pricing,
    #[serde(default)]
    pub health: Health,
}

impl CapabilityRecord {
    /// 最小构造：id + kind + provider + summary，其余默认。
    pub fn new(
        id: impl Into<String>,
        kind: CapabilityKind,
        provider: impl Into<String>,
        summary: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            kind,
            provider: provider.into(),
            summary: summary.into(),
            input_schema: None,
            output_schema: None,
            policy_capability_id: None,
            bindings: Vec::new(),
            delegation: None,
            pricing: Pricing::default(),
            health: Health::default(),
        }
    }

    pub fn with_binding(mut self, binding: Binding) -> Self {
        self.bindings.push(binding);
        self
    }

    pub fn with_delegation(mut self, product: impl Into<String>, target: impl Into<String>) -> Self {
        self.delegation = Some(ExecutionDelegation {
            product: product.into(),
            target: target.into(),
        });
        self
    }

    pub fn with_policy(mut self, capability_id: impl Into<String>) -> Self {
        self.policy_capability_id = Some(capability_id.into());
        self
    }
}

/// 一个产品/连接器把自己的能力声明**推**进 registry（pull 模型由 registry 侧驱动调用）。
///
/// AX 对接要求 ①：registry 侧载入 `agent-capability/src/<product>/` 的静态声明，
/// 不要求产品启动时主动 HTTP 注册（启动顺序解耦）。各产品实现本 trait 返回其能力清单。
pub trait CapabilityProvider {
    /// provider 标识（eos/ecc/agentx/mail/im…）。
    fn provider_id(&self) -> &str;
    /// 该 provider 声明的全部能力。
    fn declare(&self) -> Vec<CapabilityRecord>;
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum RegistryError {
    #[error("capability id already registered: {0}")]
    Duplicate(String),
    #[error("capability id has wrong provider prefix: id={id} provider={provider}")]
    PrefixMismatch { id: String, provider: String },
}

/// 能力目录：备案表 + 索引。
#[derive(Debug, Clone, Default)]
pub struct CapabilityRegistry {
    records: BTreeMap<String, CapabilityRecord>,
}

impl CapabilityRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// 登记一条能力（备案不审批；仅校验 id 唯一 + id 以 provider 前缀打头，防冒名）。
    pub fn register(&mut self, record: CapabilityRecord) -> Result<(), RegistryError> {
        let expected_prefix = format!("{}.", record.provider);
        if !record.id.starts_with(&expected_prefix) {
            return Err(RegistryError::PrefixMismatch {
                id: record.id.clone(),
                provider: record.provider.clone(),
            });
        }
        if self.records.contains_key(&record.id) {
            return Err(RegistryError::Duplicate(record.id.clone()));
        }
        self.records.insert(record.id.clone(), record);
        Ok(())
    }

    /// 拉取一个 provider 的全部声明入册（pull 模型）。遇重复/前缀错即停并返错。
    pub fn load_provider(&mut self, provider: &dyn CapabilityProvider) -> Result<usize, RegistryError> {
        let records = provider.declare();
        let count = records.len();
        for record in records {
            self.register(record)?;
        }
        Ok(count)
    }

    pub fn get(&self, id: &str) -> Option<&CapabilityRecord> {
        self.records.get(id)
    }

    pub fn len(&self) -> usize {
        self.records.len()
    }

    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// 全部能力（id 升序）。
    pub fn list(&self) -> impl Iterator<Item = &CapabilityRecord> {
        self.records.values()
    }

    /// 按 provider 过滤。
    pub fn by_provider<'a>(&'a self, provider: &'a str) -> impl Iterator<Item = &'a CapabilityRecord> {
        self.records.values().filter(move |r| r.provider == provider)
    }

    /// 按象限过滤。
    pub fn by_kind(&self, kind: CapabilityKind) -> impl Iterator<Item = &CapabilityRecord> {
        self.records.values().filter(move |r| r.kind == kind)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(id: &str, provider: &str, kind: CapabilityKind) -> CapabilityRecord {
        CapabilityRecord::new(id, kind, provider, "test")
    }

    #[test]
    fn register_and_lookup() {
        let mut reg = CapabilityRegistry::new();
        reg.register(rec("eos.org.create", "eos", CapabilityKind::Tool))
            .unwrap();
        assert_eq!(reg.len(), 1);
        assert_eq!(reg.get("eos.org.create").unwrap().provider, "eos");
        assert!(reg.get("eos.unknown").is_none());
    }

    #[test]
    fn rejects_duplicate() {
        let mut reg = CapabilityRegistry::new();
        reg.register(rec("ecc.order.create", "ecc", CapabilityKind::Tool))
            .unwrap();
        let err = reg
            .register(rec("ecc.order.create", "ecc", CapabilityKind::Tool))
            .unwrap_err();
        assert_eq!(err, RegistryError::Duplicate("ecc.order.create".into()));
    }

    #[test]
    fn rejects_prefix_mismatch_anti_impersonation() {
        // ecc 不能注册 id 以 eos. 打头的能力（防冒名占坑）。
        let mut reg = CapabilityRegistry::new();
        let err = reg
            .register(rec("eos.org.create", "ecc", CapabilityKind::Tool))
            .unwrap_err();
        assert!(matches!(err, RegistryError::PrefixMismatch { .. }));
    }

    #[test]
    fn pull_load_provider() {
        struct EosProvider;
        impl CapabilityProvider for EosProvider {
            fn provider_id(&self) -> &str {
                "eos"
            }
            fn declare(&self) -> Vec<CapabilityRecord> {
                vec![
                    rec("eos.org.create", "eos", CapabilityKind::Tool),
                    rec("eos.org", "eos", CapabilityKind::Resource),
                    rec("eos.org.member_added", "eos", CapabilityKind::Event),
                ]
            }
        }
        let mut reg = CapabilityRegistry::new();
        let n = reg.load_provider(&EosProvider).unwrap();
        assert_eq!(n, 3);
        assert_eq!(reg.by_provider("eos").count(), 3);
        assert_eq!(reg.by_kind(CapabilityKind::Tool).count(), 1);
        assert_eq!(reg.by_kind(CapabilityKind::Event).count(), 1);
    }

    #[test]
    fn record_builder_and_serde() {
        let r = CapabilityRecord::new(
            "agentx.runtime.register",
            CapabilityKind::Tool,
            "agentx",
            "注册 AgentX 运行时",
        )
        .with_policy("agentx.fleet.deployment.install")
        .with_binding(Binding::Http {
            method: "POST".into(),
            path: "/api/v1/agentx/runtimes".into(),
        })
        .with_binding(Binding::Mcp {
            name: "agentx.runtime.register".into(),
        })
        .with_delegation("agentx", "POST /api/v1/agentx/runtimes");
        let json = serde_json::to_string(&r).unwrap();
        let back: CapabilityRecord = serde_json::from_str(&json).unwrap();
        assert_eq!(back, r);
        assert_eq!(back.bindings.len(), 2);
        assert_eq!(back.delegation.unwrap().product, "agentx");
    }
}
