use crate::command::{Command, SafetyDecision};
use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use utoipa::ToSchema;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceType {
    InstallCompleted,
    UninstallCompleted,
    SelfCheckPassed,
    SelfCheckFailed,
    RegistrationCompleted,
    RuntimeStatus,
    UpgradePlanCreated,
    UpgradeCompleted,
    UpgradeFailed,
    RollbackPlanCreated,
    RollbackCompleted,
    RollbackFailed,
    HealthReport,
    CrashReport,
    DeliveryAccepted,
    SafetyDecision,
    /// 任务被 runtime 拒绝（不支持/权限不足/角色不匹配/凭据过期等）。
    /// payload 应包含 `RejectReason` 分类（见 `crate::policy::reject_reason`）。
    TaskRejected,
    /// agent 缺权限主动发起的能力授权申请。
    /// payload 含 `role` / `capability` / `reason`，对齐 IM 设计宪法 §3a/§6.2。
    CapabilityGrantRequested,
    /// 高风险动作命中策略，需要 IM 用户审批。
    /// payload 含 `current_node` / `risk_level` / `rollback_path` / `expires_at`，对齐 IM 宪法 §对话即审批。
    ApprovalRequested,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct SafetyDecisionEvidence {
    pub command_id: String,
    pub command_name: String,
    pub decision: SafetyDecision,
}

impl SafetyDecisionEvidence {
    pub fn from_command(command: &Command) -> Option<Self> {
        command.safety_decision.as_ref().map(|decision| Self {
            command_id: command.command_id.clone(),
            command_name: command.name.clone(),
            decision: decision.clone(),
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct DeliveryEvidence {
    pub evidence_id: String,
    pub evidence_type: EvidenceType,
    pub agin: String,
    pub version: String,
    pub description: String,
    pub payload: serde_json::Value,
    pub created_at: DateTime<Utc>,
    pub checksum: String,
    #[serde(default)]
    pub request_id: Option<String>,
    #[serde(default)]
    pub artifact_checksum: Option<String>,
    #[serde(default)]
    pub platform_receipt: Option<String>,
    #[serde(default)]
    pub runtime_heartbeat: Option<String>,
    #[serde(default)]
    pub rollback_checkpoint: Option<String>,
    #[serde(default)]
    pub safety_decision: Option<SafetyDecisionEvidence>,
}

impl DeliveryEvidence {
    pub fn new(
        evidence_type: EvidenceType,
        agin: &str,
        version: &str,
        description: &str,
        payload: serde_json::Value,
    ) -> Self {
        Self::new_with_verification(evidence_type, agin, version, description, payload, None)
    }

    pub fn new_with_verification(
        evidence_type: EvidenceType,
        agin: &str,
        version: &str,
        description: &str,
        payload: serde_json::Value,
        verification: Option<EvidenceVerification>,
    ) -> Self {
        let created_at = Utc::now();
        let verification = verification.unwrap_or_default();
        let checksum = Self::compute_checksum(
            evidence_type,
            agin,
            version,
            description,
            &payload,
            created_at,
            &verification,
        );

        Self {
            evidence_id: format!("ev-{}", uuid::Uuid::new_v4()),
            evidence_type,
            agin: agin.to_string(),
            version: version.to_string(),
            description: description.to_string(),
            payload,
            created_at,
            checksum,
            request_id: verification.request_id,
            artifact_checksum: verification.artifact_checksum,
            platform_receipt: verification.platform_receipt,
            runtime_heartbeat: verification.runtime_heartbeat,
            rollback_checkpoint: verification.rollback_checkpoint,
            safety_decision: verification.safety_decision,
        }
    }

    pub fn recompute_checksum(&self) -> String {
        Self::compute_checksum(
            self.evidence_type,
            &self.agin,
            &self.version,
            &self.description,
            &self.payload,
            self.created_at,
            &EvidenceVerification {
                request_id: self.request_id.clone(),
                artifact_checksum: self.artifact_checksum.clone(),
                platform_receipt: self.platform_receipt.clone(),
                runtime_heartbeat: self.runtime_heartbeat.clone(),
                rollback_checkpoint: self.rollback_checkpoint.clone(),
                safety_decision: self.safety_decision.clone(),
            },
        )
    }

    pub fn checksum_valid(&self) -> bool {
        self.checksum == self.recompute_checksum()
    }

    fn compute_checksum(
        evidence_type: EvidenceType,
        agin: &str,
        version: &str,
        description: &str,
        payload: &serde_json::Value,
        created_at: DateTime<Utc>,
        verification: &EvidenceVerification,
    ) -> String {
        use sha2::{Digest, Sha256};
        let mut hasher = Sha256::new();
        hasher.update(format!("{:?}", evidence_type).as_bytes());
        hasher.update(agin.as_bytes());
        hasher.update(version.as_bytes());
        hasher.update(description.as_bytes());
        hasher.update(payload.to_string().as_bytes());
        hasher.update(created_at.timestamp_millis().to_le_bytes());
        for value in [
            verification.request_id.as_deref(),
            verification.artifact_checksum.as_deref(),
            verification.platform_receipt.as_deref(),
            verification.runtime_heartbeat.as_deref(),
            verification.rollback_checkpoint.as_deref(),
        ] {
            if let Some(value) = value {
                hasher.update(value.as_bytes());
            }
        }
        if let Some(safety_decision) = &verification.safety_decision {
            hasher.update(
                serde_json::to_string(safety_decision)
                    .unwrap_or_default()
                    .as_bytes(),
            );
        }
        hex::encode(hasher.finalize())
    }

    pub fn safety_decision(agin: &str, version: &str, command: &Command) -> Option<Self> {
        let evidence = SafetyDecisionEvidence::from_command(command)?;
        let description = format!(
            "Safety decision for command {}: {:?}",
            command.command_id, evidence.decision.status
        );
        Some(Self::new_with_verification(
            EvidenceType::SafetyDecision,
            agin,
            version,
            &description,
            serde_json::to_value(&evidence).ok()?,
            Some(EvidenceVerification {
                request_id: Some(command.command_id.clone()),
                safety_decision: Some(evidence),
                ..EvidenceVerification::default()
            }),
        ))
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct EvidenceVerification {
    #[serde(default)]
    pub request_id: Option<String>,
    #[serde(default)]
    pub artifact_checksum: Option<String>,
    #[serde(default)]
    pub platform_receipt: Option<String>,
    #[serde(default)]
    pub runtime_heartbeat: Option<String>,
    #[serde(default)]
    pub rollback_checkpoint: Option<String>,
    #[serde(default)]
    pub safety_decision: Option<SafetyDecisionEvidence>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct HealthReportEntry {
    pub report_id: String,
    pub agin: String,
    pub overall_status: String,
    pub check_count: u32,
    pub pass_count: u32,
    pub fail_count: u32,
    pub reported_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AuditTrailEntry {
    pub entry_id: String,
    pub agin: String,
    pub action: String,
    pub actor: String,
    pub detail: Option<String>,
    pub timestamp: DateTime<Utc>,
}

impl AuditTrailEntry {
    pub fn new(agin: &str, action: &str, actor: &str, detail: Option<String>) -> Self {
        Self {
            entry_id: format!("audit-{}", uuid::Uuid::new_v4()),
            agin: agin.to_string(),
            action: action.to_string(),
            actor: actor.to_string(),
            detail,
            timestamp: Utc::now(),
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct AcceptanceGateStatus {
    pub install_ok: bool,
    pub self_check_ok: bool,
    pub registration_ok: bool,
    pub runtime_ok: bool,
    pub package_ok: bool,
    pub secrets_ok: bool,
    pub upgrade_ok: bool,
    pub rollback_ok: bool,
    pub safety_ok: bool,
}

impl AcceptanceGateStatus {
    pub fn all_critical_ok(&self) -> bool {
        self.install_ok
            && self.self_check_ok
            && self.registration_ok
            && self.runtime_ok
            && self.package_ok
            && self.secrets_ok
            && self.upgrade_ok
            && self.rollback_ok
            && self.safety_ok
    }
}

#[derive(Debug, Clone, Serialize, JsonSchema, ToSchema)]
pub struct AcceptanceReport {
    pub report_id: String,
    pub agin: String,
    pub version: String,
    pub install_ok: bool,
    pub self_check_ok: bool,
    pub registration_ok: bool,
    pub runtime_ok: bool,
    #[serde(default)]
    pub package_ok: bool,
    #[serde(default)]
    pub secrets_ok: bool,
    pub upgrade_ok: bool,
    #[serde(default)]
    pub rollback_ok: bool,
    #[serde(default)]
    pub safety_ok: bool,
    pub overall_accepted: bool,
    #[serde(default)]
    pub pre_sale_ready: bool,
    #[serde(default)]
    pub required_blockers: Vec<String>,
    pub issues: Vec<String>,
    pub evidence_refs: Vec<String>,
    pub generated_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
struct AcceptanceReportWire {
    report_id: String,
    agin: String,
    version: String,
    install_ok: bool,
    self_check_ok: bool,
    registration_ok: bool,
    runtime_ok: bool,
    #[serde(default)]
    package_ok: bool,
    #[serde(default)]
    secrets_ok: bool,
    upgrade_ok: bool,
    #[serde(default)]
    rollback_ok: bool,
    #[serde(default)]
    safety_ok: bool,
    overall_accepted: bool,
    #[serde(default)]
    pre_sale_ready: bool,
    #[serde(default)]
    required_blockers: Vec<String>,
    issues: Vec<String>,
    evidence_refs: Vec<String>,
    generated_at: DateTime<Utc>,
}

impl<'de> Deserialize<'de> for AcceptanceReport {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let wire = AcceptanceReportWire::deserialize(deserializer)?;
        let gates = AcceptanceGateStatus {
            install_ok: wire.install_ok,
            self_check_ok: wire.self_check_ok,
            registration_ok: wire.registration_ok,
            runtime_ok: wire.runtime_ok,
            package_ok: wire.package_ok,
            secrets_ok: wire.secrets_ok,
            upgrade_ok: wire.upgrade_ok,
            rollback_ok: wire.rollback_ok,
            safety_ok: wire.safety_ok,
        };
        let overall_accepted = gates.all_critical_ok() && wire.required_blockers.is_empty();
        let mut issues = wire.issues;
        if wire.overall_accepted && !overall_accepted {
            issues.push(
                "Stored acceptance=true ignored because required delivery gates are incomplete"
                    .to_string(),
            );
        }
        Ok(Self {
            report_id: wire.report_id,
            agin: wire.agin,
            version: wire.version,
            install_ok: wire.install_ok,
            self_check_ok: wire.self_check_ok,
            registration_ok: wire.registration_ok,
            runtime_ok: wire.runtime_ok,
            package_ok: wire.package_ok,
            secrets_ok: wire.secrets_ok,
            upgrade_ok: wire.upgrade_ok,
            rollback_ok: wire.rollback_ok,
            safety_ok: wire.safety_ok,
            overall_accepted,
            pre_sale_ready: overall_accepted && wire.pre_sale_ready,
            required_blockers: wire.required_blockers,
            issues,
            evidence_refs: wire.evidence_refs,
            generated_at: wire.generated_at,
        })
    }
}

impl AcceptanceReport {
    pub fn generate(
        agin: &str,
        version: &str,
        install_ok: bool,
        self_check_ok: bool,
        registration_ok: bool,
        runtime_ok: bool,
        upgrade_ok: bool,
        issues: Vec<String>,
        evidence_refs: Vec<String>,
    ) -> Self {
        Self::generate_with_blockers(
            agin,
            version,
            install_ok,
            self_check_ok,
            registration_ok,
            runtime_ok,
            upgrade_ok,
            issues,
            evidence_refs,
            Vec::new(),
        )
    }

    pub fn generate_with_blockers(
        agin: &str,
        version: &str,
        install_ok: bool,
        self_check_ok: bool,
        registration_ok: bool,
        runtime_ok: bool,
        upgrade_ok: bool,
        mut issues: Vec<String>,
        evidence_refs: Vec<String>,
        required_blockers: Vec<String>,
    ) -> Self {
        Self::generate_complete_with_blockers(
            agin,
            version,
            AcceptanceGateStatus {
                install_ok,
                self_check_ok,
                registration_ok,
                runtime_ok,
                package_ok: false,
                secrets_ok: false,
                upgrade_ok,
                rollback_ok: false,
                safety_ok: false,
            },
            {
                issues.push("Package evidence missing".to_string());
                issues.push("Secrets evidence missing".to_string());
                issues.push("Rollback evidence missing".to_string());
                issues.push("Safety evidence missing".to_string());
                issues
            },
            evidence_refs,
            required_blockers,
        )
    }

    pub fn generate_complete_with_blockers(
        agin: &str,
        version: &str,
        gates: AcceptanceGateStatus,
        issues: Vec<String>,
        evidence_refs: Vec<String>,
        required_blockers: Vec<String>,
    ) -> Self {
        Self::generate_complete_with_readiness(
            agin,
            version,
            gates,
            issues,
            evidence_refs,
            required_blockers,
            None,
        )
    }

    pub fn generate_complete_with_readiness(
        agin: &str,
        version: &str,
        gates: AcceptanceGateStatus,
        mut issues: Vec<String>,
        evidence_refs: Vec<String>,
        required_blockers: Vec<String>,
        pre_sale_ready_override: Option<bool>,
    ) -> Self {
        for blocker in &required_blockers {
            if !issues.contains(blocker) {
                issues.push(blocker.clone());
            }
        }
        for (ok, issue) in [
            (gates.install_ok, "Install evidence missing or failed"),
            (gates.self_check_ok, "Self-check evidence missing or failed"),
            (
                gates.registration_ok,
                "Registration evidence missing or failed",
            ),
            (gates.runtime_ok, "Runtime evidence missing or failed"),
            (gates.package_ok, "Package evidence missing or failed"),
            (gates.secrets_ok, "Secrets evidence missing or failed"),
            (gates.upgrade_ok, "Upgrade evidence missing or failed"),
            (gates.rollback_ok, "Rollback evidence missing or failed"),
            (gates.safety_ok, "Safety evidence missing or failed"),
        ] {
            if !ok && !issues.iter().any(|existing| existing == issue) {
                issues.push(issue.to_string());
            }
        }
        let functional_accepted = gates.all_critical_ok() && required_blockers.is_empty();
        let pre_sale_ready = functional_accepted && pre_sale_ready_override.unwrap_or(true);
        Self {
            report_id: format!("ar-{}", uuid::Uuid::new_v4()),
            agin: agin.to_string(),
            version: version.to_string(),
            install_ok: gates.install_ok,
            self_check_ok: gates.self_check_ok,
            registration_ok: gates.registration_ok,
            runtime_ok: gates.runtime_ok,
            package_ok: gates.package_ok,
            secrets_ok: gates.secrets_ok,
            upgrade_ok: gates.upgrade_ok,
            rollback_ok: gates.rollback_ok,
            safety_ok: gates.safety_ok,
            overall_accepted: functional_accepted,
            pre_sale_ready,
            required_blockers,
            issues,
            evidence_refs,
            generated_at: Utc::now(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryProduct {
    EnterpriseOs,
    Im,
    AgentX,
    Website,
}

impl DeliveryProduct {
    pub fn display_name(&self) -> &'static str {
        match self {
            Self::EnterpriseOs => "Enterprise OS",
            Self::Im => "IM",
            Self::AgentX => "AGENT X",
            Self::Website => "WEBSITE",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProductDeliveryStage {
    DeployInitializeSelfCheck,
    DeployInitializeHealthCheck,
    InstallSelfCheckUpgradeRollback,
    PublicSalesPortalCustomerDeliveryStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProductDeliveryStatus {
    Accepted,
    Blocked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryProfileScope {
    ProfileNeutral,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ProductDeliveryRequirement {
    pub blocker: String,
    pub satisfied: bool,
}

impl ProductDeliveryRequirement {
    pub fn new(blocker: &str, satisfied: bool) -> Self {
        Self {
            blocker: blocker.to_string(),
            satisfied,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ProductDeliveryEntry {
    pub product: DeliveryProduct,
    pub product_name: String,
    pub stage: ProductDeliveryStage,
    pub profile_scope: DeliveryProfileScope,
    pub status: ProductDeliveryStatus,
    pub accepted: bool,
    pub requirements: Vec<ProductDeliveryRequirement>,
    pub blockers: Vec<String>,
}

impl ProductDeliveryEntry {
    pub fn new(
        product: DeliveryProduct,
        stage: ProductDeliveryStage,
        requirements: Vec<ProductDeliveryRequirement>,
    ) -> Self {
        let blockers = requirements
            .iter()
            .filter(|requirement| !requirement.satisfied)
            .map(|requirement| requirement.blocker.clone())
            .collect::<Vec<_>>();
        let accepted = blockers.is_empty();
        Self {
            product,
            product_name: product.display_name().to_string(),
            stage,
            profile_scope: DeliveryProfileScope::ProfileNeutral,
            status: if accepted {
                ProductDeliveryStatus::Accepted
            } else {
                ProductDeliveryStatus::Blocked
            },
            accepted,
            requirements,
            blockers,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct FourProductDeliveryEvidenceStatus {
    #[serde(default)]
    pub enterprise_os_release_artifact_ok: bool,
    #[serde(default)]
    pub enterprise_os_delivery_handshake_ok: bool,
    #[serde(default)]
    pub enterprise_os_runtime_self_check_ok: bool,
    #[serde(default)]
    pub im_release_artifacts_ok: bool,
    #[serde(default)]
    pub im_delivery_handshake_ok: bool,
    #[serde(default)]
    pub im_runtime_health_check_ok: bool,
    #[serde(default)]
    pub agentx_signed_package_ok: bool,
    #[serde(default)]
    pub agentx_install_self_check_ok: bool,
    #[serde(default)]
    pub agentx_upgrade_rollback_ok: bool,
    #[serde(default)]
    pub website_public_sales_entry_ok: bool,
    #[serde(default)]
    pub website_public_domain_release_ok: bool,
    #[serde(default)]
    pub website_customer_portal_delivery_status_ok: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct FourProductDeliveryReport {
    pub report_id: String,
    #[serde(default)]
    pub order_id: Option<String>,
    pub status: ProductDeliveryStatus,
    pub accepted: bool,
    pub delivery_entries: Vec<ProductDeliveryEntry>,
    pub blockers: Vec<String>,
    pub evidence_refs: Vec<String>,
    pub generated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CommercialDeliveryTier {
    Free,
    Paid,
    Enterprise,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CommercialDeliveryEvidenceStatus {
    #[serde(default)]
    pub hosted_im_service_ok: bool,
    #[serde(default)]
    pub im_agentx_notification_ok: bool,
    #[serde(default)]
    pub agentx_basic_package_ok: bool,
    #[serde(default)]
    pub agentx_basic_heartbeat_ok: bool,
    #[serde(default)]
    pub enterprise_os_self_deploy_package_ok: bool,
    #[serde(default)]
    pub enterprise_os_license_handoff_ok: bool,
    #[serde(default)]
    pub enterprise_os_backup_restore_ok: bool,
    #[serde(default)]
    pub agentx_standard_package_ok: bool,
    #[serde(default)]
    pub agentx_enterprise_os_registration_ok: bool,
    #[serde(default)]
    pub agentx_task_execution_receipt_ok: bool,
    #[serde(default)]
    pub im_enterprise_delivery_decision_ok: bool,
    #[serde(default)]
    pub enterprise_contract_entitlement_ok: bool,
    #[serde(default)]
    pub customer_environment_deploy_ok: bool,
    #[serde(default)]
    pub agentx_batch_package_ok: bool,
    #[serde(default)]
    pub fleet_bootstrap_handoff_ok: bool,
    #[serde(default)]
    pub backup_restore_rollback_drill_ok: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CommercialDeliveryEntry {
    pub product: String,
    pub product_name: String,
    pub artifact: String,
    pub stage: String,
    pub tier: CommercialDeliveryTier,
    pub status: ProductDeliveryStatus,
    pub accepted: bool,
    pub requirements: Vec<ProductDeliveryRequirement>,
    pub blockers: Vec<String>,
}

impl CommercialDeliveryEntry {
    pub fn new(
        tier: CommercialDeliveryTier,
        product: &str,
        product_name: &str,
        artifact: &str,
        stage: &str,
        requirements: Vec<ProductDeliveryRequirement>,
    ) -> Self {
        let blockers = requirements
            .iter()
            .filter(|requirement| !requirement.satisfied)
            .map(|requirement| requirement.blocker.clone())
            .collect::<Vec<_>>();
        let accepted = blockers.is_empty();
        Self {
            product: product.to_string(),
            product_name: product_name.to_string(),
            artifact: artifact.to_string(),
            stage: stage.to_string(),
            tier,
            status: if accepted {
                ProductDeliveryStatus::Accepted
            } else {
                ProductDeliveryStatus::Blocked
            },
            accepted,
            requirements,
            blockers,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CommercialDeliveryReport {
    pub report_id: String,
    #[serde(default)]
    pub order_id: Option<String>,
    pub tier: CommercialDeliveryTier,
    pub status: ProductDeliveryStatus,
    pub accepted: bool,
    pub delivery_entries: Vec<CommercialDeliveryEntry>,
    pub blockers: Vec<String>,
    pub evidence_refs: Vec<String>,
    pub generated_at: DateTime<Utc>,
}

impl CommercialDeliveryReport {
    pub fn generate(
        tier: CommercialDeliveryTier,
        order_id: Option<String>,
        status: CommercialDeliveryEvidenceStatus,
        evidence_refs: Vec<String>,
    ) -> Self {
        let delivery_entries = match tier {
            CommercialDeliveryTier::Free => vec![
                CommercialDeliveryEntry::new(
                    tier,
                    "im_free",
                    "IM",
                    "agentnet-im-service-entry",
                    "agentnet_hosted_im_available",
                    vec![ProductDeliveryRequirement::new(
                        "im_hosted_service_entry_required",
                        status.hosted_im_service_ok,
                    )],
                ),
                CommercialDeliveryEntry::new(
                    tier,
                    "agent_x_basic",
                    "AGENT X",
                    "agentx-basic-package",
                    "download_install_heartbeat_basic",
                    vec![
                        ProductDeliveryRequirement::new(
                            "agentx_basic_package_required",
                            status.agentx_basic_package_ok,
                        ),
                        ProductDeliveryRequirement::new(
                            "agentx_basic_heartbeat_evidence_required",
                            status.agentx_basic_heartbeat_ok,
                        ),
                    ],
                ),
            ],
            CommercialDeliveryTier::Paid => vec![
                CommercialDeliveryEntry::new(
                    tier,
                    "enterprise_os",
                    "Enterprise OS",
                    "enterprise-os-self-deploy-package",
                    "download_self_deploy_initialize_license_healthcheck",
                    vec![
                        ProductDeliveryRequirement::new(
                            "enterprise_os_self_deploy_package_required",
                            status.enterprise_os_self_deploy_package_ok,
                        ),
                        ProductDeliveryRequirement::new(
                            "enterprise_os_license_handoff_required",
                            status.enterprise_os_license_handoff_ok,
                        ),
                        ProductDeliveryRequirement::new(
                            "enterprise_os_backup_restore_evidence_required",
                            status.enterprise_os_backup_restore_ok,
                        ),
                    ],
                ),
                CommercialDeliveryEntry::new(
                    tier,
                    "agent_x",
                    "AGENT X",
                    "agentx-standard-package",
                    "download_install_register_to_customer_enterprise_os",
                    vec![
                        ProductDeliveryRequirement::new(
                            "agentx_standard_package_required",
                            status.agentx_standard_package_ok,
                        ),
                        ProductDeliveryRequirement::new(
                            "agentx_enterprise_os_registration_evidence_required",
                            status.agentx_enterprise_os_registration_ok,
                        ),
                        ProductDeliveryRequirement::new(
                            "agentx_task_execution_receipt_required",
                            status.agentx_task_execution_receipt_ok,
                        ),
                    ],
                ),
                CommercialDeliveryEntry::new(
                    tier,
                    "im",
                    "IM",
                    "agentnet-im-service-and-client-entry",
                    "hosted_im_client_notification_approval_entry",
                    vec![
                        ProductDeliveryRequirement::new(
                            "im_hosted_service_entry_required",
                            status.hosted_im_service_ok,
                        ),
                        ProductDeliveryRequirement::new(
                            "im_agentx_notification_evidence_required",
                            status.im_agentx_notification_ok,
                        ),
                    ],
                ),
            ],
            CommercialDeliveryTier::Enterprise => vec![
                CommercialDeliveryEntry::new(
                    tier,
                    "enterprise_os_private",
                    "Enterprise OS",
                    "enterprise-os-private-delivery-package",
                    "customer_environment_private_or_dedicated_deploy",
                    vec![
                        ProductDeliveryRequirement::new(
                            "enterprise_contract_entitlement_required",
                            status.enterprise_contract_entitlement_ok,
                        ),
                        ProductDeliveryRequirement::new(
                            "customer_environment_deploy_evidence_required",
                            status.customer_environment_deploy_ok,
                        ),
                        ProductDeliveryRequirement::new(
                            "backup_restore_rollback_drill_required",
                            status.backup_restore_rollback_drill_ok,
                        ),
                    ],
                ),
                CommercialDeliveryEntry::new(
                    tier,
                    "im_private",
                    "IM",
                    "im-private-or-hosted-enterprise-entry",
                    "private_or_hosted_enterprise_im_delivery",
                    vec![ProductDeliveryRequirement::new(
                        "im_enterprise_delivery_decision_required",
                        status.im_enterprise_delivery_decision_ok,
                    )],
                ),
                CommercialDeliveryEntry::new(
                    tier,
                    "agent_x_enterprise",
                    "AGENT X",
                    "agentx-enterprise-batch-package",
                    "fleet_bootstrap_batch_install_audit_handoff",
                    vec![
                        ProductDeliveryRequirement::new(
                            "agentx_batch_package_required",
                            status.agentx_batch_package_ok,
                        ),
                        ProductDeliveryRequirement::new(
                            "fleet_bootstrap_handoff_required",
                            status.fleet_bootstrap_handoff_ok,
                        ),
                    ],
                ),
            ],
        };
        let blockers = delivery_entries
            .iter()
            .flat_map(|entry| entry.blockers.iter().cloned())
            .collect::<Vec<_>>();
        let accepted = blockers.is_empty();
        Self {
            report_id: format!("cdr-{}", uuid::Uuid::new_v4()),
            order_id,
            tier,
            status: if accepted {
                ProductDeliveryStatus::Accepted
            } else {
                ProductDeliveryStatus::Blocked
            },
            accepted,
            delivery_entries,
            blockers,
            evidence_refs,
            generated_at: Utc::now(),
        }
    }

    pub fn product_entry(&self, product: &str) -> Option<&CommercialDeliveryEntry> {
        self.delivery_entries
            .iter()
            .find(|entry| entry.product == product)
    }
}

impl FourProductDeliveryReport {
    pub fn generate(
        order_id: Option<String>,
        status: FourProductDeliveryEvidenceStatus,
        evidence_refs: Vec<String>,
    ) -> Self {
        let delivery_entries = vec![
            ProductDeliveryEntry::new(
                DeliveryProduct::EnterpriseOs,
                ProductDeliveryStage::DeployInitializeSelfCheck,
                vec![
                    ProductDeliveryRequirement::new(
                        "enterprise_os_release_artifact_required",
                        status.enterprise_os_release_artifact_ok,
                    ),
                    ProductDeliveryRequirement::new(
                        "enterprise_os_delivery_handshake_required",
                        status.enterprise_os_delivery_handshake_ok,
                    ),
                    ProductDeliveryRequirement::new(
                        "enterprise_os_runtime_self_check_required",
                        status.enterprise_os_runtime_self_check_ok,
                    ),
                ],
            ),
            ProductDeliveryEntry::new(
                DeliveryProduct::Im,
                ProductDeliveryStage::DeployInitializeHealthCheck,
                vec![
                    ProductDeliveryRequirement::new(
                        "im_release_artifacts_required",
                        status.im_release_artifacts_ok,
                    ),
                    ProductDeliveryRequirement::new(
                        "im_delivery_handshake_required",
                        status.im_delivery_handshake_ok,
                    ),
                    ProductDeliveryRequirement::new(
                        "im_runtime_health_check_required",
                        status.im_runtime_health_check_ok,
                    ),
                ],
            ),
            ProductDeliveryEntry::new(
                DeliveryProduct::AgentX,
                ProductDeliveryStage::InstallSelfCheckUpgradeRollback,
                vec![
                    ProductDeliveryRequirement::new(
                        "agentx_signed_package_required",
                        status.agentx_signed_package_ok,
                    ),
                    ProductDeliveryRequirement::new(
                        "agentx_install_self_check_required",
                        status.agentx_install_self_check_ok,
                    ),
                    ProductDeliveryRequirement::new(
                        "agentx_install_upgrade_rollback_evidence_required",
                        status.agentx_upgrade_rollback_ok,
                    ),
                ],
            ),
            ProductDeliveryEntry::new(
                DeliveryProduct::Website,
                ProductDeliveryStage::PublicSalesPortalCustomerDeliveryStatus,
                vec![
                    ProductDeliveryRequirement::new(
                        "website_public_sales_entry_required",
                        status.website_public_sales_entry_ok,
                    ),
                    ProductDeliveryRequirement::new(
                        "website_public_domain_release_required",
                        status.website_public_domain_release_ok,
                    ),
                    ProductDeliveryRequirement::new(
                        "website_customer_portal_delivery_status_required",
                        status.website_customer_portal_delivery_status_ok,
                    ),
                ],
            ),
        ];
        let blockers = delivery_entries
            .iter()
            .flat_map(|entry| entry.blockers.iter().cloned())
            .collect::<Vec<_>>();
        let accepted = blockers.is_empty();
        Self {
            report_id: format!("fpdr-{}", uuid::Uuid::new_v4()),
            order_id,
            status: if accepted {
                ProductDeliveryStatus::Accepted
            } else {
                ProductDeliveryStatus::Blocked
            },
            accepted,
            delivery_entries,
            blockers,
            evidence_refs,
            generated_at: Utc::now(),
        }
    }

    pub fn product_entry(&self, product: DeliveryProduct) -> Option<&ProductDeliveryEntry> {
        self.delivery_entries
            .iter()
            .find(|entry| entry.product == product)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct FaultSummary {
    pub fault_id: String,
    pub agin: String,
    pub fault_type: String,
    pub message: String,
    pub occurred_at: DateTime<Utc>,
    pub resolved: bool,
    pub resolution: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum EvidenceError {
    #[error("evidence not found: {0}")]
    NotFound(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("serde error: {0}")]
    Serde(#[from] serde_json::Error),
}

/// evidence/audit/report 目录的默认保留份数。
///
/// 这些目录是「一条记录一个 `{id}.json`」结构（见 `save_evidence`），长跑 runtime
/// 会持续写 `RuntimeStatus` / `HealthReport`，不限量会把磁盘撑爆（AgentOS X 镜像数据盘
/// 不能无限增长）。因此每次写入后按 mtime 倒序裁剪，只保留最近 N 份。
///
/// 默认 5000 份：足够覆盖一次部署 + 升级 + 回滚的全链审计取证，又能给单文件平均
/// ~2KB 的 evidence 设一个 ~10MB 量级的目录上限。可用 `with_retention` / 环境变量
/// `AGENTX_EVIDENCE_MAX_FILES` 调整；设 0 表示不裁剪（仅供测试/特殊审计场景）。
pub const DEFAULT_EVIDENCE_RETENTION: usize = 5000;

/// 控制保留份数的环境变量名。runtime / CLI 启动时读取一次即可。
pub const EVIDENCE_RETENTION_ENV: &str = "AGENTX_EVIDENCE_MAX_FILES";

/// 原子写：先写到同目录下 `.tmp-<uuid>` 临时文件，再 rename 覆盖目标路径。
///
/// 同分区 rename 是原子操作，可避免崩溃/掉电时留下半截 json（list_evidence /
/// load_evidence 解析半截文件会失败）。失败时尽力清理临时文件。
fn atomic_write(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or_else(|| std::path::Path::new("."));
    let tmp = dir.join(format!(".tmp-{}", uuid::Uuid::new_v4()));
    if let Err(error) = std::fs::write(&tmp, data) {
        let _ = std::fs::remove_file(&tmp);
        return Err(error);
    }
    if let Err(error) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(error);
    }
    Ok(())
}

pub struct EvidenceStore {
    storage_path: PathBuf,
    /// 每个 json 目录（evidence / audit / reports）的最大保留份数。0 = 不裁剪。
    max_files_per_dir: usize,
}

impl EvidenceStore {
    pub fn new(storage_path: PathBuf) -> Self {
        let retention = std::env::var(EVIDENCE_RETENTION_ENV)
            .ok()
            .and_then(|raw| raw.trim().parse::<usize>().ok())
            .unwrap_or(DEFAULT_EVIDENCE_RETENTION);
        Self {
            storage_path,
            max_files_per_dir: retention,
        }
    }

    /// 显式指定保留份数（绕过环境变量）。`max_files_per_dir = 0` 表示不裁剪。
    pub fn with_retention(storage_path: PathBuf, max_files_per_dir: usize) -> Self {
        Self {
            storage_path,
            max_files_per_dir,
        }
    }

    pub fn max_files_per_dir(&self) -> usize {
        self.max_files_per_dir
    }

    /// 裁剪目录内 `*.json` 文件，按 mtime 倒序只保留最近 `max_files_per_dir` 份，
    /// 删除更旧的。`max_files_per_dir == 0` 时直接返回（不裁剪）。
    ///
    /// 失败容忍：读目录/取元数据/删文件任一失败都只 warn，不返回 Err——裁剪是
    /// 维护旁路，绝不能阻塞或失败掉主链的 evidence 写入。
    fn prune_dir(&self, dir: &std::path::Path) {
        if self.max_files_per_dir == 0 {
            return;
        }
        let read = match std::fs::read_dir(dir) {
            Ok(read) => read,
            Err(error) => {
                tracing::warn!(
                    target = "agentx.evidence",
                    dir = %dir.display(),
                    error = %error,
                    "evidence retention: read_dir failed; skip prune",
                );
                return;
            }
        };
        // (mtime, path)；mtime 取不到的退化为 UNIX_EPOCH（最旧），优先被裁。
        let mut files: Vec<(std::time::SystemTime, PathBuf)> = Vec::new();
        for entry in read.flatten() {
            let path = entry.path();
            if path.extension().map(|e| e == "json").unwrap_or(false) {
                let mtime = entry
                    .metadata()
                    .and_then(|m| m.modified())
                    .unwrap_or(std::time::UNIX_EPOCH);
                files.push((mtime, path));
            }
        }
        if files.len() <= self.max_files_per_dir {
            return;
        }
        // 新→旧排序，保留前 max_files_per_dir 份，删其余。
        files.sort_by(|a, b| b.0.cmp(&a.0));
        for (_, path) in files.into_iter().skip(self.max_files_per_dir) {
            if let Err(error) = std::fs::remove_file(&path) {
                tracing::warn!(
                    target = "agentx.evidence",
                    path = %path.display(),
                    error = %error,
                    "evidence retention: remove stale file failed",
                );
            }
        }
    }

    pub fn evidence_dir(&self) -> PathBuf {
        self.storage_path.join("evidence")
    }

    pub fn audit_dir(&self) -> PathBuf {
        self.storage_path.join("audit")
    }

    pub fn reports_dir(&self) -> PathBuf {
        self.storage_path.join("reports")
    }

    pub fn save_evidence(&self, evidence: &DeliveryEvidence) -> Result<(), EvidenceError> {
        let dir = self.evidence_dir();
        std::fs::create_dir_all(&dir)?;
        let path = dir.join(format!("{}.json", evidence.evidence_id));
        let data = serde_json::to_string_pretty(evidence)?;
        atomic_write(&path, data.as_bytes())?;
        // 写成功后裁旧；裁剪失败只 warn，不影响本次写入结果。
        self.prune_dir(&dir);
        Ok(())
    }

    pub fn load_evidence(&self, evidence_id: &str) -> Result<DeliveryEvidence, EvidenceError> {
        let path = self.evidence_dir().join(format!("{}.json", evidence_id));
        if !path.exists() {
            return Err(EvidenceError::NotFound(evidence_id.to_string()));
        }
        let data = std::fs::read_to_string(&path)?;
        let evidence: DeliveryEvidence = serde_json::from_str(&data)?;
        Ok(evidence)
    }

    pub fn list_evidence(&self) -> Result<Vec<DeliveryEvidence>, EvidenceError> {
        let dir = self.evidence_dir();
        if !dir.exists() {
            return Ok(Vec::new());
        }
        let mut results = Vec::new();
        for entry in std::fs::read_dir(&dir)? {
            let entry = entry?;
            if entry
                .path()
                .extension()
                .map(|e| e == "json")
                .unwrap_or(false)
            {
                let data = std::fs::read_to_string(entry.path())?;
                if let Ok(evidence) = serde_json::from_str::<DeliveryEvidence>(&data) {
                    results.push(evidence);
                }
            }
        }
        results.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        Ok(results)
    }

    /// F6: 列出某 trace_id 对应的所有 evidence。
    ///
    /// 实现：扫所有 evidence，从 `payload.trace_id` 字段过滤。失败容忍——单条 evidence
    /// 读不出来不阻塞其他记录。
    ///
    /// 排序：按 `created_at` 升序（trace 时序）—— 跟 `list_evidence` 倒序不同，这里要的
    /// 是"事件发生顺序"。
    pub fn list_by_trace_id(
        &self,
        trace_id: &str,
    ) -> Result<Vec<DeliveryEvidence>, EvidenceError> {
        let mut results: Vec<DeliveryEvidence> = self
            .list_evidence()?
            .into_iter()
            .filter(|e| {
                crate::trace::TraceContext::extract_trace_id(&e.payload).as_deref()
                    == Some(trace_id)
            })
            .collect();
        results.sort_by(|a, b| a.created_at.cmp(&b.created_at));
        Ok(results)
    }

    pub fn save_audit_entry(&self, entry: &AuditTrailEntry) -> Result<(), EvidenceError> {
        let dir = self.audit_dir();
        std::fs::create_dir_all(&dir)?;
        let path = dir.join(format!("{}.json", entry.entry_id));
        let data = serde_json::to_string_pretty(entry)?;
        atomic_write(&path, data.as_bytes())?;
        self.prune_dir(&dir);
        Ok(())
    }

    pub fn list_audit_entries(
        &self,
        agin: Option<&str>,
    ) -> Result<Vec<AuditTrailEntry>, EvidenceError> {
        let dir = self.audit_dir();
        if !dir.exists() {
            return Ok(Vec::new());
        }
        let mut results = Vec::new();
        for entry in std::fs::read_dir(&dir)? {
            let entry = entry?;
            if entry
                .path()
                .extension()
                .map(|e| e == "json")
                .unwrap_or(false)
            {
                let data = std::fs::read_to_string(entry.path())?;
                if let Ok(audit) = serde_json::from_str::<AuditTrailEntry>(&data) {
                    if agin.is_none() || audit.agin == agin.unwrap() {
                        results.push(audit);
                    }
                }
            }
        }
        results.sort_by(|a, b| b.timestamp.cmp(&a.timestamp));
        Ok(results)
    }

    pub fn save_acceptance_report(&self, report: &AcceptanceReport) -> Result<(), EvidenceError> {
        let dir = self.reports_dir();
        std::fs::create_dir_all(&dir)?;
        let path = dir.join(format!("{}.json", report.report_id));
        let data = serde_json::to_string_pretty(report)?;
        atomic_write(&path, data.as_bytes())?;
        self.prune_dir(&dir);
        Ok(())
    }

    pub fn load_acceptance_report(
        &self,
        report_id: &str,
    ) -> Result<AcceptanceReport, EvidenceError> {
        let path = self.reports_dir().join(format!("{}.json", report_id));
        if !path.exists() {
            return Err(EvidenceError::NotFound(report_id.to_string()));
        }
        let data = std::fs::read_to_string(&path)?;
        let report: AcceptanceReport = serde_json::from_str(&data)?;
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_delivery_evidence_creation() {
        let evidence = DeliveryEvidence::new(
            EvidenceType::InstallCompleted,
            "agin-test",
            "0.1.0",
            "Installation completed",
            serde_json::json!({"step": "install"}),
        );
        assert!(evidence.evidence_id.starts_with("ev-"));
        assert!(!evidence.checksum.is_empty());
    }

    #[test]
    fn test_safety_decision_evidence_from_gated_industrial_command() {
        let mut command = Command::new(
            crate::command::CommandType::IndustrialControl,
            "open-valve",
            r#"{"tag":"V-1"}"#,
            "agin-test",
        )
        .with_safety_gate(crate::command::SafetyGate::industrial_l3(
            "approval-1",
            "interlock-1",
            "estop-1",
            "safe-state-1",
            "tamper-1",
            "det-log-1",
        ));
        let decision = command.evaluate_safety();
        assert!(decision.allows_execution());

        let evidence = DeliveryEvidence::safety_decision("agin-test", "0.1.0", &command).unwrap();
        assert_eq!(evidence.evidence_type, EvidenceType::SafetyDecision);
        assert_eq!(
            evidence.payload["decision"]["status"],
            serde_json::json!("allowed")
        );
        assert_eq!(
            evidence.payload["decision"]["action_class"],
            serde_json::json!("industrial_control")
        );
        assert_eq!(
            evidence.payload["decision"]["safety_level"],
            serde_json::json!("high_risk")
        );
    }

    #[test]
    fn test_audit_trail_entry() {
        let entry = AuditTrailEntry::new(
            "agin-test",
            "install",
            "system",
            Some("v0.1.0 installed".to_string()),
        );
        assert!(entry.entry_id.starts_with("audit-"));
    }

    #[test]
    fn test_acceptance_report() {
        let report = AcceptanceReport::generate(
            "agin-test",
            "0.1.0",
            true,
            true,
            true,
            true,
            true,
            vec![],
            vec!["ev-1".to_string()],
        );
        assert!(!report.overall_accepted);
        assert!(report.report_id.starts_with("ar-"));
        assert!(!report.package_ok);
        assert!(!report.secrets_ok);
        assert!(!report.rollback_ok);
        assert!(!report.safety_ok);
    }

    #[test]
    fn test_acceptance_report_with_issues() {
        let report = AcceptanceReport::generate(
            "agin-test",
            "0.1.0",
            true,
            false,
            true,
            true,
            true,
            vec!["Self-check failed".to_string()],
            vec![],
        );
        assert!(!report.overall_accepted);
        assert!(!report.pre_sale_ready);
        assert!(!report.self_check_ok);
    }

    #[test]
    fn test_acceptance_report_blocks_pre_sale_with_required_blockers() {
        let report = AcceptanceReport::generate_with_blockers(
            "agin-test",
            "0.1.0",
            true,
            true,
            true,
            true,
            true,
            vec![],
            vec!["ev-1".to_string()],
            vec!["system integration not verified on target OS".to_string()],
        );
        assert!(!report.overall_accepted);
        assert!(!report.pre_sale_ready);
        assert_eq!(report.required_blockers.len(), 1);
        assert!(report
            .issues
            .iter()
            .any(|issue| issue.contains("system integration")));
    }

    #[test]
    fn test_acceptance_report_requires_package_secrets_rollback_safety() {
        let report = AcceptanceReport::generate_complete_with_blockers(
            "agin-test",
            "0.1.0",
            AcceptanceGateStatus {
                install_ok: true,
                self_check_ok: true,
                registration_ok: true,
                runtime_ok: true,
                package_ok: false,
                secrets_ok: false,
                upgrade_ok: true,
                rollback_ok: false,
                safety_ok: false,
            },
            vec![],
            vec!["ev-install".to_string(), "ev-runtime".to_string()],
            vec![],
        );
        assert!(!report.overall_accepted);
        assert!(!report.package_ok);
        assert!(!report.secrets_ok);
        assert!(!report.rollback_ok);
        assert!(!report.safety_ok);
        assert!(report.issues.iter().any(|issue| issue.contains("Package")));
        assert!(report.issues.iter().any(|issue| issue.contains("Secrets")));
        assert!(report.issues.iter().any(|issue| issue.contains("Rollback")));
        assert!(report.issues.iter().any(|issue| issue.contains("Safety")));
    }

    #[test]
    fn test_acceptance_report_accepts_only_when_all_evidence_gates_are_complete() {
        let report = AcceptanceReport::generate_complete_with_blockers(
            "agin-test",
            "0.1.0",
            AcceptanceGateStatus {
                install_ok: true,
                self_check_ok: true,
                registration_ok: true,
                runtime_ok: true,
                package_ok: true,
                secrets_ok: true,
                upgrade_ok: true,
                rollback_ok: true,
                safety_ok: true,
            },
            vec![],
            vec![
                "ev-install".to_string(),
                "ev-self-check".to_string(),
                "ev-runtime".to_string(),
                "ev-package".to_string(),
                "ev-secrets".to_string(),
                "ev-upgrade".to_string(),
                "ev-rollback".to_string(),
                "ev-safety".to_string(),
            ],
            vec![],
        );
        assert!(report.overall_accepted);
        assert!(report.pre_sale_ready);
        assert!(report.issues.is_empty());
    }

    #[test]
    fn test_delivery_evidence_verification_fields_are_checksummed() {
        let evidence = DeliveryEvidence::new_with_verification(
            EvidenceType::RuntimeStatus,
            "agin-test",
            "0.1.0",
            "runtime heartbeat",
            serde_json::json!({"status":"ok"}),
            Some(EvidenceVerification {
                request_id: Some("req-1".to_string()),
                artifact_checksum: Some("sha256:artifact".to_string()),
                platform_receipt: Some("receipt-1".to_string()),
                runtime_heartbeat: Some("hb-1".to_string()),
                rollback_checkpoint: Some("cp-1".to_string()),
                safety_decision: None,
            }),
        );
        assert_eq!(evidence.request_id.as_deref(), Some("req-1"));
        assert_eq!(evidence.runtime_heartbeat.as_deref(), Some("hb-1"));
        assert!(evidence.checksum_valid());
        let mut tampered = evidence.clone();
        tampered.platform_receipt = Some("receipt-other".to_string());
        assert!(!tampered.checksum_valid());
    }

    #[test]
    fn test_four_product_delivery_report_blocks_by_default() {
        let report = FourProductDeliveryReport::generate(None, Default::default(), Vec::new());
        assert!(!report.accepted);
        assert_eq!(report.status, ProductDeliveryStatus::Blocked);
        assert_eq!(report.delivery_entries.len(), 4);
        assert!(report
            .product_entry(DeliveryProduct::EnterpriseOs)
            .unwrap()
            .blockers
            .contains(&"enterprise_os_release_artifact_required".to_string()));
        assert!(report
            .product_entry(DeliveryProduct::Im)
            .unwrap()
            .blockers
            .contains(&"im_release_artifacts_required".to_string()));
        assert!(report
            .product_entry(DeliveryProduct::AgentX)
            .unwrap()
            .blockers
            .contains(&"agentx_install_upgrade_rollback_evidence_required".to_string()));
        assert!(report
            .product_entry(DeliveryProduct::Website)
            .unwrap()
            .blockers
            .contains(&"website_public_domain_release_required".to_string()));
    }

    #[test]
    fn test_four_product_delivery_report_rejects_website_only_readiness() {
        let report = FourProductDeliveryReport::generate(
            Some("order-1".to_string()),
            FourProductDeliveryEvidenceStatus {
                website_public_sales_entry_ok: true,
                website_public_domain_release_ok: true,
                website_customer_portal_delivery_status_ok: true,
                ..Default::default()
            },
            vec!["ev-website".to_string()],
        );
        assert!(!report.accepted);
        assert!(
            report
                .product_entry(DeliveryProduct::Website)
                .unwrap()
                .accepted
        );
        assert!(
            !report
                .product_entry(DeliveryProduct::EnterpriseOs)
                .unwrap()
                .accepted
        );
        assert!(!report.product_entry(DeliveryProduct::Im).unwrap().accepted);
        assert!(
            !report
                .product_entry(DeliveryProduct::AgentX)
                .unwrap()
                .accepted
        );
        assert!(report
            .blockers
            .contains(&"agentx_install_upgrade_rollback_evidence_required".to_string()));
    }

    #[test]
    fn test_four_product_delivery_report_requires_agentx_upgrade_rollback() {
        let report = FourProductDeliveryReport::generate(
            None,
            FourProductDeliveryEvidenceStatus {
                enterprise_os_release_artifact_ok: true,
                enterprise_os_delivery_handshake_ok: true,
                enterprise_os_runtime_self_check_ok: true,
                im_release_artifacts_ok: true,
                im_delivery_handshake_ok: true,
                im_runtime_health_check_ok: true,
                agentx_signed_package_ok: true,
                agentx_install_self_check_ok: true,
                agentx_upgrade_rollback_ok: false,
                website_public_sales_entry_ok: true,
                website_public_domain_release_ok: true,
                website_customer_portal_delivery_status_ok: true,
            },
            vec!["ev-without-rollback".to_string()],
        );
        let agentx = report.product_entry(DeliveryProduct::AgentX).unwrap();
        assert!(!report.accepted);
        assert!(!agentx.accepted);
        assert_eq!(
            agentx.stage,
            ProductDeliveryStage::InstallSelfCheckUpgradeRollback
        );
        assert_eq!(
            agentx.blockers,
            vec!["agentx_install_upgrade_rollback_evidence_required"]
        );
    }

    #[test]
    fn test_four_product_delivery_report_accepts_only_full_path() {
        let report = FourProductDeliveryReport::generate(
            Some("order-1".to_string()),
            FourProductDeliveryEvidenceStatus {
                enterprise_os_release_artifact_ok: true,
                enterprise_os_delivery_handshake_ok: true,
                enterprise_os_runtime_self_check_ok: true,
                im_release_artifacts_ok: true,
                im_delivery_handshake_ok: true,
                im_runtime_health_check_ok: true,
                agentx_signed_package_ok: true,
                agentx_install_self_check_ok: true,
                agentx_upgrade_rollback_ok: true,
                website_public_sales_entry_ok: true,
                website_public_domain_release_ok: true,
                website_customer_portal_delivery_status_ok: true,
            },
            vec![
                "ev-enterprise-os".to_string(),
                "ev-im".to_string(),
                "ev-agentx".to_string(),
                "ev-website".to_string(),
            ],
        );
        assert!(report.accepted);
        assert_eq!(report.status, ProductDeliveryStatus::Accepted);
        assert!(report.blockers.is_empty());
        assert!(report.delivery_entries.iter().all(|entry| entry.accepted));
    }

    #[test]
    fn test_commercial_delivery_report_free_tier_blocks_by_default() {
        let report = CommercialDeliveryReport::generate(
            CommercialDeliveryTier::Free,
            None,
            Default::default(),
            Vec::new(),
        );
        assert!(!report.accepted);
        assert_eq!(report.status, ProductDeliveryStatus::Blocked);
        assert_eq!(report.delivery_entries.len(), 2);
        assert!(report.product_entry("enterprise_os").is_none());
        assert!(report.product_entry("im_free").is_some());
        assert!(report.product_entry("agent_x_basic").is_some());
        assert!(report
            .blockers
            .contains(&"im_hosted_service_entry_required".to_string()));
        assert!(report
            .blockers
            .contains(&"agentx_basic_package_required".to_string()));
        assert!(report
            .blockers
            .contains(&"agentx_basic_heartbeat_evidence_required".to_string()));
    }

    #[test]
    fn test_commercial_delivery_report_paid_tier_accepts_self_deploy_chain() {
        let report = CommercialDeliveryReport::generate(
            CommercialDeliveryTier::Paid,
            Some("order-paid".to_string()),
            CommercialDeliveryEvidenceStatus {
                hosted_im_service_ok: true,
                im_agentx_notification_ok: true,
                enterprise_os_self_deploy_package_ok: true,
                enterprise_os_license_handoff_ok: true,
                enterprise_os_backup_restore_ok: true,
                agentx_standard_package_ok: true,
                agentx_enterprise_os_registration_ok: true,
                agentx_task_execution_receipt_ok: true,
                ..Default::default()
            },
            vec!["delivery/enterprise_os_self_deploy_package.json".to_string()],
        );
        assert!(report.accepted);
        assert_eq!(report.status, ProductDeliveryStatus::Accepted);
        assert_eq!(report.tier, CommercialDeliveryTier::Paid);
        assert_eq!(report.order_id.as_deref(), Some("order-paid"));
        assert!(report.blockers.is_empty());
        assert!(report.product_entry("enterprise_os").unwrap().accepted);
        assert!(report.product_entry("agent_x").unwrap().accepted);
        assert!(report.product_entry("im").unwrap().accepted);
        assert!(report.product_entry("agent_x_basic").is_none());
    }

    #[test]
    fn test_commercial_delivery_report_paid_tier_requires_agentx_task_receipt() {
        let report = CommercialDeliveryReport::generate(
            CommercialDeliveryTier::Paid,
            Some("order-paid".to_string()),
            CommercialDeliveryEvidenceStatus {
                hosted_im_service_ok: true,
                im_agentx_notification_ok: true,
                enterprise_os_self_deploy_package_ok: true,
                enterprise_os_license_handoff_ok: true,
                enterprise_os_backup_restore_ok: true,
                agentx_standard_package_ok: true,
                agentx_enterprise_os_registration_ok: true,
                agentx_task_execution_receipt_ok: false,
                ..Default::default()
            },
            vec![],
        );
        assert!(!report.accepted);
        let agentx = report.product_entry("agent_x").unwrap();
        assert!(!agentx.accepted);
        assert_eq!(
            agentx.blockers,
            vec!["agentx_task_execution_receipt_required"]
        );
        assert!(report
            .blockers
            .contains(&"agentx_task_execution_receipt_required".to_string()));
    }

    #[test]
    fn test_commercial_delivery_report_enterprise_tier_requires_custom_handoff() {
        let report = CommercialDeliveryReport::generate(
            CommercialDeliveryTier::Enterprise,
            Some("contract-1".to_string()),
            CommercialDeliveryEvidenceStatus {
                enterprise_contract_entitlement_ok: true,
                customer_environment_deploy_ok: true,
                backup_restore_rollback_drill_ok: true,
                im_enterprise_delivery_decision_ok: true,
                agentx_batch_package_ok: true,
                fleet_bootstrap_handoff_ok: false,
                hosted_im_service_ok: true,
                ..Default::default()
            },
            vec![],
        );
        assert!(!report.accepted);
        assert_eq!(report.delivery_entries.len(), 3);
        assert!(
            report
                .product_entry("enterprise_os_private")
                .unwrap()
                .accepted
        );
        assert!(report.product_entry("im_private").unwrap().accepted);
        let agentx = report.product_entry("agent_x_enterprise").unwrap();
        assert!(!agentx.accepted);
        assert_eq!(agentx.blockers, vec!["fleet_bootstrap_handoff_required"]);
        assert!(report
            .blockers
            .contains(&"fleet_bootstrap_handoff_required".to_string()));
        assert!(!report
            .blockers
            .contains(&"im_enterprise_delivery_decision_required".to_string()));
    }

    #[test]
    fn test_legacy_acceptance_report_json_deserializes() {
        let json = serde_json::json!({
            "report_id": "ar-legacy",
            "agin": "agin-test",
            "version": "0.1.0",
            "install_ok": true,
            "self_check_ok": true,
            "registration_ok": true,
            "runtime_ok": true,
            "upgrade_ok": true,
            "overall_accepted": true,
            "issues": [],
            "evidence_refs": [],
            "generated_at": Utc::now(),
        });
        let report: AcceptanceReport = serde_json::from_value(json).unwrap();
        assert!(!report.pre_sale_ready);
        assert!(!report.package_ok);
        assert!(!report.secrets_ok);
        assert!(!report.rollback_ok);
        assert!(!report.safety_ok);
        assert!(!report.overall_accepted);
        assert!(report
            .issues
            .iter()
            .any(|issue| issue.contains("acceptance=true ignored")));
        assert!(report.required_blockers.is_empty());
    }

    #[test]
    fn test_evidence_store_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let store = EvidenceStore::new(dir.path().to_path_buf());
        let evidence = DeliveryEvidence::new(
            EvidenceType::InstallCompleted,
            "agin-test",
            "0.1.0",
            "Test",
            serde_json::json!({}),
        );
        let id = evidence.evidence_id.clone();
        store.save_evidence(&evidence).unwrap();
        let loaded = store.load_evidence(&id).unwrap();
        assert_eq!(loaded.agin, "agin-test");
    }

    #[test]
    fn test_audit_store() {
        let dir = tempfile::tempdir().unwrap();
        let store = EvidenceStore::new(dir.path().to_path_buf());
        let entry = AuditTrailEntry::new("agin-test", "start", "system", None);
        store.save_audit_entry(&entry).unwrap();
        let entries = store.list_audit_entries(Some("agin-test")).unwrap();
        assert_eq!(entries.len(), 1);
    }

    #[test]
    fn test_evidence_retention_prunes_oldest_keeps_recent() {
        let dir = tempfile::tempdir().unwrap();
        // 保留 3 份，写 10 条。
        let store = EvidenceStore::with_retention(dir.path().to_path_buf(), 3);
        let mut ids = Vec::new();
        for i in 0..10 {
            let evidence = DeliveryEvidence::new(
                EvidenceType::RuntimeStatus,
                "agin-test",
                "0.1.0",
                &format!("heartbeat {i}"),
                serde_json::json!({ "seq": i }),
            );
            ids.push(evidence.evidence_id.clone());
            store.save_evidence(&evidence).unwrap();
            // 拉开 mtime，确保 prune 能稳定区分新旧。
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        // 目录内只剩 3 份 json。
        let remaining = store.list_evidence().unwrap();
        assert_eq!(remaining.len(), 3, "should keep only retention count");
        // 保留的是最近写的 3 条（ids[7..10]）。
        for id in &ids[7..10] {
            assert!(store.load_evidence(id).is_ok(), "recent {id} must survive");
        }
        // 最早的几条已被裁掉。
        assert!(store.load_evidence(&ids[0]).is_err(), "oldest must be pruned");
    }

    #[test]
    fn test_evidence_retention_zero_disables_prune() {
        let dir = tempfile::tempdir().unwrap();
        let store = EvidenceStore::with_retention(dir.path().to_path_buf(), 0);
        for i in 0..6 {
            let evidence = DeliveryEvidence::new(
                EvidenceType::RuntimeStatus,
                "agin-test",
                "0.1.0",
                &format!("hb {i}"),
                serde_json::json!({ "seq": i }),
            );
            store.save_evidence(&evidence).unwrap();
        }
        assert_eq!(store.list_evidence().unwrap().len(), 6, "0 = no prune");
    }

    #[test]
    fn test_atomic_write_leaves_no_tmp_and_valid_json() {
        let dir = tempfile::tempdir().unwrap();
        let store = EvidenceStore::new(dir.path().to_path_buf());
        let evidence = DeliveryEvidence::new(
            EvidenceType::InstallCompleted,
            "agin-test",
            "0.1.0",
            "atomic",
            serde_json::json!({}),
        );
        store.save_evidence(&evidence).unwrap();
        // evidence 目录里没有残留 .tmp-* 文件，且 list 能正常解析。
        let tmp_left = std::fs::read_dir(store.evidence_dir())
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().starts_with(".tmp-"));
        assert!(!tmp_left, "no temp file should remain after atomic write");
        assert_eq!(store.list_evidence().unwrap().len(), 1);
    }

    #[test]
    fn test_acceptance_report_store() {
        let dir = tempfile::tempdir().unwrap();
        let store = EvidenceStore::new(dir.path().to_path_buf());
        let report = AcceptanceReport::generate(
            "agin-test",
            "0.1.0",
            true,
            true,
            true,
            true,
            true,
            vec![],
            vec![],
        );
        let id = report.report_id.clone();
        store.save_acceptance_report(&report).unwrap();
        let loaded = store.load_acceptance_report(&id).unwrap();
        assert!(!loaded.overall_accepted);
    }
}

// ====================================================================
// B2.3: EvidencePublisher trait — 统一 evidence 发布抽象
// ====================================================================
//
// 当前 evidence 只写本地（`EvidenceStore::save_evidence` 写文件）。B4 需要
// 把 evidence 上报到 IM（`POST /api/v1/im/executions/{id}/receipts`）和
// kernel-event-catalog（emit `audit.evidence.created` envelope）。
//
// 为避免改散落在 runtime.rs / delivery.rs / registration.rs 的 10+ 处
// `EvidenceStore::new().save_evidence()` 直调，引入 `EvidencePublisher` trait：
// - 短期（B2 stub）：本地 stub 实现 = 调 EvidenceStore + tracing 日志
// - 长期（B4）：HTTP 上报 IM + 事件 publish + 重试队列

use std::sync::Arc;

/// 发布 evidence 的抽象接口。所有 evidence 产生点都应该走这里，
/// 而不是直接调 `EvidenceStore::save_evidence`。
///
/// 实现要求：
/// - **必须**在本地持久化（即使远端发送失败也不能丢 evidence）
/// - **可以**异步上报远端（IM HTTP / kernel-event-catalog publish）
/// - **不抛错**给调用方（evidence 是审计旁路，不阻塞主链；失败走 tracing::warn）
pub trait EvidencePublisher: Send + Sync {
    /// 发布一条 `DeliveryEvidence`。
    ///
    /// 调用方不应假设此方法快速返回；实现可异步排队。失败不返回 Err，
    /// 调用方继续主链流程即可。
    fn publish(&self, evidence: &DeliveryEvidence);

    /// 发布一条审计条目。语义同 `publish`。
    fn publish_audit(&self, entry: &AuditTrailEntry);
}

/// 默认本地实现：调 `EvidenceStore` 写文件 + tracing 日志。
///
/// B4 升级路径：
/// 1. 增加 `http_client: Option<reqwest::Client>` + `im_endpoint: Option<String>` 字段
/// 2. `publish` 内 spawn tokio task 调 IM `/executions/{id}/receipts` HTTP POST
/// 3. 失败入本地重试队列（持久化到 `storage_path/evidence/_pending/`）
pub struct LocalLoggingEvidencePublisher {
    store: Arc<EvidenceStore>,
}

impl LocalLoggingEvidencePublisher {
    pub fn new(storage_path: PathBuf) -> Self {
        Self {
            store: Arc::new(EvidenceStore::new(storage_path)),
        }
    }

    pub fn from_store(store: Arc<EvidenceStore>) -> Self {
        Self { store }
    }
}

impl EvidencePublisher for LocalLoggingEvidencePublisher {
    fn publish(&self, evidence: &DeliveryEvidence) {
        if let Err(error) = self.store.save_evidence(evidence) {
            tracing::warn!(
                target = "agentx.evidence",
                evidence_id = %evidence.evidence_id,
                evidence_type = ?evidence.evidence_type,
                error = %error,
                "EvidencePublisher: local persist failed",
            );
            return;
        }
        tracing::debug!(
            target = "agentx.evidence",
            evidence_id = %evidence.evidence_id,
            evidence_type = ?evidence.evidence_type,
            agin = %evidence.agin,
            "evidence published (local-only, B4 will add IM HTTP upload)",
        );
    }

    fn publish_audit(&self, entry: &AuditTrailEntry) {
        if let Err(error) = self.store.save_audit_entry(entry) {
            tracing::warn!(
                target = "agentx.evidence",
                entry_id = %entry.entry_id,
                error = %error,
                "EvidencePublisher: local audit persist failed",
            );
            return;
        }
        tracing::debug!(
            target = "agentx.evidence",
            entry_id = %entry.entry_id,
            actor = %entry.actor,
            "audit entry published (local-only)",
        );
    }
}

#[cfg(test)]
mod publisher_tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn local_publisher_writes_evidence_to_store() {
        let dir = TempDir::new().unwrap();
        let publisher = LocalLoggingEvidencePublisher::new(dir.path().to_path_buf());
        let evidence = DeliveryEvidence::new(
            EvidenceType::TaskRejected,
            "agin-test",
            "0.1.0",
            "test rejection",
            serde_json::json!({"reason": "unsupported_task_type"}),
        );
        let evidence_id = evidence.evidence_id.clone();
        publisher.publish(&evidence);

        // 验证本地落地
        let store = EvidenceStore::new(dir.path().to_path_buf());
        let loaded = store.load_evidence(&evidence_id).expect("evidence persisted");
        assert_eq!(loaded.evidence_id, evidence_id);
        assert!(matches!(loaded.evidence_type, EvidenceType::TaskRejected));
    }

    #[test]
    fn local_publisher_persists_audit_entry() {
        let dir = TempDir::new().unwrap();
        let publisher = LocalLoggingEvidencePublisher::new(dir.path().to_path_buf());
        let entry = AuditTrailEntry::new(
            "agin-test",
            "test.action",
            "actor-1",
            Some("audit detail".to_string()),
        );
        let entry_id = entry.entry_id.clone();
        publisher.publish_audit(&entry);

        let audit_dir = dir.path().join("audit");
        let audit_file = audit_dir.join(format!("{}.json", entry_id));
        assert!(audit_file.exists(), "audit entry should be persisted");
    }

    #[test]
    fn list_by_trace_id_returns_only_matching_records_sorted_chronologically() {
        use crate::trace::TraceContext;
        let dir = TempDir::new().unwrap();
        let store = EvidenceStore::new(dir.path().to_path_buf());

        let trace = TraceContext::new("test");
        let other_trace = TraceContext::new("other");

        // 3 条匹配 + 2 条不匹配
        let mut e1_payload = serde_json::json!({"task_id": "t1"});
        trace.inject_into(&mut e1_payload);
        let mut e1 = DeliveryEvidence::new(
            EvidenceType::SafetyDecision,
            "agin",
            "0.1.0",
            "first",
            e1_payload,
        );
        e1.created_at = chrono::Utc::now() - chrono::Duration::seconds(30);
        store.save_evidence(&e1).unwrap();

        let mut e2_payload = serde_json::json!({"task_id": "t2"});
        trace.inject_into(&mut e2_payload);
        let mut e2 = DeliveryEvidence::new(
            EvidenceType::RuntimeStatus,
            "agin",
            "0.1.0",
            "second",
            e2_payload,
        );
        e2.created_at = chrono::Utc::now() - chrono::Duration::seconds(20);
        store.save_evidence(&e2).unwrap();

        let mut e3_payload = serde_json::json!({"task_id": "t3"});
        trace.inject_into(&mut e3_payload);
        let mut e3 = DeliveryEvidence::new(
            EvidenceType::DeliveryAccepted,
            "agin",
            "0.1.0",
            "third",
            e3_payload,
        );
        e3.created_at = chrono::Utc::now() - chrono::Duration::seconds(10);
        store.save_evidence(&e3).unwrap();

        let mut other_payload = serde_json::json!({"task_id": "x1"});
        other_trace.inject_into(&mut other_payload);
        let other = DeliveryEvidence::new(
            EvidenceType::SafetyDecision,
            "agin",
            "0.1.0",
            "other trace",
            other_payload,
        );
        store.save_evidence(&other).unwrap();

        let no_trace = DeliveryEvidence::new(
            EvidenceType::HealthReport,
            "agin",
            "0.1.0",
            "no trace at all",
            serde_json::json!({"task_id": "y1"}),
        );
        store.save_evidence(&no_trace).unwrap();

        // 查只属于 trace 的 3 条
        let results = store.list_by_trace_id(&trace.trace_id).unwrap();
        assert_eq!(results.len(), 3);
        // 时序升序：first → second → third
        assert!(results[0].description.contains("first"));
        assert!(results[1].description.contains("second"));
        assert!(results[2].description.contains("third"));

        // 不存在的 trace_id 返回空
        let empty = store.list_by_trace_id("trace-nonexistent").unwrap();
        assert!(empty.is_empty());
    }

    #[test]
    fn local_publisher_swallows_invalid_path_errors() {
        // 通过传入非法路径触发持久化错误：publisher 不应 panic
        let publisher = LocalLoggingEvidencePublisher::new(PathBuf::from("/nonexistent/path/\0"));
        let evidence = DeliveryEvidence::new(
            EvidenceType::SafetyDecision,
            "agin-x",
            "0.1.0",
            "should fail locally",
            serde_json::json!({}),
        );
        // 不 panic 即通过
        publisher.publish(&evidence);
    }
}
