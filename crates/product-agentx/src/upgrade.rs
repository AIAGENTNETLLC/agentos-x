use crate::manifest::RuntimeProfileMetadata;
use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use utoipa::ToSchema;

// ── 搬入 soul 的类型，re-export 保持旧路径（crate::upgrade::X）兼容 ──────────
pub use agentx_soul::lifecycle::{UpgradeAcceptanceEvidence, UpgradeEvidenceKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum UpgradeStatus {
    NotStarted,
    Checking,
    Ready,
    InProgress,
    Completed,
    Failed,
    RolledBack,
}

/// Process exit code for CLI after upgrade execute (T0).
/// - Completed → 0
/// - RolledBack → 2（升级失败但产品已自动回滚到 checkpoint）
/// - Failed / 其它 → 1
pub fn upgrade_process_exit_code(status: &UpgradeStatus) -> i32 {
    match status {
        UpgradeStatus::Completed => 0,
        UpgradeStatus::RolledBack => 2,
        _ => 1,
    }
}

#[cfg(test)]
mod upgrade_exit_code_tests {
    use super::*;
    #[test]
    fn completed_is_zero() {
        assert_eq!(upgrade_process_exit_code(&UpgradeStatus::Completed), 0);
    }
    #[test]
    fn failed_is_one() {
        assert_eq!(upgrade_process_exit_code(&UpgradeStatus::Failed), 1);
    }
    #[test]
    fn rolled_back_is_two() {
        assert_eq!(upgrade_process_exit_code(&UpgradeStatus::RolledBack), 2);
    }
}


#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct UpgradePlan {
    pub plan_id: String,
    pub from_version: String,
    pub to_version: String,
    #[serde(default)]
    pub runtime_profile: RuntimeProfileMetadata,
    pub status: UpgradeStatus,
    pub compatibility: CompatibilityResult,
    pub checkpoint: RollbackCheckpoint,
    pub steps: Vec<UpgradeStep>,
    pub created_at: DateTime<Utc>,
    pub started_at: Option<DateTime<Utc>>,
    pub completed_at: Option<DateTime<Utc>>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CompatibilityResult {
    pub compatible: bool,
    pub from_version: String,
    pub to_version: String,
    pub min_upgrade_from: Option<String>,
    pub breaking_changes: Vec<String>,
    pub warnings: Vec<String>,
    #[serde(default)]
    pub runtime_profile: RuntimeProfileMetadata,
    pub checked_at: DateTime<Utc>,
}

impl CompatibilityResult {
    pub fn check(
        from: &str,
        to: &str,
        min_upgrade_from: Option<&str>,
        breaking: &[String],
    ) -> Self {
        let compatible = if let Some(min) = min_upgrade_from {
            version_gte(from, min)
        } else {
            true
        };
        Self {
            compatible,
            from_version: from.to_string(),
            to_version: to.to_string(),
            min_upgrade_from: min_upgrade_from.map(|s| s.to_string()),
            breaking_changes: breaking.to_vec(),
            warnings: Vec::new(),
            runtime_profile: RuntimeProfileMetadata::l3_full_agent_runtime(),
            checked_at: Utc::now(),
        }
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum UpgradeStepType {
    PreCheck,
    Backup,
    Download,
    Verify,
    StopAgent,
    ApplyFiles,
    RunMigration,
    PostCheck,
    StartAgent,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct UpgradeStep {
    pub step_type: UpgradeStepType,
    pub description: String,
    pub completed: bool,
    pub error: Option<String>,
}

/// One file captured under `checkpoints/files/` for restore.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CheckpointFileEntry {
    /// Relative name under `checkpoints/files/` (e.g. `agent.config.json`, `system/usr_local_bin_agentx`).
    pub backup_name: String,
    pub sha256: String,
    /// Absolute path if system-scoped; empty / relative = under AGENTX_HOME.
    #[serde(default)]
    pub absolute_restore: Option<String>,
    /// Relative to AGENTX_HOME when `absolute_restore` is None.
    #[serde(default)]
    pub home_relative: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RollbackCheckpoint {
    pub checkpoint_id: String,
    pub version: String,
    pub created_at: DateTime<Utc>,
    pub config_snapshot: String,
    pub identity_snapshot: String,
    pub binary_sha256: Option<String>,
    pub data_snapshot_path: Option<String>,
    pub checksum: String,
    /// Pre-upgrade `runtime.version` / `version` stamp content (home).
    #[serde(default)]
    pub version_stamp: Option<String>,
    /// Expanded file inventory (version stamps, /usr/local/bin/agentx, control-center, …).
    #[serde(default)]
    pub file_entries: Vec<CheckpointFileEntry>,
    /// True when product auto-rollback ran after a failed step (audit hint).
    #[serde(default)]
    pub auto_rollback_armed: bool,
}

impl RollbackCheckpoint {
    pub fn create(version: &str, config_json: &str, identity_json: &str) -> Self {
        Self::create_with_binary(version, config_json, identity_json, None)
    }

    pub fn create_with_binary(
        version: &str,
        config_json: &str,
        identity_json: &str,
        binary_sha256: Option<String>,
    ) -> Self {
        Self::create_full(
            version,
            config_json,
            identity_json,
            binary_sha256,
            None,
            Vec::new(),
        )
    }

    pub fn create_full(
        version: &str,
        config_json: &str,
        identity_json: &str,
        binary_sha256: Option<String>,
        version_stamp: Option<String>,
        file_entries: Vec<CheckpointFileEntry>,
    ) -> Self {
        let checksum = Self::checksum(
            version,
            config_json,
            identity_json,
            binary_sha256.as_deref(),
            version_stamp.as_deref(),
            &file_entries,
        );

        Self {
            checkpoint_id: format!("cp-{}", uuid::Uuid::new_v4()),
            version: version.to_string(),
            created_at: Utc::now(),
            config_snapshot: config_json.to_string(),
            identity_snapshot: identity_json.to_string(),
            binary_sha256,
            data_snapshot_path: None,
            checksum,
            version_stamp,
            file_entries,
            auto_rollback_armed: true,
        }
    }

    fn checksum(
        version: &str,
        config_json: &str,
        identity_json: &str,
        binary_sha256: Option<&str>,
        version_stamp: Option<&str>,
        file_entries: &[CheckpointFileEntry],
    ) -> String {
        let mut hasher = Sha256::new();
        hasher.update(config_json.as_bytes());
        hasher.update(identity_json.as_bytes());
        hasher.update(version.as_bytes());
        if let Some(binary_sha256) = binary_sha256 {
            hasher.update(binary_sha256.as_bytes());
        }
        // Backward-compatible: only fold expanded fields when present (old checkpoints have empty).
        if let Some(stamp) = version_stamp {
            hasher.update(b"|vstamp|");
            hasher.update(stamp.as_bytes());
        }
        if !file_entries.is_empty() {
            hasher.update(b"|files|");
            for e in file_entries {
                hasher.update(e.backup_name.as_bytes());
                hasher.update(e.sha256.as_bytes());
                if let Some(a) = &e.absolute_restore {
                    hasher.update(a.as_bytes());
                }
                if let Some(h) = &e.home_relative {
                    hasher.update(h.as_bytes());
                }
            }
        }
        hex::encode(hasher.finalize())
    }

    pub fn verify(&self) -> bool {
        let computed = Self::checksum(
            &self.version,
            &self.config_snapshot,
            &self.identity_snapshot,
            self.binary_sha256.as_deref(),
            self.version_stamp.as_deref(),
            &self.file_entries,
        );
        computed == self.checksum
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct RollbackResult {
    pub checkpoint_id: String,
    pub from_version: String,
    pub to_version: String,
    pub success: bool,
    pub rolled_back_at: DateTime<Utc>,
    pub error: Option<String>,
}

// ── UpgradeEvidenceKind / UpgradeAcceptanceEvidence 已搬入 soul ──────────────
// 两个依赖操作类型的构造器改为 product 侧自由函数（不破坏 orphan rule）。

/// 从 UpgradePlan 构造 UpgradeAcceptanceEvidence（原 inherent impl::from_plan）。
pub(crate) fn evidence_from_plan(plan: &UpgradePlan) -> UpgradeAcceptanceEvidence {
    let steps_completed = plan.steps.iter().filter(|step| step.completed).count();
    let mut blockers = Vec::new();
    if plan.status == UpgradeStatus::Failed {
        blockers.push(
            plan.error
                .clone()
                .unwrap_or_else(|| "upgrade failed without detailed step error".to_string()),
        );
    }
    if !plan.checkpoint.verify() {
        blockers.push("rollback checkpoint verification failed".to_string());
    }
    let success = plan.status == UpgradeStatus::Completed && blockers.is_empty();
    let kind = match plan.status {
        UpgradeStatus::Completed => UpgradeEvidenceKind::UpgradeCompleted,
        UpgradeStatus::Failed => UpgradeEvidenceKind::UpgradeFailed,
        _ => UpgradeEvidenceKind::PlanCreated,
    };
    UpgradeAcceptanceEvidence {
        evidence_id: format!("upg-ev-{}", uuid::Uuid::new_v4()),
        kind,
        plan_id: Some(plan.plan_id.clone()),
        checkpoint_id: Some(plan.checkpoint.checkpoint_id.clone()),
        from_version: plan.from_version.clone(),
        to_version: plan.to_version.clone(),
        success,
        steps_total: plan.steps.len(),
        steps_completed,
        blockers,
        generated_at: Utc::now(),
    }
}

/// 从 RollbackResult 构造 UpgradeAcceptanceEvidence（原 inherent impl::from_rollback）。
pub(crate) fn evidence_from_rollback(result: &RollbackResult) -> UpgradeAcceptanceEvidence {
    UpgradeAcceptanceEvidence {
        evidence_id: format!("upg-ev-{}", uuid::Uuid::new_v4()),
        kind: if result.success {
            UpgradeEvidenceKind::RollbackCompleted
        } else {
            UpgradeEvidenceKind::RollbackFailed
        },
        plan_id: None,
        checkpoint_id: Some(result.checkpoint_id.clone()),
        from_version: result.from_version.clone(),
        to_version: result.to_version.clone(),
        success: result.success,
        steps_total: 1,
        steps_completed: usize::from(result.success),
        blockers: result.error.clone().into_iter().collect(),
        generated_at: Utc::now(),
    }
}

#[derive(Debug, thiserror::Error)]
pub enum UpgradeError {
    #[error("incompatible version: {from} -> {to}")]
    Incompatible { from: String, to: String },
    #[error("upgrade already in progress")]
    AlreadyInProgress,
    #[error("no upgrade in progress")]
    NotInProgress,
    #[error("checkpoint not found: {0}")]
    CheckpointNotFound(String),
    #[error("checkpoint verification failed: {0}")]
    CheckpointVerificationFailed(String),
    #[error("upgrade step failed: {0}")]
    StepFailed(String),
    #[error("download failed: {0}")]
    DownloadFailed(String),
    #[error("apply failed: {0}")]
    ApplyFailed(String),
    #[error("rollback failed: {0}")]
    RollbackFailed(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("serde error: {0}")]
    Serde(#[from] serde_json::Error),
    /// OTA 签名链验证失败（任务 ③·Ed25519 验签 / sha256 / 拒降级任一不过·拒升级）。
    #[error("OTA 验签链失败: {0}")]
    OtaVerification(#[from] crate::ota_verify::OtaVerifyError),
}

pub struct UpgradeExecutor {
    storage_path: PathBuf,
    current_plan: Option<UpgradePlan>,
    local_package_path: Option<PathBuf>,
    /// OTA 签名链上下文（B-1 T3·任务 ③）：设置后 Verify 步骤走 Ed25519 验签链
    /// （`ota_verify::verify_ota_chain`：验签 + sha256 + 拒降级）**前置**于落系统，
    /// 取代/前置原 sha256-only 校验。未设置则回退原 env sha256-only 路径（兼容）。
    ota_context: Option<OtaUpgradeContext>,
}

/// OTA 升级签名上下文（任务 ③·把 ota_verify 验签链接进 UpgradeExecutor）。
///
/// 调用方（CLI / daemon OTA 编排）下载 manifest 7 字段 + signature 后构造此上下文并
/// `set_ota_context`，执行升级时 Verify 步骤会用它跑全验签链。公钥默认从烤进镜像的
/// `ota_verify::PUBKEYS_PATH`（`/etc/agentx/ota/pubkeys.ed25519`）加载，可覆盖（测试用）。
#[derive(Debug, Clone)]
pub struct OtaUpgradeContext {
    /// manifest 7 个签名字段（本地不信传入 canonical·按字段重构）。
    pub manifest: crate::ota_verify::OtaManifest,
    /// 制品签名（标准 base64 的 64 字节 Ed25519 签名）。
    pub signature_b64: String,
    /// 公钥文件路径（默认烤进镜像的 PUBKEYS_PATH）。
    pub pubkeys_path: PathBuf,
    /// 显式降级标志（默认 false·拒降级）。
    pub force_downgrade: bool,
}

impl OtaUpgradeContext {
    /// 用默认烤进公钥路径构造（生产路径）。
    pub fn new(manifest: crate::ota_verify::OtaManifest, signature_b64: impl Into<String>) -> Self {
        Self {
            manifest,
            signature_b64: signature_b64.into(),
            pubkeys_path: PathBuf::from(crate::ota_verify::PUBKEYS_PATH),
            force_downgrade: false,
        }
    }

    /// 覆盖公钥文件路径（测试 / 非默认部署用）。
    pub fn with_pubkeys_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.pubkeys_path = path.into();
        self
    }

    /// 显式允许降级（调用方带 --force·跳过拒降级）。
    pub fn with_force_downgrade(mut self, force: bool) -> Self {
        self.force_downgrade = force;
        self
    }
}

fn runtime_binary_filename() -> &'static str {
    if cfg!(windows) {
        "agentx.exe"
    } else {
        "agentx"
    }
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), std::io::Error> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        let to = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_recursive(&entry.path(), &to)?;
        } else if ty.is_file() {
            if let Some(parent) = to.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::copy(entry.path(), &to)?;
        }
    }
    Ok(())
}

fn file_sha256(path: &Path) -> Result<String, std::io::Error> {
    let bytes = std::fs::read(path)?;
    Ok(hex::encode(Sha256::digest(&bytes)))
}

impl UpgradeExecutor {
    pub fn new(storage_path: PathBuf) -> Self {
        Self {
            storage_path,
            current_plan: None,
            local_package_path: None,
            ota_context: None,
        }
    }

    pub fn with_local_package_path(mut self, package_path: impl Into<PathBuf>) -> Self {
        self.local_package_path = Some(package_path.into());
        self
    }

    pub fn set_local_package_path(&mut self, package_path: impl Into<PathBuf>) {
        self.local_package_path = Some(package_path.into());
    }

    /// 设置 OTA 签名链上下文（任务 ③）：之后 Verify 步骤走 Ed25519 验签链前置。
    pub fn set_ota_context(&mut self, context: OtaUpgradeContext) {
        self.ota_context = Some(context);
    }

    /// 链式设置 OTA 签名链上下文。
    pub fn with_ota_context(mut self, context: OtaUpgradeContext) -> Self {
        self.ota_context = Some(context);
        self
    }

    pub fn plans_path(&self) -> PathBuf {
        self.storage_path.join("upgrade_plans")
    }

    pub fn checkpoints_path(&self) -> PathBuf {
        self.storage_path.join("checkpoints")
    }

    pub fn evidence_path(&self) -> PathBuf {
        self.storage_path.join("upgrade_evidence")
    }

    fn save_acceptance_evidence(
        &self,
        evidence: &UpgradeAcceptanceEvidence,
    ) -> Result<(), UpgradeError> {
        std::fs::create_dir_all(self.evidence_path())?;
        let path = self
            .evidence_path()
            .join(format!("{}.json", evidence.evidence_id));
        let data = serde_json::to_string_pretty(evidence)?;
        std::fs::write(path, data)?;
        Ok(())
    }

    pub fn list_acceptance_evidence(&self) -> Result<Vec<UpgradeAcceptanceEvidence>, UpgradeError> {
        let dir = self.evidence_path();
        if !dir.exists() {
            return Ok(Vec::new());
        }
        let mut evidence = Vec::new();
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            if entry
                .path()
                .extension()
                .map(|ext| ext == "json")
                .unwrap_or(false)
            {
                let data = std::fs::read_to_string(entry.path())?;
                if let Ok(item) = serde_json::from_str::<UpgradeAcceptanceEvidence>(&data) {
                    evidence.push(item);
                }
            }
        }
        evidence.sort_by(|a, b| b.generated_at.cmp(&a.generated_at));
        Ok(evidence)
    }

    pub fn create_plan(
        &mut self,
        from_version: &str,
        to_version: &str,
        min_upgrade_from: Option<&str>,
        breaking_changes: &[String],
    ) -> Result<UpgradePlan, UpgradeError> {
        if self.current_plan.is_some()
            && self.current_plan.as_ref().unwrap().status == UpgradeStatus::InProgress
        {
            return Err(UpgradeError::AlreadyInProgress);
        }

        let compatibility = CompatibilityResult::check(
            from_version,
            to_version,
            min_upgrade_from,
            breaking_changes,
        );
        if !compatibility.compatible {
            return Err(UpgradeError::Incompatible {
                from: from_version.to_string(),
                to: to_version.to_string(),
            });
        }

        let config_snapshot = self.read_config_snapshot();
        let identity_snapshot = self.read_identity_snapshot();
        let binary_sha256 = self.current_binary_sha256();
        let checkpoint = RollbackCheckpoint::create_with_binary(
            from_version,
            &config_snapshot,
            &identity_snapshot,
            binary_sha256,
        );

        let steps = vec![
            UpgradeStep {
                step_type: UpgradeStepType::PreCheck,
                description: "Pre-upgrade compatibility check".to_string(),
                completed: true,
                error: None,
            },
            UpgradeStep {
                step_type: UpgradeStepType::Backup,
                description: "Create rollback checkpoint".to_string(),
                completed: false,
                error: None,
            },
            UpgradeStep {
                step_type: UpgradeStepType::Download,
                description: format!("Download version {}", to_version),
                completed: false,
                error: None,
            },
            UpgradeStep {
                step_type: UpgradeStepType::Verify,
                description: "Verify download checksum".to_string(),
                completed: false,
                error: None,
            },
            UpgradeStep {
                step_type: UpgradeStepType::StopAgent,
                description: "Stop running agent".to_string(),
                completed: false,
                error: None,
            },
            UpgradeStep {
                step_type: UpgradeStepType::ApplyFiles,
                description: "Apply upgrade files".to_string(),
                completed: false,
                error: None,
            },
            UpgradeStep {
                step_type: UpgradeStepType::RunMigration,
                description: "Run data migrations".to_string(),
                completed: false,
                error: None,
            },
            UpgradeStep {
                step_type: UpgradeStepType::PostCheck,
                description: "Post-upgrade verification".to_string(),
                completed: false,
                error: None,
            },
            UpgradeStep {
                step_type: UpgradeStepType::StartAgent,
                description: "Start agent with new version".to_string(),
                completed: false,
                error: None,
            },
        ];

        let plan = UpgradePlan {
            plan_id: format!("plan-{}", uuid::Uuid::new_v4()),
            from_version: from_version.to_string(),
            to_version: to_version.to_string(),
            runtime_profile: RuntimeProfileMetadata::l3_full_agent_runtime(),
            status: UpgradeStatus::Ready,
            compatibility,
            checkpoint,
            steps,
            created_at: Utc::now(),
            started_at: None,
            completed_at: None,
            error: None,
        };

        self.current_plan = Some(plan.clone());
        self.save_plan(&plan)?;
        self.save_acceptance_evidence(&evidence_from_plan(&plan))?;
        Ok(plan)
    }

    fn read_config_snapshot(&self) -> String {
        let config_path = self.storage_path.join("config").join("agent.config.json");
        if config_path.exists() {
            std::fs::read_to_string(&config_path).unwrap_or_else(|_| "{}".to_string())
        } else {
            "{}".to_string()
        }
    }

    fn read_identity_snapshot(&self) -> String {
        let identity_path = self.storage_path.join("identity").join("identity.json");
        if identity_path.exists() {
            std::fs::read_to_string(&identity_path).unwrap_or_else(|_| "{}".to_string())
        } else {
            "{}".to_string()
        }
    }

    fn runtime_binary_path(&self) -> PathBuf {
        let name = if cfg!(windows) {
            "agentx.exe"
        } else {
            "agentx"
        };
        self.storage_path.join("bin").join(name)
    }

    fn current_binary_sha256(&self) -> Option<String> {
        file_sha256(&self.runtime_binary_path()).ok()
    }

    fn execute_pre_check(&self) -> Result<(), UpgradeError> {
        let config_path = self.storage_path.join("config").join("agent.config.json");
        if !config_path.exists() {
            return Err(UpgradeError::StepFailed(
                "config file not found".to_string(),
            ));
        }
        let identity_path = self.storage_path.join("identity").join("identity.json");
        if !identity_path.exists() {
            return Err(UpgradeError::StepFailed(
                "identity file not found".to_string(),
            ));
        }
        Ok(())
    }

    /// Capture one path into checkpoint files dir; returns entry if copied.
    fn backup_one_file(
        &self,
        backup_dir: &Path,
        src: &Path,
        backup_name: &str,
        home_relative: Option<&str>,
        absolute_restore: Option<&str>,
    ) -> Option<CheckpointFileEntry> {
        if !src.is_file() {
            return None;
        }
        let dst = backup_dir.join(backup_name);
        if let Some(parent) = dst.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if std::fs::copy(src, &dst).is_err() {
            return None;
        }
        let sha = file_sha256(&dst).ok()?;
        Some(CheckpointFileEntry {
            backup_name: backup_name.to_string(),
            sha256: sha,
            absolute_restore: absolute_restore.map(|s| s.to_string()),
            home_relative: home_relative.map(|s| s.to_string()),
        })
    }

    fn execute_backup(&self) -> Result<(), UpgradeError> {
        let cp_dir = self.checkpoints_path();
        std::fs::create_dir_all(&cp_dir)?;

        let plan = self
            .current_plan
            .as_ref()
            .ok_or(UpgradeError::NotInProgress)?;

        let config_path = self.storage_path.join("config").join("agent.config.json");
        let identity_path = self.storage_path.join("identity").join("identity.json");

        let config_json = if config_path.exists() {
            std::fs::read_to_string(&config_path).unwrap_or_default()
        } else {
            "{}".to_string()
        };
        let identity_json = if identity_path.exists() {
            std::fs::read_to_string(&identity_path).unwrap_or_default()
        } else {
            "{}".to_string()
        };
        let bin_path = self.runtime_binary_path();
        let binary_sha256 = file_sha256(&bin_path).ok();

        // Prefer runtime.version, then version
        let version_stamp = ["runtime.version", "version"]
            .iter()
            .find_map(|n| {
                let p = self.storage_path.join(n);
                std::fs::read_to_string(p)
                    .ok()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
            });

        let backup_dir = cp_dir.join("files");
        std::fs::create_dir_all(&backup_dir)?;

        let mut file_entries: Vec<CheckpointFileEntry> = Vec::new();

        // Home-scoped product surface
        if let Some(e) = self.backup_one_file(
            &backup_dir,
            &config_path,
            "agent.config.json",
            Some("config/agent.config.json"),
            None,
        ) {
            file_entries.push(e);
        }
        if let Some(e) = self.backup_one_file(
            &backup_dir,
            &identity_path,
            "identity.json",
            Some("identity/identity.json"),
            None,
        ) {
            file_entries.push(e);
        }
        if let Some(e) = self.backup_one_file(
            &backup_dir,
            &bin_path,
            runtime_binary_filename(),
            Some(&format!("bin/{}", runtime_binary_filename())),
            None,
        ) {
            file_entries.push(e);
        }
        for name in ["runtime.version", "version", "base-security.version"] {
            if let Some(e) = self.backup_one_file(
                &backup_dir,
                &self.storage_path.join(name),
                name,
                Some(name),
                None,
            ) {
                file_entries.push(e);
            }
        }

        // System paths (best-effort; restore only when writable / root)
        #[cfg(unix)]
        {
            let system_specs: &[(&str, &str)] = &[
                ("/usr/local/bin/agentx", "system/usr_local_bin_agentx"),
                ("/opt/agentx/runtime.version", "system/opt_agentx_runtime.version"),
                ("/opt/agentx/version", "system/opt_agentx_version"),
                (
                    "/opt/agentos-control-center/bin/agentos-control-center",
                    "system/opt_agentos_control_center_bin",
                ),
                (
                    "/etc/agentx/base-security.version",
                    "system/etc_agentx_base_security.version",
                ),
            ];
            for (abs, bak) in system_specs {
                if let Some(e) = self.backup_one_file(
                    &backup_dir,
                    Path::new(abs),
                    bak,
                    None,
                    Some(abs),
                ) {
                    file_entries.push(e);
                }
            }
        }

        let checkpoint = RollbackCheckpoint::create_full(
            &plan.from_version,
            &config_json,
            &identity_json,
            binary_sha256,
            version_stamp,
            file_entries,
        );

        let checkpoint_path = cp_dir.join(format!("{}.json", checkpoint.checkpoint_id));
        let data = serde_json::to_string_pretty(&checkpoint)
            .map_err(|e| UpgradeError::StepFailed(format!("checkpoint serialize: {}", e)))?;
        std::fs::write(&checkpoint_path, data)
            .map_err(|e| UpgradeError::StepFailed(format!("checkpoint write: {}", e)))?;

        // Also write latest pointer for auto-rollback discoverability
        let _ = std::fs::write(
            cp_dir.join("LATEST"),
            format!("{}\n", checkpoint.checkpoint_id),
        );

        Ok(())
    }

    fn download_upgrade_package(&self) -> Result<(), UpgradeError> {
        let plan = self
            .current_plan
            .as_ref()
            .ok_or(UpgradeError::NotInProgress)?;
        let download_dir = self.storage_path.join("upgrade_downloads");
        std::fs::create_dir_all(&download_dir)?;
        let archive_path = download_dir.join(format!("agentx-{}.tar.gz", plan.to_version));

        let local_package_path = self.local_package_path.clone().or_else(|| {
            std::env::var("AGENTX_UPGRADE_PACKAGE")
                .ok()
                .map(PathBuf::from)
        });
        if let Some(source) = local_package_path {
            if !source.exists() {
                return Err(UpgradeError::DownloadFailed(format!(
                    "local upgrade package not found: {}",
                    source.display()
                )));
            }
            std::fs::copy(&source, &archive_path).map_err(|e| {
                UpgradeError::DownloadFailed(format!("copy local upgrade package failed: {}", e))
            })?;
            return Ok(());
        }

        let base_url = std::env::var("AX_DELIVERY_URL").map_err(|_| {
            UpgradeError::DownloadFailed(
                "AX_DELIVERY_URL or AGENTX_UPGRADE_PACKAGE must be set; refusing placeholder release host".to_string(),
            )
        })?;
        let expected_sha256 = std::env::var("AGENTX_UPGRADE_SHA256").map_err(|_| {
            UpgradeError::DownloadFailed(
                "AGENTX_UPGRADE_SHA256 must be set for remote upgrade verification".to_string(),
            )
        })?;

        let client = reqwest::blocking::Client::builder()
            .timeout(std::time::Duration::from_secs(120))
            .no_proxy()
            .build()
            .map_err(|e| UpgradeError::DownloadFailed(format!("http client: {}", e)))?;

        let url = format!(
            "{}/agentx/{}/agentx-{}.tar.gz",
            base_url.trim_end_matches('/'),
            plan.to_version,
            plan.to_version
        );

        let resp = client
            .get(&url)
            .send()
            .map_err(|e| UpgradeError::DownloadFailed(format!("download request failed: {}", e)))?;

        if !resp.status().is_success() {
            return Err(UpgradeError::DownloadFailed(format!(
                "download failed (HTTP {})",
                resp.status()
            )));
        }

        let bytes = resp
            .bytes()
            .map_err(|e| UpgradeError::DownloadFailed(format!("read body failed: {}", e)))?;
        let actual = hex::encode(Sha256::digest(&bytes));
        if !actual.eq_ignore_ascii_case(expected_sha256.trim()) {
            return Err(UpgradeError::DownloadFailed(format!(
                "sha256 mismatch: expected {}, got {}",
                expected_sha256.trim(),
                actual
            )));
        }

        std::fs::write(&archive_path, &bytes)
            .map_err(|e| UpgradeError::DownloadFailed(format!("write archive failed: {}", e)))?;

        Ok(())
    }

    fn verify_download(&self) -> Result<(), UpgradeError> {
        let plan = self
            .current_plan
            .as_ref()
            .ok_or(UpgradeError::NotInProgress)?;
        let archive_path = self
            .storage_path
            .join("upgrade_downloads")
            .join(format!("agentx-{}.tar.gz", plan.to_version));
        if !archive_path.exists() {
            return Err(UpgradeError::DownloadFailed(
                "archive not found for verification".to_string(),
            ));
        }
        let bytes = std::fs::read(&archive_path)?;
        if bytes.is_empty() {
            return Err(UpgradeError::DownloadFailed("archive is empty".to_string()));
        }
        // 任务 ③：OTA 签名链前置——设置了 ota_context 就走 Ed25519 验签链（验签 + sha256 +
        // 拒降级），取代下面的 sha256-only env 路径。任一步失败 → OtaVerification 错误拒升级。
        if let Some(ctx) = &self.ota_context {
            let (pubkeys, _skipped) =
                crate::ota_verify::load_pubkeys_from_file(&ctx.pubkeys_path)?;
            crate::ota_verify::verify_ota_chain(
                &ctx.manifest,
                &ctx.signature_b64,
                &pubkeys,
                &bytes,
                &plan.from_version,
                ctx.force_downgrade,
            )?;
        }

        if let Ok(expected) = std::env::var("AGENTX_UPGRADE_SHA256") {
            let actual = hex::encode(Sha256::digest(&bytes));
            if !actual.eq_ignore_ascii_case(expected.trim()) {
                return Err(UpgradeError::DownloadFailed(format!(
                    "sha256 mismatch: expected {}, got {}",
                    expected.trim(),
                    actual
                )));
            }
        }
        Ok(())
    }

    fn stop_agent(&self) -> Result<(), UpgradeError> {
        let pidfile = self.storage_path.join("runtime").join("agentx.pid");
        if pidfile.exists() {
            let pid_str = std::fs::read_to_string(&pidfile).unwrap_or_default();
            if let Ok(pid) = pid_str.trim().parse::<u32>() {
                #[cfg(unix)]
                {
                    unsafe {
                        libc::kill(pid as i32, libc::SIGTERM);
                    }
                    std::thread::sleep(std::time::Duration::from_millis(500));
                    unsafe {
                        if libc::kill(pid as i32, 0) == 0 {
                            libc::kill(pid as i32, libc::SIGKILL);
                        }
                    }
                }
                #[cfg(not(unix))]
                {
                    let _ = std::process::Command::new("taskkill")
                        .args(["/PID", &pid.to_string(), "/F"])
                        .output();
                }
            }
        }
        Ok(())
    }

    fn apply_upgrade_files(&self) -> Result<(), UpgradeError> {
        let plan = self
            .current_plan
            .as_ref()
            .ok_or(UpgradeError::NotInProgress)?;
        let archive_path = self
            .storage_path
            .join("upgrade_downloads")
            .join(format!("agentx-{}.tar.gz", plan.to_version));

        if !archive_path.exists() {
            return Err(UpgradeError::ApplyFailed(
                "upgrade archive not found".to_string(),
            ));
        }

        let staging_dir = self.storage_path.join("upgrade_staging");
        if staging_dir.exists() {
            let _ = std::fs::remove_dir_all(&staging_dir);
        }
        std::fs::create_dir_all(&staging_dir)
            .map_err(|e| UpgradeError::ApplyFailed(format!("staging dir: {}", e)))?;

        #[cfg(unix)]
        {
            let output = std::process::Command::new("tar")
                .arg("xzf")
                .arg(&archive_path)
                .arg("-C")
                .arg(&staging_dir)
                .output()
                .map_err(|e| UpgradeError::ApplyFailed(format!("tar extract: {}", e)))?;

            if !output.status.success() {
                let stderr = String::from_utf8_lossy(&output.stderr);
                return Err(UpgradeError::ApplyFailed(format!(
                    "tar extract failed: {}",
                    stderr
                )));
            }
        }

        #[cfg(not(unix))]
        {
            let output = std::process::Command::new("powershell")
                .args([
                    "-Command",
                    &format!(
                        "Expand-Archive -Path '{}' -DestinationPath '{}'",
                        archive_path.display(),
                        staging_dir.display()
                    ),
                ])
                .output()
                .map_err(|e| UpgradeError::ApplyFailed(format!("extract: {}", e)))?;

            if !output.status.success() {
                return Err(UpgradeError::ApplyFailed("extract failed".to_string()));
            }
        }

        // ── 一体齐套 apply（UI 交接 §〇）：control-center → system-ui → agentx → version 戳 ──
        // 禁止：只拷 binary / 只跑半包仍标 Completed；control-center 在包内则必须落盘成功。

        let to_version = plan.to_version.clone();
        let control_center_install = staging_dir.join("control-center").join("install.sh");
        let control_center_bin = staging_dir
            .join("control-center")
            .join("opt")
            .join("agentos-control-center")
            .join("bin")
            .join("agentos-control-center");
        let has_control_center =
            control_center_install.is_file() || control_center_bin.is_file();
        let system_ui_install = staging_dir.join("system-ui").join("install.sh");
        let has_system_ui = system_ui_install.is_file();

        // 1) control-center 定版设置壳（先于 system-ui，便于 settings-shell 叠层）
        if has_control_center {
            #[cfg(unix)]
            {
                let script = if control_center_install.is_file() {
                    control_center_install.clone()
                } else {
                    // payload without install.sh — use co-located helper if we embedded it
                    staging_dir.join("control-center").join("install.sh")
                };
                if script.is_file() {
                    self.run_root_bash_script(&script, &staging_dir, &[("AGENTOS_OTA_VERSION", &to_version)])
                        .map_err(|e| {
                            UpgradeError::ApplyFailed(format!("control-center install: {e}"))
                        })?;
                } else {
                    // minimal inline: rsync prefix if present
                    let prefix = staging_dir
                        .join("control-center")
                        .join("opt")
                        .join("agentos-control-center");
                    if !prefix.is_dir() {
                        return Err(UpgradeError::ApplyFailed(
                            "control-center present in package but no install.sh and no opt/ tree"
                                .into(),
                        ));
                    }
                    let status = self
                        .run_root_command(
                            "bash",
                            &[
                                "-c",
                                "set -e; mkdir -p /opt; rsync -a --delete \"$1/\" /opt/agentos-control-center/; \
                             install -m 755 \"$1/bin/agentos-control-center\" /opt/agentos-control-center/bin/agentos-control-center 2>/dev/null || true",
                                "cc-inline",
                                prefix.to_str().unwrap_or(""),
                            ],
                            &staging_dir,
                            &[],
                        )
                        .map_err(|e| {
                            UpgradeError::ApplyFailed(format!("control-center inline spawn: {e}"))
                        })?;
                    if !status.success() {
                        return Err(UpgradeError::ApplyFailed(format!(
                            "control-center inline install failed (exit {:?})",
                            status.code()
                        )));
                    }
                }
                // 验收：包内声明 binary 必须落到 /opt
                let live = Path::new("/opt/agentos-control-center/bin/agentos-control-center");
                if !live.is_file() {
                    return Err(UpgradeError::ApplyFailed(
                        "control-center package present but /opt/agentos-control-center/bin/agentos-control-center missing after install"
                            .into(),
                    ));
                }
            }
            #[cfg(not(unix))]
            {
                return Err(UpgradeError::ApplyFailed(
                    "control-center OTA only supported on unix".into(),
                ));
            }
        }

        // 2) system-ui 元库 + web + launcher + privileged-settings（install.sh 内也会再装 CC）
        if has_system_ui {
            #[cfg(unix)]
            {
                self.run_root_bash_script(
                    &system_ui_install,
                    &staging_dir,
                    &[("AGENTOS_OTA_VERSION", &to_version)],
                )
                .map_err(|e| UpgradeError::ApplyFailed(format!("system-ui install: {e}")))?;
            }
            #[cfg(not(unix))]
            {
                return Err(UpgradeError::ApplyFailed(
                    "system-ui OTA only supported on unix".into(),
                ));
            }
        }

        // 3) base-security：仅当真是底座包（有 pool/ 或 pins 且非 UI 双轨 marker）
        let base_apply = staging_dir.join("base").join("apply.sh");
        let base_pins = staging_dir.join("base").join("package-pins.json");
        let base_pool = staging_dir.join("base").join("pool");
        let ui_dual_path_marker = base_pins.is_file()
            && std::fs::read_to_string(&base_pins)
                .map(|s| s.contains("UI dual-path") || s.contains("system-ui install"))
                .unwrap_or(false);
        let is_real_base_security =
            base_pool.is_dir() || (base_pins.is_file() && !ui_dual_path_marker && !has_system_ui);
        if is_real_base_security {
            #[cfg(unix)]
            {
                let flavor = std::env::var("AGENTOS_BASE_OTA_FLAVOR").unwrap_or_else(|_| {
                    if Path::new("/usr/bin/gnome-shell").exists()
                        || Path::new("/opt/agentos-control-center/bin/agentos-control-center")
                            .exists()
                    {
                        "desktop".into()
                    } else {
                        "server".into()
                    }
                });
                let script = if base_apply.exists() {
                    base_apply.clone()
                } else {
                    PathBuf::from("/usr/local/lib/agentos-base-security/apply-base-security.sh")
                };
                if !script.exists() {
                    return Err(UpgradeError::ApplyFailed(format!(
                        "base-security apply script missing: {}",
                        script.display()
                    )));
                }
                let status = std::process::Command::new("bash")
                    .arg(&script)
                    .arg(&flavor)
                    .env("BASE_SECURITY_PINS_JSON", &base_pins)
                    .env(
                        "BASE_SECURITY_POOL_DIR",
                        staging_dir.join("base").join("pool"),
                    )
                    .env(
                        "BASE_SECURITY_VERSION_HOME",
                        self.storage_path.join("base-security.version"),
                    )
                    .status()
                    .map_err(|e| {
                        UpgradeError::ApplyFailed(format!("base-security apply spawn: {e}"))
                    })?;
                if !status.success() {
                    return Err(UpgradeError::ApplyFailed(format!(
                        "base-security apply failed (exit {:?})",
                        status.code()
                    )));
                }
            }
            #[cfg(not(unix))]
            {
                return Err(UpgradeError::ApplyFailed(
                    "base-security OTA only supported on unix".into(),
                ));
            }
        }

        // 4) agentx binary → AGENTX_HOME/bin + 尽力同步 /usr/local/bin（root 时）
        let binary_name = runtime_binary_filename();
        let bin_src = [
            staging_dir.join("bin").join(binary_name),
            staging_dir.join(binary_name),
        ]
        .into_iter()
        .find(|path| path.exists());

        if let Some(bin_src) = bin_src {
            let bin_dst = self.runtime_binary_path();
            std::fs::create_dir_all(bin_dst.parent().unwrap())
                .map_err(|e| UpgradeError::ApplyFailed(format!("bin dir: {}", e)))?;
            std::fs::copy(&bin_src, &bin_dst)
                .map_err(|e| UpgradeError::ApplyFailed(format!("bin copy: {}", e)))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&bin_dst, std::fs::Permissions::from_mode(0o755));
                // root：同步公开路径，避免 CLI 仍跑旧 /usr/local/bin/agentx
                if unsafe { libc::geteuid() } == 0 {
                    let _ = std::fs::copy(&bin_src, Path::new("/usr/local/bin/agentx"));
                    let _ = std::fs::set_permissions(
                        Path::new("/usr/local/bin/agentx"),
                        std::fs::Permissions::from_mode(0o755),
                    );
                }
            }
        } else if !is_real_base_security && !has_system_ui && !has_control_center {
            return Err(UpgradeError::ApplyFailed(
                "agentx binary missing from upgrade archive".to_string(),
            ));
        }

        // 5) 强制 version 戳（禁止只 Completed 不改 version 文件）
        {
            let stamp = format!("{}\n", to_version);
            for name in ["runtime.version", "version"] {
                let path = self.storage_path.join(name);
                std::fs::write(&path, &stamp).map_err(|e| {
                    UpgradeError::ApplyFailed(format!("write {}: {e}", path.display()))
                })?;
            }
            #[cfg(unix)]
            if unsafe { libc::geteuid() } == 0 {
                let _ = std::fs::create_dir_all("/opt/agentx");
                let _ = std::fs::create_dir_all("/etc/agentx");
                let _ = std::fs::write("/opt/agentx/runtime.version", &stamp);
                let _ = std::fs::write("/opt/agentx/version", &stamp);
                let _ = std::fs::write("/etc/agentx/version", &stamp);
            }
            // Keep identity.json version in sync when present (must not outrank stamp files).
            let identity_path = self.storage_path.join("identity").join("identity.json");
            if identity_path.is_file() {
                if let Ok(raw) = std::fs::read_to_string(&identity_path) {
                    if let Ok(mut val) = serde_json::from_str::<serde_json::Value>(&raw) {
                        if let Some(obj) = val.as_object_mut() {
                            obj.insert(
                                "version".into(),
                                serde_json::Value::String(to_version.to_string()),
                            );
                            if let Ok(out) = serde_json::to_string_pretty(&val) {
                                let _ = std::fs::write(&identity_path, out);
                            }
                        }
                    }
                }
            }
        }

        let new_config = staging_dir.join("config").join("agent.config.json");
        if new_config.exists() {
            let config_dst = self.storage_path.join("config").join("agent.config.json");
            let _ = std::fs::copy(&new_config, &config_dst);
        }

        // web/ → AGENTX_HOME（API 亦装 /usr/share via system-ui-install）
        let web_src = staging_dir.join("web");
        if web_src.is_dir() {
            let web_dst = self.storage_path.join("web");
            let _ = copy_dir_recursive(&web_src, &web_dst);
        }

        Ok(())
    }

    /// 以 root（或 sudo -n）跑 bash 脚本；失败返回 ApplyFailed 文案。
    #[cfg(unix)]
    fn run_root_bash_script(
        &self,
        script: &Path,
        cwd: &Path,
        envs: &[(&str, &str)],
    ) -> Result<(), String> {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(script, std::fs::Permissions::from_mode(0o755));
        let status = self.run_root_command(
            "bash",
            &[script.to_str().unwrap_or("")],
            cwd,
            envs,
        )?;
        if !status.success() {
            return Err(format!(
                "{} failed (exit {:?}); need root or sudo -n",
                script.display(),
                status.code()
            ));
        }
        Ok(())
    }

    #[cfg(unix)]
    fn run_root_command(
        &self,
        program: &str,
        args: &[&str],
        cwd: &Path,
        envs: &[(&str, &str)],
    ) -> Result<std::process::ExitStatus, String> {
        let is_root = unsafe { libc::geteuid() } == 0;
        let mut cmd = if is_root {
            let mut c = std::process::Command::new(program);
            c.args(args);
            for (k, v) in envs {
                c.env(k, v);
            }
            c
        } else {
            // sudo 默认 env_reset，必须 env K=V 显式传入（否则 AGENTOS_OTA_VERSION 丢失）
            let mut c = std::process::Command::new("sudo");
            c.arg("-n");
            c.arg("env");
            for (k, v) in envs {
                c.arg(format!("{k}={v}"));
            }
            c.arg(program);
            c.args(args);
            c
        };
        cmd.current_dir(cwd);
        cmd.status()
            .map_err(|e| format!("spawn {program}: {e}"))
    }

    #[cfg(not(unix))]
    fn run_root_bash_script(
        &self,
        _script: &Path,
        _cwd: &Path,
        _envs: &[(&str, &str)],
    ) -> Result<(), String> {
        Err("root bash only on unix".into())
    }

    #[cfg(not(unix))]
    fn run_root_command(
        &self,
        _program: &str,
        _args: &[&str],
        _cwd: &Path,
        _envs: &[(&str, &str)],
    ) -> Result<std::process::ExitStatus, String> {
        Err("root command only on unix".into())
    }

    fn run_migrations(&self) -> Result<(), UpgradeError> {
        let plan = self
            .current_plan
            .as_ref()
            .ok_or(UpgradeError::NotInProgress)?;
        let migration_dir = self.storage_path.join("migrations");
        let mut migration_paths = Vec::new();
        if migration_dir.exists() {
            for entry in std::fs::read_dir(&migration_dir)
                .map_err(|e| UpgradeError::StepFailed(format!("migration dir read: {}", e)))?
            {
                let path = entry
                    .map_err(|e| UpgradeError::StepFailed(format!("migration entry read: {}", e)))?
                    .path();
                if path.extension().map(|ext| ext == "sql").unwrap_or(false) {
                    migration_paths.push(path);
                }
            }
        }
        migration_paths.sort();

        let generated_at = Utc::now();
        let migrations = migration_paths
            .iter()
            .map(|path| {
                let sha256 = file_sha256(path)
                    .map_err(|e| UpgradeError::StepFailed(format!("migration hash: {}", e)))?;
                Ok(serde_json::json!({
                    "file_name": path.file_name().and_then(|name| name.to_str()).unwrap_or_default(),
                    "path": path,
                    "sha256": sha256,
                    "status": "recorded_not_applied",
                    "recorded_at": generated_at,
                }))
            })
            .collect::<Result<Vec<_>, UpgradeError>>()?;

        let evidence_dir = self.evidence_path().join("migrations");
        std::fs::create_dir_all(&evidence_dir)?;
        let evidence = serde_json::json!({
            "evidence_type": "migration_manifest_record",
            "execution_status": "recorded_not_applied",
            "plan_id": plan.plan_id,
            "from_version": plan.from_version,
            "to_version": plan.to_version,
            "migration_dir": migration_dir,
            "migration_count": migrations.len(),
            "migrations": migrations,
            "generated_at": generated_at,
        });
        std::fs::write(
            evidence_dir.join(format!("{}-migration-manifest-record.json", plan.plan_id)),
            serde_json::to_string_pretty(&evidence)?,
        )?;
        Ok(())
    }

    fn post_upgrade_check(&self) -> Result<(), UpgradeError> {
        let plan = self
            .current_plan
            .as_ref()
            .ok_or(UpgradeError::NotInProgress)?;
        let config_path = self.storage_path.join("config").join("agent.config.json");
        if !config_path.exists() {
            return Err(UpgradeError::ApplyFailed(
                "post-check: config file missing after upgrade".to_string(),
            ));
        }
        let bin_path = self.runtime_binary_path();
        if !bin_path.is_file() {
            return Err(UpgradeError::ApplyFailed(
                "post-check: runtime binary missing after upgrade".to_string(),
            ));
        }
        // version 戳必须与 plan.to_version 一致（防假 Completed）
        let version_path = self.storage_path.join("runtime.version");
        if version_path.is_file() {
            let v = std::fs::read_to_string(&version_path)
                .unwrap_or_default()
                .trim()
                .to_string();
            if v != plan.to_version {
                return Err(UpgradeError::ApplyFailed(format!(
                    "post-check: runtime.version={v:?} != plan.to_version={}",
                    plan.to_version
                )));
            }
        } else {
            return Err(UpgradeError::ApplyFailed(
                "post-check: runtime.version missing after upgrade".into(),
            ));
        }
        // 若包内曾有 control-center，升后 /opt 必须有 binary
        let staging_cc = self
            .storage_path
            .join("upgrade_staging")
            .join("control-center");
        if staging_cc.is_dir() {
            let live = Path::new("/opt/agentos-control-center/bin/agentos-control-center");
            if !live.is_file() {
                return Err(UpgradeError::ApplyFailed(
                    "post-check: package had control-center/ but live binary missing".into(),
                ));
            }
        }
        Ok(())
    }

    fn start_agent(&self) -> Result<(), UpgradeError> {
        let plan = self
            .current_plan
            .as_ref()
            .ok_or(UpgradeError::NotInProgress)?;
        let bin_path = self.runtime_binary_path();
        if !bin_path.is_file() {
            return Err(UpgradeError::StepFailed(
                "runtime binary missing; cannot prove upgraded agent start".to_string(),
            ));
        }
        let binary_sha256 = file_sha256(&bin_path)
            .map_err(|e| UpgradeError::StepFailed(format!("runtime binary hash: {}", e)))?;
        let runtime_dir = self.storage_path.join("runtime");
        std::fs::create_dir_all(&runtime_dir)?;
        let proof = serde_json::json!({
            "version": plan.to_version,
            "binary_path": bin_path,
            "binary_sha256": binary_sha256,
            "started_at": Utc::now(),
            "start_mode": "upgrade_acceptance_probe"
        });
        std::fs::write(
            runtime_dir.join("running-version.json"),
            serde_json::to_string_pretty(&proof)?,
        )?;
        Ok(())
    }

    fn load_latest_checkpoint_from_disk(&self) -> Option<RollbackCheckpoint> {
        let cp_dir = self.storage_path.join("checkpoints");
        // Prefer LATEST pointer
        if let Ok(id) = std::fs::read_to_string(cp_dir.join("LATEST")) {
            let id = id.trim();
            if !id.is_empty() {
                let path = cp_dir.join(format!("{}.json", id));
                if let Ok(data) = std::fs::read_to_string(&path) {
                    if let Ok(cp) = serde_json::from_str::<RollbackCheckpoint>(&data) {
                        return Some(cp);
                    }
                }
            }
        }
        let mut latest_cp: Option<RollbackCheckpoint> = None;
        let mut latest_ts: i64 = 0;
        if let Ok(entries) = std::fs::read_dir(&cp_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().map(|e| e == "json").unwrap_or(false) {
                    if let Ok(data) = std::fs::read_to_string(&path) {
                        if let Ok(cp) = serde_json::from_str::<RollbackCheckpoint>(&data) {
                            let ts = path
                                .metadata()
                                .ok()
                                .and_then(|m| m.modified().ok())
                                .map(|t| {
                                    t.duration_since(std::time::UNIX_EPOCH)
                                        .unwrap_or_default()
                                        .as_secs() as i64
                                })
                                .unwrap_or(0);
                            if ts >= latest_ts {
                                latest_ts = ts;
                                latest_cp = Some(cp);
                            }
                        }
                    }
                }
            }
        }
        latest_cp
    }

    /// Product-grade execute: short-circuit on first step error; after Backup
    /// succeeds, any later failure **auto-rollback** to checkpoint (not ops 宇回退).
    pub fn execute(&mut self) -> Result<UpgradePlan, UpgradeError> {
        {
            let plan = self
                .current_plan
                .as_mut()
                .ok_or(UpgradeError::NotInProgress)?;
            if plan.status != UpgradeStatus::Ready {
                return Err(UpgradeError::NotInProgress);
            }
            plan.status = UpgradeStatus::InProgress;
            plan.started_at = Some(Utc::now());
        }

        let pending: Vec<(usize, UpgradeStepType)> = {
            let plan = self
                .current_plan
                .as_ref()
                .ok_or(UpgradeError::NotInProgress)?;
            plan.steps
                .iter()
                .enumerate()
                .filter(|(_, s)| !s.completed)
                .map(|(i, s)| (i, s.step_type))
                .collect()
        };

        let mut backup_done = false;
        let mut failed_step: Option<String> = None;

        for (idx, step_type) in pending {
            let result = match step_type {
                UpgradeStepType::PreCheck => self.execute_pre_check(),
                UpgradeStepType::Backup => self.execute_backup(),
                UpgradeStepType::Download => self.download_upgrade_package(),
                UpgradeStepType::Verify => self.verify_download(),
                UpgradeStepType::StopAgent => self.stop_agent(),
                UpgradeStepType::ApplyFiles => self.apply_upgrade_files(),
                UpgradeStepType::RunMigration => self.run_migrations(),
                UpgradeStepType::PostCheck => self.post_upgrade_check(),
                UpgradeStepType::StartAgent => self.start_agent(),
            };

            match result {
                Ok(()) => {
                    {
                        let plan = self
                            .current_plan
                            .as_mut()
                            .ok_or(UpgradeError::NotInProgress)?;
                        plan.steps[idx].completed = true;
                    }
                    if step_type == UpgradeStepType::Backup {
                        backup_done = true;
                        if let Some(cp) = self.load_latest_checkpoint_from_disk() {
                            if let Some(plan) = self.current_plan.as_mut() {
                                plan.checkpoint = cp;
                            }
                        }
                    }
                }
                Err(e) => {
                    let plan = self
                        .current_plan
                        .as_mut()
                        .ok_or(UpgradeError::NotInProgress)?;
                    plan.steps[idx].error = Some(e.to_string());
                    failed_step = Some(format!("{}: {}", plan.steps[idx].description, e));
                    break; // short-circuit: never continue after first failure
                }
            }
        }

        if let Some(err) = failed_step {
            {
                let plan = self
                    .current_plan
                    .as_mut()
                    .ok_or(UpgradeError::NotInProgress)?;
                plan.status = UpgradeStatus::Failed;
                plan.error = Some(err.clone());
            }
            let failed_plan = self.current_plan.as_ref().unwrap().clone();
            self.save_plan(&failed_plan)?;
            self.save_acceptance_evidence(&evidence_from_plan(&failed_plan))?;

            // Auto-rollback only if Backup completed and checkpoint verifies
            if backup_done {
                if let Some(cp) = self.load_latest_checkpoint_from_disk() {
                    if let Some(plan) = self.current_plan.as_mut() {
                        plan.checkpoint = cp;
                    }
                }
                let can_roll = self
                    .current_plan
                    .as_ref()
                    .map(|p| p.checkpoint.verify())
                    .unwrap_or(false);
                if can_roll {
                    match self.rollback() {
                        Ok(rb) if rb.success => {
                            // rollback() sets RolledBack and saves evidence
                            let plan = self
                                .load_latest_plan()
                                .unwrap_or_else(|_| failed_plan.clone());
                            return Ok(plan);
                        }
                        Ok(rb) => {
                            // Partial rollback failure — stay Failed with detail
                            if let Ok(mut plan) = self.load_latest_plan() {
                                plan.status = UpgradeStatus::Failed;
                                plan.error = Some(format!(
                                    "{}; auto-rollback incomplete: {}",
                                    err,
                                    rb.error.unwrap_or_else(|| "unknown".into())
                                ));
                                self.current_plan = Some(plan.clone());
                                self.save_plan(&plan)?;
                                self.save_acceptance_evidence(&evidence_from_plan(&plan))?;
                                return Ok(plan);
                            }
                        }
                        Err(rb_err) => {
                            if let Some(plan) = self.current_plan.as_mut() {
                                plan.status = UpgradeStatus::Failed;
                                plan.error = Some(format!(
                                    "{}; auto-rollback error: {}",
                                    err, rb_err
                                ));
                                let p = plan.clone();
                                self.save_plan(&p)?;
                                self.save_acceptance_evidence(&evidence_from_plan(&p))?;
                                return Ok(p);
                            }
                        }
                    }
                }
            }

            let result = self.current_plan.as_ref().unwrap().clone();
            Ok(result)
        } else {
            let plan = self
                .current_plan
                .as_mut()
                .ok_or(UpgradeError::NotInProgress)?;
            plan.status = UpgradeStatus::Completed;
            plan.completed_at = Some(Utc::now());
            let result = plan.clone();
            self.save_plan(&result)?;
            self.save_acceptance_evidence(&evidence_from_plan(&result))?;
            Ok(result)
        }
    }

    pub fn rollback(&mut self) -> Result<RollbackResult, UpgradeError> {
        let plan = self
            .current_plan
            .as_ref()
            .ok_or(UpgradeError::NotInProgress)?;
        if !plan.checkpoint.verify() {
            return Err(UpgradeError::CheckpointVerificationFailed(
                plan.checkpoint.checkpoint_id.clone(),
            ));
        }
        let checkpoint = plan.checkpoint.clone();
        let from_version = plan.to_version.clone();
        let to_version = plan.from_version.clone();

        let config_path = self.storage_path.join("config").join("agent.config.json");
        let identity_path = self.storage_path.join("identity").join("identity.json");
        let bin_path = self.runtime_binary_path();
        if let Some(parent) = config_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        if let Some(parent) = identity_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        if let Some(parent) = bin_path.parent() {
            std::fs::create_dir_all(parent)?;
        }

        let mut rollback_errors: Vec<String> = Vec::new();
        let backup_dir = self.checkpoints_path().join("files");

        // Expanded inventory first (covers version stamps + system paths)
        if !checkpoint.file_entries.is_empty() {
            for entry in &checkpoint.file_entries {
                let src = backup_dir.join(&entry.backup_name);
                if !src.is_file() {
                    rollback_errors.push(format!(
                        "checkpoint file missing: {}",
                        entry.backup_name
                    ));
                    continue;
                }
                let dst = if let Some(abs) = &entry.absolute_restore {
                    PathBuf::from(abs)
                } else if let Some(rel) = &entry.home_relative {
                    self.storage_path.join(rel)
                } else {
                    // legacy names
                    match entry.backup_name.as_str() {
                        "agent.config.json" => config_path.clone(),
                        "identity.json" => identity_path.clone(),
                        n if n == runtime_binary_filename() => bin_path.clone(),
                        other => self.storage_path.join(other),
                    }
                };
                if let Some(parent) = dst.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                match std::fs::copy(&src, &dst) {
                    Ok(_) => {
                        #[cfg(unix)]
                        {
                            use std::os::unix::fs::PermissionsExt;
                            if entry.backup_name.contains("agentx")
                                || entry.backup_name.contains("control_center")
                                || entry.home_relative.as_deref()
                                    == Some(&format!("bin/{}", runtime_binary_filename()))
                            {
                                let _ = std::fs::set_permissions(
                                    &dst,
                                    std::fs::Permissions::from_mode(0o755),
                                );
                            }
                        }
                        if let Ok(actual) = file_sha256(&dst) {
                            if !actual.eq_ignore_ascii_case(&entry.sha256) {
                                rollback_errors.push(format!(
                                    "checksum mismatch restoring {}: expected {}, got {}",
                                    entry.backup_name, entry.sha256, actual
                                ));
                            }
                        }
                    }
                    Err(e) => {
                        // System paths may fail without root — non-fatal for home-only recovery
                        if entry.absolute_restore.is_some() {
                            // best-effort: note but don't fail whole product rollback
                            eprintln!(
                                "upgrade rollback: skip system path {} ({})",
                                dst.display(),
                                e
                            );
                        } else {
                            rollback_errors.push(format!(
                                "restore {} → {}: {}",
                                entry.backup_name,
                                dst.display(),
                                e
                            ));
                        }
                    }
                }
            }
        } else {
            // Legacy narrow restore (pre-expansion checkpoints)
            if !checkpoint.config_snapshot.is_empty() && checkpoint.config_snapshot != "{}" {
                if let Err(e) = std::fs::write(&config_path, &checkpoint.config_snapshot) {
                    rollback_errors.push(format!("config restore failed: {}", e));
                }
            }

            if !checkpoint.identity_snapshot.is_empty() && checkpoint.identity_snapshot != "{}" {
                if let Err(e) = std::fs::write(&identity_path, &checkpoint.identity_snapshot) {
                    rollback_errors.push(format!("identity restore failed: {}", e));
                }
            }

            let backup_binary = backup_dir.join(runtime_binary_filename());
            if backup_binary.exists() {
                if let Err(e) = std::fs::copy(&backup_binary, &bin_path) {
                    rollback_errors.push(format!("binary restore failed: {}", e));
                } else {
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        let _ = std::fs::set_permissions(
                            &bin_path,
                            std::fs::Permissions::from_mode(0o755),
                        );
                    }
                    if let Some(expected) = &checkpoint.binary_sha256 {
                        match file_sha256(&bin_path) {
                            Ok(actual) if actual.eq_ignore_ascii_case(expected) => {}
                            Ok(actual) => rollback_errors.push(format!(
                                "binary checksum mismatch after rollback: expected {}, got {}",
                                expected, actual
                            )),
                            Err(e) => {
                                rollback_errors.push(format!("binary checksum failed: {}", e))
                            }
                        }
                    }
                }
            } else if let Some(expected) = &checkpoint.binary_sha256 {
                match file_sha256(&bin_path) {
                    Ok(actual) if actual.eq_ignore_ascii_case(expected) => {}
                    Ok(_) => rollback_errors.push("binary rollback backup missing".to_string()),
                    Err(e) => {
                        rollback_errors.push(format!("binary rollback backup missing: {}", e))
                    }
                }
            }
        }

        // Version stamp from checkpoint field if files didn't cover it
        if let Some(stamp) = &checkpoint.version_stamp {
            let body = if stamp.ends_with('\n') {
                stamp.clone()
            } else {
                format!("{}\n", stamp)
            };
            for name in ["runtime.version", "version"] {
                let p = self.storage_path.join(name);
                let _ = std::fs::write(p, &body);
            }
        }

        let success = rollback_errors.is_empty();
        let error = if success {
            None
        } else {
            Some(rollback_errors.join("; "))
        };

        let result = RollbackResult {
            checkpoint_id: checkpoint.checkpoint_id.clone(),
            from_version,
            to_version,
            success,
            rolled_back_at: Utc::now(),
            error,
        };

        let plan = self
            .current_plan
            .as_mut()
            .ok_or(UpgradeError::NotInProgress)?;
        plan.status = UpgradeStatus::RolledBack;
        if let Some(ref e) = result.error {
            plan.error = Some(format!(
                "rolled back after failure; restore notes: {}",
                e
            ));
        }
        let evidence = evidence_from_rollback(&result);
        let plan = self.current_plan.take().unwrap();
        self.save_plan(&plan)?;
        self.save_acceptance_evidence(&evidence)?;
        // Keep plan loadable for CLI status after auto-rollback
        self.current_plan = Some(plan);

        Ok(result)
    }

    pub fn execute_with_rollout(
        &mut self,
        _strategy: crate::rollout::RolloutStrategy,
        agin: &str,
    ) -> Result<(UpgradePlan, crate::rollout::InstanceRollout), UpgradeError> {
        use crate::rollout::{InstanceRollout, InstanceStatus};

        let plan = self
            .current_plan
            .as_ref()
            .ok_or(UpgradeError::NotInProgress)?;

        let to_version = plan.to_version.clone();
        let from_version = plan.from_version.clone();

        let mut rollout = InstanceRollout::new(agin, 1, &from_version, &to_version);
        rollout.status = InstanceStatus::Upgrading;
        rollout.started_at = Some(Utc::now());

        let rollout_dir = self.storage_path.join("rollout");
        let _ = std::fs::create_dir_all(&rollout_dir);
        let rollout_path = rollout_dir.join(format!("rollout-{}.json", rollout.instance_agin));
        let rollout_json = serde_json::to_string_pretty(&rollout)
            .map_err(|e| UpgradeError::StepFailed(format!("rollout serialize: {}", e)))?;
        let _ = std::fs::write(&rollout_path, rollout_json);

        // execute() already auto-rolls on step failure after Backup
        let execute_result = self.execute();

        match execute_result {
            Ok(plan) if plan.status == UpgradeStatus::Completed => {
                rollout.status = InstanceStatus::Succeeded;
                rollout.completed_at = Some(Utc::now());
                rollout.health_passed = true;
                let rollout_json = serde_json::to_string_pretty(&rollout)
                    .map_err(|e| UpgradeError::StepFailed(format!("rollout serialize: {}", e)))?;
                let _ = std::fs::write(&rollout_path, rollout_json);
                Ok((plan, rollout))
            }
            Ok(plan) if plan.status == UpgradeStatus::RolledBack => {
                rollout.status = InstanceStatus::RolledBack;
                rollout.completed_at = Some(Utc::now());
                rollout.health_passed = false;
                rollout.error = plan.error.clone();
                let rollout_json = serde_json::to_string_pretty(&rollout)
                    .map_err(|e| UpgradeError::StepFailed(format!("rollout serialize: {}", e)))?;
                let _ = std::fs::write(&rollout_path, rollout_json);
                Err(UpgradeError::StepFailed(
                    plan.error
                        .clone()
                        .unwrap_or_else(|| "upgrade failed; auto-rolled back".into()),
                ))
            }
            Ok(plan) => {
                // Failed without successful auto-rollback — try once more if checkpoint ok
                rollout.status = InstanceStatus::Failed;
                rollout.completed_at = Some(Utc::now());
                rollout.health_passed = false;
                rollout.error = plan.error.clone();
                let _ = std::fs::write(
                    &rollout_path,
                    serde_json::to_string_pretty(&rollout).unwrap_or_default(),
                );
                if plan.checkpoint.verify() {
                    if let Ok(rb) = self.rollback() {
                        if rb.success {
                            rollout.status = InstanceStatus::RolledBack;
                            let _ = std::fs::write(
                                &rollout_path,
                                serde_json::to_string_pretty(&rollout).unwrap_or_default(),
                            );
                        }
                    }
                }
                Err(UpgradeError::StepFailed(
                    plan.error
                        .unwrap_or_else(|| "upgrade failed".into()),
                ))
            }
            Err(e) => {
                rollout.status = InstanceStatus::Failed;
                rollout.completed_at = Some(Utc::now());
                rollout.health_passed = false;
                rollout.error = Some(e.to_string());
                let rollout_json = serde_json::to_string_pretty(&rollout)
                    .map_err(|e2| UpgradeError::StepFailed(format!("rollout serialize: {}", e2)))?;
                let _ = std::fs::write(&rollout_path, rollout_json);

                let _ = self.rollback();
                rollout.status = InstanceStatus::RolledBack;
                let rollout_json = serde_json::to_string_pretty(&rollout)
                    .map_err(|e2| UpgradeError::StepFailed(format!("rollout serialize: {}", e2)))?;
                let _ = std::fs::write(&rollout_path, rollout_json);

                Err(e)
            }
        }
    }

    pub fn current_plan(&self) -> Option<&UpgradePlan> {
        self.current_plan.as_ref()
    }

    fn save_plan(&self, plan: &UpgradePlan) -> Result<(), UpgradeError> {
        std::fs::create_dir_all(self.plans_path())?;
        let path = self.plans_path().join(format!("{}.json", plan.plan_id));
        let data = serde_json::to_string_pretty(plan)?;
        std::fs::write(path, data)?;
        Ok(())
    }

    pub fn load_plan(&mut self, plan_id: &str) -> Result<UpgradePlan, UpgradeError> {
        let path = self.plans_path().join(format!("{}.json", plan_id));
        if !path.exists() {
            return Err(UpgradeError::CheckpointNotFound(plan_id.to_string()));
        }
        let data = std::fs::read_to_string(&path)?;
        let plan: UpgradePlan = serde_json::from_str(&data)?;
        self.current_plan = Some(plan.clone());
        Ok(plan)
    }

    pub fn load_latest_plan(&mut self) -> Result<UpgradePlan, UpgradeError> {
        let dir = self.plans_path();
        if !dir.exists() {
            return Err(UpgradeError::CheckpointNotFound("latest".to_string()));
        }

        let mut latest: Option<UpgradePlan> = None;
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            if !entry
                .path()
                .extension()
                .map(|ext| ext == "json")
                .unwrap_or(false)
            {
                continue;
            }
            let data = std::fs::read_to_string(entry.path())?;
            let plan: UpgradePlan = serde_json::from_str(&data)?;
            if latest
                .as_ref()
                .map(|current| plan.created_at > current.created_at)
                .unwrap_or(true)
            {
                latest = Some(plan);
            }
        }

        let plan = latest.ok_or_else(|| UpgradeError::CheckpointNotFound("latest".to_string()))?;
        self.current_plan = Some(plan.clone());
        Ok(plan)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static UPGRADE_ENV_LOCK: Mutex<()> = Mutex::new(());

    struct UpgradeEnvRestore {
        package: Option<String>,
        base_url: Option<String>,
        sha256: Option<String>,
    }

    impl UpgradeEnvRestore {
        fn capture() -> Self {
            Self {
                package: std::env::var("AGENTX_UPGRADE_PACKAGE").ok(),
                base_url: std::env::var("AX_DELIVERY_URL").ok(),
                sha256: std::env::var("AGENTX_UPGRADE_SHA256").ok(),
            }
        }
    }

    impl Drop for UpgradeEnvRestore {
        fn drop(&mut self) {
            restore_env("AGENTX_UPGRADE_PACKAGE", self.package.as_deref());
            restore_env("AX_DELIVERY_URL", self.base_url.as_deref());
            restore_env("AGENTX_UPGRADE_SHA256", self.sha256.as_deref());
        }
    }

    fn restore_env(key: &str, value: Option<&str>) {
        if let Some(value) = value {
            std::env::set_var(key, value);
        } else {
            std::env::remove_var(key);
        }
    }

    #[test]
    fn test_compatibility_check() {
        let result = CompatibilityResult::check("0.1.0", "0.2.0", Some("0.1.0"), &[]);
        assert!(result.compatible);
    }

    #[test]
    fn test_compatibility_check_fail() {
        let result = CompatibilityResult::check("0.0.9", "0.2.0", Some("0.1.0"), &[]);
        assert!(!result.compatible);
    }

    #[test]
    fn test_rollback_checkpoint() {
        let cp = RollbackCheckpoint::create("0.1.0", r#"{"test": true}"#, r#"{"agin": "test"}"#);
        assert!(cp.verify());
        assert!(cp.checkpoint_id.starts_with("cp-"));
    }

    #[test]
    fn test_rollback_checkpoint_tampered() {
        let mut cp =
            RollbackCheckpoint::create("0.1.0", r#"{"test": true}"#, r#"{"agin": "test"}"#);
        cp.version = "0.2.0".to_string();
        assert!(!cp.verify());
    }

    #[test]
    fn test_upgrade_plan_creation() {
        let dir = tempfile::tempdir().unwrap();
        let mut executor = UpgradeExecutor::new(dir.path().to_path_buf());
        let plan = executor.create_plan("0.1.0", "0.2.0", None, &[]).unwrap();
        assert_eq!(plan.status, UpgradeStatus::Ready);
        assert_eq!(plan.steps.len(), 9);
        assert_eq!(
            plan.runtime_profile.primary_level,
            crate::manifest::RuntimeProfileLevel::L3FullAgentRuntime
        );
        assert_eq!(
            plan.runtime_profile.handoff_level,
            Some(crate::manifest::RuntimeProfileLevel::L4EnterpriseHandoff)
        );
        let serialized = serde_json::to_value(&plan).unwrap();
        assert_eq!(
            serialized["runtime_profile"]["primary_level"],
            "l3_full_agent_runtime"
        );
        assert!(serialized["runtime_profile"]["embedded_targets"]
            .as_array()
            .unwrap()
            .iter()
            .any(|value| value == "l2_edge_transport"));
    }

    #[test]
    fn test_upgrade_execution_download_fails() {
        let _guard = UPGRADE_ENV_LOCK.lock().unwrap();
        let _env_restore = UpgradeEnvRestore::capture();
        std::env::remove_var("AGENTX_UPGRADE_PACKAGE");
        std::env::remove_var("AX_DELIVERY_URL");
        std::env::remove_var("AGENTX_UPGRADE_SHA256");
        let dir = tempfile::tempdir().unwrap();
        // Minimal home so Backup can arm checkpoint; Download then fails → auto-rollback
        let home = dir.path();
        std::fs::create_dir_all(home.join("config")).unwrap();
        std::fs::create_dir_all(home.join("identity")).unwrap();
        std::fs::write(
            home.join("config/agent.config.json"),
            r#"{"agent_name":"t"}"#,
        )
        .unwrap();
        std::fs::write(home.join("identity/identity.json"), r#"{"agin":"t"}"#).unwrap();
        std::fs::write(home.join("version"), "0.1.0\n").unwrap();
        let mut executor = UpgradeExecutor::new(home.to_path_buf());
        executor.create_plan("0.1.0", "0.2.0", None, &[]).unwrap();
        let result = executor.execute().unwrap();
        // Backup succeeds → Download fails → product auto-rollback → RolledBack
        assert_eq!(
            result.status,
            UpgradeStatus::RolledBack,
            "{:?}",
            result.error
        );
        assert!(result.error.is_some() || result.status == UpgradeStatus::RolledBack);
        let evidence = executor.list_acceptance_evidence().unwrap();
        assert!(
            evidence
                .iter()
                .any(|item| item.kind == UpgradeEvidenceKind::UpgradeFailed && !item.success)
                || evidence.iter().any(|item| {
                    item.kind == UpgradeEvidenceKind::RollbackCompleted && item.success
                }),
            "expected UpgradeFailed and/or RollbackCompleted evidence, got {:?}",
            evidence.iter().map(|e| &e.kind).collect::<Vec<_>>()
        );
        assert!(
            evidence
                .iter()
                .any(|item| item.kind == UpgradeEvidenceKind::RollbackCompleted && item.success),
            "auto-rollback must leave RollbackCompleted evidence"
        );
        // version stamp restored
        assert_eq!(
            std::fs::read_to_string(home.join("version"))
                .unwrap()
                .trim(),
            "0.1.0"
        );
    }

    #[test]
    fn test_execute_auto_rollback_restores_binary_after_apply_fail() {
        let _guard = UPGRADE_ENV_LOCK.lock().unwrap();
        let _env_restore = UpgradeEnvRestore::capture();
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        std::fs::create_dir_all(home.join("config")).unwrap();
        std::fs::create_dir_all(home.join("identity")).unwrap();
        std::fs::create_dir_all(home.join("bin")).unwrap();
        std::fs::write(
            home.join("config/agent.config.json"),
            r#"{"agent_name":"test","version":"0.1.0"}"#,
        )
        .unwrap();
        std::fs::write(home.join("identity/identity.json"), r#"{"agin":"t"}"#).unwrap();
        std::fs::write(home.join("bin").join(runtime_binary_filename()), "OLD_BIN").unwrap();
        std::fs::write(home.join("runtime.version"), "0.1.0\n").unwrap();
        std::fs::write(home.join("version"), "0.1.0\n").unwrap();

        // Corrupt package path: empty file that will pass download copy but fail tar extract/apply
        let bad_pkg = home.join("bad-upgrade.tar.gz");
        std::fs::write(&bad_pkg, b"not-a-valid-tar-gz").unwrap();
        std::env::set_var("AGENTX_UPGRADE_PACKAGE", &bad_pkg);

        let mut executor = UpgradeExecutor::new(home.to_path_buf());
        executor.create_plan("0.1.0", "0.2.0", None, &[]).unwrap();
        let result = executor.execute().unwrap();
        assert_eq!(
            result.status,
            UpgradeStatus::RolledBack,
            "expected auto-rollback, got {:?} err={:?}",
            result.status,
            result.error
        );
        assert_eq!(
            std::fs::read_to_string(home.join("bin").join(runtime_binary_filename())).unwrap(),
            "OLD_BIN"
        );
        assert_eq!(
            std::fs::read_to_string(home.join("runtime.version"))
                .unwrap()
                .trim(),
            "0.1.0"
        );
        assert_eq!(
            upgrade_process_exit_code(&result.status),
            2,
            "RolledBack must be exit 2"
        );
    }

    #[test]
    fn test_rollback_restores_files() {
        let dir = tempfile::tempdir().unwrap();
        let config_dir = dir.path().join("config");
        std::fs::create_dir_all(&config_dir).unwrap();
        let config_content = r#"{"agent_name": "test", "version": "0.1.0"}"#;
        std::fs::write(config_dir.join("agent.config.json"), config_content).unwrap();
        let bin_dir = dir.path().join("bin");
        std::fs::create_dir_all(&bin_dir).unwrap();
        std::fs::write(bin_dir.join(runtime_binary_filename()), "agentx 0.1.0").unwrap();

        let identity_dir = dir.path().join("identity");
        std::fs::create_dir_all(&identity_dir).unwrap();
        let identity_content = r#"{"agin": "test-agin"}"#;
        std::fs::write(identity_dir.join("identity.json"), identity_content).unwrap();

        let mut executor = UpgradeExecutor::new(dir.path().to_path_buf());
        let plan = executor.create_plan("0.1.0", "0.2.0", None, &[]).unwrap();
        assert_ne!(plan.checkpoint.config_snapshot, "{}");
        assert_ne!(plan.checkpoint.identity_snapshot, "{}");

        std::fs::write(
            config_dir.join("agent.config.json"),
            r#"{"version":"0.2.0"}"#,
        )
        .unwrap();
        let mut resumed_executor = UpgradeExecutor::new(dir.path().to_path_buf());
        let loaded = resumed_executor.load_latest_plan().unwrap();
        assert_eq!(loaded.plan_id, plan.plan_id);

        let result = resumed_executor.rollback().unwrap();
        assert!(result.success);
        assert_eq!(result.from_version, "0.2.0");
        assert_eq!(result.to_version, "0.1.0");

        let evidence = resumed_executor.list_acceptance_evidence().unwrap();
        assert!(evidence
            .iter()
            .any(|item| item.kind == UpgradeEvidenceKind::RollbackCompleted && item.success));

        let restored_config =
            std::fs::read_to_string(config_dir.join("agent.config.json")).unwrap();
        assert_eq!(restored_config, config_content);
    }

    #[test]
    fn test_execute_upgrade_from_local_tarball_then_rollback() {
        let _guard = UPGRADE_ENV_LOCK.lock().unwrap();
        let _env_restore = UpgradeEnvRestore::capture();
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let config_dir = home.join("config");
        let identity_dir = home.join("identity");
        let bin_dir = home.join("bin");
        std::fs::create_dir_all(&config_dir).unwrap();
        std::fs::create_dir_all(&identity_dir).unwrap();
        std::fs::create_dir_all(&bin_dir).unwrap();
        let original_config = r#"{"agent_name":"test","version":"0.1.0"}"#;
        let original_identity = r#"{"agin":"test-agin"}"#;
        std::fs::write(config_dir.join("agent.config.json"), original_config).unwrap();
        std::fs::write(identity_dir.join("identity.json"), original_identity).unwrap();
        std::fs::write(bin_dir.join(runtime_binary_filename()), "agentx 0.1.0").unwrap();
        let migrations_dir = home.join("migrations");
        std::fs::create_dir_all(&migrations_dir).unwrap();
        std::fs::write(
            migrations_dir.join("002_add_runtime_index.sql"),
            "CREATE INDEX idx_runtime ON runtime(version);",
        )
        .unwrap();
        std::fs::write(
            migrations_dir.join("001_add_upgrade_audit.sql"),
            "CREATE TABLE upgrade_audit(id TEXT PRIMARY KEY);",
        )
        .unwrap();

        let package_dir = home.join("package");
        std::fs::create_dir_all(package_dir.join("bin")).unwrap();
        std::fs::create_dir_all(package_dir.join("config")).unwrap();
        std::fs::write(
            package_dir.join("bin").join(runtime_binary_filename()),
            "agentx 0.2.0",
        )
        .unwrap();
        std::fs::write(
            package_dir.join("config").join("agent.config.json"),
            r#"{"agent_name":"test","version":"0.2.0"}"#,
        )
        .unwrap();
        let archive_path = home.join("agentx-0.2.0.tar.gz");
        {
            let archive = std::fs::File::create(&archive_path).unwrap();
            let encoder = flate2::write::GzEncoder::new(archive, flate2::Compression::default());
            let mut builder = tar::Builder::new(encoder);
            builder
                .append_path_with_name(
                    package_dir.join("bin").join(runtime_binary_filename()),
                    format!("bin/{}", runtime_binary_filename()),
                )
                .unwrap();
            builder
                .append_path_with_name(
                    package_dir.join("config").join("agent.config.json"),
                    "config/agent.config.json",
                )
                .unwrap();
            builder.finish().unwrap();
        }

        std::env::set_var("AGENTX_UPGRADE_PACKAGE", &archive_path);
        let mut executor = UpgradeExecutor::new(home.to_path_buf());
        let plan = executor.create_plan("0.1.0", "0.2.0", None, &[]).unwrap();
        assert_eq!(plan.status, UpgradeStatus::Ready);

        let executed = executor.execute().unwrap();
        assert_eq!(
            executed.status,
            UpgradeStatus::Completed,
            "{:?}",
            executed.error
        );
        assert!(executed.steps.iter().all(|step| step.completed));
        assert_eq!(
            std::fs::read_to_string(home.join("bin").join(runtime_binary_filename())).unwrap(),
            "agentx 0.2.0"
        );
        let running_version = home.join("runtime").join("running-version.json");
        assert!(running_version.exists());
        let running: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(running_version).unwrap()).unwrap();
        assert_eq!(running["version"], "0.2.0");
        assert_eq!(
            std::fs::read_to_string(config_dir.join("agent.config.json")).unwrap(),
            r#"{"agent_name":"test","version":"0.2.0"}"#
        );
        let migration_proof_path = executor
            .evidence_path()
            .join("migrations")
            .join(format!("{}-migration-manifest-record.json", plan.plan_id));
        assert!(migration_proof_path.exists());
        let migration_proof: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(migration_proof_path).unwrap()).unwrap();
        assert_eq!(migration_proof["plan_id"], plan.plan_id);
        assert_eq!(migration_proof["from_version"], "0.1.0");
        assert_eq!(migration_proof["to_version"], "0.2.0");
        assert_eq!(migration_proof["migration_count"], 2);
        let migrations = migration_proof["migrations"].as_array().unwrap();
        assert_eq!(migrations[0]["file_name"], "001_add_upgrade_audit.sql");
        assert_eq!(
            migration_proof["evidence_type"],
            "migration_manifest_record"
        );
        assert_eq!(migration_proof["execution_status"], "recorded_not_applied");
        assert_eq!(migrations[0]["status"], "recorded_not_applied");
        assert!(migrations[0]["sha256"].as_str().unwrap().len() == 64);
        assert_eq!(migrations[1]["file_name"], "002_add_runtime_index.sql");

        let evidence = executor.list_acceptance_evidence().unwrap();
        assert!(evidence
            .iter()
            .any(|item| item.kind == UpgradeEvidenceKind::UpgradeCompleted && item.success));

        let rollback = executor.rollback().unwrap();
        assert!(rollback.success);
        assert_eq!(
            std::fs::read_to_string(config_dir.join("agent.config.json")).unwrap(),
            original_config
        );
        assert_eq!(
            std::fs::read_to_string(identity_dir.join("identity.json")).unwrap(),
            original_identity
        );
        assert_eq!(
            std::fs::read_to_string(home.join("bin").join(runtime_binary_filename())).unwrap(),
            "agentx 0.1.0"
        );
    }

    #[test]
    fn test_incompatible_upgrade() {
        let dir = tempfile::tempdir().unwrap();
        let mut executor = UpgradeExecutor::new(dir.path().to_path_buf());
        let result = executor.create_plan("0.0.9", "0.2.0", Some("0.1.0"), &[]);
        assert!(result.is_err());
    }
}
