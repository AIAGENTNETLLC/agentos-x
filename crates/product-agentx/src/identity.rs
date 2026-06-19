use agent_runtime::AgentIdentityConstraints;
use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use utoipa::ToSchema;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum IdentityStatus {
    Active,
    Suspended,
    Revoked,
    PendingActivation,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AgentFingerprint {
    pub machine_id: String,
    pub os_type: String,
    pub arch: String,
    pub hostname: String,
    pub generated_at: DateTime<Utc>,
}

impl AgentFingerprint {
    pub fn generate() -> Self {
        Self {
            machine_id: Uuid::new_v4().to_string(),
            os_type: std::env::consts::OS.to_string(),
            arch: std::env::consts::ARCH.to_string(),
            hostname: hostname::get()
                .map(|h| h.to_string_lossy().to_string())
                .unwrap_or_default(),
            generated_at: Utc::now(),
        }
    }

    pub fn to_hash(&self) -> String {
        let mut hasher = Sha256::new();
        hasher.update(self.machine_id.as_bytes());
        hasher.update(self.os_type.as_bytes());
        hasher.update(self.arch.as_bytes());
        hasher.update(self.hostname.as_bytes());
        hex::encode(hasher.finalize())
    }
}

mod hostname {
    pub fn get() -> Result<std::ffi::OsString, ()> {
        Ok(std::env::var("HOSTNAME")
            .unwrap_or_else(|_| "unknown".to_string())
            .into())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AgentInstanceBinding {
    pub account_id: String,
    pub registration_ip: String,
    pub registered_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AgentProductIdentity {
    pub agin: String,
    pub fingerprint: String,
    pub fingerprint_detail: AgentFingerprint,
    pub instance_id: String,
    pub issued_at: DateTime<Utc>,
    pub issuer: String,
    pub status: IdentityStatus,
    pub binding: Option<AgentInstanceBinding>,
    pub constraints: AgentIdentityConstraints,
    pub version: String,
}

impl AgentProductIdentity {
    pub fn new(agent_name: &str, version: &str) -> Self {
        let fingerprint = AgentFingerprint::generate();
        let agin = format!("agin-{}", Uuid::new_v4());
        let instance_id = format!("inst-{}", Uuid::new_v4());
        Self {
            agin,
            fingerprint: fingerprint.to_hash(),
            fingerprint_detail: fingerprint,
            instance_id,
            issued_at: Utc::now(),
            issuer: format!("agentx-{}", agent_name),
            status: IdentityStatus::PendingActivation,
            binding: None,
            constraints: AgentIdentityConstraints {
                max_instances: 1,
                transferable: false,
                replicable: false,
            },
            version: version.to_string(),
        }
    }

    pub fn activate(&mut self) {
        self.status = IdentityStatus::Active;
    }

    pub fn suspend(&mut self) {
        self.status = IdentityStatus::Suspended;
    }

    pub fn revoke(&mut self) {
        self.status = IdentityStatus::Revoked;
    }

    pub fn bind(&mut self, account_id: String, registration_ip: String) {
        self.binding = Some(AgentInstanceBinding {
            account_id,
            registration_ip,
            registered_at: Some(Utc::now()),
        });
        self.status = IdentityStatus::Active;
    }

    pub fn is_active(&self) -> bool {
        self.status == IdentityStatus::Active
    }

    pub fn is_unique_instance(&self) -> bool {
        !self.agin.is_empty() && !self.instance_id.is_empty()
    }

    pub fn verify_fingerprint(&self) -> bool {
        self.fingerprint_detail.to_hash() == self.fingerprint
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct IdentityBootstrapResult {
    pub identity: AgentProductIdentity,
    pub is_new: bool,
    pub previous_agin: Option<String>,
    pub bootstrap_at: DateTime<Utc>,
}

#[derive(Debug, thiserror::Error)]
pub enum IdentityError {
    #[error("identity already activated: {0}")]
    AlreadyActivated(String),
    #[error("identity revoked: {0}")]
    Revoked(String),
    #[error("fingerprint mismatch: expected {expected}, got {actual}")]
    FingerprintMismatch { expected: String, actual: String },
    #[error("instance conflict: {0}")]
    InstanceConflict(String),
    #[error("identity not found: {0}")]
    NotFound(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("serde error: {0}")]
    Serde(#[from] serde_json::Error),
}

pub struct IdentityBootstrap {
    storage_path: std::path::PathBuf,
}

impl IdentityBootstrap {
    pub fn new(storage_path: std::path::PathBuf) -> Self {
        Self { storage_path }
    }

    pub fn bootstrap(
        &self,
        agent_name: &str,
        version: &str,
    ) -> Result<IdentityBootstrapResult, IdentityError> {
        let identity_path = self.storage_path.join("identity.json");
        if identity_path.exists() {
            let data = std::fs::read_to_string(&identity_path)?;
            let existing: AgentProductIdentity = serde_json::from_str(&data)?;
            if existing.is_active() {
                if !existing.verify_fingerprint() {
                    return Err(IdentityError::FingerprintMismatch {
                        expected: existing.fingerprint.clone(),
                        actual: existing.fingerprint_detail.to_hash(),
                    });
                }
                return Ok(IdentityBootstrapResult {
                    identity: existing,
                    is_new: false,
                    previous_agin: None,
                    bootstrap_at: Utc::now(),
                });
            }
            if existing.status == IdentityStatus::Revoked {
                return Err(IdentityError::Revoked(existing.agin));
            }
        }

        let identity = AgentProductIdentity::new(agent_name, version);
        let result = IdentityBootstrapResult {
            previous_agin: None,
            is_new: true,
            identity: identity.clone(),
            bootstrap_at: Utc::now(),
        };

        std::fs::create_dir_all(&self.storage_path)?;
        let data = serde_json::to_string_pretty(&identity)?;
        std::fs::write(&identity_path, data)?;

        Ok(result)
    }

    pub fn load(&self) -> Result<AgentProductIdentity, IdentityError> {
        let identity_path = self.storage_path.join("identity.json");
        if !identity_path.exists() {
            return Err(IdentityError::NotFound(
                self.storage_path.to_string_lossy().to_string(),
            ));
        }
        let data = std::fs::read_to_string(&identity_path)?;
        let identity: AgentProductIdentity = serde_json::from_str(&data)?;
        Ok(identity)
    }

    pub fn save(&self, identity: &AgentProductIdentity) -> Result<(), IdentityError> {
        std::fs::create_dir_all(&self.storage_path)?;
        let data = serde_json::to_string_pretty(identity)?;
        let identity_path = self.storage_path.join("identity.json");
        std::fs::write(&identity_path, data)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_identity_creation() {
        let identity = AgentProductIdentity::new("test-agent", "0.1.0");
        assert!(identity.agin.starts_with("agin-"));
        assert!(identity.instance_id.starts_with("inst-"));
        assert_eq!(identity.status, IdentityStatus::PendingActivation);
        assert!(!identity.is_active());
        assert!(identity.is_unique_instance());
    }

    #[test]
    fn test_identity_activation() {
        let mut identity = AgentProductIdentity::new("test-agent", "0.1.0");
        identity.activate();
        assert_eq!(identity.status, IdentityStatus::Active);
        assert!(identity.is_active());
    }

    #[test]
    fn test_identity_binding() {
        let mut identity = AgentProductIdentity::new("test-agent", "0.1.0");
        identity.bind("account-123".to_string(), "127.0.0.1".to_string());
        assert!(identity.is_active());
        assert!(identity.binding.is_some());
        assert_eq!(identity.binding.as_ref().unwrap().account_id, "account-123");
    }

    #[test]
    fn test_fingerprint_generation() {
        let fp = AgentFingerprint::generate();
        let hash = fp.to_hash();
        assert!(!hash.is_empty());
        assert_eq!(hash.len(), 64);
    }

    #[test]
    fn test_identity_bootstrap_new() {
        let dir = tempfile::tempdir().unwrap();
        let bootstrap = IdentityBootstrap::new(dir.path().to_path_buf());
        let result = bootstrap.bootstrap("test-agent", "0.1.0").unwrap();
        assert!(result.is_new);
        assert!(result.identity.agin.starts_with("agin-"));
    }

    #[test]
    fn test_identity_bootstrap_existing() {
        let dir = tempfile::tempdir().unwrap();
        let bootstrap = IdentityBootstrap::new(dir.path().to_path_buf());
        let result1 = bootstrap.bootstrap("test-agent", "0.1.0").unwrap();
        let mut identity = result1.identity;
        identity.activate();
        bootstrap.save(&identity).unwrap();
        let result2 = bootstrap.bootstrap("test-agent", "0.1.0").unwrap();
        assert!(!result2.is_new);
        assert_eq!(result2.identity.agin, identity.agin);
    }
}
