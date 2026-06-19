use kernel_contracts::{PrincipalRef, PrincipalType};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// Principal type variants for unified principal system
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PrincipalKind {
    /// Human users (internal employees, external customers)
    Human,
    /// AI agents (autonomous code executors)
    Agent,
    /// Application services (backend services, microservices)
    App,
    /// Bot accounts (automated scripts, webhooks)
    Bot,
    /// Service accounts (machine-to-machine, system integrations)
    ServiceAccount,
    /// Organization principals（组织身份主体，持权利、被人/agent 绑定）
    Organization,
}

impl From<PrincipalType> for PrincipalKind {
    fn from(pt: PrincipalType) -> Self {
        match pt {
            PrincipalType::Human => PrincipalKind::Human,
            PrincipalType::Agent => PrincipalKind::Agent,
            PrincipalType::App => PrincipalKind::App,
            PrincipalType::Bot => PrincipalKind::Bot,
            PrincipalType::System => PrincipalKind::ServiceAccount,
            PrincipalType::Organization => PrincipalKind::Organization,
        }
    }
}

impl From<PrincipalKind> for PrincipalType {
    fn from(kind: PrincipalKind) -> Self {
        match kind {
            PrincipalKind::Human => PrincipalType::Human,
            PrincipalKind::Agent => PrincipalType::Agent,
            PrincipalKind::App => PrincipalType::App,
            PrincipalKind::Bot => PrincipalType::Bot,
            PrincipalKind::ServiceAccount => PrincipalType::System,
            PrincipalKind::Organization => PrincipalType::Organization,
        }
    }
}

/// Unified principal representation that wraps different principal types
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct Principal {
    pub id: String,
    pub kind: PrincipalKind,
    pub display_name: Option<String>,
    pub metadata: serde_json::Value,
}

impl Principal {
    /// Create a new principal with minimal info
    pub fn new(id: impl Into<String>, kind: PrincipalKind) -> Self {
        Self {
            id: id.into(),
            kind,
            display_name: None,
            metadata: serde_json::Value::Null,
        }
    }

    /// Create a human principal
    pub fn human(id: impl Into<String>) -> Self {
        Self::new(id, PrincipalKind::Human)
    }

    /// Create an agent principal
    pub fn agent(id: impl Into<String>) -> Self {
        Self::new(id, PrincipalKind::Agent)
    }

    /// Create an app principal
    pub fn app(id: impl Into<String>) -> Self {
        Self::new(id, PrincipalKind::App)
    }

    /// Create a bot principal
    pub fn bot(id: impl Into<String>) -> Self {
        Self::new(id, PrincipalKind::Bot)
    }

    /// Create a service account principal
    pub fn service_account(id: impl Into<String>) -> Self {
        Self::new(id, PrincipalKind::ServiceAccount)
    }

    /// Convert to PrincipalRef
    pub fn to_ref(&self) -> PrincipalRef {
        PrincipalRef {
            principal_id: self.id.clone(),
            principal_type: self.kind.into(),
        }
    }

    /// Get the principal type string representation
    pub fn kind_str(&self) -> &'static str {
        match self.kind {
            PrincipalKind::Human => "human",
            PrincipalKind::Agent => "agent",
            PrincipalKind::App => "app",
            PrincipalKind::Bot => "bot",
            PrincipalKind::ServiceAccount => "service_account",
            PrincipalKind::Organization => "org",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn principal_human_roundtrip() {
        let p = Principal::human("user-123");
        assert_eq!(p.id, "user-123");
        assert_eq!(p.kind, PrincipalKind::Human);
        assert_eq!(p.kind_str(), "human");
    }

    #[test]
    fn principal_agent_roundtrip() {
        let p = Principal::agent("agent-456");
        assert_eq!(p.id, "agent-456");
        assert_eq!(p.kind, PrincipalKind::Agent);
        assert_eq!(p.kind_str(), "agent");
    }

    #[test]
    fn principal_to_ref() {
        let p = Principal::app("app-789");
        let r = p.to_ref();
        assert_eq!(r.principal_id, "app-789");
        assert_eq!(r.principal_type, PrincipalType::App);
    }

    #[test]
    fn principal_kind_from_principal_type() {
        assert_eq!(
            PrincipalKind::from(PrincipalType::Human),
            PrincipalKind::Human
        );
        assert_eq!(
            PrincipalKind::from(PrincipalType::Agent),
            PrincipalKind::Agent
        );
        assert_eq!(PrincipalKind::from(PrincipalType::App), PrincipalKind::App);
        assert_eq!(PrincipalKind::from(PrincipalType::Bot), PrincipalKind::Bot);
        assert_eq!(
            PrincipalKind::from(PrincipalType::System),
            PrincipalKind::ServiceAccount
        );
    }

    #[test]
    fn principal_kind_to_principal_type() {
        assert_eq!(
            PrincipalType::from(PrincipalKind::Human),
            PrincipalType::Human
        );
        assert_eq!(
            PrincipalType::from(PrincipalKind::Agent),
            PrincipalType::Agent
        );
        assert_eq!(PrincipalType::from(PrincipalKind::App), PrincipalType::App);
        assert_eq!(PrincipalType::from(PrincipalKind::Bot), PrincipalType::Bot);
        assert_eq!(
            PrincipalType::from(PrincipalKind::ServiceAccount),
            PrincipalType::System
        );
    }

    #[test]
    fn principal_kind_organization_roundtrip() {
        assert_eq!(PrincipalKind::from(PrincipalType::Organization), PrincipalKind::Organization);
        assert_eq!(PrincipalType::from(PrincipalKind::Organization), PrincipalType::Organization);
        let p = Principal::new("org-1", PrincipalKind::Organization);
        // kind_str() must return "org" (同 principal_id.rs prefix()，全局统一缩写)
        assert_eq!(p.kind_str(), "org");
    }

    #[test]
    fn kind_str_org_matches_principal_id_prefix() {
        // 严重·语义一致性：kind_str() 与 principal_id.rs prefix() 必须返回同一字符串。
        // 两者都应返回 "org"，不得一个返回 "organization"、另一个返回 "org"。
        let p = Principal::new("test", PrincipalKind::Organization);
        assert_eq!(p.kind_str(), "org",
            "kind_str() must return \"org\" to match principal_id.rs prefix()");
    }
}
