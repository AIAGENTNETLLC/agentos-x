use crate::manifest::RuntimeProfileMetadata;
pub use agentx_soul::model_access::client::{LlmEndpoint, LlmProtocol};
/// LlmConfig is a type alias for LlmEndpoint — preserves call-site names across crate.
pub type LlmConfig = LlmEndpoint;
use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use utoipa::ToSchema;

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AgentXConfig {
    pub agent_id: String,
    pub agent_name: String,
    pub agin: String,
    pub server_url: String,
    pub storage_path: String,
    pub command_policy: CommandPolicy,
    pub task_poll_interval_ms: u64,
    pub webhook_port: u16,
    pub runtime_mode: RuntimeMode,
    #[serde(default)]
    pub runtime_profile: RuntimeProfileMetadata,
    pub platform_binding: Option<PlatformBinding>,
    #[serde(default)]
    pub entitlement: Option<EntitlementConfig>,
    pub llm: LlmConfig,
    pub distributed_docs: Option<DistributedDocsConfig>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CommandPolicy {
    Autonomous,
    Strict,
    ConfirmFirst,
}

impl Default for CommandPolicy {
    fn default() -> Self {
        Self::Strict
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeMode {
    Standalone,
    PlatformConnected,
    Hybrid,
}

impl Default for RuntimeMode {
    fn default() -> Self {
        Self::Standalone
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct PlatformBinding {
    pub organization_id: String,
    pub fleet_id: Option<String>,
    pub environment: String,
    pub bound_at: DateTime<Utc>,
    pub api_endpoint: String,
    pub credential_ref: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct EntitlementSubject {
    pub organization_id: String,
    pub environment: String,
    pub product_line: String,
    pub fleet_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct EntitlementConfig {
    pub license_id: String,
    pub entitlement_id: String,
    pub deploy_token_ref: String,
    pub subject: EntitlementSubject,
    pub issued_at: DateTime<Utc>,
    pub expires_at: Option<DateTime<Utc>>,
    pub features: Vec<String>,
    pub signature: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum EntitlementFailureKind {
    MissingLicenseId,
    MissingEntitlementId,
    MissingDeployTokenRef,
    MissingOrganizationId,
    MissingEnvironment,
    MissingProductLine,
    Expired,
    MissingRuntimeFeature,
    MissingSignature,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct EntitlementValidationReport {
    pub valid: bool,
    pub failures: Vec<EntitlementFailureKind>,
    pub checked_at: DateTime<Utc>,
}

// LlmConfig = LlmEndpoint (type alias above).
// load_from_sidecar: product layer owns fs; soul's LlmEndpoint only has load_from_json.
// These free functions read sidecar files then call soul APIs.

/// Load `LlmEndpoint` from `<storage_path>/llm.json`. Returns `None` if absent, malformed, or
/// missing required fields (base_url / model).
pub fn llm_endpoint_load_from_sidecar(storage_path: &std::path::Path) -> Option<LlmEndpoint> {
    let data = std::fs::read_to_string(storage_path.join("llm.json")).ok()?;
    LlmEndpoint::load_from_json(&data)
}

/// Load `LlmRoutingConfig` from `<storage_path>/llm_routing.json` (preferred) falling back to
/// `llm.json` migration. Returns `None` if neither is present or parseable.
pub fn llm_routing_load_from_sidecar(
    storage_path: &std::path::Path,
) -> Option<agentx_soul::model_access::routing::LlmRoutingConfig> {
    let routing_json = std::fs::read_to_string(storage_path.join("llm_routing.json")).ok();
    let endpoint_json = std::fs::read_to_string(storage_path.join("llm.json")).ok();
    agentx_soul::model_access::routing::LlmRoutingConfig::from_json(
        routing_json.as_deref(),
        endpoint_json.as_deref(),
    )
}

/// 原子 0600 写入 `<storage_path>/llm.json`（daemon 唯一 LLM 事实源，含明文 api_key）。
///
/// 与 setup.rs / LlmRoutingConfig::save_to_sidecar 同一范式：父目录 0700、create-with-mode 0600
/// 消除 write-then-chmod 的 TOCTOU 窗口（api_key 是 secret，绝不能短暂落 0644）。
/// firstboot_apply 的 write_llm_config 复用此点，不再各自拼 fs 逻辑。
pub fn write_llm_json(storage_path: &std::path::Path, cfg: &LlmEndpoint) -> std::io::Result<()> {
    let json = serde_json::to_string_pretty(cfg)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e.to_string()))?;
    let path = storage_path.join("llm.json");
    #[cfg(unix)]
    {
        use std::io::Write as _;
        use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _, PermissionsExt as _};
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(storage_path)?;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&path)?;
        // 兜底：已存在文件 open 不重设 mode，经 fd 收紧到 0600（无 TOCTOU）。
        f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        f.write_all(json.as_bytes())?;
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(storage_path)?;
        std::fs::write(&path, json.as_bytes())?;
    }
    Ok(())
}

// Convenience extension: add .load_from_sidecar() to LlmConfig via a trait so call sites
// that do LlmConfig::load_from_sidecar(...) continue to work without changes.
pub trait LlmSidecarExt: Sized {
    fn load_from_sidecar(storage_path: &std::path::Path) -> Option<Self>;
}
impl LlmSidecarExt for LlmEndpoint {
    fn load_from_sidecar(storage_path: &std::path::Path) -> Option<Self> {
        llm_endpoint_load_from_sidecar(storage_path)
    }
}

pub use agentx_soul::model_access::routing::LlmRoutingConfig;

pub trait LlmRoutingSidecarExt: Sized {
    fn load_from_sidecar(storage_path: &std::path::Path) -> Option<Self>;
    fn save_to_sidecar(&self, storage_path: &std::path::Path) -> std::io::Result<()>;
}
impl LlmRoutingSidecarExt for LlmRoutingConfig {
    fn load_from_sidecar(storage_path: &std::path::Path) -> Option<Self> {
        llm_routing_load_from_sidecar(storage_path)
    }

    fn save_to_sidecar(&self, storage_path: &std::path::Path) -> std::io::Result<()> {
        let json = self.to_json_pretty().map_err(|e| {
            std::io::Error::new(std::io::ErrorKind::Other, e.to_string())
        })?;
        let path = storage_path.join("llm_routing.json");
        #[cfg(unix)]
        {
            use std::io::Write;
            use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
            // 父目录 0700(owner-only),仅新建时生效不破坏既有目录
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(storage_path)?;
            // 原子 create-with-mode 0600,消除 write-then-chmod 的 TOCTOU 窗口
            let mut f = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&path)?;
            // 兜底:已存在文件 open 不重设 mode,经 fd fchmod 收紧到 0600(无 TOCTOU)
            f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
            f.write_all(json.as_bytes())?;
        }
        #[cfg(not(unix))]
        {
            std::fs::create_dir_all(storage_path)?;
            std::fs::write(&path, json.as_bytes())?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct DistributedDocsConfig {
    pub enabled: bool,
    pub ws_path: String,
    pub scan_paths: Vec<String>,
    pub scan_interval_ms: u64,
    pub max_file_size: u64,
    pub supported_extensions: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RuntimeProfile {
    pub agent_id: String,
    pub agin: String,
    #[serde(default)]
    pub runtime_profile: RuntimeProfileMetadata,
    pub started_at: Option<DateTime<Utc>>,
    pub pid: Option<u32>,
    pub status: RuntimeStatus,
    pub last_heartbeat_at: Option<DateTime<Utc>>,
    pub restart_count: u32,
    pub config_dir: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeStatus {
    Stopped,
    Starting,
    Running,
    Stopping,
    Crashed,
    Upgrading,
}

impl Default for RuntimeStatus {
    fn default() -> Self {
        Self::Stopped
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AgentCredentials {
    pub api_key: String,
    pub api_secret: Option<String>,
    pub token: Option<String>,
    pub refresh_token: Option<String>,
    pub organization_id: Option<String>,
    pub fleet_id: Option<String>,
    pub issued_at: DateTime<Utc>,
    pub expires_at: Option<DateTime<Utc>>,
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("config not found: {0}")]
    NotFound(String),
    #[error("config validation failed: {0}")]
    Validation(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("serde error: {0}")]
    Serde(#[from] serde_json::Error),
}

pub struct ConfigStore {
    config_dir: PathBuf,
}

impl ConfigStore {
    pub fn new(config_dir: PathBuf) -> Self {
        Self { config_dir }
    }

    pub fn config_path(&self) -> PathBuf {
        self.config_dir.join("agent.config.json")
    }

    pub fn credentials_path(&self) -> PathBuf {
        self.config_dir.join("credentials.json")
    }

    pub fn profile_path(&self) -> PathBuf {
        self.config_dir.join("runtime_profile.json")
    }

    pub fn load_config(&self) -> Result<AgentXConfig, ConfigError> {
        let path = self.config_path();
        if !path.exists() {
            return Err(ConfigError::NotFound(path.to_string_lossy().to_string()));
        }
        let data = std::fs::read_to_string(&path)?;
        let config: AgentXConfig = serde_json::from_str(&data)?;
        self.validate_config(&config)?;
        Ok(config)
    }

    pub fn save_config(&self, config: &AgentXConfig) -> Result<(), ConfigError> {
        self.validate_config(config)?;
        // llm.api_key 校验已移除：方案③ LLM key 存 ~/.agentx/llm.json(0600)，不再要求 vault: 前缀
        std::fs::create_dir_all(&self.config_dir)?;
        let data = serde_json::to_string_pretty(config)?;
        std::fs::write(self.config_path(), data)?;
        Ok(())
    }

    pub fn load_profile(&self) -> Result<RuntimeProfile, ConfigError> {
        let path = self.profile_path();
        if !path.exists() {
            return Err(ConfigError::NotFound(path.to_string_lossy().to_string()));
        }
        let data = std::fs::read_to_string(&path)?;
        let profile: RuntimeProfile = serde_json::from_str(&data)?;
        Ok(profile)
    }

    pub fn save_profile(&self, profile: &RuntimeProfile) -> Result<(), ConfigError> {
        std::fs::create_dir_all(&self.config_dir)?;
        let data = serde_json::to_string_pretty(profile)?;
        std::fs::write(self.profile_path(), data)?;
        Ok(())
    }

    pub fn init_default(&self, agent_name: &str, agin: &str) -> Result<AgentXConfig, ConfigError> {
        let config = AgentXConfig {
            agent_id: uuid::Uuid::new_v4().to_string(),
            agent_name: agent_name.to_string(),
            agin: agin.to_string(),
            server_url: String::new(),
            storage_path: self
                .config_dir
                .join("storage")
                .to_string_lossy()
                .to_string(),
            command_policy: CommandPolicy::default(),
            task_poll_interval_ms: 5000,
            webhook_port: 3100,
            runtime_mode: RuntimeMode::Standalone,
            runtime_profile: RuntimeProfileMetadata::l3_full_agent_runtime(),
            platform_binding: None,
            entitlement: None,
            llm: LlmConfig::default(),
            distributed_docs: None,
        };
        self.save_config(&config)?;
        Ok(config)
    }

    pub fn validate_entitlement_config(
        entitlement: &EntitlementConfig,
    ) -> EntitlementValidationReport {
        let mut failures = Vec::new();
        if entitlement.license_id.trim().is_empty() {
            failures.push(EntitlementFailureKind::MissingLicenseId);
        }
        if entitlement.entitlement_id.trim().is_empty() {
            failures.push(EntitlementFailureKind::MissingEntitlementId);
        }
        if entitlement.deploy_token_ref.trim().is_empty() {
            failures.push(EntitlementFailureKind::MissingDeployTokenRef);
        }
        if entitlement.subject.organization_id.trim().is_empty() {
            failures.push(EntitlementFailureKind::MissingOrganizationId);
        }
        if entitlement.subject.environment.trim().is_empty() {
            failures.push(EntitlementFailureKind::MissingEnvironment);
        }
        if entitlement.subject.product_line.trim().is_empty() {
            failures.push(EntitlementFailureKind::MissingProductLine);
        }
        if entitlement
            .expires_at
            .map(|expires_at| expires_at <= Utc::now())
            .unwrap_or(false)
        {
            failures.push(EntitlementFailureKind::Expired);
        }
        if !entitlement
            .features
            .iter()
            .any(|feature| feature.eq_ignore_ascii_case("runtime"))
        {
            failures.push(EntitlementFailureKind::MissingRuntimeFeature);
        }
        if entitlement
            .signature
            .as_deref()
            .map(str::trim)
            .filter(|signature| !signature.is_empty())
            .is_none()
        {
            failures.push(EntitlementFailureKind::MissingSignature);
        }

        EntitlementValidationReport {
            valid: failures.is_empty(),
            failures,
            checked_at: Utc::now(),
        }
    }

    fn validate_config(&self, config: &AgentXConfig) -> Result<(), ConfigError> {
        if config.agent_name.is_empty() {
            return Err(ConfigError::Validation(
                "agent_name is required".to_string(),
            ));
        }
        if config.agin.is_empty() {
            return Err(ConfigError::Validation("agin is required".to_string()));
        }
        if config.storage_path.is_empty() {
            return Err(ConfigError::Validation(
                "storage_path is required".to_string(),
            ));
        }
        if let Some(binding) = &config.platform_binding {
            Self::validate_credential_ref(&binding.credential_ref)?;
        }
        if let Some(entitlement) = &config.entitlement {
            let report = Self::validate_entitlement_config(entitlement);
            if !report.valid {
                return Err(ConfigError::Validation(format!(
                    "entitlement validation failed: {:?}",
                    report.failures
                )));
            }
        }
        Ok(())
    }

    pub fn validate_credential_ref(credential_ref: &str) -> Result<(), ConfigError> {
        let trimmed = credential_ref.trim();
        if trimmed.is_empty() {
            return Err(ConfigError::Validation(
                "credential_ref is required for platform and delivery bindings".to_string(),
            ));
        }
        if matches!(trimmed, "agent-api-key" | "auto") {
            return Err(ConfigError::Validation(format!(
                "credential_ref must be issued by registration, not fallback value {trimmed:?}"
            )));
        }
        if trimmed.to_ascii_lowercase().starts_with("bearer ") {
            return Err(ConfigError::Validation(
                "credential_ref must not contain bearer token material".to_string(),
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // 裁定 c：llm.json 是 daemon LLM 配置唯一事实源（LlmEndpoint::load_from_sidecar 读全量）。
    #[test]
    fn llm_config_load_from_sidecar_roundtrip_and_gates() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        // 1) 无 llm.json → None。
        assert!(LlmConfig::load_from_sidecar(home).is_none());
        // 2) 完整 llm.json（含额外字段，serde 忽略）→ Some 全字段。
        std::fs::write(
            home.join("llm.json"),
            r#"{"protocol":"openai_chat","api_key":"sk-x","model":"deepseek-v4-pro","base_url":"https://api.deepseek.com","max_tokens":4096}"#,
        )
        .unwrap();
        let cfg = LlmConfig::load_from_sidecar(home).expect("base_url+model 非空应 Some");
        assert_eq!(cfg.api_key, "sk-x");
        assert_eq!(cfg.model, "deepseek-v4-pro");
        assert_eq!(cfg.max_tokens, Some(4096));
        // 3) base_url 空 → None（调用方据此干净报 llm_not_configured，不崩）。
        std::fs::write(
            home.join("llm.json"),
            r#"{"protocol":"openai_chat","api_key":"","model":"","base_url":"","max_tokens":4096}"#,
        )
        .unwrap();
        assert!(LlmConfig::load_from_sidecar(home).is_none());
        // 4) 损坏 JSON → None（不 panic）。
        std::fs::write(home.join("llm.json"), "not json").unwrap();
        assert!(LlmConfig::load_from_sidecar(home).is_none());
    }

    #[test]
    fn test_config_default_init() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::new(dir.path().to_path_buf());
        let config = store.init_default("test-agent", "agin-test").unwrap();
        assert_eq!(config.agent_name, "test-agent");
        assert_eq!(config.agin, "agin-test");
        assert_eq!(config.runtime_mode, RuntimeMode::Standalone);
        assert_eq!(
            config.runtime_profile.primary_level,
            crate::manifest::RuntimeProfileLevel::L3FullAgentRuntime
        );
        assert_eq!(
            config.runtime_profile.handoff_level,
            Some(crate::manifest::RuntimeProfileLevel::L4EnterpriseHandoff)
        );
    }

    #[test]
    fn test_config_save_load_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::new(dir.path().to_path_buf());
        let config = store.init_default("test-agent", "agin-test").unwrap();
        let loaded = store.load_config().unwrap();
        assert_eq!(loaded.agent_name, config.agent_name);
        assert_eq!(loaded.agin, config.agin);
    }

    #[test]
    fn test_config_validation_empty_name() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::new(dir.path().to_path_buf());
        let mut config = store.init_default("test", "agin-test").unwrap();
        config.agent_name = String::new();
        let result = store.save_config(&config);
        assert!(result.is_err());
    }

    #[test]
    fn test_platform_binding_rejects_fallback_credential_refs() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::new(dir.path().to_path_buf());
        let mut config = store.init_default("test-agent", "agin-test").unwrap();
        config.platform_binding = Some(PlatformBinding {
            organization_id: "org-1".to_string(),
            fleet_id: None,
            environment: "production".to_string(),
            bound_at: Utc::now(),
            api_endpoint: "https://api.example.com".to_string(),
            credential_ref: "agent-api-key".to_string(),
        });
        assert!(store.save_config(&config).is_err());

        config.platform_binding.as_mut().unwrap().credential_ref = "auto".to_string();
        assert!(store.save_config(&config).is_err());

        config.platform_binding.as_mut().unwrap().credential_ref =
            "cred-issued-by-platform".to_string();
        store.save_config(&config).unwrap();
        let persisted = std::fs::read_to_string(store.config_path()).unwrap();
        assert!(persisted.contains("cred-issued-by-platform"));
        assert!(!persisted.contains("agent-api-key"));
        assert!(!persisted.contains("\"auto\""));
    }

    #[test]
    fn test_profile_save_load() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::new(dir.path().to_path_buf());
        let profile = RuntimeProfile {
            agent_id: "agent-1".to_string(),
            agin: "agin-1".to_string(),
            runtime_profile: RuntimeProfileMetadata::l3_full_agent_runtime(),
            started_at: Some(Utc::now()),
            pid: Some(12345),
            status: RuntimeStatus::Running,
            last_heartbeat_at: Some(Utc::now()),
            restart_count: 0,
            config_dir: dir.path().to_string_lossy().to_string(),
        };
        store.save_profile(&profile).unwrap();
        let loaded = store.load_profile().unwrap();
        assert_eq!(loaded.agent_id, "agent-1");
        assert_eq!(loaded.status, RuntimeStatus::Running);
        assert_eq!(
            loaded.runtime_profile.primary_level,
            crate::manifest::RuntimeProfileLevel::L3FullAgentRuntime
        );
    }

    #[test]
    fn test_runtime_profile_serialization_and_embedded_metadata() {
        let profile = RuntimeProfileMetadata::l2_edge_embedded_reserved();
        let json = serde_json::to_value(&profile).unwrap();
        assert_eq!(json["primary_level"], "l2_edge_transport");
        assert_eq!(json["transport"]["gateway_required"], true);
        assert!(json["transport"]["protocols"]
            .as_array()
            .unwrap()
            .iter()
            .any(|value| value == "mqtt"));
        assert!(json["transport"]["encodings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|value| value == "cbor"));
        assert_eq!(json["security"]["hardware_root_of_trust"], true);
        let roundtrip: RuntimeProfileMetadata = serde_json::from_value(json).unwrap();
        assert_eq!(
            roundtrip.primary_level,
            crate::manifest::RuntimeProfileLevel::L2EdgeTransport
        );
    }

    #[test]
    fn test_structured_entitlement_validation() {
        let entitlement = EntitlementConfig {
            license_id: "lic-test".to_string(),
            entitlement_id: "ent-test".to_string(),
            deploy_token_ref: "vault:deploy-token".to_string(),
            subject: EntitlementSubject {
                organization_id: "org-1".to_string(),
                environment: "production".to_string(),
                product_line: "ENTERPRISE_OS".to_string(),
                fleet_id: Some("fleet-1".to_string()),
            },
            issued_at: Utc::now(),
            expires_at: Some(Utc::now() + chrono::Duration::days(30)),
            features: vec!["runtime".to_string(), "upgrade".to_string()],
            signature: Some("sig-test".to_string()),
        };
        let report = ConfigStore::validate_entitlement_config(&entitlement);
        assert!(report.valid);
        assert!(report.failures.is_empty());
    }

    #[test]
    fn test_structured_entitlement_rejects_missing_runtime_and_token_ref() {
        let entitlement = EntitlementConfig {
            license_id: "lic-test".to_string(),
            entitlement_id: "ent-test".to_string(),
            deploy_token_ref: String::new(),
            subject: EntitlementSubject {
                organization_id: "org-1".to_string(),
                environment: "production".to_string(),
                product_line: "ENTERPRISE_OS".to_string(),
                fleet_id: None,
            },
            issued_at: Utc::now(),
            expires_at: None,
            features: vec!["install".to_string()],
            signature: None,
        };
        let report = ConfigStore::validate_entitlement_config(&entitlement);
        assert!(!report.valid);
        assert!(report
            .failures
            .contains(&EntitlementFailureKind::MissingDeployTokenRef));
        assert!(report
            .failures
            .contains(&EntitlementFailureKind::MissingRuntimeFeature));
        assert!(report
            .failures
            .contains(&EntitlementFailureKind::MissingSignature));
    }
}
