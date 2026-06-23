use crate::command::{ActionClass, SafetyLevel};
use chrono::{DateTime, Utc};
use hex;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use utoipa::ToSchema;

// ── 搬入 soul 的类型，re-export 保持旧路径（crate::manifest::X）兼容 ──────────
pub use agentx_soul::lifecycle::{
    ArtifactPlatform, HostGuardianPackageManifest, ManifestTransparencyReport, ReleaseArtifact,
    ReleaseManifest, HOST_GUARDIAN_PACKAGE_SCHEMA_VERSION,
};

// ── HostGuardianPackageManifest::from_artifact 改为 product 自由函数 ──────────
/// 从制品路径构造 HostGuardianPackageManifest（原 inherent impl::from_artifact）。
/// 依赖 std::fs / sha2，不适合放 soul，故保留在 product 侧。
pub fn host_guardian_manifest_from_artifact(
    product: &str,
    version: &str,
    agin: &str,
    instance_id: &str,
    artifact_path: PathBuf,
    service_manager: &str,
    service_name: &str,
    system_integration_ref: Option<String>,
) -> Result<HostGuardianPackageManifest, ManifestError> {
    let metadata = std::fs::metadata(&artifact_path)?;
    if !metadata.is_file() {
        return Err(ManifestError::NotFound(artifact_path.display().to_string()));
    }
    let platform = ArtifactPlatform::current();
    Ok(HostGuardianPackageManifest {
        schema_version: HOST_GUARDIAN_PACKAGE_SCHEMA_VERSION.to_string(),
        product: product.to_string(),
        version: version.to_string(),
        agin: agin.to_string(),
        instance_id: instance_id.to_string(),
        platform,
        target_triple: platform.to_target_triple().to_string(),
        artifact_path: artifact_path.display().to_string(),
        size_bytes: metadata.len(),
        checksum_sha256: compute_file_checksum(&artifact_path)?,
        service_manager: service_manager.to_string(),
        service_name: service_name.to_string(),
        system_integration_ref,
        generated_at: Utc::now(),
    })
}

// ─────────────────────────────────────────────────────────────────────────────
// 运行时档案（依赖 ActionClass/SafetyLevel，留在 product 侧）
// ─────────────────────────────────────────────────────────────────────────────

// WP-8 Slice 1a：RuntimeProfile 族迁 agentx-soul::lifecycle（Command/CommandResult 字段依赖·soul 需可见）。
pub use agentx_soul::lifecycle::{
    RuntimeProfileLevel, RuntimeProfileMetadata, RuntimeResourceProfile,
    RuntimeSecurityProfile, RuntimeTransportProfile, RUNTIME_PROFILE_SCHEMA_VERSION,
};

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ActionSafetyDeclaration {
    pub action_name: String,
    pub action_class: ActionClass,
    pub safety_level: SafetyLevel,
    pub approval_required: bool,
    pub physical_interlock_required: bool,
    pub emergency_stop_required: bool,
    pub offline_safe_state_required: bool,
    pub tamper_evidence_required: bool,
    pub deterministic_log_required: bool,
}

impl ActionSafetyDeclaration {
    pub fn shell(action_name: &str) -> Self {
        Self {
            action_name: action_name.to_string(),
            action_class: ActionClass::ShellCommand,
            safety_level: SafetyLevel::Standard,
            approval_required: false,
            physical_interlock_required: false,
            emergency_stop_required: false,
            offline_safe_state_required: false,
            tamper_evidence_required: false,
            deterministic_log_required: false,
        }
    }

    pub fn high_risk_industrial(action_name: &str) -> Self {
        Self {
            action_name: action_name.to_string(),
            action_class: ActionClass::IndustrialControl,
            safety_level: SafetyLevel::HighRisk,
            approval_required: true,
            physical_interlock_required: true,
            emergency_stop_required: true,
            offline_safe_state_required: true,
            tamper_evidence_required: true,
            deterministic_log_required: true,
        }
    }

    pub fn is_safety_gate_required(&self) -> bool {
        self.approval_required
            || self.physical_interlock_required
            || self.emergency_stop_required
            || self.offline_safe_state_required
            || self.tamper_evidence_required
            || self.deterministic_log_required
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RuntimeActionManifest {
    pub profile: String,
    #[serde(default)]
    pub runtime_profile: RuntimeProfileMetadata,
    pub action_classes: Vec<String>,
    pub declarations: Vec<ActionSafetyDeclaration>,
    pub generated_at: DateTime<Utc>,
}

impl RuntimeActionManifest {
    pub fn l3_local_default() -> Self {
        Self {
            // 真派生（非硬编码）：profile 串 = daemon 实际装配能力的诚实自评（声明不超自评上限）。
            profile: agentx_soul::drive::SelfDrivingProfile::current_runtime()
                .assess()
                .as_wire_str()
                .to_string(),
            runtime_profile: RuntimeProfileMetadata::l3_full_agent_runtime(),
            action_classes: vec![
                "shell_command".to_string(),
                "local_runtime".to_string(),
                "enterprise_handoff".to_string(),
                "industrial_control_reserved".to_string(),
            ],
            declarations: vec![
                ActionSafetyDeclaration::shell("shell_command"),
                ActionSafetyDeclaration::high_risk_industrial("industrial_physical_control"),
            ],
            generated_at: Utc::now(),
        }
    }

    pub fn fleet_node_agent() -> Self {
        Self {
            profile: "fleet-node-agent".to_string(),
            runtime_profile: RuntimeProfileMetadata::fleet_node_agent(),
            action_classes: vec![
                "fleet_node_bootstrap".to_string(),
                "fleet_node_preflight".to_string(),
                "fleet_deployment_install".to_string(),
                "fleet_deployment_upgrade".to_string(),
                "fleet_deployment_rollback".to_string(),
                "fleet_health_check".to_string(),
                "fleet_evidence_collect".to_string(),
            ],
            declarations: vec![
                ActionSafetyDeclaration {
                    action_name: "fleet_deployment_install".to_string(),
                    action_class: ActionClass::LocalRuntime,
                    safety_level: SafetyLevel::Standard,
                    approval_required: false,
                    physical_interlock_required: false,
                    emergency_stop_required: false,
                    offline_safe_state_required: false,
                    tamper_evidence_required: true,
                    deterministic_log_required: true,
                },
                ActionSafetyDeclaration {
                    action_name: "fleet_deployment_rollback".to_string(),
                    action_class: ActionClass::LocalRuntime,
                    safety_level: SafetyLevel::HighRisk,
                    approval_required: true,
                    physical_interlock_required: false,
                    emergency_stop_required: false,
                    offline_safe_state_required: true,
                    tamper_evidence_required: true,
                    deterministic_log_required: true,
                },
            ],
            generated_at: Utc::now(),
        }
    }

    pub fn requires_safety_gate(&self, action_name: &str) -> bool {
        self.declarations
            .iter()
            .find(|declaration| declaration.action_name == action_name)
            .map(ActionSafetyDeclaration::is_safety_gate_required)
            .unwrap_or(false)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct VersionContract {
    pub current_version: String,
    pub product_name: String,
    pub protocol_version: String,
    pub min_supported_version: String,
    pub build_hash: String,
    pub build_timestamp: DateTime<Utc>,
}

impl VersionContract {
    pub fn new(product_name: &str, version: &str) -> Self {
        Self {
            current_version: version.to_string(),
            product_name: product_name.to_string(),
            protocol_version: "1.0.0".to_string(),
            min_supported_version: "0.1.0".to_string(),
            build_hash: env!("CARGO_PKG_VERSION").to_string(),
            build_timestamp: Utc::now(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ArtifactMatrix {
    pub version: String,
    pub artifacts: Vec<ReleaseArtifact>,
}

impl ArtifactMatrix {
    pub fn for_version(version: &str) -> Self {
        let artifacts = ArtifactPlatform::all()
            .into_iter()
            .map(|platform| ReleaseArtifact {
                filename: format!("agentx-{}-{}.tar.gz", version, platform.to_target_triple()),
                platform,
                target_triple: platform.to_target_triple().to_string(),
                size_bytes: 0,
                checksum_sha256: String::new(),
                signature_sha256: None,
                download_url: None,
                install_cmd: None,
                created_at: Utc::now(),
            })
            .collect();
        Self {
            version: version.to_string(),
            artifacts,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ManifestError {
    #[error("manifest not found: {0}")]
    NotFound(String),
    #[error("checksum mismatch: expected {expected}, got {actual}")]
    ChecksumMismatch { expected: String, actual: String },
    #[error("artifact not found for platform: {0:?}")]
    ArtifactNotFound(ArtifactPlatform),
    #[error("incompatible version: {from} -> {to}")]
    IncompatibleVersion { from: String, to: String },
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("serde error: {0}")]
    Serde(#[from] serde_json::Error),
}

pub struct ManifestStore {
    storage_path: PathBuf,
}

impl ManifestStore {
    pub fn new(storage_path: PathBuf) -> Self {
        Self { storage_path }
    }

    pub fn manifest_path(&self, version: &str) -> PathBuf {
        self.storage_path.join(format!("manifest-{}.json", version))
    }

    pub fn save(&self, manifest: &ReleaseManifest) -> Result<(), ManifestError> {
        std::fs::create_dir_all(&self.storage_path)?;
        let path = self.manifest_path(&manifest.version);
        let data = serde_json::to_string_pretty(manifest)?;
        std::fs::write(path, data)?;
        Ok(())
    }

    pub fn load(&self, version: &str) -> Result<ReleaseManifest, ManifestError> {
        let path = self.manifest_path(version);
        if !path.exists() {
            return Err(ManifestError::NotFound(version.to_string()));
        }
        let data = std::fs::read_to_string(&path)?;
        let manifest: ReleaseManifest = serde_json::from_str(&data)?;
        let computed = manifest.compute_manifest_checksum();
        if computed != manifest.checksum_manifest {
            return Err(ManifestError::ChecksumMismatch {
                expected: manifest.checksum_manifest,
                actual: computed,
            });
        }
        Ok(manifest)
    }

    pub fn list_versions(&self) -> Result<Vec<String>, ManifestError> {
        if !self.storage_path.exists() {
            return Ok(vec![]);
        }
        let mut versions = Vec::new();
        for entry in std::fs::read_dir(&self.storage_path)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with("manifest-") && name.ends_with(".json") {
                let version = name
                    .trim_start_matches("manifest-")
                    .trim_end_matches(".json")
                    .to_string();
                versions.push(version);
            }
        }
        versions.sort();
        Ok(versions)
    }
}

pub fn compute_file_checksum(path: &PathBuf) -> Result<String, ManifestError> {
    compute_file_checksum_path(path.as_path())
}

fn compute_file_checksum_path(path: &std::path::Path) -> Result<String, ManifestError> {
    let data = std::fs::read(path)?;
    let mut hasher = Sha256::new();
    hasher.update(&data);
    Ok(hex::encode(hasher.finalize()))
}

// ────────────────────────────────────────────────────────────────────────────
// WP-7 Slice 4b-1：含 std::fs 的 manifest 校验/透明度报告自由函数（留 product 层）。
// 契约数据类型已迁 agentx-soul::lifecycle；这些 fn 因碰 fs 不能进 soul（依赖铁律），
// 由 product 持有，对迁出的数据类型做本地文件校验。
// ────────────────────────────────────────────────────────────────────────────

/// ReleaseManifest 透明度报告（纯数据·无本地文件校验）。
pub fn release_transparency_report(manifest: &ReleaseManifest) -> ManifestTransparencyReport {
    release_transparency_report_with_root(manifest, None)
}

/// ReleaseManifest 透明度报告 + 可选本地 artifact 目录校验（碰 fs）。
pub fn release_transparency_report_with_root(
    manifest: &ReleaseManifest,
    artifact_root: Option<&std::path::Path>,
) -> ManifestTransparencyReport {
    let missing_platforms: Vec<ArtifactPlatform> = ArtifactPlatform::all()
        .into_iter()
        .filter(|platform| manifest.find_artifact(*platform).is_none())
        .collect();
    let empty_checksums: Vec<String> = manifest
        .artifacts
        .iter()
        .filter(|artifact| artifact.checksum_sha256.trim().is_empty())
        .map(|artifact| artifact.filename.clone())
        .collect();
    let zero_sized_artifacts: Vec<String> = manifest
        .artifacts
        .iter()
        .filter(|artifact| artifact.size_bytes == 0)
        .map(|artifact| artifact.filename.clone())
        .collect();
    let missing_download_urls: Vec<String> = manifest
        .artifacts
        .iter()
        .filter(|artifact| {
            artifact
                .download_url
                .as_deref()
                .map(str::trim)
                .unwrap_or_default()
                .is_empty()
        })
        .map(|artifact| artifact.filename.clone())
        .collect();
    let missing_signatures: Vec<String> = manifest
        .artifacts
        .iter()
        .filter(|artifact| {
            artifact
                .signature_sha256
                .as_deref()
                .map(str::trim)
                .unwrap_or_default()
                .is_empty()
        })
        .map(|artifact| artifact.filename.clone())
        .collect();
    let checksum_manifest_valid =
        manifest.compute_manifest_checksum() == manifest.checksum_manifest;
    let mut missing_local_artifacts = Vec::new();
    let mut checksum_mismatches = Vec::new();
    let mut unsigned_or_unverifiable_artifacts = Vec::new();
    for artifact in &manifest.artifacts {
        if artifact.download_url.is_some() && artifact_root.is_none() {
            unsigned_or_unverifiable_artifacts.push(artifact.filename.clone());
            continue;
        }
        let Some(root) = artifact_root else {
            unsigned_or_unverifiable_artifacts.push(artifact.filename.clone());
            continue;
        };
        let artifact_path = root.join(&artifact.filename);
        let metadata = match std::fs::metadata(&artifact_path) {
            Ok(metadata) if metadata.is_file() => metadata,
            _ => {
                missing_local_artifacts.push(artifact.filename.clone());
                continue;
            }
        };
        if metadata.len() != artifact.size_bytes {
            checksum_mismatches.push(format!(
                "{} size expected {} got {}",
                artifact.filename,
                artifact.size_bytes,
                metadata.len()
            ));
            continue;
        }
        match compute_file_checksum_path(&artifact_path) {
            Ok(actual) if actual == artifact.checksum_sha256 => {}
            Ok(actual) => checksum_mismatches.push(format!(
                "{} checksum expected {} got {}",
                artifact.filename, artifact.checksum_sha256, actual
            )),
            Err(_) => missing_local_artifacts.push(artifact.filename.clone()),
        }
    }
    let mut blockers = Vec::new();
    if !missing_platforms.is_empty() {
        blockers.push(format!(
            "missing artifact platform(s): {}",
            missing_platforms
                .iter()
                .map(|p| p.to_target_triple())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if !empty_checksums.is_empty() {
        blockers.push(format!(
            "artifact checksum missing: {}",
            empty_checksums.join(", ")
        ));
    }
    if !zero_sized_artifacts.is_empty() {
        blockers.push(format!(
            "artifact size is zero: {}",
            zero_sized_artifacts.join(", ")
        ));
    }
    if !missing_download_urls.is_empty() {
        blockers.push(format!(
            "artifact download URL missing: {}",
            missing_download_urls.join(", ")
        ));
    }
    if !missing_signatures.is_empty() {
        blockers.push(format!(
            "artifact signature missing: {}",
            missing_signatures.join(", ")
        ));
    }
    if !missing_local_artifacts.is_empty() {
        blockers.push(format!(
            "local artifact file missing: {}",
            missing_local_artifacts.join(", ")
        ));
    }
    if !checksum_mismatches.is_empty() {
        blockers.push(format!(
            "local artifact size/checksum mismatch: {}",
            checksum_mismatches.join("; ")
        ));
    }
    if !unsigned_or_unverifiable_artifacts.is_empty() {
        blockers.push(format!(
            "artifact cannot be locally verified or signed: {}",
            unsigned_or_unverifiable_artifacts.join(", ")
        ));
    }
    if !checksum_manifest_valid {
        blockers.push("manifest checksum does not match artifact matrix".to_string());
    }
    ManifestTransparencyReport {
        product: manifest.product.clone(),
        version: manifest.version.clone(),
        artifact_count: manifest.artifacts.len(),
        expected_platform_count: ArtifactPlatform::all().len(),
        missing_platforms,
        empty_checksums,
        zero_sized_artifacts,
        missing_download_urls,
        missing_signatures,
        missing_local_artifacts,
        checksum_mismatches,
        unsigned_or_unverifiable_artifacts,
        checksum_manifest_valid,
        ready_for_distribution: blockers.is_empty(),
        blockers,
        generated_at: Utc::now(),
    }
}

/// HostGuardianPackageManifest 当前主机校验（碰 fs：校验 artifact_path 指向的本地文件）。
pub fn validate_host_guardian_current(manifest: &HostGuardianPackageManifest) -> Result<(), String> {
    if manifest.schema_version != HOST_GUARDIAN_PACKAGE_SCHEMA_VERSION {
        return Err("host guardian package schema version is unsupported".to_string());
    }
    if manifest.product.trim().is_empty()
        || manifest.version.trim().is_empty()
        || manifest.agin.trim().is_empty()
        || manifest.instance_id.trim().is_empty()
    {
        return Err("host guardian package identity fields are incomplete".to_string());
    }
    let current_platform = ArtifactPlatform::current();
    if manifest.platform != current_platform {
        return Err(format!(
            "host guardian platform mismatch: expected {} got {}",
            current_platform.to_target_triple(),
            manifest.target_triple
        ));
    }
    if manifest.target_triple != current_platform.to_target_triple() {
        return Err("host guardian target triple does not match current platform".to_string());
    }
    if manifest.service_manager.trim().is_empty() || manifest.service_name.trim().is_empty() {
        return Err("host guardian service manager/name is missing".to_string());
    }
    if manifest.checksum_sha256.trim().is_empty() {
        return Err("host guardian artifact checksum is missing".to_string());
    }
    if manifest.size_bytes == 0 {
        return Err("host guardian artifact size is zero".to_string());
    }
    let artifact_path = std::path::Path::new(&manifest.artifact_path);
    let metadata = std::fs::metadata(artifact_path)
        .map_err(|_| format!("host guardian artifact is missing: {}", manifest.artifact_path))?;
    if !metadata.is_file() {
        return Err(format!(
            "host guardian artifact is not a file: {}",
            manifest.artifact_path
        ));
    }
    if metadata.len() != manifest.size_bytes {
        return Err(format!(
            "host guardian artifact size expected {} got {}",
            manifest.size_bytes,
            metadata.len()
        ));
    }
    let actual = compute_file_checksum_path(artifact_path)
        .map_err(|_| "host guardian artifact checksum cannot be computed".to_string())?;
    if actual != manifest.checksum_sha256 {
        return Err(format!(
            "host guardian artifact checksum expected {} got {}",
            manifest.checksum_sha256, actual
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_artifact_platform_current() {
        let current = ArtifactPlatform::current();
        let all = ArtifactPlatform::all();
        assert!(all.contains(&current));
    }

    #[test]
    fn test_runtime_action_manifest_profiles_l3_and_embedded_targets() {
        let manifest = RuntimeActionManifest::l3_local_default();
        assert_eq!(manifest.profile, "L3");
        assert_eq!(
            manifest.runtime_profile.primary_level,
            RuntimeProfileLevel::L3FullAgentRuntime
        );
        assert_eq!(
            manifest.runtime_profile.handoff_level,
            Some(RuntimeProfileLevel::L4EnterpriseHandoff)
        );
        let json = serde_json::to_value(&manifest).unwrap();
        assert_eq!(
            json["runtime_profile"]["primary_level"],
            "l3_full_agent_runtime"
        );
        assert!(json["runtime_profile"]["embedded_targets"]
            .as_array()
            .unwrap()
            .iter()
            .any(|value| value == "l0_mcu"));
        assert!(manifest
            .action_classes
            .iter()
            .any(|class| class == "industrial_control_reserved"));
    }

    #[test]
    fn test_runtime_action_manifest_distinguishes_shell_and_industrial_controls() {
        let manifest = RuntimeActionManifest::l3_local_default();
        let shell = manifest
            .declarations
            .iter()
            .find(|declaration| declaration.action_name == "shell_command")
            .unwrap();
        assert_eq!(shell.action_class, ActionClass::ShellCommand);
        assert_eq!(shell.safety_level, SafetyLevel::Standard);
        assert!(!manifest.requires_safety_gate("shell_command"));

        let industrial = manifest
            .declarations
            .iter()
            .find(|declaration| declaration.action_name == "industrial_physical_control")
            .unwrap();
        assert_eq!(industrial.action_class, ActionClass::IndustrialControl);
        assert_eq!(industrial.safety_level, SafetyLevel::HighRisk);
        assert!(manifest.requires_safety_gate("industrial_physical_control"));
        assert!(industrial.approval_required);
        assert!(industrial.physical_interlock_required);
        assert!(industrial.emergency_stop_required);
        assert!(industrial.offline_safe_state_required);
        assert!(industrial.tamper_evidence_required);
        assert!(industrial.deterministic_log_required);
    }

    #[test]
    fn test_fleet_node_agent_profile_exposes_managed_deployment_capabilities() {
        let manifest = RuntimeActionManifest::fleet_node_agent();
        assert_eq!(manifest.profile, "fleet-node-agent");
        assert!(manifest
            .runtime_profile
            .capabilities
            .iter()
            .any(|capability| capability == "fleet.node.bootstrap"));
        assert!(manifest
            .runtime_profile
            .capabilities
            .iter()
            .any(|capability| capability == "fleet.deployment.rollback"));
        assert_eq!(
            manifest.runtime_profile.security.credential_mode,
            "enterprise_os_credential_ref_vault_hmac"
        );
        assert!(manifest.runtime_profile.security.attestation_required);
        assert!(manifest.requires_safety_gate("fleet_deployment_rollback"));
        assert!(manifest.requires_safety_gate("fleet_deployment_install"));
    }

    #[test]
    fn test_host_guardian_manifest_validates_current_host_artifact() {
        let dir = tempfile::tempdir().unwrap();
        let artifact_path = dir.path().join("agentx");
        std::fs::write(&artifact_path, b"agentx-linux-binary").unwrap();

        let manifest = host_guardian_manifest_from_artifact(
            "agent_x",
            "0.1.0",
            "agin-test",
            "inst-test",
            artifact_path,
            "systemd",
            "agentx-guardian.service",
            Some("system/system_integration.json".to_string()),
        )
        .unwrap();

        assert_eq!(
            manifest.schema_version,
            HOST_GUARDIAN_PACKAGE_SCHEMA_VERSION
        );
        assert_eq!(manifest.platform, ArtifactPlatform::current());
        assert_eq!(
            manifest.target_triple,
            ArtifactPlatform::current().to_target_triple()
        );
        assert!(manifest.size_bytes > 0);
        assert!(validate_host_guardian_current(&manifest).is_ok());
    }

    #[test]
    fn test_release_manifest_checksum() {
        let manifest = ReleaseManifest {
            version: "0.1.0".to_string(),
            product: "agentx".to_string(),
            release_name: "test".to_string(),
            release_notes: String::new(),
            artifacts: vec![ReleaseArtifact {
                filename: "test.tar.gz".to_string(),
                platform: ArtifactPlatform::LinuxX64,
                target_triple: "x86_64-unknown-linux-gnu".to_string(),
                size_bytes: 1024,
                checksum_sha256: "abc123".to_string(),
                signature_sha256: None,
                download_url: None,
                install_cmd: None,
                created_at: Utc::now(),
            }],
            min_upgrade_from: None,
            breaking_changes: vec![],
            released_at: Utc::now(),
            checksum_manifest: String::new(),
        };
        let checksum = manifest.compute_manifest_checksum();
        assert!(!checksum.is_empty());
    }

    #[test]
    fn test_version_compatibility() {
        let manifest = ReleaseManifest {
            version: "0.2.0".to_string(),
            product: "agentx".to_string(),
            release_name: "test".to_string(),
            release_notes: String::new(),
            artifacts: vec![],
            min_upgrade_from: Some("0.1.0".to_string()),
            breaking_changes: vec![],
            released_at: Utc::now(),
            checksum_manifest: String::new(),
        };
        assert!(manifest.is_compatible_upgrade_from("0.1.0"));
        assert!(manifest.is_compatible_upgrade_from("0.1.5"));
        assert!(!manifest.is_compatible_upgrade_from("0.0.9"));
    }

    #[test]
    fn test_manifest_transparency_blocks_missing_or_mismatched_local_artifact() {
        let dir = tempfile::tempdir().unwrap();
        let mut manifest = ReleaseManifest {
            version: "0.1.0".to_string(),
            product: "agentx".to_string(),
            release_name: "test".to_string(),
            release_notes: String::new(),
            artifacts: ArtifactPlatform::all()
                .into_iter()
                .map(|platform| ReleaseArtifact {
                    filename: format!("agentx-{}.tar.gz", platform.to_target_triple()),
                    platform,
                    target_triple: platform.to_target_triple().to_string(),
                    size_bytes: 4,
                    checksum_sha256: "badchecksum".to_string(),
                    signature_sha256: None,
                    download_url: None,
                    install_cmd: Some(format!(
                        "tar -xzf {} && ./install.sh",
                        platform.to_target_triple()
                    )),
                    created_at: Utc::now(),
                })
                .collect(),
            min_upgrade_from: None,
            breaking_changes: vec![],
            released_at: Utc::now(),
            checksum_manifest: String::new(),
        };
        manifest.checksum_manifest = manifest.compute_manifest_checksum();
        let report = release_transparency_report_with_root(&manifest, Some(dir.path()));
        assert!(!report.ready_for_distribution);
        assert_eq!(
            report.missing_local_artifacts.len(),
            ArtifactPlatform::all().len()
        );

        let first = &manifest.artifacts[0];
        std::fs::write(dir.path().join(&first.filename), b"data").unwrap();
        let report = release_transparency_report_with_root(&manifest, Some(dir.path()));
        assert!(!report.ready_for_distribution);
        assert!(!report.checksum_mismatches.is_empty());
    }

    #[test]
    fn test_manifest_transparency_blocks_remote_only_artifacts() {
        let mut manifest = ReleaseManifest {
            version: "0.1.0".to_string(),
            product: "agentx".to_string(),
            release_name: "test".to_string(),
            release_notes: String::new(),
            artifacts: ArtifactPlatform::all()
                .into_iter()
                .map(|platform| ReleaseArtifact {
                    filename: format!("agentx-{}.tar.gz", platform.to_target_triple()),
                    platform,
                    target_triple: platform.to_target_triple().to_string(),
                    size_bytes: 4,
                    checksum_sha256: "abc".to_string(),
                    signature_sha256: None,
                    download_url: Some("https://example.invalid/agentx.tar.gz".to_string()),
                    install_cmd: Some(format!(
                        "tar -xzf {} && ./install.sh",
                        platform.to_target_triple()
                    )),
                    created_at: Utc::now(),
                })
                .collect(),
            min_upgrade_from: None,
            breaking_changes: vec![],
            released_at: Utc::now(),
            checksum_manifest: String::new(),
        };
        manifest.checksum_manifest = manifest.compute_manifest_checksum();
        let report = release_transparency_report(&manifest);
        assert!(!report.ready_for_distribution);
        assert_eq!(
            report.unsigned_or_unverifiable_artifacts.len(),
            ArtifactPlatform::all().len()
        );
    }

    #[test]
    fn test_manifest_store_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let store = ManifestStore::new(dir.path().to_path_buf());
        let mut manifest = ReleaseManifest {
            version: "0.1.0".to_string(),
            product: "agentx".to_string(),
            release_name: "test".to_string(),
            release_notes: String::new(),
            artifacts: vec![],
            min_upgrade_from: None,
            breaking_changes: vec![],
            released_at: Utc::now(),
            checksum_manifest: String::new(),
        };
        manifest.checksum_manifest = manifest.compute_manifest_checksum();
        store.save(&manifest).unwrap();
        let loaded = store.load("0.1.0").unwrap();
        assert_eq!(loaded.version, "0.1.0");
        assert_eq!(loaded.product, "agentx");
    }

    #[test]
    fn test_artifact_matrix() {
        let matrix = ArtifactMatrix::for_version("0.1.0");
        assert_eq!(matrix.artifacts.len(), 5);
        assert_eq!(matrix.version, "0.1.0");
    }

    #[test]
    fn test_manifest_transparency_blocks_incomplete_artifact_matrix() {
        let mut manifest = ReleaseManifest {
            version: "0.1.0".to_string(),
            product: "agentx".to_string(),
            release_name: "test".to_string(),
            release_notes: String::new(),
            artifacts: vec![ReleaseArtifact {
                filename: "agentx-0.1.0-linux.tar.gz".to_string(),
                platform: ArtifactPlatform::LinuxX64,
                target_triple: "x86_64-unknown-linux-musl".to_string(),
                size_bytes: 0,
                checksum_sha256: String::new(),
                signature_sha256: None,
                download_url: None,
                install_cmd: Some("tar -xzf agentx.tar.gz && ./install.sh".to_string()),
                created_at: Utc::now(),
            }],
            min_upgrade_from: None,
            breaking_changes: vec![],
            released_at: Utc::now(),
            checksum_manifest: String::new(),
        };
        manifest.checksum_manifest = manifest.compute_manifest_checksum();
        let report = release_transparency_report(&manifest);
        assert!(!report.ready_for_distribution);
        assert_eq!(report.artifact_count, 1);
        assert!(!report.missing_platforms.is_empty());
        assert_eq!(report.empty_checksums.len(), 1);
        assert_eq!(report.zero_sized_artifacts.len(), 1);
    }
}

