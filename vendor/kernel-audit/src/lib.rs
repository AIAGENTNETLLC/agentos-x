use std::{collections::HashMap, fmt::Debug};

use chrono::Utc;
use kernel_contracts::{
    new_id, AuditAction, AuditActor, AuditCount, AuditEvent, AuditLogEntry, AuditLogStats,
    AuditResource, AuditSeverity,
};
use serde::Serialize;

pub mod store;
pub use store::{AuditStore, AuditStoreError, InMemoryAuditStore};

#[cfg(feature = "store-sqlx")]
pub mod pg_store;
#[cfg(feature = "store-sqlx")]
pub use pg_store::PgAuditStore;

#[derive(Debug, Clone)]
pub struct AuditTrail {
    entries: Vec<AuditLogEntry>,
    events: Vec<AuditEvent>,
    max_entries: usize,
}

impl Default for AuditTrail {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            events: Vec::new(),
            max_entries: 500,
        }
    }
}

impl AuditTrail {
    /// 构造指定容量上限的 AuditTrail（供 InMemoryAuditStore::with_capacity 使用）。
    pub(crate) fn with_max_entries(max_entries: usize) -> Self {
        Self {
            entries: Vec::new(),
            events: Vec::new(),
            max_entries,
        }
    }

    pub fn record(
        &mut self,
        action: AuditAction,
        actor: AuditActor,
        resource_type: AuditResource,
        resource_id: impl Into<String>,
        organization_id: Option<String>,
        metadata: serde_json::Value,
    ) -> AuditLogEntry {
        self.record_with_severity(
            action,
            actor,
            severity_for(action),
            resource_type,
            resource_id,
            organization_id,
            metadata,
        )
    }

    pub fn record_with_severity(
        &mut self,
        action: AuditAction,
        actor: AuditActor,
        severity: AuditSeverity,
        resource_type: AuditResource,
        resource_id: impl Into<String>,
        organization_id: Option<String>,
        metadata: serde_json::Value,
    ) -> AuditLogEntry {
        let entry = AuditLogEntry {
            id: new_id("audit"),
            action,
            severity,
            actor,
            resource_type,
            resource_id: resource_id.into(),
            organization_id,
            metadata,
            created_at: Utc::now(),
        };
        self.push_entry(entry.clone());
        entry
    }

    pub fn record_event(&mut self, event: AuditEvent) -> AuditEvent {
        self.events.push(event.clone());
        if self.events.len() > self.max_entries {
            let drain_count = self.events.len() - self.max_entries;
            self.events.drain(0..drain_count);
        }
        event
    }

    pub fn list_events(&self, organization_id: Option<&str>) -> Vec<AuditEvent> {
        self.events
            .iter()
            .filter(|event| match organization_id {
                Some(organization_id) => event.organization_id.as_deref() == Some(organization_id),
                None => true,
            })
            .cloned()
            .collect()
    }

    pub(crate) fn push_entry(&mut self, entry: AuditLogEntry) {
        self.entries.push(entry);
        if self.entries.len() > self.max_entries {
            let drain_count = self.entries.len() - self.max_entries;
            self.entries.drain(0..drain_count);
        }
    }

    pub fn list(&self, organization_id: Option<&str>) -> Vec<AuditLogEntry> {
        self.entries
            .iter()
            .filter(|entry| match organization_id {
                Some(organization_id) => entry.organization_id.as_deref() == Some(organization_id),
                None => true,
            })
            .cloned()
            .collect()
    }

    pub fn stats(&self, organization_id: Option<&str>) -> AuditLogStats {
        let entries = self.list(organization_id);
        stats_for_entries(&entries)
    }

    pub fn wire_stats(&self, organization_id: Option<&str>) -> AuditLogStats {
        let entries = self.list(organization_id);
        wire_stats_for_entries(&entries)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn event_len(&self) -> usize {
        self.events.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty() && self.events.is_empty()
    }
}

pub fn stats_for_entries(entries: &[AuditLogEntry]) -> AuditLogStats {
    stats_for_entries_with_key(entries, StatsKeyFormat::Legacy)
}

pub fn wire_stats_for_entries(entries: &[AuditLogEntry]) -> AuditLogStats {
    stats_for_entries_with_key(entries, StatsKeyFormat::Wire)
}

#[derive(Debug, Clone, Copy)]
enum StatsKeyFormat {
    Legacy,
    Wire,
}

fn stats_for_entries_with_key(
    entries: &[AuditLogEntry],
    key_format: StatsKeyFormat,
) -> AuditLogStats {
    let mut by_action = HashMap::new();
    let mut by_resource = HashMap::new();
    let mut by_severity = HashMap::new();
    let mut by_principal_type = HashMap::new();

    for entry in entries {
        *by_action
            .entry(enum_key(&entry.action, key_format))
            .or_insert(0usize) += 1;
        *by_resource
            .entry(enum_key(&entry.resource_type, key_format))
            .or_insert(0usize) += 1;
        *by_severity
            .entry(enum_key(&entry.severity, key_format))
            .or_insert(0usize) += 1;
        *by_principal_type
            .entry(enum_key(&entry.actor.principal.principal_type, key_format))
            .or_insert(0usize) += 1;
    }

    let recent_critical = entries
        .iter()
        .filter(|entry| entry.severity == AuditSeverity::Critical)
        .rev()
        .take(10)
        .cloned()
        .collect();

    AuditLogStats {
        total: entries.len(),
        by_action: counts_to_vec(by_action),
        by_resource: counts_to_vec(by_resource),
        by_severity: counts_to_vec(by_severity),
        by_principal_type: counts_to_vec(by_principal_type),
        recent_critical,
    }
}

fn counts_to_vec(mut counts: HashMap<String, usize>) -> Vec<AuditCount> {
    let mut items = counts
        .drain()
        .map(|(key, count)| AuditCount { key, count })
        .collect::<Vec<_>>();
    items.sort_by(|left, right| {
        right
            .count
            .cmp(&left.count)
            .then_with(|| left.key.cmp(&right.key))
    });
    items
}

fn enum_key<T>(value: &T, key_format: StatsKeyFormat) -> String
where
    T: Debug + Serialize,
{
    match key_format {
        StatsKeyFormat::Legacy => format!("{value:?}").to_ascii_lowercase(),
        StatsKeyFormat::Wire => serde_json::to_value(value)
            .ok()
            .and_then(|value| value.as_str().map(str::to_string))
            .expect("enum should serialize as string"),
    }
}

fn severity_for(action: AuditAction) -> AuditSeverity {
    match action {
        AuditAction::OrganizationCreated
        | AuditAction::OrganizationSuspended
        | AuditAction::OrganizationDeleted
        | AuditAction::OrganizationReactivated
        | AuditAction::OrganizationPolicyUpdated
        | AuditAction::OrganizationMemberAdded
        | AuditAction::FleetCreated
        | AuditAction::FleetAgentAdded
        | AuditAction::RuntimeAgentRegistered
        | AuditAction::RuntimeAgentHeartbeatRecorded
        | AuditAction::FleetCommandIssued
        | AuditAction::FleetCommandDelivered
        | AuditAction::FleetCommandCompleted
        | AuditAction::FleetCommandFailed
        | AuditAction::SpaceCreated
        | AuditAction::DocumentCreated
        | AuditAction::DocumentCommentAdded
        | AuditAction::DocumentCommentResolved
        | AuditAction::DocumentAclEntryUpserted
        | AuditAction::DocumentTemplateCreated
        | AuditAction::DocumentCreatedFromTemplate
        | AuditAction::DocumentCollaborationSessionStarted
        | AuditAction::DocumentCollaborationSessionClosed
        | AuditAction::KnowledgeArticlePublished
        | AuditAction::KnowledgeSearchPerformed
        | AuditAction::KnowledgeReferenceCreated
        | AuditAction::KnowledgeFavoriteUpdated
        | AuditAction::KnowledgeRecentVisitRecorded
        | AuditAction::KnowledgeQuestionAnswered
        | AuditAction::EnterpriseAssetFolderCreated
        | AuditAction::EnterpriseAssetCreated
        | AuditAction::EnterpriseAssetUpdated
        | AuditAction::EnterpriseAssetArchived
        | AuditAction::EnterpriseAssetRestored
        | AuditAction::EnterpriseAssetStorageGrantIssued
        | AuditAction::EnterpriseAssetVersionCreated
        | AuditAction::EnterpriseAssetPreviewRequested
        | AuditAction::TaskCreated
        | AuditAction::ApprovalTemplateCreated
        | AuditAction::ApprovalTemplateUpdated
        | AuditAction::ApprovalTemplateArchived
        | AuditAction::ApprovalTemplateRestored
        | AuditAction::ApprovalSubmitted
        | AuditAction::ApprovalAdvanced
        | AuditAction::ApprovalApproved
        | AuditAction::ApprovalRejected
        | AuditAction::ApprovalWithdrawn
        | AuditAction::ApprovalTransferred
        | AuditAction::ApprovalSignAdded
        | AuditAction::ApprovalCommentAdded
        | AuditAction::ApprovalEvidenceAttached
        | AuditAction::TodoGenerated
        | AuditAction::TodoCompleted
        | AuditAction::TodoCancelled
        | AuditAction::NotificationPreferenceUpdated
        | AuditAction::AppPermissionGranted
        | AuditAction::AppPermissionRevoked
        | AuditAction::AgentCredentialProvisioned
        | AuditAction::AgentCredentialRotated
        | AuditAction::AgentCredentialRevoked
        | AuditAction::ControlledSecretCreated
        | AuditAction::ControlledSecretRotated
        | AuditAction::ControlledSecretRevoked
        | AuditAction::ControlledSecretGranted
        | AuditAction::ControlledSecretMaterialized
        | AuditAction::DepartmentCreated
        | AuditAction::DepartmentMoved
        | AuditAction::JobPositionCreated
        | AuditAction::ReportingLineSet
        | AuditAction::OrganizationMembersImported
        | AuditAction::OrganizationMembersExported
        | AuditAction::CalendarEventCreated
        | AuditAction::CalendarEventUpdated
        | AuditAction::CalendarFreeBusyQueried
        | AuditAction::CalendarEventDeleted
        | AuditAction::MeetingCreated
        | AuditAction::MeetingCheckedIn
        | AuditAction::MeetingAdmissionRequested
        | AuditAction::MeetingAdmissionResolved
        | AuditAction::MeetingCollaborationStarted
        | AuditAction::MeetingCollaborationCompleted
        | AuditAction::MeetingMinutesPublished
        | AuditAction::MeetingRoomCreated
        | AuditAction::MeetingRoomUpdated
        | AuditAction::MeetingRoomBooked
        | AuditAction::AnnouncementPublished
        | AuditAction::AnnouncementReadConfirmed
        | AuditAction::ReportTemplateCreated
        | AuditAction::ReportSubmitted
        | AuditAction::BiDashboardCreated
        | AuditAction::BiMetricDefinitionCreated
        | AuditAction::BiQueryExecutionRequested
        | AuditAction::BiQueryExecutionCompleted
        | AuditAction::BiExportRequested
        | AuditAction::BiAnalyticsReportViewed
        | AuditAction::EmployeeProfileCreated
        | AuditAction::EmployeeProfileUpdated
        | AuditAction::EmployeeOnboarded
        | AuditAction::EmployeeOffboarded
        | AuditAction::RecruitmentCandidateCreated
        | AuditAction::RecruitmentCandidateStageUpdated
        | AuditAction::EmployeeLifecycleChangeCreated
        | AuditAction::EmployeeLifecycleChangeProcessed
        | AuditAction::EmployeeContractDocumentBound
        | AuditAction::EmployeeContractSignatureUpdated
        | AuditAction::AttendanceDeviceEventRecorded
        | AuditAction::AttendanceRecordCreated
        | AuditAction::AttendanceRecordUpdated
        | AuditAction::AttendanceAdjustmentRequested
        | AuditAction::AttendanceAdjustmentApproved
        | AuditAction::AttendanceAdjustmentRejected
        | AuditAction::AttendanceExceptionsExported
        | AuditAction::LeaveRequestCreated
        | AuditAction::LeaveRequestApproved
        | AuditAction::LeaveRequestRejected
        | AuditAction::ProjectCreated
        | AuditAction::ProjectUpdated
        | AuditAction::ProjectArchived
        | AuditAction::SsoCallbackProcessed
        | AuditAction::RoleCreated
        | AuditAction::RoleMenuBound
        | AuditAction::RoleAssigned
        | AuditAction::DataScopeUpdated
        | AuditAction::ExternalContactCreated
        | AuditAction::ExternalCollaborationSpaceCreated
        | AuditAction::ExternalCollaborationSpaceArchived
        | AuditAction::ExternalCollaborationSpacePortalViewed
        | AuditAction::EmailAccountCreated
        | AuditAction::EmailMessageArchived
        | AuditAction::EmailMessageConvertedToTask
        | AuditAction::EmailDraftCreated
        | AuditAction::EmailDraftSubmitted
        | AuditAction::EmailDraftReviewed
        | AuditAction::EmailDraftSendQueued
        | AuditAction::FinanceBudgetCreated
        | AuditAction::ExpenseClaimSubmitted
        | AuditAction::ExpenseClaimApproved
        | AuditAction::ExpenseClaimRejected
        | AuditAction::ExpenseClaimPaid
        | AuditAction::ProcurementRequestSubmitted
        | AuditAction::ProcurementRequestApproved
        | AuditAction::ProcurementRequestRejected
        | AuditAction::PasswordResetRequested
        | AuditAction::PasswordResetCompleted
        | AuditAction::PhoneLoginCodeRequested
        | AuditAction::PhoneLoginCompleted
        | AuditAction::AuthLoginRecorded
        | AuditAction::DeviceBound
        | AuditAction::DeviceTrustUpdated
        | AuditAction::ConversationCreated
        | AuditAction::ConversationUpdated
        | AuditAction::MessageSent
        | AuditAction::MessageRecalled
        | AuditAction::BotCreated
        | AuditAction::BotInstalled
        | AuditAction::BotUninstalled
        | AuditAction::CardTemplateCreated
        | AuditAction::CardSent
        | AuditAction::CardCallbackProcessed
        | AuditAction::DocumentVersionCreated
        | AuditAction::DocumentVersionRestored
        | AuditAction::ShareLinkCreated
        | AuditAction::ShareLinkRevoked
        | AuditAction::GlobalSearchPerformed
        | AuditAction::AnnouncementExported
        | AuditAction::FormTemplateCreated
        | AuditAction::FormFieldLibraryItemCreated
        | AuditAction::FormFillLinkCreated
        | AuditAction::FormFillLinkSubmitted
        | AuditAction::FormSubmissionSubmitted
        | AuditAction::FormSubmissionsExported
        | AuditAction::ApprovalReminded
        | AuditAction::ApprovalArchived
        | AuditAction::TripRequestCreated
        | AuditAction::TripRequestApproved
        | AuditAction::TripRequestRejected
        | AuditAction::OvertimeRequestCreated
        | AuditAction::OvertimeRequestApproved
        | AuditAction::OvertimeRequestRejected
        | AuditAction::AttendanceGroupCreated
        | AuditAction::ShiftTemplateCreated
        | AuditAction::EmployeeDocumentBound
        | AuditAction::AssetAllocated
        | AuditAction::AssetReturned
        | AuditAction::VisitorRegistered
        | AuditAction::WorkItemCreated
        | AuditAction::WorkItemUpdated
        | AuditAction::MilestoneCreated
        | AuditAction::OkrObjectiveCreated
        | AuditAction::PerformanceKpiCreated
        | AuditAction::PerformanceReviewCreated
        | AuditAction::PerformanceReviewCompleted
        | AuditAction::PerformanceOneOnOneCreated
        | AuditAction::PerformanceOneOnOneCompleted
        | AuditAction::PerformanceBonusCoefficientSet
        | AuditAction::PerformanceManagerReportViewed
        | AuditAction::RiskCreated
        | AuditAction::RiskResolved
        | AuditAction::RetroCreated
        | AuditAction::WebhookCreated
        | AuditAction::WebhookUpdated
        | AuditAction::WebhookDeliveryQueued
        | AuditAction::WebhookDeliveryDelivered
        | AuditAction::QuotaSet
        | AuditAction::QuotaUsageRecorded
        | AuditAction::EventSubscriptionCreated
        | AuditAction::LowCodePageCreated
        | AuditAction::LowCodePageVersionPublished
        | AuditAction::LowCodeDataModelCreated
        | AuditAction::LowCodeAutomationRuleCreated
        | AuditAction::LowCodeAutomationRuleStatusUpdated
        | AuditAction::LowCodeAutomationRunQueued
        | AuditAction::LowCodeAutomationRunCompleted
        | AuditAction::AppPublishedToMarket
        | AuditAction::AppMarketEntryReviewed
        | AuditAction::AppMarketEntryInstalled
        | AuditAction::AppMarketEntryUninstalled
        | AuditAction::ExportApprovalRequested
        | AuditAction::ExportApprovalProcessed
        | AuditAction::AuditLogExported
        | AuditAction::BackupCreated
        | AuditAction::BackupRestored
        | AuditAction::ReleaseGovernanceCreated
        | AuditAction::ReleaseGovernanceUpdated
        | AuditAction::AdminSubaccountCreated
        | AuditAction::AdminDelegated
        | AuditAction::AdminDelegateRevoked
        | AuditAction::FieldMaskingRuleCreated
        | AuditAction::CrossProductReceiptRecorded
        | AuditAction::OrganizationCertificationSubmitted
        | AuditAction::OrganizationCertificationMaterialAdded
        | AuditAction::OrganizationCertificationReviewed
        | AuditAction::LicenseActivated
        | AuditAction::PrincipalAuthorizeEvaluated
        | AuditAction::DeploymentInstanceHeartbeatRecorded
        | AuditAction::DeploymentRehearsalRecorded
        | AuditAction::WorkbenchCardCreated
        | AuditAction::WorkbenchCardUpdated
        | AuditAction::WorkbenchCardArchived
        | AuditAction::WorkbenchTeamScheduleViewed
        | AuditAction::WorkbenchMetricsViewed => AuditSeverity::Info,
        AuditAction::QuotaUsageDenied => AuditSeverity::Warning,

        AuditAction::SessionForceLogout
        | AuditAction::WebhookDeliveryFailed
        | AuditAction::LicenseActivationDenied
        | AuditAction::LicenseRevoked
        | AuditAction::AdminSubaccountStatusUpdated
        | AuditAction::AdminSubaccountPasswordReset
        | AuditAction::RiskAlertTriggered
        | AuditAction::RiskAlertResolved => AuditSeverity::Warning,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kernel_contracts::{AuditActor, AuditResult, PrincipalRef, PrincipalType, ResourceRef};

    #[test]
    fn aggregates_stats_for_filtered_organization() {
        let mut trail = AuditTrail::default();
        let actor = AuditActor::new(PrincipalRef::new("user-1", PrincipalType::Human), "test");

        trail.record(
            AuditAction::TaskCreated,
            actor,
            AuditResource::Task,
            "task-1",
            Some("org-1".to_string()),
            serde_json::json!({}),
        );

        let stats = trail.stats(Some("org-1"));
        assert_eq!(stats.total, 1);
        assert_eq!(stats.by_action.first().map(|item| item.count), Some(1));
    }

    #[test]
    fn records_actor_principal_and_normalized_source() {
        let mut trail = AuditTrail::default();
        let actor = AuditActor::new(PrincipalRef::new("agent-1", PrincipalType::Agent), "  ");

        let entry = trail.record(
            AuditAction::FleetCommandIssued,
            actor,
            AuditResource::FleetCommand,
            "cmd-1",
            Some("org-1".to_string()),
            serde_json::json!({ "guard": "tenant" }),
        );

        assert_eq!(entry.actor.principal.principal_id, "agent-1");
        assert_eq!(entry.actor.principal.principal_type, PrincipalType::Agent);
        assert_eq!(entry.actor.source, kernel_contracts::DEFAULT_AUDIT_SOURCE);
        assert_eq!(entry.organization_id.as_deref(), Some("org-1"));
    }

    #[test]
    fn records_unified_audit_event_without_losing_request_trace_or_reason() {
        let mut trail = AuditTrail::default();
        let actor = AuditActor::new(PrincipalRef::new("bot-1", PrincipalType::Bot), "test");
        let event = AuditEvent {
            id: new_id("audit"),
            actor,
            action: "license.activate".to_string(),
            resource: ResourceRef::new("license", "lic-1"),
            result: AuditResult::Denied,
            reason: Some("license.expired".to_string()),
            request_id: Some("req-1".to_string()),
            trace_id: Some("trace-1".to_string()),
            organization_id: Some("org-1".to_string()),
            occurred_at: Utc::now(),
            metadata: serde_json::json!({"source": "policy"}),
        };

        let recorded = trail.record_event(event.clone());
        let events = trail.list_events(Some("org-1"));

        assert_eq!(recorded.action, "license.activate");
        assert_eq!(trail.event_len(), 1);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].resource.resource_id, "lic-1");
        assert_eq!(events[0].result, AuditResult::Denied);
        assert_eq!(events[0].reason.as_deref(), Some("license.expired"));
        assert_eq!(events[0].request_id.as_deref(), Some("req-1"));
        assert_eq!(events[0].trace_id.as_deref(), Some("trace-1"));
        assert_eq!(events[0].metadata, serde_json::json!({"source": "policy"}));
    }

    #[test]
    fn stats_for_entries_keeps_legacy_debug_lowercase_keys() {
        let mut trail = AuditTrail::default();
        let actor = AuditActor::new(PrincipalRef::new("user-1", PrincipalType::Human), "test");
        let entry = trail.record_with_severity(
            AuditAction::SessionForceLogout,
            actor,
            AuditSeverity::Critical,
            AuditResource::Session,
            "session-1",
            Some("org-1".to_string()),
            serde_json::json!({}),
        );

        let stats = stats_for_entries(&[entry]);

        assert_eq!(stats.total, 1);
        assert_eq!(
            stats.by_action.first().map(|item| item.key.as_str()),
            Some("sessionforcelogout")
        );
        assert_eq!(
            stats.by_severity.first().map(|item| item.key.as_str()),
            Some("critical")
        );
        assert_eq!(stats.recent_critical.len(), 1);
    }

    #[test]
    fn wire_stats_for_entries_exposes_wire_enum_keys_without_breaking_legacy_stats() {
        let mut trail = AuditTrail::default();
        let actor = AuditActor::new(PrincipalRef::new("user-1", PrincipalType::Human), "test");
        let entry = trail.record_with_severity(
            AuditAction::FleetCommandIssued,
            actor,
            AuditSeverity::Info,
            AuditResource::FleetCommand,
            "cmd-1",
            Some("org-1".to_string()),
            serde_json::json!({}),
        );

        let legacy_stats = stats_for_entries(std::slice::from_ref(&entry));
        let wire_stats = wire_stats_for_entries(&[entry]);

        assert_eq!(
            legacy_stats.by_action.first().map(|item| item.key.as_str()),
            Some("fleetcommandissued")
        );
        assert_eq!(
            legacy_stats
                .by_resource
                .first()
                .map(|item| item.key.as_str()),
            Some("fleetcommand")
        );
        assert_eq!(
            wire_stats.by_action.first().map(|item| item.key.as_str()),
            Some("fleet_command_issued")
        );
        assert_eq!(
            wire_stats.by_resource.first().map(|item| item.key.as_str()),
            Some("fleet_command")
        );
    }

    #[test]
    fn in_memory_store_append_and_query_round_trip() {
        use crate::{AuditStore, InMemoryAuditStore};

        let store = InMemoryAuditStore::new();
        let actor = AuditActor::new(PrincipalRef::new("user-1", PrincipalType::Human), "test");
        let mut trail = AuditTrail::default();
        let entry = trail.record(
            AuditAction::TaskCreated,
            actor,
            AuditResource::Task,
            "t-1",
            Some("org-1".to_string()),
            serde_json::json!({}),
        );
        let entry_id = entry.id.clone();

        store.append(&entry).unwrap();

        let results = store.query(Some("org-1"), 10).unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].id, entry_id);

        let other = store.query(Some("org-2"), 10).unwrap();
        assert!(other.is_empty());
    }

    #[test]
    fn in_memory_store_with_capacity_limits_entries() {
        use crate::{AuditStore, InMemoryAuditStore};

        let store = InMemoryAuditStore::with_capacity(2);
        let actor = AuditActor::new(PrincipalRef::new("user-1", PrincipalType::Human), "test");

        for i in 0..3u32 {
            let mut trail = AuditTrail::default();
            let entry = trail.record(
                AuditAction::TaskCreated,
                actor.clone(),
                AuditResource::Task,
                format!("task-{i}"),
                Some("org-cap".to_string()),
                serde_json::json!({}),
            );
            store.append(&entry).unwrap();
        }

        // capacity=2, oldest evicted — at most 2 entries
        let results = store.query(Some("org-cap"), 10).unwrap();
        assert!(results.len() <= 2, "capacity=2 should cap at 2 entries, got {}", results.len());
    }
}

#[cfg(all(test, feature = "store-sqlx"))]
mod pg_store_tests {
    use super::*;
    use crate::pg_store::PgAuditStore;
    use kernel_contracts::{AuditAction, AuditActor, AuditResource, PrincipalRef, PrincipalType};
    use sqlx::postgres::PgPoolOptions;

    async fn test_pool() -> Option<sqlx::PgPool> {
        let url = std::env::var("TEST_DATABASE_URL").ok()?;
        PgPoolOptions::new()
            .max_connections(2)
            .connect(&url)
            .await
            .ok()
    }

    #[tokio::test]
    async fn pg_audit_store_append_and_query_round_trip() {
        let Some(pool) = test_pool().await else {
            eprintln!("BLOCKED: TEST_DATABASE_URL 未设置，跳过 PgAuditStore 集成测试");
            return;
        };
        let store = PgAuditStore::new(pool);
        let actor = AuditActor::new(
            PrincipalRef::new("user-pg-test", PrincipalType::Human),
            "pg_store_test",
        );
        let mut trail = AuditTrail::default();
        let entry = trail.record(
            AuditAction::TaskCreated,
            actor,
            AuditResource::Task,
            "task-pg-1",
            Some("org-pg-test".to_string()),
            serde_json::json!({"test": true}),
        );
        let id = entry.id.clone();

        store.append_async(&entry).await.expect("append 失败");
        // 幂等：重复插入不报错
        store.append_async(&entry).await.expect("重复 append 应幂等");

        let results = store
            .query_async(Some("org-pg-test"), 10)
            .await
            .expect("query 失败");
        assert!(results.iter().any(|e| e.id == id), "插入的 entry 应能查回");

        // 清理：避免测试数据污染
        sqlx::query("DELETE FROM enterprise_audit_logs WHERE organization_id = 'org-pg-test'")
            .execute(store.pool())
            .await
            .unwrap();
    }
}
