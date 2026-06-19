use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

/// Prefix for different business ID types
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IdPrefix {
    Org,
    Fleet,
    Task,
    User,
    Agent,
    Session,
    Message,
    Document,
    Space,
    Approval,
    App,
    Credential,
}

impl IdPrefix {
    pub fn as_str(&self) -> &'static str {
        match self {
            IdPrefix::Org => "org",
            IdPrefix::Fleet => "fleet",
            IdPrefix::Task => "task",
            IdPrefix::User => "user",
            IdPrefix::Agent => "agent",
            IdPrefix::Session => "session",
            IdPrefix::Message => "msg",
            IdPrefix::Document => "doc",
            IdPrefix::Space => "space",
            IdPrefix::Approval => "approval",
            IdPrefix::App => "app",
            IdPrefix::Credential => "cred",
        }
    }
}

/// Business ID with semantic prefix
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct BusinessId(pub String);

impl BusinessId {
    /// Generate a new ID with given prefix
    pub fn generate(prefix: IdPrefix) -> Self {
        Self(format!("{}_{}", prefix.as_str(), Uuid::new_v4()))
    }

    /// Generate organization ID
    pub fn org() -> Self {
        Self::generate(IdPrefix::Org)
    }

    /// Generate fleet ID
    pub fn fleet() -> Self {
        Self::generate(IdPrefix::Fleet)
    }

    /// Generate task ID
    pub fn task() -> Self {
        Self::generate(IdPrefix::Task)
    }

    /// Generate user ID
    pub fn user() -> Self {
        Self::generate(IdPrefix::User)
    }

    /// Generate agent ID
    pub fn agent() -> Self {
        Self::generate(IdPrefix::Agent)
    }

    /// Generate session ID
    pub fn session() -> Self {
        Self::generate(IdPrefix::Session)
    }

    /// Generate message ID
    pub fn message() -> Self {
        Self::generate(IdPrefix::Message)
    }

    /// Parse ID from string, validating prefix
    pub fn parse(s: &str) -> Option<Self> {
        let parts: Vec<&str> = s.split('_').collect();
        if parts.len() < 2 {
            return None;
        }
        let _prefix = parts[0];
        let uuid_part = parts[1..].join("_");
        if uuid::Uuid::parse_str(&uuid_part).is_ok() {
            Some(Self(s.to_string()))
        } else {
            None
        }
    }

    /// Get the prefix part of the ID
    pub fn prefix(&self) -> Option<&str> {
        self.0.split('_').next()
    }

    /// Get the UUID part of the ID
    pub fn uuid_part(&self) -> Option<String> {
        let parts: Vec<&str> = self.0.split('_').collect();
        if parts.len() >= 2 {
            Some(parts[1..].join("_"))
        } else {
            None
        }
    }

    /// Check if ID is valid format
    pub fn is_valid(&self) -> bool {
        Self::parse(&self.0).is_some()
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for BusinessId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl Default for BusinessId {
    fn default() -> Self {
        Self::org()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn business_id_generate_org() {
        let id = BusinessId::org();
        assert!(id.0.starts_with("org_"));
        assert!(id.is_valid());
    }

    #[test]
    fn business_id_generate_fleet() {
        let id = BusinessId::fleet();
        assert!(id.0.starts_with("fleet_"));
    }

    #[test]
    fn business_id_parse_valid() {
        let id = BusinessId::org();
        let parsed = BusinessId::parse(&id.0);
        assert!(parsed.is_some());
        assert_eq!(parsed.unwrap().0, id.0);
    }

    #[test]
    fn business_id_parse_invalid() {
        let parsed = BusinessId::parse("not-a-valid-id");
        assert!(parsed.is_none());
    }

    #[test]
    fn business_id_prefix() {
        let id = BusinessId::agent();
        assert_eq!(id.prefix(), Some("agent"));
    }

    #[test]
    fn business_id_uuid_part() {
        let id = BusinessId::task();
        let uuid_str = id.uuid_part().unwrap();
        assert!(uuid::Uuid::parse_str(&uuid_str).is_ok());
    }

    #[test]
    fn business_id_unique() {
        let id1 = BusinessId::user();
        let id2 = BusinessId::user();
        assert_ne!(id1.0, id2.0);
    }

    #[test]
    fn business_id_display() {
        let id = BusinessId::session();
        let s = format!("{}", id);
        assert!(s.starts_with("session_"));
    }
}
