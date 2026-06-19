//! 生命周期契约类型（纯数据层）：升级/回滚证据 + 制品/发布清单。
//! 禁止依赖 product-agentx 侧的操作类型（UpgradePlan / RollbackResult 等）。
//! 构造器若依赖操作类型，已改为 product 侧自由函数（upgrade.rs）。

use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use utoipa::ToSchema;

// ────────────────────────────────────────────────────────────────────────────
// 升级证据（纯数据）
// ────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum UpgradeEvidenceKind {
    PlanCreated,
    UpgradeCompleted,
    UpgradeFailed,
    RollbackCompleted,
    RollbackFailed,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct UpgradeAcceptanceEvidence {
    pub evidence_id: String,
    pub kind: UpgradeEvidenceKind,
    pub plan_id: Option<String>,
    pub checkpoint_id: Option<String>,
    pub from_version: String,
    pub to_version: String,
    pub success: bool,
    pub steps_total: usize,
    pub steps_completed: usize,
    pub blockers: Vec<String>,
    pub generated_at: DateTime<Utc>,
}

// ────────────────────────────────────────────────────────────────────────────
// 制品平台
// ────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactPlatform {
    LinuxX64,
    LinuxArm64,
    DarwinX64,
    DarwinArm64,
    WinX64,
}

impl ArtifactPlatform {
    pub fn current() -> Self {
        match (std::env::consts::OS, std::env::consts::ARCH) {
            ("linux", "x86_64") => Self::LinuxX64,
            ("linux", "aarch64") => Self::LinuxArm64,
            ("macos", "x86_64") => Self::DarwinX64,
            ("macos", "aarch64") => Self::DarwinArm64,
            ("windows", "x86_64") => Self::WinX64,
            _ => Self::LinuxX64,
        }
    }

    pub fn all() -> Vec<Self> {
        vec![
            Self::LinuxX64,
            Self::LinuxArm64,
            Self::DarwinX64,
            Self::DarwinArm64,
            Self::WinX64,
        ]
    }

    pub fn to_target_triple(&self) -> &'static str {
        match self {
            Self::LinuxX64 => "x86_64-unknown-linux-gnu",
            Self::LinuxArm64 => "aarch64-unknown-linux-gnu",
            Self::DarwinX64 => "x86_64-apple-darwin",
            Self::DarwinArm64 => "aarch64-apple-darwin",
            Self::WinX64 => "x86_64-pc-windows-msvc",
        }
    }
}

// ────────────────────────────────────────────────────────────────────────────
// 发布制品
// ────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ReleaseArtifact {
    pub filename: String,
    pub platform: ArtifactPlatform,
    pub target_triple: String,
    pub size_bytes: u64,
    pub checksum_sha256: String,
    #[serde(default)]
    pub signature_sha256: Option<String>,
    #[serde(default)]
    pub download_url: Option<String>,
    pub install_cmd: Option<String>,
    pub created_at: DateTime<Utc>,
}

// ────────────────────────────────────────────────────────────────────────────
// 发布清单 ManifestTransparencyReport（纯数据载体）
// ────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ManifestTransparencyReport {
    pub product: String,
    pub version: String,
    pub artifact_count: usize,
    pub expected_platform_count: usize,
    pub missing_platforms: Vec<ArtifactPlatform>,
    pub empty_checksums: Vec<String>,
    pub zero_sized_artifacts: Vec<String>,
    pub missing_download_urls: Vec<String>,
    pub missing_signatures: Vec<String>,
    pub missing_local_artifacts: Vec<String>,
    pub checksum_mismatches: Vec<String>,
    pub unsigned_or_unverifiable_artifacts: Vec<String>,
    pub checksum_manifest_valid: bool,
    pub ready_for_distribution: bool,
    pub blockers: Vec<String>,
    pub generated_at: DateTime<Utc>,
}

// ────────────────────────────────────────────────────────────────────────────
// 发布清单 ReleaseManifest
// ────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ReleaseManifest {
    pub version: String,
    pub product: String,
    pub release_name: String,
    pub release_notes: String,
    pub artifacts: Vec<ReleaseArtifact>,
    pub min_upgrade_from: Option<String>,
    pub breaking_changes: Vec<String>,
    pub released_at: DateTime<Utc>,
    pub checksum_manifest: String,
}

impl ReleaseManifest {
    pub fn compute_manifest_checksum(&self) -> String {
        let mut hasher = Sha256::new();
        for artifact in &self.artifacts {
            hasher.update(artifact.filename.as_bytes());
            hasher.update(artifact.checksum_sha256.as_bytes());
            if let Some(signature) = &artifact.signature_sha256 {
                hasher.update(signature.as_bytes());
            }
            if let Some(download_url) = &artifact.download_url {
                hasher.update(download_url.as_bytes());
            }
        }
        hasher.update(self.version.as_bytes());
        hex::encode(hasher.finalize())
    }

    pub fn find_artifact(&self, platform: ArtifactPlatform) -> Option<&ReleaseArtifact> {
        self.artifacts.iter().find(|a| a.platform == platform)
    }
    pub fn is_compatible_upgrade_from(&self, from_version: &str) -> bool {
        if let Some(min) = &self.min_upgrade_from {
            Self::version_gte(from_version, min)
        } else {
            true
        }
    }

    fn version_gte(v: &str, min: &str) -> bool {
        let parse = |s: &str| -> Vec<u32> {
            s.trim_start_matches('v')
                .split('.')
                .filter_map(|p| p.parse().ok())
                .collect()
        };
        let v_parts = parse(v);
        let min_parts = parse(min);
        for i in 0..min_parts.len().max(v_parts.len()) {
            let v_val = v_parts.get(i).copied().unwrap_or(0);
            let min_val = min_parts.get(i).copied().unwrap_or(0);
            if v_val > min_val {
                return true;
            }
            if v_val < min_val {
                return false;
            }
        }
        true
    }
}

// ────────────────────────────────────────────────────────────────────────────
// Host Guardian 包清单
// ────────────────────────────────────────────────────────────────────────────

pub const HOST_GUARDIAN_PACKAGE_SCHEMA_VERSION: &str = "agentx.host_guardian_package.v1";

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct HostGuardianPackageManifest {
    pub schema_version: String,
    pub product: String,
    pub version: String,
    pub agin: String,
    pub instance_id: String,
    pub platform: ArtifactPlatform,
    pub target_triple: String,
    pub artifact_path: String,
    pub size_bytes: u64,
    pub checksum_sha256: String,
    pub service_manager: String,
    pub service_name: String,
    pub system_integration_ref: Option<String>,
    pub generated_at: DateTime<Utc>,
}

// ────────────────────────────────────────────────────────────────────────────
// 运行时档案 RuntimeProfile 族（WP-8 Slice 1a 从 product/manifest.rs 迁入·纯数据·impl 仅读 std::env::consts）
// ────────────────────────────────────────────────────────────────────────────

pub const RUNTIME_PROFILE_SCHEMA_VERSION: &str = "agentx.runtime_profile.v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeProfileLevel {
    L0Mcu,
    L1Plc,
    L2EdgeTransport,
    L3FullAgentRuntime,
    L4EnterpriseHandoff,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RuntimeTransportProfile {
    pub protocols: Vec<String>,
    pub encodings: Vec<String>,
    pub fieldbus_bridges: Vec<String>,
    pub gateway_required: bool,
    pub offline_buffering: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RuntimeResourceProfile {
    pub cpu_arch: Option<String>,
    pub os: Option<String>,
    pub memory_limit_bytes: Option<u64>,
    pub storage_limit_bytes: Option<u64>,
    pub realtime_class: Option<String>,
    pub power_profile: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RuntimeSecurityProfile {
    pub credential_mode: String,
    pub secure_boot_required: bool,
    pub hardware_root_of_trust: bool,
    pub attestation_required: bool,
    pub tamper_evidence_required: bool,
    pub network_isolation: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RuntimeProfileMetadata {
    pub schema_version: String,
    pub primary_level: RuntimeProfileLevel,
    pub handoff_level: Option<RuntimeProfileLevel>,
    pub transport: RuntimeTransportProfile,
    pub resources: RuntimeResourceProfile,
    pub security: RuntimeSecurityProfile,
    pub capabilities: Vec<String>,
    pub embedded_targets: Vec<RuntimeProfileLevel>,
}

impl RuntimeProfileMetadata {
    pub fn l3_full_agent_runtime() -> Self {
        Self {
            schema_version: RUNTIME_PROFILE_SCHEMA_VERSION.to_string(),
            primary_level: RuntimeProfileLevel::L3FullAgentRuntime,
            handoff_level: Some(RuntimeProfileLevel::L4EnterpriseHandoff),
            transport: RuntimeTransportProfile {
                protocols: vec!["https".to_string(), "websocket".to_string()],
                encodings: vec!["json".to_string()],
                fieldbus_bridges: Vec::new(),
                gateway_required: false,
                offline_buffering: true,
            },
            resources: RuntimeResourceProfile {
                cpu_arch: Some(std::env::consts::ARCH.to_string()),
                os: Some(std::env::consts::OS.to_string()),
                memory_limit_bytes: None,
                storage_limit_bytes: None,
                realtime_class: None,
                power_profile: None,
            },
            security: RuntimeSecurityProfile {
                credential_mode: "vault_hmac".to_string(),
                secure_boot_required: false,
                hardware_root_of_trust: false,
                attestation_required: false,
                tamper_evidence_required: true,
                network_isolation: None,
            },
            capabilities: vec![
                "agentx.runtime.full".to_string(),
                "agentx.enterprise_handoff".to_string(),
            ],
            embedded_targets: vec![
                RuntimeProfileLevel::L0Mcu,
                RuntimeProfileLevel::L1Plc,
                RuntimeProfileLevel::L2EdgeTransport,
            ],
        }
    }

    pub fn l2_edge_embedded_reserved() -> Self {
        Self {
            schema_version: RUNTIME_PROFILE_SCHEMA_VERSION.to_string(),
            primary_level: RuntimeProfileLevel::L2EdgeTransport,
            handoff_level: Some(RuntimeProfileLevel::L4EnterpriseHandoff),
            transport: RuntimeTransportProfile {
                protocols: vec!["mqtt".to_string(), "coap".to_string()],
                encodings: vec!["cbor".to_string(), "protobuf".to_string()],
                fieldbus_bridges: vec!["modbus".to_string(), "opc_ua".to_string()],
                gateway_required: true,
                offline_buffering: true,
            },
            resources: RuntimeResourceProfile {
                cpu_arch: None,
                os: Some("rtos_or_edge_linux".to_string()),
                memory_limit_bytes: None,
                storage_limit_bytes: None,
                realtime_class: Some("soft_realtime".to_string()),
                power_profile: Some("edge_low_power".to_string()),
            },
            security: RuntimeSecurityProfile {
                credential_mode: "provisioned_device_credential".to_string(),
                secure_boot_required: true,
                hardware_root_of_trust: true,
                attestation_required: true,
                tamper_evidence_required: true,
                network_isolation: Some("gateway_segmented".to_string()),
            },
            capabilities: vec![
                "agentx.runtime.embedded_reserved".to_string(),
                "agentx.enterprise_handoff".to_string(),
            ],
            embedded_targets: vec![
                RuntimeProfileLevel::L0Mcu,
                RuntimeProfileLevel::L1Plc,
                RuntimeProfileLevel::L2EdgeTransport,
            ],
        }
    }

    pub fn fleet_node_agent() -> Self {
        let mut profile = Self::l3_full_agent_runtime();
        profile.capabilities.extend([
            "fleet.node.bootstrap".to_string(),
            "fleet.node.preflight".to_string(),
            "fleet.deployment.install".to_string(),
            "fleet.deployment.upgrade".to_string(),
            "fleet.deployment.rollback".to_string(),
            "fleet.health.check".to_string(),
            "fleet.evidence.collect".to_string(),
        ]);
        profile.security.credential_mode = "enterprise_os_credential_ref_vault_hmac".to_string();
        profile.security.attestation_required = true;
        profile.security.network_isolation = Some("outbound_managed".to_string());
        profile
    }
}

impl Default for RuntimeProfileMetadata {
    fn default() -> Self {
        Self::l3_full_agent_runtime()
    }
}
