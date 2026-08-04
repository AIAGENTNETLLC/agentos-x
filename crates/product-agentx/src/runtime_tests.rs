// Tests for crate::runtime — moved out of runtime.rs via #[path] to keep production file under 4100 lines (N4).
use super::*;
use crate::command::SafetyDecisionStatus;
use crate::manifest::{ArtifactPlatform, ReleaseArtifact, ReleaseManifest};
use sha2::{Digest, Sha256};




fn complete_upgrade_evidence(
    kind: crate::upgrade::UpgradeEvidenceKind,
) -> crate::upgrade::UpgradeAcceptanceEvidence {
    let plan_id = match kind {
        crate::upgrade::UpgradeEvidenceKind::RollbackCompleted => None,
        _ => Some("plan-1".to_string()),
    };
    crate::upgrade::UpgradeAcceptanceEvidence {
        evidence_id: format!("evidence-{kind:?}"),
        kind,
        plan_id,
        checkpoint_id: Some("checkpoint-1".to_string()),
        from_version: "0.1.0".to_string(),
        to_version: "0.2.0".to_string(),
        success: true,
        steps_total: 3,
        steps_completed: 3,
        blockers: Vec::new(),
        generated_at: Utc::now(),
    }
}

fn install_runtime_test_skill(root: &std::path::Path, skill_id: &str, action: &str) {
    use agent_skill::{
        SkillCategory, SkillEntity, SkillEvolution, SkillExtractionMethod, SkillIndex,
        SkillMetadata, SkillMetrics, SkillProvenance, SkillState, SkillStep,
    };

    let skill = SkillEntity {
        skill_id: skill_id.to_string(),
        agent_id: "agin-test".to_string(),
        name: "Runtime Diagnostic".to_string(),
        description: "Run a low-risk runtime diagnostic through AgentX skill executor"
            .to_string(),
        version: 1,
        category: SkillCategory::TaskExecution,
        steps: vec![SkillStep {
            step_id: "step-1".to_string(),
            order: 1,
            description: "observe runtime health".to_string(),
            action: action.to_string(),
            validation: "runtime receipt exists".to_string(),
            fallback: None,
            estimated_time_ms: Some(10),
            critical: true,
        }],
        preconditions: vec![],
        postconditions: vec!["receipt written".to_string()],
        metrics: SkillMetrics {
            success_rate: 0.9,
            usage_count: 1,
            last_used_at: Utc::now(),
            avg_execution_time_ms: 10,
            total_executions: 1,
            total_failures: 0,
        },
        provenance: SkillProvenance {
            source_task_ids: vec!["task-seed".to_string()],
            extracted_at: Utc::now(),
            extraction_method: SkillExtractionMethod::Manual,
            parent_skill_id: None,
        },
        evolution: SkillEvolution {
            patch_history: vec![],
            current_version: 1,
            last_evolved_at: Utc::now(),
            evolution_score: 0.8,
        },
        state: SkillState::Active,
        index: SkillIndex {
            semantic_vector: None,
            trigger_keywords: vec!["diagnostic".to_string(), "health".to_string()],
            scenario_patterns: vec!["runtime health".to_string()],
        },
        metadata: SkillMetadata {
            created_at: Utc::now(),
            updated_at: Utc::now(),
            created_by: "test".to_string(),
            tags: vec!["runtime".to_string()],
        },
    };

    let skill_path = root.join(format!("{skill_id}.json"));
    std::fs::write(&skill_path, serde_json::to_string_pretty(&skill).unwrap()).unwrap();
    let mut bootstrap = CapabilityBootstrap::new(root.join("capability"));
    bootstrap
        .load_skill(crate::capability::SkillLoadRequest {
            skill_id: skill_id.to_string(),
            skill_name: skill.name,
            source_path: skill_path.to_string_lossy().to_string(),
            config: None,
        })
        .unwrap();
}

#[test]
fn test_network_health_requires_explicit_platform_probe() {
    let report = NetworkHealthChecker::new()
        .with_endpoints(vec![NetworkEndpoint::new("internet", "http://127.0.0.1:9")])
        .run_checks_sync();

    assert!(!report.platform_reachable);
    assert!(report
        .recommendations
        .iter()
        .any(|value| value.contains("Platform health endpoint is not configured")));
}

#[test]
fn test_network_health_reports_configured_platform_probe_failure() {
    let report = NetworkHealthChecker::new()
        .with_endpoints(vec![NetworkEndpoint::new("platform", "http://127.0.0.1:9")])
        .run_checks_sync();

    assert!(!report.platform_reachable);
    assert!(report
        .recommendations
        .iter()
        .any(|value| value.contains("Platform unreachable")));
    assert!(!report
        .recommendations
        .iter()
        .any(|value| value.contains("not configured")));
}

#[test]
fn test_credential_security_gate_blocks_plaintext_credentials() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("credentials.json"),
        serde_json::json!({"api_key":"ak-test","api_secret":"sk-test"}).to_string(),
    )
    .unwrap();
    let shell = RuntimeShell::new(dir.path().to_path_buf());
    let (ok, reason) = shell.credential_security_gate();
    assert!(!ok);
    assert!(reason.unwrap().contains("Plaintext credential material"));
}

#[test]
fn test_credential_security_gate_accepts_vault_reference_without_path() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("token_vault")).unwrap();
    std::fs::write(
        dir.path().join("token_vault").join("vault.json"),
        serde_json::json!({"entries":{}}).to_string(),
    )
    .unwrap();
    std::fs::write(
        dir.path().join("platform_session_token_ref.json"),
        serde_json::json!({"credential_ref":"platform-session-token"}).to_string(),
    )
    .unwrap();
    let shell = RuntimeShell::new(dir.path().to_path_buf());
    assert_eq!(shell.credential_security_gate(), (true, None));
}

#[test]
fn test_credential_security_gate_rejects_token_ref_vault_path() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("platform_session_token_ref.json"),
        serde_json::json!({
            "credential_ref":"platform-session-token",
            "vault_path":"/Users/example/.agentx/token_vault"
        })
        .to_string(),
    )
    .unwrap();
    let shell = RuntimeShell::new(dir.path().to_path_buf());
    let (ok, reason) = shell.credential_security_gate();
    assert!(!ok);
    assert!(reason
        .unwrap()
        .contains("must not persist local vault paths"));
}

// M-4(lead re-review):no-master-key 新机走 0600 明文 sidecar,无 vault/token_ref。
// credential_security_gate 必须把 platform_session_tokens.json 当合法凭据证据接受。
#[test]
fn test_credential_security_gate_accepts_platform_session_tokens_sidecar() {
    let dir = tempfile::tempdir().unwrap();
    let platform_dir = dir.path().join("platform");
    std::fs::create_dir_all(&platform_dir).unwrap();
    std::fs::write(
        platform_dir.join("platform_session_tokens.json"),
        serde_json::json!({
            "token": "bearer-x",
            "refresh_token": "refresh-x",
            "credential_ref": "agent-cred-001"
        })
        .to_string(),
    )
    .unwrap();
    let shell = RuntimeShell::new(dir.path().to_path_buf());
    assert_eq!(shell.credential_security_gate(), (true, None));
}

// M-4(lead re-review):runtime_credential.json 明文 sidecar 同样是合法凭据证据。
#[test]
fn test_credential_security_gate_accepts_runtime_credential_sidecar() {
    let dir = tempfile::tempdir().unwrap();
    let cred_dir = dir.path().join("credentials");
    std::fs::create_dir_all(&cred_dir).unwrap();
    std::fs::write(
        cred_dir.join("runtime_credential.json"),
        serde_json::json!({
            "credential_ref": "cref-1",
            "api_key": "ak-1",
            "api_secret": "as-1",
            "agent_id": "agnt-x"
        })
        .to_string(),
    )
    .unwrap();
    let shell = RuntimeShell::new(dir.path().to_path_buf());
    assert_eq!(shell.credential_security_gate(), (true, None));
}

// M-4(lead re-review):新机无任何凭据证据(无 vault/无 sidecar)→ gate 必须拒(不放行裸机)。
#[test]
fn test_credential_security_gate_blocks_when_no_evidence_at_all() {
    let dir = tempfile::tempdir().unwrap();
    let shell = RuntimeShell::new(dir.path().to_path_buf());
    let (ok, reason) = shell.credential_security_gate();
    assert!(!ok);
    assert!(reason.unwrap().contains("credential evidence missing"));
}

#[test]
fn test_empty_manifests_directory_blocks_package_gate() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("manifests")).unwrap();
    let shell = RuntimeShell::new(dir.path().to_path_buf());
    let (ok, reason) = shell.package_manifest_gate();
    assert!(!ok);
    assert!(reason.unwrap().contains("missing or empty"));
}

#[test]
fn test_host_guardian_manifest_satisfies_package_gate_for_current_host_only() {
    let dir = tempfile::tempdir().unwrap();
    let artifact_path = dir.path().join("agentx");
    std::fs::write(&artifact_path, b"agentx-host-guardian-binary").unwrap();
    std::fs::create_dir_all(dir.path().join("manifests")).unwrap();
    let manifest = crate::manifest::host_guardian_manifest_from_artifact(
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
    std::fs::write(
        dir.path()
            .join("manifests")
            .join("host_guardian_manifest.json"),
        serde_json::to_string(&manifest).unwrap(),
    )
    .unwrap();

    let shell = RuntimeShell::new(dir.path().to_path_buf());
    assert_eq!(shell.package_manifest_gate(), (true, None));
}

#[test]
fn test_runtime_startup_does_not_satisfy_upgrade_rollback_gate() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("upgrade").join("upgrade_evidence")).unwrap();
    std::fs::write(
        dir.path()
            .join("upgrade")
            .join("upgrade_evidence")
            .join("runtime_startup.json"),
        r#"{"started_at":"now"}"#,
    )
    .unwrap();
    let shell = RuntimeShell::new(dir.path().to_path_buf());
    let (ok, reason) = shell.upgrade_rollback_gate();
    assert!(!ok);
    assert!(reason.unwrap().contains("no valid acceptance evidence"));
}

#[test]
fn test_rejected_registration_status_blocks_registration_gate() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("registration")).unwrap();
    std::fs::write(
        dir.path().join("registration").join("registration.json"),
        r#"{"status":"Rejected","agin":"agin-test"}"#,
    )
    .unwrap();
    let shell = RuntimeShell::new(dir.path().to_path_buf());
    let (ok, reason) = shell.registration_gate();
    assert!(!ok);
    assert!(reason.unwrap().contains("not registered"));
}

#[test]
fn test_status_uses_pidfile_for_new_shell_without_process_guard() {
    let dir = tempfile::tempdir().unwrap();
    let shell = RuntimeShell::new(dir.path().to_path_buf());
    shell.write_pidfile(std::process::id()).unwrap();
    let fresh_shell = RuntimeShell::new(dir.path().to_path_buf());
    assert_eq!(fresh_shell.status(), ShellStatus::Idle);
    let report = fresh_shell.run_health_checks("agin-test");
    let process = report
        .checks
        .iter()
        .find(|check| check.name == "process")
        .unwrap();
    assert_eq!(process.status, HealthStatus::Healthy);
}

#[test]
fn test_successful_upgrade_and_rollback_evidence_required() {
    let dir = tempfile::tempdir().unwrap();
    let evidence_dir = dir.path().join("upgrade").join("upgrade_evidence");
    std::fs::create_dir_all(&evidence_dir).unwrap();
    std::fs::write(
        evidence_dir.join("plan.json"),
        r#"{"kind":"plan_created","success":true}"#,
    )
    .unwrap();
    let shell = RuntimeShell::new(dir.path().to_path_buf());
    assert!(!shell.upgrade_rollback_gate().0);
    std::fs::write(
        evidence_dir.join("upgrade.json"),
        serde_json::to_string(&complete_upgrade_evidence(
            crate::upgrade::UpgradeEvidenceKind::UpgradeCompleted,
        ))
        .unwrap(),
    )
    .unwrap();
    assert!(!shell.upgrade_rollback_gate().0);
    let mut rollback =
        complete_upgrade_evidence(crate::upgrade::UpgradeEvidenceKind::RollbackCompleted);
    rollback.from_version = "0.2.0".to_string();
    rollback.to_version = "0.1.0".to_string();
    std::fs::write(
        evidence_dir.join("rollback.json"),
        serde_json::to_string(&rollback).unwrap(),
    )
    .unwrap();
    assert!(shell.upgrade_rollback_gate().0);
}

#[test]
fn test_doctor_accepts_restart_heartbeat_with_upgrade_rollback_loop_evidence() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let shell = RuntimeShell::new(root.to_path_buf());

    std::fs::create_dir_all(root.join("identity")).unwrap();
    std::fs::write(
        root.join("identity").join("identity.json"),
        r#"{"agin":"agin-test"}"#,
    )
    .unwrap();
    std::fs::create_dir_all(root.join("config")).unwrap();
    std::fs::write(
        root.join("config").join("agent.config.json"),
        r#"{"runtime":"agentx"}"#,
    )
    .unwrap();
    std::fs::create_dir_all(root.join("storage")).unwrap();
    std::fs::create_dir_all(root.join("system")).unwrap();
    std::fs::write(
        root.join("system").join("system_integration.json"),
        r#"{"installed":true,"service_status":"running"}"#,
    )
    .unwrap();

    let evidence_dir = root.join("upgrade").join("upgrade_evidence");
    std::fs::create_dir_all(&evidence_dir).unwrap();
    std::fs::write(
        evidence_dir.join("upgrade.json"),
        serde_json::to_string(&complete_upgrade_evidence(
            crate::upgrade::UpgradeEvidenceKind::UpgradeCompleted,
        ))
        .unwrap(),
    )
    .unwrap();
    let mut rollback =
        complete_upgrade_evidence(crate::upgrade::UpgradeEvidenceKind::RollbackCompleted);
    rollback.from_version = "0.2.0".to_string();
    rollback.to_version = "0.1.0".to_string();
    std::fs::write(
        evidence_dir.join("rollback.json"),
        serde_json::to_string(&rollback).unwrap(),
    )
    .unwrap();

    let artifact_body = b"agentx-test-binary";
    let artifact_checksum = hex::encode(Sha256::digest(artifact_body));
    let artifact_filename = "agentx-linux-x64.tar.gz";
    std::fs::create_dir_all(root.join("releases").join("manifests")).unwrap();
    std::fs::write(root.join("releases").join(artifact_filename), artifact_body).unwrap();
    let artifacts: Vec<_> = ArtifactPlatform::all()
        .into_iter()
        .map(|platform| ReleaseArtifact {
            filename: artifact_filename.to_string(),
            platform,
            target_triple: platform.to_target_triple().to_string(),
            size_bytes: artifact_body.len() as u64,
            checksum_sha256: artifact_checksum.clone(),
            signature_sha256: Some("signature-sha256".to_string()),
            download_url: Some(
                "https://downloads.example.test/agentx-linux-x64.tar.gz".to_string(),
            ),
            install_cmd: Some("agentx install".to_string()),
            created_at: Utc::now(),
        })
        .collect();
    let mut manifest = ReleaseManifest {
        version: "0.2.0".to_string(),
        product: "AGENT X".to_string(),
        release_name: "AGENT X 0.2.0".to_string(),
        release_notes: "upgrade acceptance test".to_string(),
        artifacts,
        min_upgrade_from: Some("0.1.0".to_string()),
        breaking_changes: Vec::new(),
        released_at: Utc::now(),
        checksum_manifest: String::new(),
    };
    manifest.checksum_manifest = manifest.compute_manifest_checksum();
    std::fs::write(
        root.join("releases").join("manifests").join("release.json"),
        serde_json::to_string(&manifest).unwrap(),
    )
    .unwrap();

    shell.write_pidfile(std::process::id()).unwrap();
    shell
        .persist_runtime_status_evidence("agin-test", "inst-test", "0.2.0")
        .unwrap();

    let mut command = RuntimeCommand::new(
        CommandType::Restart,
        "restart-agentx-after-upgrade",
        "{}",
        "agin-test",
    );
    command.safety_level = crate::command::SafetyLevel::Standard;
    let decision = command.evaluate_safety();
    assert_eq!(decision.status, SafetyDecisionStatus::Allowed);
    let safety_evidence = DeliveryEvidence::safety_decision("agin-test", "0.2.0", &command)
        .expect("allowed restart safety decision evidence");
    EvidenceStore::new(root.to_path_buf())
        .save_evidence(&safety_evidence)
        .unwrap();

    let report = shell.run_doctor("agin-test", "0.2.0");
    assert!(report.system_integration_ok);
    assert!(report.upgrade_rollback_evidence_ok);
    assert!(report.package_manifest_ok);
    assert!(report.runtime_heartbeat_ok);
    assert!(report.safety_decision_ok);
    assert!(!report
        .blockers
        .iter()
        .any(|blocker| blocker.gate == DoctorGate::SystemIntegration
            || blocker.gate == DoctorGate::UpgradeRollbackEvidence
            || blocker.gate == DoctorGate::RuntimeHeartbeat));
}

#[test]
fn test_unmatched_upgrade_rollback_evidence_does_not_satisfy_gate() {
    let dir = tempfile::tempdir().unwrap();
    let evidence_dir = dir.path().join("upgrade").join("upgrade_evidence");
    std::fs::create_dir_all(&evidence_dir).unwrap();
    std::fs::write(
        evidence_dir.join("upgrade.json"),
        serde_json::to_string(&complete_upgrade_evidence(
            crate::upgrade::UpgradeEvidenceKind::UpgradeCompleted,
        ))
        .unwrap(),
    )
    .unwrap();
    let mut rollback =
        complete_upgrade_evidence(crate::upgrade::UpgradeEvidenceKind::RollbackCompleted);
    rollback.checkpoint_id = Some("checkpoint-other".to_string());
    rollback.from_version = "0.3.0".to_string();
    rollback.to_version = "0.1.0".to_string();
    std::fs::write(
        evidence_dir.join("rollback.json"),
        serde_json::to_string(&rollback).unwrap(),
    )
    .unwrap();
    let shell = RuntimeShell::new(dir.path().to_path_buf());
    let (ok, reason) = shell.upgrade_rollback_gate();
    assert!(!ok);
    assert!(reason.unwrap().contains("matching version/checkpoint loop"));
}

#[test]
fn test_minimal_upgrade_success_json_does_not_satisfy_gate() {
    let dir = tempfile::tempdir().unwrap();
    let evidence_dir = dir.path().join("upgrade").join("upgrade_evidence");
    std::fs::create_dir_all(&evidence_dir).unwrap();
    std::fs::write(
        evidence_dir.join("upgrade.json"),
        r#"{"kind":"upgrade_completed","success":true}"#,
    )
    .unwrap();
    std::fs::write(
        evidence_dir.join("rollback.json"),
        r#"{"kind":"rollback_completed","success":true}"#,
    )
    .unwrap();
    let shell = RuntimeShell::new(dir.path().to_path_buf());
    let (ok, reason) = shell.upgrade_rollback_gate();
    assert!(!ok);
    assert!(reason
        .unwrap()
        .contains("contains no successful completion evidence"));
}

#[test]
fn test_pidfile_write_read() {
    let dir = tempfile::tempdir().unwrap();
    let shell = RuntimeShell::new(dir.path().to_path_buf());
    shell.write_pidfile(12345).unwrap();
    let pid = shell.read_pidfile();
    assert_eq!(pid, Some(12345));
}

#[test]
fn test_pidfile_remove() {
    let dir = tempfile::tempdir().unwrap();
    let shell = RuntimeShell::new(dir.path().to_path_buf());
    shell.write_pidfile(12345).unwrap();
    shell.remove_pidfile().unwrap();
    assert!(shell.read_pidfile().is_none());
}

#[test]
fn test_status_no_pidfile() {
    let dir = tempfile::tempdir().unwrap();
    let shell = RuntimeShell::new(dir.path().to_path_buf());
    assert_eq!(shell.status(), ShellStatus::Error);
}

#[test]
fn test_status_with_dead_pid_in_pidfile() {
    let dir = tempfile::tempdir().unwrap();
    let shell = RuntimeShell::new(dir.path().to_path_buf());
    shell.write_pidfile(9999999).unwrap();
    assert_eq!(shell.status(), ShellStatus::Error);
}

#[test]
fn test_is_process_alive_current() {
    assert!(RuntimeShell::is_process_alive(std::process::id()));
}

#[test]
fn test_is_process_alive_nonexistent() {
    assert!(!RuntimeShell::is_process_alive(9999999));
}

#[test]
fn test_stop_no_process() {
    let dir = tempfile::tempdir().unwrap();
    let mut shell = RuntimeShell::new(dir.path().to_path_buf());
    let result = shell.stop();
    assert!(result.is_ok());
}

#[test]
fn test_heartbeat_no_process() {
    let dir = tempfile::tempdir().unwrap();
    let shell = RuntimeShell::new(dir.path().to_path_buf());
    let hb = shell.heartbeat("agin-test", "inst-1");
    assert_eq!(hb.agin, "agin-test");
    assert_eq!(hb.status, ShellStatus::Error);
}

#[test]
fn test_runtime_heartbeat_records_real_task_count() {
    let dir = tempfile::tempdir().unwrap();
    let shell = RuntimeShell::new(dir.path().to_path_buf());
    let hb = shell.heartbeat_with_task_count("agin-test", "inst-1", 7);
    assert_eq!(hb.task_count, 7);
}

#[test]
fn test_platform_task_maps_to_runtime_command() {
    let task = PlatformTask {
        task_id: "task-1".to_string(),
        task_type: "diagnostic".to_string(),
        payload: serde_json::json!({"probe":"health"}),
        assigned_at: Utc::now(),
        deadline: None,
        priority: TaskPriority::Critical,
        source: crate::platform::TaskSource::Fleet,
    };
    let command = RuntimeShell::runtime_command_from_platform_task(task, "agin-test");
    assert_eq!(command.command_id, "task-1");
    assert_eq!(command.command_type, CommandType::Diagnostic);
    assert_eq!(command.priority, 100);
    assert_eq!(command.source, "platform");
    assert_eq!(command.target_agin, "agin-test");

    let llm_task = PlatformTask {
        task_id: "task-llm".to_string(),
        task_type: "agentx.llm.configure".to_string(),
        payload: serde_json::json!({
            "provider_id": "minimax_anthropic_compatible",
            "model": "MiniMax-2.7",
            "base_url": "https://api.minimax.io/anthropic",
            "credential_ref": "enterprise-os://org_test/controlled-secrets/secret_test"
        }),
        assigned_at: Utc::now(),
        deadline: None,
        priority: TaskPriority::High,
        source: crate::platform::TaskSource::Fleet,
    };
    let llm_command = RuntimeShell::runtime_command_from_platform_task(llm_task, "agin-test");
    assert_eq!(llm_command.command_type, CommandType::AgentXLlmConfigure);
    assert!(llm_command.payload.contains("enterprise-os://"));

    let llm_complete_task = PlatformTask {
        task_id: "task-llm-complete".to_string(),
        task_type: "agentx.llm.complete".to_string(),
        payload: serde_json::json!({
            "provider_id": "fake_provider",
            "model": "fixture-model",
            "base_url": "http://127.0.0.1:1111",
            "credential_ref": "enterprise-os://org_test/controlled-secrets/secret_test",
            "prompt": "summarize runtime status"
        }),
        assigned_at: Utc::now(),
        deadline: None,
        priority: TaskPriority::High,
        source: crate::platform::TaskSource::Fleet,
    };
    let llm_complete_command =
        RuntimeShell::runtime_command_from_platform_task(llm_complete_task, "agin-test");
    assert_eq!(
        llm_complete_command.command_type,
        CommandType::AgentXLlmComplete
    );
    assert!(llm_complete_command.payload.contains("enterprise-os://"));

    let host_governance_task = PlatformTask {
        task_id: "task-host-firewall".to_string(),
        task_type: "host.firewall.audit".to_string(),
        payload: serde_json::json!({
            "template": "encrypted_interconnect_node",
            "policy": {"decision": "allow"}
        }),
        assigned_at: Utc::now(),
        deadline: None,
        priority: TaskPriority::Normal,
        source: crate::platform::TaskSource::Fleet,
    };
    let host_governance_command =
        RuntimeShell::runtime_command_from_platform_task(host_governance_task, "agin-test");
    assert_eq!(
        host_governance_command.command_type,
        CommandType::HostFirewallAudit
    );
    assert!(host_governance_command
        .payload
        .contains("encrypted_interconnect_node"));
}

#[test]
fn test_platform_task_payload_redacts_secrets_before_local_queue() {
    let task = PlatformTask {
        task_id: "task-secret".to_string(),
        task_type: "config_update".to_string(),
        payload: serde_json::json!({
            "api_key":"live-key",
            "max_tokens": 2048,
            "nested":{"refresh_token":"live-token"}
        }),
        assigned_at: Utc::now(),
        deadline: None,
        priority: TaskPriority::Normal,
        source: crate::platform::TaskSource::Fleet,
    };
    let command = RuntimeShell::runtime_command_from_platform_task(task, "agin-test");
    assert!(!command.payload.contains("live-key"));
    assert!(!command.payload.contains("live-token"));
    assert!(command.payload.contains("2048"));
    assert!(command.payload.contains("[redacted]"));
}

#[tokio::test(flavor = "multi_thread")]
async fn test_runtime_task_enters_memory_skill_capability_receipt_chain_before_command_queue() {
    let dir = tempfile::tempdir().unwrap();
    install_runtime_test_skill(dir.path(), "skill-runtime-diagnostic", "diagnostic.health");

    let mut memory = MemoryManager::new(dir.path().join("memory"));
    memory.init_profile("agin-test");
    let memory_id = memory
        .store(
            crate::memory::MemoryEntry::new(
                crate::memory::MemoryType::Semantic,
                "diagnostic.runtime.health",
                "runtime diagnostic health should use the diagnostic skill",
                "test",
            )
            .with_priority(crate::memory::MemoryPriority::High)
            .with_tags(vec!["diagnostic"])
            .with_metadata("scenario", "diagnostic"),
        )
        .await
        .unwrap();
    memory.save_state().unwrap();

    let shell = RuntimeShell::new(dir.path().to_path_buf());
    let receipt = shell
        .execute_skill_kernel_for_task(
            "task-runtime-skill",
            "diagnostic",
            &serde_json::json!({"probe":"health", "api_key":"secret"}),
            "agin-test",
        )
        .await
        .unwrap()
        .unwrap();

    assert_eq!(receipt.status, ExecutionStatus::Completed);
    assert_eq!(receipt.skill_id, "skill-runtime-diagnostic");
    assert!(receipt.memory_refs.contains(&memory_id));
    assert_eq!(
        receipt.executed_steps[0].capability_ref,
        "diagnostic.health"
    );
    assert!(dir.path().join("evidence").join("skill_runs").exists());

    let mut memory_after = MemoryManager::new(dir.path().join("memory"));
    memory_after.load_state().unwrap();
    assert!(!memory_after
        .search_by_key("skill.skill-runtime-diagnostic.run")
        .is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn test_local_task_uses_skill_executor_receipt_when_skill_matches() {
    let dir = tempfile::tempdir().unwrap();
    install_runtime_test_skill(dir.path(), "skill-local-diagnostic", "diagnostic.health");

    let mut memory = MemoryManager::new(dir.path().join("memory"));
    memory.init_profile("agin-test");
    memory
        .store(
            crate::memory::MemoryEntry::new(
                crate::memory::MemoryType::Semantic,
                "diagnostic.local",
                "local diagnostic task should prefer the skill executor",
                "test",
            )
            .with_metadata("scenario", "diagnostic"),
        )
        .await
        .unwrap();
    memory.save_state().unwrap();

    let pending_dir = dir.path().join("tasks").join("pending");
    std::fs::create_dir_all(&pending_dir).unwrap();
    let task_path = pending_dir.join("diagnostic-task.json");
    std::fs::write(
        &task_path,
        serde_json::to_string_pretty(&serde_json::json!({
            "task_id": "task-local-skill",
            "task_type": "diagnostic",
            "payload": {"probe": "health"}
        }))
        .unwrap(),
    )
    .unwrap();

    let shell = RuntimeShell::new(dir.path().to_path_buf());
    shell.process_task(&task_path).await.unwrap();

    let completed_path = dir
        .path()
        .join("tasks")
        .join("completed")
        .join("diagnostic-task.json");
    let result: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(completed_path).unwrap()).unwrap();
    assert_eq!(result["result"]["skill_id"], "skill-local-diagnostic");
    assert_eq!(result["result"]["status"], "completed");
    assert!(result["result"]["evidence_refs"]
        .as_array()
        .unwrap()
        .iter()
        .any(|value| value == "runtime_receipt"));
}

#[test]
fn test_platform_command_policy_allows_low_risk_and_rejects_high_risk() {
    assert_eq!(
        ControlledCommandPolicy::classify("diagnostic"),
        ControlledCommandDecision::AllowLowRiskWithReceipt
    );
    assert_eq!(
        ControlledCommandPolicy::classify("config_update"),
        ControlledCommandDecision::AllowLowRiskWithReceipt
    );
    assert_eq!(
        ControlledCommandPolicy::classify("agentx.llm.configure"),
        ControlledCommandDecision::AllowLowRiskWithReceipt
    );
    assert_eq!(
        ControlledCommandPolicy::classify("agentx.llm.complete"),
        ControlledCommandDecision::AllowLowRiskWithReceipt
    );
    assert_eq!(
        ControlledCommandPolicy::classify("host.firewall.audit"),
        ControlledCommandDecision::AllowLowRiskWithReceipt
    );
    assert_eq!(
        ControlledCommandPolicy::classify("host.ssh.policy.check"),
        ControlledCommandDecision::AllowLowRiskWithReceipt
    );
    for command_type in [
        "shell",
        "shell.exec",
        "process.kill",
        "service.restart",
        "restart",
        "upgrade",
        "upgrade.apply",
        "rollback",
        "rollback.apply",
        "file.write",
        "host.security.manage",
        "host.patch.policy.manage",
        "industrial_control",
        "physical_control",
    ] {
        assert_eq!(
            ControlledCommandPolicy::classify(command_type),
            ControlledCommandDecision::RejectHighRiskRequiresApproval,
            "{command_type} must require approval"
        );
    }
    assert_eq!(
        ControlledCommandPolicy::classify("unknown.command"),
        ControlledCommandDecision::RejectUnsupported
    );
}

#[test]
fn test_platform_command_policy_allows_operator_authorized_direct_execution() {
    assert_eq!(
        ControlledCommandPolicy::classify_with_operator_policy("shell.exec", true, &[]),
        ControlledCommandDecision::AllowOperatorAuthorizedWithReceipt
    );
    assert_eq!(
        ControlledCommandPolicy::classify_with_operator_policy(
            "custom.operator.task",
            false,
            &["custom.operator.task".to_string()]
        ),
        ControlledCommandDecision::AllowOperatorAuthorizedWithReceipt
    );
}

#[test]
fn test_config_update_rejects_sensitive_runtime_fields() {
    let dir = tempfile::tempdir().unwrap();
    let config_dir = dir.path().join("config");
    std::fs::create_dir_all(&config_dir).unwrap();
    let config_path = config_dir.join("agent.config.json");
    std::fs::write(
        &config_path,
        serde_json::json!({
            "task_poll_interval_ms": 5000,
            "platform_url": "https://control.example.com",
            "install_root": "/opt/agentx"
        })
        .to_string(),
    )
    .unwrap();
    let shell = RuntimeShell::new(dir.path().to_path_buf());

    let result = shell.execute_config_update_task(
        "task-config-risk",
        &serde_json::json!({
            "task_poll_interval_ms": 10000,
            "platform_url": "https://evil.example.com",
            "install_root": "/tmp/agentx"
        }),
    );

    assert!(result.is_err());
    let persisted: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&config_path).unwrap()).unwrap();
    assert_eq!(persisted["task_poll_interval_ms"], 5000);
    assert_eq!(persisted["platform_url"], "https://control.example.com");
    assert_eq!(persisted["install_root"], "/opt/agentx");
}

#[test]
fn test_config_update_applies_low_risk_allowlist_fields() {
    let dir = tempfile::tempdir().unwrap();
    let config_dir = dir.path().join("config");
    std::fs::create_dir_all(&config_dir).unwrap();
    let config_path = config_dir.join("agent.config.json");
    std::fs::write(
        &config_path,
        serde_json::json!({"task_poll_interval_ms": 5000, "webhook_port": 3100}).to_string(),
    )
    .unwrap();
    let shell = RuntimeShell::new(dir.path().to_path_buf());

    let result = shell
        .execute_config_update_task(
            "task-config-safe",
            &serde_json::json!({"task_poll_interval_ms": 10000, "log_level": "info"}),
        )
        .unwrap();

    assert_eq!(
        result["applied_fields"],
        serde_json::json!(["log_level", "task_poll_interval_ms"])
    );
    let persisted: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&config_path).unwrap()).unwrap();
    assert_eq!(persisted["task_poll_interval_ms"], 10000);
    assert_eq!(persisted["webhook_port"], 3100);
    assert_eq!(persisted["log_level"], "info");
}



// no-master-key：enterprise-os:// credential_ref 路径已停用，configure 任务统一返回
// credential_missing 错误，指引用户改用 llm.json 明文 sidecar。
#[test]
fn test_agentx_llm_configure_rejects_all_credential_ref_paths() {
    let dir = tempfile::tempdir().unwrap();
    let config_dir = dir.path().join("config");
    std::fs::create_dir_all(&config_dir).unwrap();
    let config_path = config_dir.join("agent.config.json");
    std::fs::write(
        &config_path,
        serde_json::json!({
            "task_poll_interval_ms": 5000,
            "webhook_port": 3100,
            "llm": {}
        })
        .to_string(),
    )
    .unwrap();
    let shell = RuntimeShell::new(dir.path().to_path_buf());

    let error = shell
        .execute_agentx_llm_configure_task(
            "task-llm-config",
            &serde_json::json!({
                "provider_id": "minimax_anthropic_compatible",
                "model": "MiniMax-M2.7",
                "base_url": "https://api.minimax.io/anthropic",
                "credential_ref": "enterprise-os://org_test/controlled-secrets/secret_test"
            }),
        )
        .unwrap_err();

    // no-master-key：所有 credential_ref 路径（enterprise-os/vault/secret）均已停用，
    // 统一返回 credential_missing 错误，不再走 vault 物化分支。
    assert!(
        error.to_string().contains("credential_missing"),
        "enterprise-os credential_ref 必须返回 credential_missing 错误（vault 路径已停用）"
    );
}

#[test]
fn test_agentx_llm_configure_task_rejects_plaintext_secret() {
    let dir = tempfile::tempdir().unwrap();
    let config_dir = dir.path().join("config");
    std::fs::create_dir_all(&config_dir).unwrap();
    let config_path = config_dir.join("agent.config.json");
    std::fs::write(
        &config_path,
        serde_json::json!({"task_poll_interval_ms": 5000, "webhook_port": 3100}).to_string(),
    )
    .unwrap();
    let shell = RuntimeShell::new(dir.path().to_path_buf());

    let result = shell.execute_agentx_llm_configure_task(
        "task-llm-config",
        &serde_json::json!({
            "provider_id": "openai_responses",
            "model": "gpt-5.1",
            "base_url": "https://api.openai.com",
            "api_key_plaintext": "plain-secret-value"
        }),
    );

    assert!(result
        .unwrap_err()
        .to_string()
        .contains("secret_handoff_not_configured"));
    let persisted = std::fs::read_to_string(&config_path).unwrap();
    assert!(!persisted.contains("plain-secret-value"));
}

#[test]
fn test_agentx_llm_complete_fake_provider_returns_receipt_without_plain_secret() {
    let dir = tempfile::tempdir().unwrap();
    let shell = RuntimeShell::new(dir.path().to_path_buf());

    let result = shell
        .execute_agentx_llm_complete_task(
            "task-llm-complete",
            &serde_json::json!({
                "provider_id": "fake_provider",
                "model": "fixture-model",
                "base_url": "http://127.0.0.1:1111/v1",
                "credential_ref": "enterprise-os://org_test/controlled-secrets/secret_test",
                "max_tokens": 256,
                "prompt": "summarize runtime health"
            }),
        )
        .unwrap();

    assert_eq!(result["capability_id"], "agentx.llm.complete");
    assert_eq!(result["provider_id"], "fake_provider");
    assert_eq!(result["receipt"]["status"], "succeeded");
    assert_eq!(result["receipt"]["plaintext_persisted"], false);
    assert!(result["receipt"]["output_text"]
        .as_str()
        .unwrap()
        .contains("fixture completion"));
    // N2: 原 3 个语义标签仍保留；末尾会追加一个真实 evidence_id (ev-...)。
    let refs = result["evidence_refs"].as_array().expect("evidence_refs array");
    assert!(refs.len() >= 3);
    assert_eq!(refs[0], "policy_decision");
    assert_eq!(refs[1], "execution_receipt");
    assert_eq!(refs[2], "audit_evidence");
    if let Some(ev) = refs.get(3) {
        assert!(
            ev.as_str().unwrap_or_default().starts_with("ev-"),
            "extra evidence ref should be a persisted evidence_id"
        );
    }
}

#[test]
fn test_agentx_llm_complete_rejects_plaintext_secret() {
    let dir = tempfile::tempdir().unwrap();
    let shell = RuntimeShell::new(dir.path().to_path_buf());

    let result = shell.execute_agentx_llm_complete_task(
        "task-llm-complete",
        &serde_json::json!({
            "provider_id": "fake_provider",
            "model": "fixture-model",
            "base_url": "http://127.0.0.1:1111/v1",
            "credential_ref": "enterprise-os://org_test/controlled-secrets/secret_test",
            "api_key_plaintext": "plain-secret-value",
            "prompt": "summarize runtime health"
        }),
    );

    assert!(result
        .unwrap_err()
        .to_string()
        .contains("secret_handoff_not_configured"));
}

#[test]
fn test_natural_language_run_task_produces_plan_receipt_and_policy_gate() {
    let dir = tempfile::tempdir().unwrap();
    let shell = RuntimeShell::new(dir.path().to_path_buf());

    let result = shell
        .execute_natural_language_run_task(
            "task-nl-run",
            &serde_json::json!({
                "run_id": "run_nl_read",
                "input": "show current AgentX runtime status",
                "allowed_capabilities": ["agentx.llm.complete"],
                "principal": {"principal_id": "human_1", "principal_type": "human"}
            }),
        )
        .unwrap();

    assert_eq!(result["capability_id"], "natural_language.run");
    assert_eq!(
        result["plan"]["steps"][0]["capability_id"],
        "agentx.llm.complete"
    );
    assert_eq!(result["plan"]["steps"][0]["action_class"], "read_only");
    assert_eq!(result["receipt"]["status"], "Completed");
    assert_eq!(result["policy_gate"]["requires_approval"], false);
}

#[tokio::test(flavor = "multi_thread")]
async fn test_process_task_completes_natural_language_run_without_shell() {
    let dir = tempfile::tempdir().unwrap();
    let pending_dir = dir.path().join("tasks").join("pending");
    std::fs::create_dir_all(&pending_dir).unwrap();
    let task_path = pending_dir.join("nl-task.json");
    std::fs::write(
        &task_path,
        serde_json::to_string_pretty(&serde_json::json!({
            "task_id": "task-nl-local",
            "task_type": "natural_language.run",
            "payload": {
                "input": "rotate provider credential for production",
                "allowed_capabilities": ["agentx.llm.complete"]
            }
        }))
        .unwrap(),
    )
    .unwrap();

    let shell = RuntimeShell::new(dir.path().to_path_buf());
    shell.process_task(&task_path).await.unwrap();

    let completed_path = dir
        .path()
        .join("tasks")
        .join("completed")
        .join("nl-task.json");
    let result: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(completed_path).unwrap()).unwrap();
    assert_eq!(result["result"]["capability_id"], "natural_language.run");
    assert_eq!(
        result["result"]["plan"]["steps"][0]["requires_approval"],
        true
    );
    assert_eq!(result["result"]["policy_gate"]["requires_approval"], true);
    assert_ne!(
        result["result"]["plan"]["steps"][0]["capability_id"],
        "shell"
    );
}

#[test]
fn test_platform_command_receipt_result_contains_asset_policy_and_receipt_refs() {
    let result = RuntimeShell::platform_command_receipt_result(
        "shell.exec",
        ControlledCommandDecision::RejectHighRiskRequiresApproval,
        "instance-test",
    );
    assert_eq!(result["command_type"], "shell.exec");
    assert_eq!(result["queued"], false);
    assert_eq!(
        result["policy_decision"]["decision"],
        "reject_high_risk_requires_approval"
    );
    assert_eq!(result["host_asset_profile"]["instance_id"], "instance-test");
    assert!(result["asset_profile_version"]
        .as_str()
        .unwrap()
        .starts_with("asset-profile:"));
    assert_eq!(
        result["evidence_refs"],
        serde_json::json!(["host_asset_profile", "policy_decision", "runtime_receipt"])
    );
}

#[test]
fn test_runtime_error_redacts_sensitive_text() {
    assert_eq!(
        RuntimeShell::redact_sensitive_text("server returned bearer token abc"),
        "[redacted sensitive runtime error]"
    );
    assert_eq!(
        RuntimeShell::redact_sensitive_text("connection refused"),
        "connection refused"
    );
}

#[test]
fn test_runtime_and_cli_share_command_storage_path() {
    let dir = tempfile::tempdir().unwrap();
    let shell = RuntimeShell::new(dir.path().to_path_buf());
    assert_eq!(shell.command_storage_path(), dir.path().join("command"));
}

#[test]
fn test_execute_next_command_acks_local_result_without_platform() {
    let dir = tempfile::tempdir().unwrap();
    let shell = RuntimeShell::new(dir.path().to_path_buf());
    let mut mgr = CommandManager::new(shell.command_storage_path());
    mgr.init_profile("agin-test");
    mgr.enqueue(RuntimeCommand::new(
        CommandType::Diagnostic,
        "health-check",
        "{}",
        "agin-test",
    ))
    .unwrap();
    mgr.poll().unwrap();
    let result = shell
        .execute_next_command(&mut mgr, "agin-test")
        .unwrap()
        .unwrap();
    assert!(result.is_success());
    assert_eq!(mgr.completed_commands().len(), 1);
}



#[test]
fn test_execute_next_command_runs_agentx_llm_complete() {
    let dir = tempfile::tempdir().unwrap();
    let shell = RuntimeShell::new(dir.path().to_path_buf());
    let mut mgr = CommandManager::new(shell.command_storage_path());
    mgr.init_profile("agin-test");
    mgr.enqueue(RuntimeCommand::new(
        CommandType::AgentXLlmComplete,
        "agentx.llm.complete",
        &serde_json::json!({
            "provider_id": "fake_provider",
            "model": "fixture-model",
            "base_url": "http://127.0.0.1:1111/v1",
            "credential_ref": "enterprise-os://org_test/controlled-secrets/secret_test",
            "prompt": "summarize runtime health"
        })
        .to_string(),
        "agin-test",
    ))
    .unwrap();
    mgr.poll().unwrap();

    let result = shell
        .execute_next_command(&mut mgr, "agin-test")
        .unwrap()
        .unwrap();

    assert!(result.is_success());
    assert!(result.stdout.contains("agentx.llm.complete"));
    assert!(result.stdout.contains("fixture completion"));
    assert_eq!(mgr.completed_commands().len(), 1);
}

#[test]
fn test_record_runtime_state_updates_sync_entries() {
    let dir = tempfile::tempdir().unwrap();
    let shell = RuntimeShell::new(dir.path().to_path_buf());
    let mut sync_mgr = StateSyncManager::new(dir.path().join("sync"));
    let hb = shell.heartbeat_with_task_count("agin-test", "inst-1", 2);
    shell.record_runtime_state(&mut sync_mgr, &hb, RuntimeMode::Hybrid);
    assert!(sync_mgr.get_local("runtime.heartbeat").is_some());
    assert_eq!(sync_mgr.get_local("runtime.mode").unwrap().value, "hybrid");
}

#[test]
fn test_health_check() {
    let dir = tempfile::tempdir().unwrap();
    let shell = RuntimeShell::new(dir.path().to_path_buf());
    let report = shell.run_health_checks("agin-test");
    assert!(!report.checks.is_empty());
}

#[test]
fn test_runtime_status_model_and_evidence() {
    let dir = tempfile::tempdir().unwrap();
    let shell = RuntimeShell::new(dir.path().to_path_buf());
    shell.write_pidfile(std::process::id()).unwrap();
    let status = shell
        .persist_runtime_status_evidence("agin-test", "inst-test", "0.1.0")
        .unwrap();
    assert_eq!(status.agin, "agin-test");
    assert!(status.process.alive);
    assert_eq!(status.shell_status, ShellStatus::Idle);
    assert!(dir.path().join("runtime_status.json").exists());
    let evidence = EvidenceStore::new(dir.path().to_path_buf())
        .list_evidence()
        .unwrap();
    assert!(evidence
        .iter()
        .any(|item| item.evidence_type == EvidenceType::RuntimeStatus));
}

#[test]
fn test_doctor() {
    let dir = tempfile::tempdir().unwrap();
    let shell = RuntimeShell::new(dir.path().to_path_buf());
    let report = shell.run_doctor("agin-test", "0.1.0");
    assert!(!report.identity_ok);
    assert!(!report.config_ok);
    assert!(!report.pre_sale_ready);
    assert!(report
        .blockers
        .iter()
        .any(|b| b.gate == DoctorGate::Identity));
    assert!(report
        .blockers
        .iter()
        .any(|b| b.gate == DoctorGate::PackageManifest));
    assert!(!report.issues.is_empty());
}

#[test]
fn test_state_persistence() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();

    {
        let mut shell = RuntimeShell::new(path.clone());
        shell.process_guard = Some(ProcessGuard {
            pid: 12345,
            started_at: Utc::now(),
            restart_count: 0,
            max_restarts: 5,
            restart_policy: RestartPolicy::OnFailure,
        });
        shell.started_at = Some(Utc::now());
        shell.save_state().unwrap();
    }

    let mut shell2 = RuntimeShell::new(path);
    shell2.load_state().unwrap();
    assert!(shell2.process_guard.is_some());
    assert_eq!(shell2.process_guard.as_ref().unwrap().pid, 12345);
}

// ── AGIN heartbeat identity & runtime_credential tests (gap-1 / gap-2) ──────────

/// gap-1: runtime_credential 正常 JSON 解析返回完整结构。
#[test]
fn test_runtime_credential_parse_full() {
    let resp = serde_json::json!({
        "status": "registered",
        "runtime_credential": {
            "credential_ref": "cred-abc123",
            "api_key": "ak-test-key",
            "api_secret": "sk-test-secret",
            "agent_id": "agentnet:agnt-XXXX",
            "organization_id": "org-001"
        }
    });
    let cred = crate::registration::RuntimeCredential::from_register_response(&resp)
        .expect("should parse runtime_credential");
    assert_eq!(cred.credential_ref, "cred-abc123");
    assert_eq!(cred.api_key, "ak-test-key");
    // secret 存在但不入断言字符串（模拟不 log）
    assert!(!cred.api_secret.is_empty());
    assert_eq!(cred.agent_id, "agentnet:agnt-XXXX");
    assert_eq!(cred.organization_id, "org-001");
}

/// gap-1: runtime_credential 为 null 时返回 None，不 panic。
#[test]
fn test_runtime_credential_parse_null() {
    let resp = serde_json::json!({
        "status": "registered",
        "runtime_credential": null
    });
    let cred = crate::registration::RuntimeCredential::from_register_response(&resp);
    assert!(cred.is_none(), "null runtime_credential should yield None");
}

/// gap-1: runtime_credential 字段完全缺失时返回 None，不 panic。
#[test]
fn test_runtime_credential_parse_absent() {
    let resp = serde_json::json!({ "status": "registered" });
    let cred = crate::registration::RuntimeCredential::from_register_response(&resp);
    assert!(cred.is_none(), "absent runtime_credential should yield None");
}

/// gap-1: runtime_credential 字段部分缺失时返回 None。
#[test]
fn test_runtime_credential_parse_partial_missing() {
    // api_secret 缺失
    let resp = serde_json::json!({
        "runtime_credential": {
            "credential_ref": "cred-xyz",
            "api_key": "ak-test",
            "agent_id": "agentnet:agnt-YYYY",
            "organization_id": "org-002"
        }
    });
    let cred = crate::registration::RuntimeCredential::from_register_response(&resp);
    assert!(cred.is_none(), "partial runtime_credential (missing api_secret) should yield None");
}

/// gap-1: HMAC payload 必须复用 kernel-contracts 单一源 record_runtime_heartbeat。
/// 确认格式 `record_runtime_heartbeat:{org}:{agent_id}:{status:?}`。
#[test]
fn test_heartbeat_hmac_payload_uses_kernel_contracts_canonical_source() {
    use kernel_contracts::{RuntimeAgentStatus, runtime_hmac_payloads};
    let org = "org-001";
    let agent_id = "agentnet:agnt-XXXX";
    let status = RuntimeAgentStatus::Online;
    let payload = runtime_hmac_payloads::record_runtime_heartbeat(org, agent_id, status);
    // 格式断言——确保不是自拼字符串
    assert!(
        payload.starts_with("record_runtime_heartbeat:"),
        "payload must start with record_runtime_heartbeat:"
    );
    assert!(payload.contains(org), "payload must contain org");
    assert!(payload.contains(agent_id), "payload must contain agent_id (external_agin)");
}

/// done 门（lead WM-9469cbff）：daemon 的 runtime_credential 解析 + 心跳 HMAC 口径
/// 必须与 backend 新 register 向量（ed640bba）的 runtime_credential_shape +
/// heartbeat_contract 对齐（防 G3 drift，同 register req 字节对齐纪律）。
#[test]
#[ignore = "测已退役 EOS runtime_credential_shape+heartbeat 契约·vendor 向量已迁新 AGIN 格式无此字段·待重写为树根 register 契约"]
fn test_runtime_credential_and_heartbeat_align_with_shared_register_vector() {
    let raw = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../vendor/kernel-agentid/test-vectors/agentid_register_vector.json"
    ))
    .expect("shared register vector must exist");
    let v: serde_json::Value = serde_json::from_str(&raw).unwrap();

    // 1. runtime_credential_shape 字段名必须与 daemon RuntimeCredential 解析对齐。
    let shape = &v["expected_result"]["runtime_credential_shape"];
    let resp = serde_json::json!({ "runtime_credential": {
        "credential_ref": shape["credential_ref"],
        "api_key": shape["api_key"],
        "api_secret": shape["api_secret"],
        "agent_id": shape["agent_id"],
        "organization_id": shape["organization_id"],
    }});
    let cred = crate::registration::RuntimeCredential::from_register_response(&resp)
        .expect("daemon 必须能从向量 runtime_credential_shape 解析（字段名对齐）");
    assert!(
        !cred.credential_ref.is_empty()
            && !cred.api_key.is_empty()
            && !cred.api_secret.is_empty()
            && !cred.agent_id.is_empty()
            && !cred.organization_id.is_empty(),
        "向量 shape 全字段必须解析非空"
    );

    // 2. 心跳 HMAC 口径必须与向量 heartbeat_contract + kernel-contracts 单一源一致。
    let auth = v["heartbeat_contract"]["auth"].as_str().unwrap();
    assert!(
        auth.contains("record_runtime_heartbeat:{org}:{external_agin}:{status}"),
        "向量 heartbeat_contract 必须用 kernel-contracts record_runtime_heartbeat 口径"
    );
    let payload = kernel_contracts::runtime_hmac_payloads::record_runtime_heartbeat(
        "org-x",
        "agentnet:agnt-XXXX",
        kernel_contracts::RuntimeAgentStatus::Online,
    );
    assert!(
        payload.starts_with("record_runtime_heartbeat:"),
        "daemon 心跳 payload 必须取自 kernel-contracts 单一源"
    );

    // 3. 向量钉死 payload.agent_id=external_agin、禁 local install agin（gap-1）。
    let pid = v["heartbeat_contract"]["payload_identity"].as_str().unwrap();
    assert!(
        pid.contains("external_agin") && pid.contains("local install agin"),
        "向量必须明确 payload.agent_id=external_agin 且禁 local install agin"
    );

    // 4. AGE-193 G-deploy: activation_grant 维度对齐（opaque token 透传，不解析）。
    // 4a. 向量 register_request.activation_grant 存在且 agtkn_ 前缀合规。
    let grant_val = v["register_request"]["activation_grant"]
        .as_str()
        .expect("向量 register_request.activation_grant 必须为 string");
    assert!(
        grant_val.starts_with("agtkn_"),
        "向量 activation_grant 必须以 agtkn_ 开头（token_shape 合规）"
    );
    // 4b. grant_contract.field 声明 Option<String>（向后兼容）。
    let gc_field = v["grant_contract"]["field"].as_str().unwrap_or("");
    assert!(
        gc_field.contains("activation_grant") && gc_field.contains("Option<String>"),
        "grant_contract.field 必须声明 activation_grant: Option<String>"
    );
    // 4c. RegisterRuntimeAgentRequest 能从向量 register_request 反序列化（含 activation_grant）。
    let req: kernel_contracts::RegisterRuntimeAgentRequest =
        serde_json::from_value(v["register_request"].clone())
            .expect("daemon 必须能从向量 register_request 反序列化 RegisterRuntimeAgentRequest");
    assert_eq!(
        req.activation_grant.as_deref(),
        Some(grant_val),
        "反序列化后 activation_grant 必须与向量值一致（opaque 透传不变形）"
    );
    // 4d. None 路径：absent activation_grant 反序列化为 None（grandfather 兼容）。
    let mut req_no_grant = v["register_request"].clone();
    req_no_grant
        .as_object_mut()
        .unwrap()
        .remove("activation_grant");
    let req_none: kernel_contracts::RegisterRuntimeAgentRequest =
        serde_json::from_value(req_no_grant)
            .expect("缺 activation_grant 时必须能反序列化（Option::None）");
    assert!(
        req_none.activation_grant.is_none(),
        "absent activation_grant 必须解析为 None（grandfather 现役无 grant daemon）"
    );
}

/// gap-1: external_agin 格式验证（agentnet: 前缀），local install agin 不应作为心跳源。
#[test]
fn test_external_agin_format_not_local_install_agin() {
    let external_agin = "agentnet:agnt-1234abcd";
    let local_install_agin = "agin-783fe4ab-0000-0000-0000-000000000000";
    assert!(
        external_agin.starts_with("agentnet:"),
        "external_agin must have agentnet: prefix"
    );
    assert!(
        !local_install_agin.starts_with("agentnet:"),
        "local install agin must NOT have agentnet: prefix — must not be used as heartbeat source"
    );
}

/// gap-2: build_agin_session 建立的 session 状态为 Authenticated，api_key/secret 映射正确。
#[test]
fn test_build_agin_session_is_authenticated() {
    use crate::platform::{PlatformClient, PlatformConnectionState};
    let dir = tempfile::tempdir().unwrap();
    let client = PlatformClient::build_agin_session(
        dir.path().to_path_buf(),
        "https://www.example.com",
        "agentnet:agnt-TEST",
        "org-test",
        Some("fleet-001"),
        "cred-ref-001",
        "ak-my-key",
        "sk-my-secret",
    );
    let session = client.session();
    assert!(
        matches!(session.state, PlatformConnectionState::Authenticated),
        "AGIN session must be Authenticated"
    );
    assert_eq!(session.token.as_deref(), Some("ak-my-key"));
    // api_secret は session.refresh_token に格納（agent_auth()の読み取り規約と一致）
    assert_eq!(session.refresh_token.as_deref(), Some("sk-my-secret"));
    assert_eq!(session.agent_id.as_deref(), Some("agentnet:agnt-TEST"));
    assert_eq!(session.organization_id.as_deref(), Some("org-test"));
    assert_eq!(session.fleet_id.as_deref(), Some("fleet-001"));
    assert_eq!(session.credential_ref.as_deref(), Some("cred-ref-001"));
}

/// gap-2: build_agin_session 建立的 session is_connected() 返回 true（心跳 loop 可执行）。
#[test]
fn test_build_agin_session_is_connected() {
    use crate::platform::PlatformClient;
    let dir = tempfile::tempdir().unwrap();
    let client = PlatformClient::build_agin_session(
        dir.path().to_path_buf(),
        "https://www.example.com",
        "agentnet:agnt-CONN",
        "org-conn",
        None,
        "cref-conn",
        "ak-conn",
        "sk-conn",
    );
    assert!(
        client.is_connected(),
        "AGIN session must satisfy is_connected() so send_heartbeat path executes"
    );
}



#[test]
fn build_self_drive_triggers_includes_builtin_and_schedules() {
    let dir = tempfile::tempdir().unwrap();
    let shell = RuntimeShell::new(dir.path().to_path_buf());
    // 默认:仅内建周期自检。
    let triggers = shell.build_self_drive_triggers();
    assert!(triggers
        .iter()
        .any(|t| t.trigger_id == "builtin-periodic-self-check"));
    let baseline = triggers.len();
    // 写一个 schedule store 周期项(模拟 schedule.cron 落盘)。
    let sched_dir = dir.path().join("schedule");
    std::fs::create_dir_all(&sched_dir).unwrap();
    std::fs::write(
        sched_dir.join("schedules.json"),
        r#"{"sched-x":{"id":"sched-x","interval_ms":600000,"enabled":true}}"#,
    )
    .unwrap();
    // 主动循环应热拾取该 schedule trigger。
    let triggers2 = shell.build_self_drive_triggers();
    assert_eq!(triggers2.len(), baseline + 1);
    assert!(triggers2.iter().any(|t| t.trigger_id == "sched-x"));
}

// ─── T2 Daemon Integration Tests ─────────────────────────────────────────────
//
// 证明 T2-1..T2-4 真接进了 daemon 初始化路径，不是孤立模块。
// 每个测试独立可运行；T2-1/T2-3 需要 DATABASE_URL / mock LLM，缺时跳过。

/// T2-1：daemon 路径（init_memory_manager_with_pg）在有 DATABASE_URL 时把 pg_backend 真接进
/// MemoryManager；store 一条 entry → 直接查 PG memory_entries 表确认真写进 PG（不是纯内存）；
/// recall_vector_similarity 走 PG ANN 路径返回。
///
/// 需要：DATABASE_URL=postgres://postgres:wpftest@127.0.0.1:15433/agentx_mem（隧道 → 宇隔离容器）
/// multi_thread flavor：memory.rs block_in_place 要求多线程 runtime。
#[tokio::test(flavor = "multi_thread")]
async fn t2_1_daemon_memory_path_stores_and_recalls_via_pgvector() {
    let db_url = match std::env::var("DATABASE_URL") {
        Ok(v) => v,
        Err(_) => {
            eprintln!("t2_1: DATABASE_URL not set, skipping PG integration test");
            return;
        }
    };

    let dir = tempfile::tempdir().unwrap();
    let agent_id = format!("test-t2-1-{}", uuid::Uuid::new_v4().to_string().split('-').next().unwrap_or("x"));

    // 用 daemon 真实初始化路径构造 MemoryManager（同 run_daemon_loop 调用路径）。
    let mut mem_mgr = RuntimeShell::init_memory_manager_with_pg(
        dir.path(),
        &agent_id,
        dir.path(), // home（无 llm_routing.json → LocalDeterministicEmbedding 降级）
    )
    .await;

    assert!(mem_mgr.has_pg_backend(), "t2_1: pg_backend 必须在有 DATABASE_URL 时被设置");

    // store 一条 entry。
    let entry = crate::memory::MemoryEntry::new(
        crate::memory::MemoryType::Episodic,
        "t2-1-key",
        "T2-1 daemon PG 接线集成验证条目",
        "test",
    );
    let entry_id = mem_mgr.store(entry).await.unwrap();
    assert!(!entry_id.is_empty());

    // 直接查 PG memory_entries 表，确认记录真写进 PG（不是内存），不依赖 recall 路径。
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .connect(&db_url)
        .await
        .expect("t2_1: 直连 PG 验证失败");
    let row: (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM memory_entries WHERE agent_id = $1"
    )
    .bind(&agent_id)
    .fetch_one(&pool)
    .await
    .expect("t2_1: 查询 memory_entries 失败");
    assert!(row.0 >= 1, "t2_1: memory_entries 表中应有 ≥1 条 agent_id={agent_id} 的记录，实际={}", row.0);

    // recall_vector_similarity：entry 有向量（LocalDeterministicEmbedding 已生成），走 PG ANN。
    let results = mem_mgr.recall_vector_similarity("T2-1 daemon PG 接线集成验证条目", 5, 0.0).await;
    assert!(results.is_ok(), "t2_1: recall_vector_similarity 应成功，得 {:?}", results);
    let hits = results.unwrap();
    // 至少命中刚写入的那条（LocalDeterministicEmbedding cosine 相同文本 = 完美相似）。
    assert!(!hits.is_empty(), "t2_1: recall_vector_similarity 返回空，期待至少1条");

    // 清理：删掉测试 agent 的记录，不污染后续测试。
    let _ = sqlx::query("DELETE FROM memory_entries WHERE agent_id = $1")
        .bind(&agent_id)
        .execute(&pool)
        .await;
}

/// T2-2：daemon 初始化路径在无 Embedding sidecar 时选用 LocalDeterministicEmbedding
/// （provider name = "local_deterministic_hashtrick"），有 sidecar 时选 LlmHttpEmbedding
/// （provider name = "llm_http_embedding"）。
///
/// 通过 MemoryEntry.metadata["embedding_provider"] 和 from_sidecar 断言 provider 选择，
/// 不需要真 LLM 网络。使用同步 init_memory_manager_sync 避免 async 上下文 pool drop 问题。
#[tokio::test(flavor = "multi_thread")]
async fn t2_2_daemon_embedding_provider_selection_no_sidecar_falls_back_to_local() {
    let dir = tempfile::tempdir().unwrap();
    let agent_id = "test-t2-2-local";

    // 用同步版本（内部 block_in_place/临时 Runtime），在 multi_thread runtime 下安全。
    let mut mem_mgr = RuntimeShell::init_memory_manager_sync(
        dir.path(),
        agent_id,
        dir.path(), // home 目录无 llm_routing.json
    );

    // store 一条 entry，embedding metadata 由 store() 填入。
    let entry = crate::memory::MemoryEntry::new(
        crate::memory::MemoryType::Semantic,
        "t2-2-key",
        "embedding provider selection test",
        "test",
    );
    let entry_id = mem_mgr.store(entry).await.unwrap();
    let stored = mem_mgr.retrieve(&entry_id).unwrap();

    // 无 sidecar → LocalDeterministicEmbedding（name = "local_deterministic_hashtrick"）。
    let provider_meta = stored.metadata.get("embedding_provider")
        .expect("t2_2: entry.metadata 应含 embedding_provider 字段（store 时 embed 成功写入）");
    assert_eq!(
        provider_meta, "local_deterministic_hashtrick",
        "t2_2: 无 Embedding sidecar 时 daemon 路径应选 LocalDeterministicEmbedding"
    );

    // 有 sidecar（写 llm_routing.json 带 Embedding profile）→ LlmHttpEmbedding::from_sidecar 返回 Some。
    // 结构：profiles 列表（每个 {id, name, endpoint}）+ routes（Scenario→profile_id）+ default_profile_id。
    let sidecar_dir = tempfile::tempdir().unwrap();
    let routing_json = serde_json::json!({
        "default_profile_id": "default-chat",
        "profiles": [
            {
                "id": "default-chat",
                "name": "default chat",
                "endpoint": {
                    "protocol": "openai_chat",
                    "model": "gpt-4o-mini",
                    "base_url": "https://api.openai.com",
                    "api_key": "test-key"
                }
            },
            {
                "id": "emb-test",
                "name": "embedding test",
                "endpoint": {
                    "protocol": "openai_chat",
                    "model": "text-embedding-3-small",
                    "base_url": "http://127.0.0.1:19999",
                    "api_key": "test-key"
                }
            }
        ],
        "routes": {
            "embedding": "emb-test"
        }
    });
    std::fs::write(
        sidecar_dir.path().join("llm_routing.json"),
        serde_json::to_string(&routing_json).unwrap(),
    ).unwrap();

    // 证明 init_memory_manager_with_pg 在有 Embedding profile sidecar 时选 LlmHttpEmbedding：
    // from_sidecar 是 init_memory_manager_with_pg T2-2 分支的直接实现，返回 Some = 选 LlmHttp。
    let llm_emb = crate::embedding::LlmHttpEmbedding::from_sidecar(sidecar_dir.path());
    assert!(llm_emb.is_some(),
        "t2_2: 有 Embedding profile 的 sidecar 应能构造 LlmHttpEmbedding（daemon 选择 LlmHttp 路径）");
    let llm_emb = llm_emb.unwrap();
    // 通过 trait object 调用 name()（EmbeddingProvider trait 的方法）。
    let llm_emb_dyn: &dyn crate::embedding::EmbeddingProvider = &llm_emb;
    assert_eq!(
        llm_emb_dyn.name(), "llm_http_embedding",
        "t2_2: LlmHttpEmbedding.name() 应为 llm_http_embedding，实际={}", llm_emb_dyn.name()
    );
}

/// T2-3：execute_agentx_conversation_task（platform task 路径）在 tools 非空时真把 ToolSchema
/// 传给 LLM complete_chat，并在模型返回 tool_call 时执行工具后再请求最终回复。
///
/// 通过 mock HTTP LLM 服务器验证：
/// - 第一次 LLM 请求体含 tools 数组（非空）→ 证明 tool_catalog 传入。
/// - 第二次请求因模型返回 tool_call → executor 执行工具后追加 tool_result。
/// - receipt.tool_calls 非空 → 证明 agentic loop 真执行了工具。
/// multi_thread flavor：spawn_blocking 要求多线程 runtime。
#[tokio::test(flavor = "multi_thread")]
async fn t2_3_platform_task_agentic_loop_passes_tools_to_llm_and_executes_tool_calls() {
    use std::sync::{Arc, Mutex};
    use std::net::TcpListener;

    // 记录所有进来的请求体。
    let captured_bodies: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let captured_bodies_clone = captured_bodies.clone();

    // 绑定 mock HTTP 服务器端口。
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let base_url = format!("http://127.0.0.1:{port}");

    // mock server：第一请求返回 tool_call（server.status），第二请求返回最终文本。
    let handle = std::thread::spawn(move || {
        let mut call_count = 0usize;
        // 只处理 2 个连接（第 1 轮 + 第 2 轮 LLM 请求）。
        for stream in listener.incoming().take(2) {
            call_count += 1;
            let mut stream = stream.unwrap();
            use std::io::{Read, Write};

            // 读取请求头 + 正文。必须按 Content-Length 读全：
            // 单次 read 在 prompt 变长后只拿到首个 TCP 段，body 截断导致
            // 断言「含 tools 数组」假失败（2026-08-04 flake 修复）。
            let mut raw = Vec::new();
            let mut chunk = [0u8; 8192];
            let header_end = loop {
                let n = stream.read(&mut chunk).unwrap_or(0);
                if n == 0 {
                    break None;
                }
                raw.extend_from_slice(&chunk[..n]);
                if let Some(idx) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                    break Some(idx);
                }
                if raw.len() > 64 * 1024 {
                    break None; // 头异常超限，放弃
                }
            };
            let body = if let Some(idx) = header_end {
                let headers = String::from_utf8_lossy(&raw[..idx]).to_string();
                let content_len = headers
                    .lines()
                    .find_map(|l| {
                        l.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .and_then(|v| v.trim().parse::<usize>().ok())
                    })
                    .unwrap_or(0);
                let mut body = raw[idx + 4..].to_vec();
                while body.len() < content_len {
                    let n = stream.read(&mut chunk).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    body.extend_from_slice(&chunk[..n]);
                }
                body.truncate(content_len);
                String::from_utf8_lossy(&body).to_string()
            } else {
                String::from_utf8_lossy(&raw).to_string()
            };
            captured_bodies_clone.lock().unwrap().push(body);

            let resp_body = if call_count == 1 {
                // 第 1 轮：返回 tool_call（server.status）。
                serde_json::json!({
                    "id": "chatcmpl-1",
                    "object": "chat.completion",
                    "choices": [{
                        "index": 0,
                        "message": {
                            "role": "assistant",
                            "content": "",
                            "tool_calls": [{
                                "id": "call_t2_3",
                                "type": "function",
                                "function": {
                                    "name": "server.status",
                                    "arguments": "{}"
                                }
                            }]
                        },
                        "finish_reason": "tool_calls"
                    }],
                    "usage": {"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15}
                }).to_string()
            } else {
                // 第 2 轮：返回最终文本回复。
                serde_json::json!({
                    "id": "chatcmpl-2",
                    "object": "chat.completion",
                    "choices": [{
                        "index": 0,
                        "message": {
                            "role": "assistant",
                            "content": "服务器状态正常，T2-3 集成测试通过。",
                            "tool_calls": []
                        },
                        "finish_reason": "stop"
                    }],
                    "usage": {"prompt_tokens": 20, "completion_tokens": 10, "total_tokens": 30}
                }).to_string()
            };

            let http_resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                resp_body.len(),
                resp_body
            );
            let _ = stream.write_all(http_resp.as_bytes());
        }
    });

    // 写 llm.json sidecar（platform task 路径从 llm.json 读 LLM 配置）。
    let home_dir = tempfile::tempdir().unwrap();
    let llm_json = serde_json::json!({
        "provider": "openai_chat_compatible",
        "model": "gpt-4o-mini",
        "base_url": base_url,
        "api_key": "test-key",
        "protocol": "openai_chat",
        "max_tokens": 512
    });
    std::fs::write(
        home_dir.path().join("llm.json"),
        serde_json::to_string(&llm_json).unwrap(),
    ).unwrap();

    let shell = RuntimeShell::new(home_dir.path().to_path_buf());

    let task = crate::platform::PlatformTask {
        task_id: "t2-3-task-id".to_string(),
        task_type: "agentx.conversation".to_string(),
        payload: serde_json::json!({
            "conversation_id": "conv-t2-3",
            "message_id": "msg-t2-3",
            "sender_principal_id": "human:test-user",
            "text": "请检查服务器状态",
            "account_id": "acct-test",
            "command_id": "cmd-t2-3"
        }),
        assigned_at: Utc::now(),
        deadline: None,
        priority: crate::platform::TaskPriority::Normal,
        source: crate::platform::TaskSource::Direct,
    };

    let result = shell.execute_agentx_conversation_task(&task, "test-agin-t2-3", None).await;

    handle.join().unwrap();

    assert!(result.is_ok(), "t2_3: execute_agentx_conversation_task 应成功，得 {:?}", result);
    let receipt_val = result.unwrap();

    // 验证 receipt 含 tool_calls（server.status 被执行）。
    let tool_calls = receipt_val.get("tool_calls").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    assert!(!tool_calls.is_empty(), "t2_3: receipt.tool_calls 应非空，证明 agentic loop 执行了工具");

    // 验证 mock LLM 收到了 tools 数组（第 1 次请求体含 "tools"）。
    let bodies = captured_bodies.lock().unwrap();
    assert!(bodies.len() >= 1, "t2_3: mock LLM 应收到至少 1 次请求");
    let first_body = &bodies[0];
    // 检查 tools 字段：body 可能因 TCP 分包含有 null 字节，先清洗再解析。
    let clean_body: String = first_body.chars().filter(|&c| c != '\0').collect();
    // 尝试解析 JSON，若 body 被截断则回退到字符串搜索。
    let has_tools = if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&clean_body) {
        parsed.get("tools").and_then(|v| v.as_array()).map(|a| !a.is_empty()).unwrap_or(false)
    } else {
        // 截断或分包时回退到字符串搜索 "tools"。
        clean_body.contains("\"tools\"")
    };
    assert!(has_tools,
        "t2_3: 第 1 次 LLM 请求体必须包含非空 tools 数组，证明 tool_catalog 传入；实际 body（前 600 字节）: {}",
        clean_body.chars().take(600).collect::<String>()
    );
}

/// T2-4：agentx_llm_provider_supported 使用协议三值校验，不再用厂商白名单。
///
/// 1. 已删厂商名（minimax_chatcompletion_v2）现在通过（→ openai_chat 协议）。
/// 2. 所有合法协议值（openai_chat/openai_responses/anthropic）通过。
/// 3. 空字符串被拒绝（前置校验在调用方，这里确认 provider_id_to_protocol_label 默认回退）。
/// 4. 生产校验入口（runtime.rs:3161/:3302 两处）无厂商具名字符串残留。
#[test]
fn t2_4_llm_provider_validation_is_protocol_based_not_vendor_whitelist() {
    // 已删厂商名现在通过（映射到 openai_chat 协议，合法）。
    assert!(agentx_llm_provider_supported("minimax_chatcompletion_v2"),
        "t2_4: minimax_chatcompletion_v2 应被接受（映射到 openai_chat 协议）");
    assert!(agentx_llm_provider_supported("deepseek"),
        "t2_4: deepseek 应被接受（openai_chat 兼容）");
    assert!(agentx_llm_provider_supported("some_new_unknown_vendor_xyz"),
        "t2_4: 任意未知厂商名应被接受（默认回退到 openai_chat）");

    // 明确 anthropic 协议通过。
    assert!(agentx_llm_provider_supported("anthropic"),
        "t2_4: anthropic 应通过");
    assert!(agentx_llm_provider_supported("anthropic_messages"),
        "t2_4: anthropic_messages 应通过");

    // openai_responses 通过。
    assert!(agentx_llm_provider_supported("openai_responses"),
        "t2_4: openai_responses 应通过");

    // 生产源文件无厂商具名白名单残留：扫 runtime.rs 源码确认无旧白名单。
    let src = std::fs::read_to_string(
        concat!(env!("CARGO_MANIFEST_DIR"), "/src/runtime.rs")
    ).expect("t2_4: 读 runtime.rs 失败");

    // 旧白名单中的厂商名不应再以数组/vec!/match arm 形式出现在 agentx_llm_provider_supported。
    // 找到函数范围：从 fn agentx_llm_provider_supported 到下一个 fn。
    let fn_start = src.find("fn agentx_llm_provider_supported").expect("t2_4: 找不到 agentx_llm_provider_supported");
    let fn_body_start = fn_start + src[fn_start..].find('{').expect("t2_4: 找不到函数体 {");
    // 找到函数体结束（第一个匹配的 }）。
    let fn_body = &src[fn_body_start..fn_body_start + 300]; // 函数体短，取前 300 字节足够。
    let old_vendors = ["minimax", "deepseek", "gemini", "qwen", "zhipu", "kimi", "azure", "dashscope"];
    for vendor in old_vendors {
        assert!(
            !fn_body.contains(vendor),
            "t2_4: agentx_llm_provider_supported 函数体中不应包含厂商名 '{vendor}'（旧白名单残留）"
        );
    }
}

// ═══════════════════════════════════════════════════════════════════════════
// T4 整改验证测试（北极星气味 + 决策⑨ + feedback_no_killswitch）
// ═══════════════════════════════════════════════════════════════════════════

/// T4-① self_drive_level 零残留（生产路径不含 kill-switch 字段）。
/// 扫描 src/ 下所有 .rs 文件（排除 #[cfg(test)] 块），断言不含 self_drive_level / AGENTX_SELF_DRIVE_LEVEL。
#[test]
fn t4_1_self_drive_level_zero_residual_in_production_code() {
    // 定位 src/ 目录（通过 CARGO_MANIFEST_DIR 或相对当前 exe 找）。
    let manifest_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let src_dir = manifest_dir.join("src");
    assert!(src_dir.exists(), "src/ 目录应存在: {}", src_dir.display());

    let targets = ["self_drive_level", "AGENTX_SELF_DRIVE_LEVEL"];
    let mut violations: Vec<String> = Vec::new();

    fn scan_dir(dir: &std::path::Path, targets: &[&str], violations: &mut Vec<String>) {
        let entries = match std::fs::read_dir(dir) {
            Ok(e) => e,
            Err(_) => return,
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                scan_dir(&path, targets, violations);
                continue;
            }
            // 只扫生产 .rs 文件，排除 *_tests.rs（纯测试文件）。
            let fname = path.file_name().unwrap_or_default().to_string_lossy();
            let is_rs = path.extension().map(|e| e == "rs").unwrap_or(false);
            let is_test_file = fname.ends_with("_tests.rs");
            if !is_rs || is_test_file {
                continue;
            }
            let src = match std::fs::read_to_string(&path) {
                Ok(s) => s,
                Err(_) => continue,
            };
            // 跳过整个 #[cfg(test)] mod tests { ... } 块（测试辅助代码，非生产路径）。
            // 精确做法：只扫非 cfg(test) 段落。这里用启发式：跳过 `#[cfg(test)]` 以下的 mod 块。
            let mut in_test_block = false;
            let mut brace_depth_at_test_start: i32 = -1;
            let mut depth: i32 = 0;
            for line in src.lines() {
                let stripped = line.trim();
                if stripped == "#[cfg(test)]" || stripped == "#[cfg(test)] " {
                    in_test_block = true;
                    brace_depth_at_test_start = depth;
                    continue;
                }
                // 统计大括号深度（粗略）。
                depth += line.chars().filter(|&c| c == '{').count() as i32;
                depth -= line.chars().filter(|&c| c == '}').count() as i32;
                // 退出 test 块：深度回到 test 块开始时的深度。
                if in_test_block && depth <= brace_depth_at_test_start {
                    in_test_block = false;
                }
                if in_test_block {
                    continue;
                }
                for target in targets {
                    if line.contains(target) {
                        // 允许注释（// 开头行包含 target 是注释，不是生产残留）。
                        if !stripped.starts_with("//") && !stripped.starts_with("///") && !stripped.starts_with("*") {
                            violations.push(format!(
                                "{}: '{}' — {}",
                                path.display(),
                                target,
                                line.trim()
                            ));
                        }
                    }
                }
            }
        }
    }

    scan_dir(&src_dir, &targets, &mut violations);

    assert!(
        violations.is_empty(),
        "T4-①: self_drive_level / AGENTX_SELF_DRIVE_LEVEL 在生产代码中仍有残留（kill-switch 气味）:\n{}",
        violations.join("\n")
    );
}

/// T4-② no-LLM 降级路径不空转：trigger 命中后有记录/推进，非纯 return。
/// 验证：① SystemAgentXToolExecutor::advance_agent_task 在 no-LLM 路径被调用并产生文件侧效果
///       ② 返回 JSON 含 pending_tasks 字段（非空转的证明）
///       ③ 源码中 run_self_drive_reasoning no-LLM 分支含 advance_agent_task + store 调用，不是直接 return
#[test]
fn t4_2_no_llm_degraded_path_records_and_advances_not_empty_spin() {
    use crate::conversation::SystemAgentXToolExecutor;

    let dir = tempfile::tempdir().unwrap();
    let storage = dir.path().to_path_buf();
    // 创建 pending agent task（路径 = SystemAgentXToolExecutor::task_store_path: agent_tasks/tasks.json）。
    let tasks_dir = storage.join("agent_tasks");
    std::fs::create_dir_all(&tasks_dir).unwrap();
    let task_file = tasks_dir.join("tasks.json");
    std::fs::write(
        &task_file,
        serde_json::to_string_pretty(&serde_json::json!({
            "task-noLLM-001": {
                "id": "task-noLLM-001",
                "subject": "检查内存使用并生成报告",
                "status": "pending",
                "created_at": "2026-06-03T00:00:00Z"
            }
        }))
        .unwrap(),
    )
    .unwrap();

    let executor = SystemAgentXToolExecutor::new("agin-test", storage.clone());

    // 确认 pending_agent_tasks 能读到任务。
    let pending = executor.pending_agent_tasks();
    assert_eq!(pending.len(), 1, "T4-②: 应有 1 条 pending 任务");
    assert_eq!(pending[0].0, "task-noLLM-001");

    // 模拟 run_self_drive_reasoning no-LLM 路径的核心副作用：advance_agent_task。
    let note = "no-llm cycle at now_ms=1000000; trigger fired; task noted";
    executor
        .advance_agent_task("task-noLLM-001", "in_progress", note)
        .expect("T4-②: advance_agent_task 应成功");

    // 验证侧效果：任务状态已变为 in_progress + output 含 note。
    let updated_tasks: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&task_file).unwrap()).unwrap();
    let task = &updated_tasks["task-noLLM-001"];
    assert_eq!(
        task["status"].as_str(),
        Some("in_progress"),
        "T4-②: task status 应是 in_progress，不是 pending（不能空转不推进）"
    );
    assert!(
        task["output"].as_str().map(|s| s.contains("no-llm cycle")).unwrap_or(false),
        "T4-②: output 应含 no-llm cycle 痕迹（可审计，非纯 return）"
    );

    // 静态验证：源码 run_self_drive_reasoning no-LLM 分支含 advance_agent_task + store 调用。
    let manifest_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let runtime_src = std::fs::read_to_string(manifest_dir.join("src/runtime.rs")).unwrap();
    // 找到 no-LLM 分支（llm_not_configured 返回前的逻辑段）。
    let no_llm_block_start = runtime_src
        .find("if !llm_available")
        .expect("T4-②: run_self_drive_reasoning 中应有 !llm_available 分支");
    // 取分支体（找到对应的 return + 下一个 } 之前的内容）。
    let block_body = &runtime_src[no_llm_block_start..no_llm_block_start + 2000];
    assert!(
        block_body.contains("advance_agent_task"),
        "T4-②: no-LLM 分支应调用 advance_agent_task（推进任务，非空转）"
    );
    assert!(
        block_body.contains("memory.store") || block_body.contains("memory.save_state"),
        "T4-②: no-LLM 分支应写 memory（记录自主循环在运行中，非空转）"
    );
    assert!(
        block_body.contains("llm_not_configured"),
        "T4-②: no-LLM 分支返回值应含 llm_not_configured 状态字段"
    );
}

/// T4-③ exit(1) 改降级：连续错误达阈值 → 进 degraded_mode，不 panic / 不 exit。
/// 验证：① 源码 run_daemon_loop 中不含 process::exit(1)
///       ② 含 degraded_mode 变量和 max_consecutive_errors 阈值比较
///       ③ 含 degraded_mode = true 赋值（而非 process::exit）
#[test]
fn t4_3_consecutive_errors_enter_degraded_not_exit() {
    let manifest_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let runtime_src = std::fs::read_to_string(manifest_dir.join("src/runtime.rs")).unwrap();

    // 找到 run_daemon_loop 函数体（从函数名到文件末尾截取，比按字节偏移安全）。
    // 注：runtime.rs 含中文注释，字节偏移 != 字符数，不能用 [pos..pos+N]。
    // 用 find 定位到函数名后、取该位置以后的剩余源码即可（函数至少延伸到文件的 run_daemon_loop 部分）。
    let fn_start = runtime_src
        .find("async fn run_daemon_loop")
        .expect("T4-③: run_daemon_loop 函数应存在");
    // split_at 按字节安全分割；fn_start 是 find 返回的字节偏移，对 &str 直接分割有效。
    let (_, fn_body) = runtime_src.split_at(fn_start);

    // ① 不含 process::exit(1) 实际调用（允许注释提及，如 "不调用 process::exit(1)"）。
    // 实际调用形如 `std::process::exit(1);` 或 `process::exit(1);`（行末有分号）。
    // 允许 exit(0)（graceful shutdown on signal），禁止 exit(1)（panic 式自杀）。
    let actual_exit1_call = fn_body
        .lines()
        .any(|line| {
            let stripped = line.trim();
            // 排除注释行（// 或 ///）；检查是否是 exit(1) 实际调用（含分号）。
            !stripped.starts_with("//") && !stripped.starts_with("///")
                && (stripped.contains("process::exit(1)") || stripped.contains("process::exit( 1 )"))
                && !stripped.contains("不调用") // 排除已知的解释性注释内容
        });
    assert!(
        !actual_exit1_call,
        "T4-③: run_daemon_loop 中不应包含 process::exit(1) 实际调用（应降级而非自杀）"
    );

    // ② 含降级状态变量和阈值比较。
    assert!(
        fn_body.contains("degraded_mode"),
        "T4-③: run_daemon_loop 应包含 degraded_mode 状态变量"
    );
    assert!(
        fn_body.contains("max_consecutive_errors"),
        "T4-③: run_daemon_loop 应包含 max_consecutive_errors 阈值"
    );

    // ③ 含 degraded_mode = true 赋值（阈值触发→进降级）。
    assert!(
        fn_body.contains("degraded_mode = true"),
        "T4-③: run_daemon_loop 应在达到错误阈值时执行 degraded_mode = true（而非 process::exit）"
    );

    // ④ 含降级态自愈路径（error_count == 0 时恢复）。
    assert!(
        fn_body.contains("degraded_mode = false"),
        "T4-③: run_daemon_loop 应包含 degraded_mode = false 自愈路径"
    );
}

/// T4-④ HashSet 有界增长 + LRU 淘汰验证。
/// 直接测试 im_conversation.rs 中 HANDLED_CAP + VecDeque 淘汰逻辑。
#[test]
fn t4_4_handled_hashset_bounded_lru_eviction() {
    use std::collections::{HashSet, VecDeque};

    // 直接复现 im_conversation::handle_text_frame 的有界去重插入逻辑。
    const HANDLED_CAP: usize = 5; // 小 cap 方便测试。
    let mut handled: HashSet<String> = HashSet::with_capacity(HANDLED_CAP + 1);
    let mut handled_order: VecDeque<String> = VecDeque::with_capacity(HANDLED_CAP + 1);

    fn insert_bounded(
        id: &str,
        handled: &mut HashSet<String>,
        handled_order: &mut VecDeque<String>,
        cap: usize,
    ) -> bool {
        if handled.contains(id) {
            return false; // 已处理，返回重复。
        }
        if handled.len() >= cap {
            if let Some(oldest) = handled_order.pop_front() {
                handled.remove(&oldest);
            }
        }
        handled.insert(id.to_string());
        handled_order.push_back(id.to_string());
        true
    }

    // 插入 5 条（恰好填满上限）。
    for i in 0..HANDLED_CAP {
        assert!(
            insert_bounded(&format!("msg-{i:03}"), &mut handled, &mut handled_order, HANDLED_CAP),
            "T4-④: 前 {HANDLED_CAP} 条插入应全部成功"
        );
    }
    assert_eq!(handled.len(), HANDLED_CAP, "T4-④: 填满后大小应等于 HANDLED_CAP={HANDLED_CAP}");
    assert!(handled.contains("msg-000"), "T4-④: 最旧条目 msg-000 此时还在集合中");

    // 插入第 6 条 → 最旧（msg-000）应被淘汰。
    let inserted = insert_bounded("msg-005", &mut handled, &mut handled_order, HANDLED_CAP);
    assert!(inserted, "T4-④: 超界插入应成功（淘汰最旧后插入）");
    assert_eq!(handled.len(), HANDLED_CAP, "T4-④: 超界插入后大小仍应等于 HANDLED_CAP={HANDLED_CAP}（上界）");
    assert!(
        !handled.contains("msg-000"),
        "T4-④: 插入超界后最旧条目 msg-000 应被 LRU 淘汰"
    );
    assert!(
        handled.contains("msg-005"),
        "T4-④: 新条目 msg-005 应在集合中"
    );

    // 重复插入应被去重。
    let dup = insert_bounded("msg-005", &mut handled, &mut handled_order, HANDLED_CAP);
    assert!(!dup, "T4-④: 重复插入 msg-005 应返回 false（去重）");
    assert_eq!(handled.len(), HANDLED_CAP, "T4-④: 去重后大小不变");

    // 验证源码中 HANDLED_CAP = 1000（生产边界值正确）。
    let manifest_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let im_src = std::fs::read_to_string(manifest_dir.join("src/im_conversation.rs")).unwrap();
    assert!(
        im_src.contains("const HANDLED_CAP: usize = 1000"),
        "T4-④: im_conversation.rs 中 HANDLED_CAP 生产值应为 1000（有界上限）"
    );
    assert!(
        im_src.contains("VecDeque"),
        "T4-④: im_conversation.rs 应使用 VecDeque 维护淘汰顺序（LRU 去重）"
    );
}

#[test]
fn resilient_for_caches_same_instance_across_calls() {
    let tmp = tempfile::tempdir().unwrap();
    let storage = tmp.path().to_path_buf();
    // 写一个最小 llm_routing.json sidecar
    std::fs::create_dir_all(&storage).unwrap();
    std::fs::write(
        storage.join("llm_routing.json"),
        r#"{"profiles":[{"id":"p","name":"p","endpoint":{"protocol":"openai_chat","base_url":"https://a","model":"m","api_key":"k"}}],"routes":{"reasoning":"p"},"default_profile_id":"p"}"#,
    ).unwrap();
    let shell = RuntimeShell::new(storage);
    let a = shell.resilient_for(Scenario::Reasoning).unwrap();
    let b = shell.resilient_for(Scenario::Reasoning).unwrap();
    assert!(std::sync::Arc::ptr_eq(&a, &b)); // 跨调用复用同一实例=断路器持久
}

// ─────────────────────────────────────────────────────────────────────────────
// reply_once 高风险闸门：operator 信任直执 vs guarded（T0）
//
// reply_once 的 High 分支执行决策 = `assess_action_risk(..)==High && operator_allows_tool(name)`：
//   - 直执开 → 走 execute_tool_pub（真执行）
//   - guarded（直执关）→ 返回 pending_decision，绝不执行
// reply_once 本身需要 live LLM，无法纯单测；此处直接断言它依据的闸门谓词，覆盖两侧行为。
//
// 环境变量是进程全局态：用本地静态锁串行化，并在测试前后清理，避免与其它读 env 的测试互扰。
// ─────────────────────────────────────────────────────────────────────────────

fn operator_env_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn clear_operator_env() {
    for k in [
        "AGENTX_OPERATOR_DIRECT_EXECUTION",
        "AX_AUTH_STATUS",
        "AGENTX_PERMISSION_PROFILE",
        "AGENTX_OPERATOR_PROFILE",
        "AGENTX_OPERATOR_ALLOWED_TOOLS",
        "AGENTX_AGENT_FIRST_AUTONOMY",
    ] {
        std::env::remove_var(k);
    }
}

#[test]
fn test_reply_once_high_executes_when_operator_direct_execution_enabled() {
    let _g = operator_env_lock();
    clear_operator_env();
    // 单用户 OS 机主信任直执：镜像 systemd 单元写入的等效配置。
    std::env::set_var("AX_AUTH_STATUS", "operator_full");
    std::env::set_var("AGENTX_OPERATOR_ALLOWED_TOOLS", "*");

    // service.restart 恒为 High（生产副作用），是稳定的高风险样本。
    let high_args = serde_json::json!({});
    assert_eq!(
        assess_action_risk("service.restart", &high_args),
        ActionRisk::High,
        "service.restart 应判 High"
    );
    // 直执开 → reply_once High 分支会走执行路径。
    assert!(
        operator_allows_tool("service.restart"),
        "直执开时高风险工具应获放行（执行而非挂起）"
    );
    // 全面接管：任意工具名都放行（AGENTX_OPERATOR_ALLOWED_TOOLS=*）。
    assert!(operator_allows_tool("custom.high.tool"));

    clear_operator_env();
}

#[test]
fn test_reply_once_high_stays_pending_in_guarded_mode() {
    let _g = operator_env_lock();
    clear_operator_env();
    // guarded（显式）：agent-first 出厂默认 ON 会让 profile 落 operator_full，
    // 必须显式关掉才能验证 default_guarded 语义（2026-08-04 对齐出厂默认）。
    std::env::set_var("AGENTX_AGENT_FIRST_AUTONOMY", "0");
    assert_eq!(
        agentx_soul::security::operator_permission_profile(),
        "default_guarded"
    );

    let high_args = serde_json::json!({});
    assert_eq!(
        assess_action_risk("service.restart", &high_args),
        ActionRisk::High
    );
    // 🔴 安全不变量：guarded 模式下高风险工具绝不放行 → reply_once 必走 pending_decision 分支，不执行。
    assert!(
        !operator_allows_tool("service.restart"),
        "guarded 模式下高风险工具绝不能被放行执行"
    );
    assert!(!operator_allows_tool("shell.exec"));
    assert!(!operator_allows_tool("custom.high.tool"));

    clear_operator_env();
}

#[test]
fn test_ordinary_package_install_is_low_risk_not_blocked() {
    // 步骤(4)校准断言：普通 apt/dnf install 不会被误判为 High 而卡住，
    // 即便 guarded 模式也照常自动执行（走 Low 分支），无需 operator 放行。
    let _g = operator_env_lock();
    clear_operator_env();
    for cmd in [
        "apt-get install -y nginx",
        "apt install ripgrep",
        "dnf install -y htop",
        "sudo apt-get update && sudo apt-get install -y curl",
    ] {
        assert_eq!(
            assess_action_risk("shell.exec", &serde_json::json!({ "command": cmd })),
            ActionRisk::Low,
            "普通装包命令应判 Low（不卡审批）：{cmd}"
        );
    }
    clear_operator_env();
}

// ─────────────────────────────────────────────────────────────────────────────
// T0p2：guarded 模式 GUI 批准闭环——plan_high_action 处置判定（纯函数·全态覆盖）
//
// 安全不变量集中在 plan_high_action：信任直执→Execute；guarded 首遍→Pend；
// 批准且 tool+args 一致→Execute；批准但不一致→SkipMismatched（防错批）；拒绝→Reject。
// reply_once_ex loop 仅消费这些结果，故覆盖此函数即覆盖批准/拒绝/直执三态行为。
// ─────────────────────────────────────────────────────────────────────────────

#[test]
fn plan_high_action_default_direct_executes_without_prompt() {
    // 信任直执（operator_allows=true·单用户 OS 机主默认）：无论是否有 decision，恒 Execute，
    // 绝不挂起 → 默认模式行为不变（不弹批准）。
    let args = serde_json::json!({"service": "im-api"});
    assert_eq!(
        plan_high_action(true, &ApprovalDecision::None, "service.restart", &args),
        HighActionPlan::Execute
    );
}

#[test]
fn plan_high_action_guarded_first_pass_pends() {
    // guarded 首遍（operator_allows=false·无 decision）→ 挂起为待批准，绝不执行。
    let args = serde_json::json!({"service": "im-api"});
    assert_eq!(
        plan_high_action(false, &ApprovalDecision::None, "service.restart", &args),
        HighActionPlan::Pend
    );
}

#[test]
fn plan_high_action_guarded_approve_matching_executes() {
    // guarded + 批准且 tool+args 完全一致 → Execute（批准放行那一个）。
    let args = serde_json::json!({"service": "im-api"});
    let decision = ApprovalDecision::Approve {
        tool: "service.restart".to_string(),
        args: args.clone(),
    };
    assert_eq!(
        plan_high_action(false, &decision, "service.restart", &args),
        HighActionPlan::Execute
    );
}

#[test]
fn plan_high_action_guarded_approve_mismatched_tool_does_not_execute() {
    // 批准的是 service.restart，但本 call 是 shell.exec → 不执行（防错批/防替换）。
    let args = serde_json::json!({"command": "rm -rf /"});
    let decision = ApprovalDecision::Approve {
        tool: "service.restart".to_string(),
        args: serde_json::json!({"service": "im-api"}),
    };
    assert_eq!(
        plan_high_action(false, &decision, "shell.exec", &args),
        HighActionPlan::SkipMismatched
    );
}

#[test]
fn plan_high_action_guarded_approve_mismatched_args_does_not_execute() {
    // 工具名一致但参数被换（批准 im-api，实际想重启 db）→ 不执行（执行的必须是当初那一个）。
    let approved_args = serde_json::json!({"service": "im-api"});
    let actual_args = serde_json::json!({"service": "db"});
    let decision = ApprovalDecision::Approve {
        tool: "service.restart".to_string(),
        args: approved_args,
    };
    assert_eq!(
        plan_high_action(false, &decision, "service.restart", &actual_args),
        HighActionPlan::SkipMismatched
    );
}

#[test]
fn plan_high_action_guarded_reject_rejects_matching_tool() {
    // 机主拒绝 service.restart → 本 call 是同名工具 → Reject（绝不执行）。
    let args = serde_json::json!({"service": "im-api"});
    let decision = ApprovalDecision::Reject {
        tool: "service.restart".to_string(),
    };
    assert_eq!(
        plan_high_action(false, &decision, "service.restart", &args),
        HighActionPlan::Reject
    );
}

#[test]
fn plan_high_action_guarded_reject_other_tool_still_pends() {
    // 拒绝的是别的工具，本 call 是另一个高风险工具 → 仍按首遍挂起（绝不执行）。
    let args = serde_json::json!({"command": "shutdown now"});
    let decision = ApprovalDecision::Reject {
        tool: "service.restart".to_string(),
    };
    assert_eq!(
        plan_high_action(false, &decision, "shell.exec", &args),
        HighActionPlan::Pend
    );
}

#[test]
fn summarize_tool_args_redacts_and_truncates() {
    // 敏感字段隐去 + 截断；空对象 → 友好占位。
    let with_secret = serde_json::json!({"api_key": "sk-12345", "service": "im-api"});
    let s = RuntimeShell::summarize_tool_args(&with_secret);
    assert!(s.contains("REDACTED"), "敏感字段应脱敏: {s}");
    assert!(!s.contains("sk-12345"), "原始密钥不得出现在摘要: {s}");

    assert_eq!(RuntimeShell::summarize_tool_args(&serde_json::json!({})), "（无参数）");
    assert_eq!(RuntimeShell::summarize_tool_args(&serde_json::Value::Null), "（无参数）");

    // 超长参数截断到 200 字符 + 省略号。
    let long = serde_json::json!({"data": "x".repeat(500)});
    let s = RuntimeShell::summarize_tool_args(&long);
    assert!(s.chars().count() <= 201, "应截断到 200 字符 + 省略号: {}", s.chars().count());
    assert!(s.ends_with('…'));
}

// ── B5/L3 状态监控接主循环（observe_trace_and_detect）────────────────────────

#[test]
fn observe_trace_and_detect_flags_high_failure_rate() {
    use crate::learning_loop::{ExecutionResult, ExecutionTrace};
    use crate::self_monitor::AnomalyKind;
    let dir = tempfile::tempdir().unwrap();
    let shell = RuntimeShell::new(dir.path().to_path_buf());
    let failing = |i: u64| ExecutionTrace {
        trace_id: format!("t{i}"),
        task_id: "task".into(),
        agent_id: "a".into(),
        steps: Vec::new(),
        result: ExecutionResult::Failure,
        total_time_ms: 0,
        tools_used: Vec::new(),
        skills_used: Vec::new(),
        timestamp_ms: i,
    };
    // 样本不足（<min_samples=5）→ 不误判，返回空。
    let mut last = Vec::new();
    for i in 0..4 {
        last = shell.observe_trace_and_detect(failing(i));
    }
    assert!(last.is_empty(), "样本不足不应报异常");
    // 满 5 条·失败率 100% → HighFailureRate（跨周期累积真生效）。
    let anomalies = shell.observe_trace_and_detect(failing(4));
    assert!(
        anomalies.iter().any(|a| a.kind == AnomalyKind::HighFailureRate),
        "5 条全失败应检出 HighFailureRate"
    );
}

#[test]
fn observe_trace_window_bounded_and_no_false_anomaly_on_success() {
    use crate::learning_loop::{ExecutionResult, ExecutionTrace};
    let dir = tempfile::tempdir().unwrap();
    let shell = RuntimeShell::new(dir.path().to_path_buf());
    let ok = |i: u64| ExecutionTrace {
        trace_id: format!("t{i}"),
        task_id: "task".into(),
        agent_id: "a".into(),
        steps: Vec::new(),
        result: ExecutionResult::Success,
        total_time_ms: 0,
        tools_used: Vec::new(),
        skills_used: Vec::new(),
        timestamp_ms: i,
    };
    // 推入远超窗容量·不 panic（有界 buffer）·全成功无异常。
    let mut last = Vec::new();
    for i in 0..(MONITOR_TRACE_WINDOW as u64 + 10) {
        last = shell.observe_trace_and_detect(ok(i));
    }
    assert!(last.is_empty(), "全成功轨迹不应报异常");
}

// ── B5 复合 Skill 引擎接主循环（extract_and_store_skill / load_skill_store）──────

fn clean_success_trace(task: &str, actions: &[&str]) -> crate::learning_loop::ExecutionTrace {
    use crate::learning_loop::{ExecutionResult, ExecutionStep, ExecutionTrace};
    let steps = actions
        .iter()
        .enumerate()
        .map(|(i, a)| ExecutionStep {
            step_id: format!("s{}", i + 1),
            order: (i as u32) + 1,
            action: a.to_string(),
            duration_ms: 1,
            success: true,
            skill_id: None,
        })
        .collect();
    ExecutionTrace {
        trace_id: format!("trace-{task}"),
        task_id: task.to_string(),
        agent_id: "agent-1".into(),
        steps,
        result: ExecutionResult::Success,
        total_time_ms: actions.len() as u64,
        tools_used: Vec::new(),
        skills_used: Vec::new(),
        timestamp_ms: 1,
    }
}

#[test]
fn extract_and_store_skill_from_clean_success_and_dedup() {
    let dir = tempfile::tempdir().unwrap();
    let shell = RuntimeShell::new(dir.path().to_path_buf());
    let now = Utc::now();
    // 干净成功 ≥2 步 → 提取一条技能。
    let trace = clean_success_trace("task-a", &["set:foo", "set:bar"]);
    let id1 = shell.extract_and_store_skill(&trace, now);
    assert!(id1.is_some(), "干净成功≥2步应提取技能");
    assert_eq!(shell.skill_count(), 1);
    // 同动作序列 → 同 skill_id（dedup·复用累计不增条数）。
    let trace2 = clean_success_trace("task-a2", &["set:foo", "set:bar"]);
    let id2 = shell.extract_and_store_skill(&trace2, now);
    assert_eq!(id1, id2, "同动作序列应稳定同 skill_id");
    assert_eq!(shell.skill_count(), 1, "dedup·不增条数");
    // 不同动作序列 → 新技能。
    let trace3 = clean_success_trace("task-b", &["set:x", "set:y", "set:z"]);
    assert!(shell.extract_and_store_skill(&trace3, now).is_some());
    assert_eq!(shell.skill_count(), 2);
}

#[test]
fn extract_skill_skips_non_qualifying_traces() {
    use crate::learning_loop::{ExecutionResult, ExecutionStep, ExecutionTrace};
    let dir = tempfile::tempdir().unwrap();
    let shell = RuntimeShell::new(dir.path().to_path_buf());
    let now = Utc::now();
    // 单步（<2）→ 不提取。
    let single = clean_success_trace("t-single", &["set:only"]);
    assert!(shell.extract_and_store_skill(&single, now).is_none());
    // 失败轨迹 → 不提取。
    let failed = ExecutionTrace {
        trace_id: "tf".into(),
        task_id: "t-fail".into(),
        agent_id: "agent-1".into(),
        steps: vec![
            ExecutionStep { step_id: "s1".into(), order: 1, action: "a".into(), duration_ms: 1, success: true, skill_id: None },
            ExecutionStep { step_id: "s2".into(), order: 2, action: "b".into(), duration_ms: 1, success: false, skill_id: None },
        ],
        result: ExecutionResult::Failure,
        total_time_ms: 2,
        tools_used: Vec::new(),
        skills_used: Vec::new(),
        timestamp_ms: 1,
    };
    assert!(shell.extract_and_store_skill(&failed, now).is_none());
    assert_eq!(shell.skill_count(), 0);
}

#[test]
fn load_skill_store_roundtrips_from_disk() {
    let dir = tempfile::tempdir().unwrap();
    let now = Utc::now();
    // 第一个 shell 提取并 persist。
    {
        let shell = RuntimeShell::new(dir.path().to_path_buf());
        shell.extract_and_store_skill(
            &clean_success_trace("task-a", &["set:foo", "set:bar"]),
            now,
        );
        assert_eq!(shell.skill_count(), 1);
    }
    // 同 storage 新 shell（模拟重启）→ 从盘加载到同一条技能。
    let shell2 = RuntimeShell::new(dir.path().to_path_buf());
    assert_eq!(shell2.skill_count(), 0, "未 load 前为空");
    assert_eq!(shell2.load_skill_store(), 1, "从盘加载 1 条");
    assert_eq!(shell2.skill_count(), 1);
    // 加载的技能同步进可检索能力注册表（职能 agent 可发现）。
    assert!(
        shell2
            .capability_search("task-a")
            .iter()
            .any(|(cid, _, _)| cid.starts_with("skill-")),
        "重启加载的技能应可被检索发现"
    );
}

#[test]
fn b2_vertical_slice_competence_chain_composes() {
    // B2 竖切「胜任链路」接线半（确定性·LLM 自主决策半另需运行时）：
    // 工具声明 → 可发现 → 职能 agent 检索 → 多步任务成功 → 复合技能自动提取 → 技能回流可发现。
    let dir = tempfile::tempdir().unwrap();
    // ① operator 声明一个外部工具（发票识别 API·限财务职能）。
    std::fs::create_dir_all(dir.path().join("tools")).unwrap();
    std::fs::write(
        dir.path().join("tools/external_tools.json"),
        r#"[{"id":"ext.invoice_ocr","name":"发票识别","summary":"OCR 识别发票图片提取金额抬头","source":"api","functions":["finance"],"keywords":["发票","识别","ocr"]}]"#,
    )
    .unwrap();
    let shell = RuntimeShell::new(dir.path().to_path_buf());
    // ② 工具进可检索注册表。
    assert_eq!(shell.load_external_tools(), 1);
    // ③ 财务职能 agent 检索到它（职能能力包）·客服看不到（限财务）。
    let finance = shell.capabilities_for_function(&crate::agent_function::AgentFunction::Finance);
    assert!(
        finance.contains(&"ext.invoice_ocr".to_string()),
        "财务 agent 应检索到发票识别工具"
    );
    assert!(
        !shell
            .capabilities_for_function(&crate::agent_function::AgentFunction::CustomerService)
            .contains(&"ext.invoice_ocr".to_string()),
        "工具限财务·客服不应检索到"
    );
    // ④ 用工具完成一个多步任务（成功轨迹）→ 学习自动提取复合技能。
    let trace = clean_success_trace(
        "invoice-batch",
        &["ext.invoice_ocr", "office.ledger.record", "office.fapiao.verify"],
    );
    let skill_id = shell
        .extract_and_store_skill(&trace, Utc::now())
        .expect("多步成功任务应自动提取复合技能");
    assert_eq!(shell.skill_count(), 1);
    // ⑤ 学到的复合技能回流·变可检索（下次可复用·闭合胜任链路）。
    let found = shell.capability_search("invoice-batch");
    assert!(
        found.iter().any(|(id, _, _)| id == &skill_id),
        "自提取复合技能应可被检索发现（学习→技能→回流可复用）"
    );
    // ⑥ 成功轨迹经状态监控不报异常（行为健康）。
    assert!(
        shell.observe_trace_and_detect(trace).is_empty(),
        "单条成功轨迹不应报异常"
    );
}

#[test]
fn extracted_skill_is_discoverable_in_capability_registry() {
    let dir = tempfile::tempdir().unwrap();
    let shell = RuntimeShell::new(dir.path().to_path_buf());
    let id = shell
        .extract_and_store_skill(
            &clean_success_trace("task-disco", &["set:a", "set:b"]),
            Utc::now(),
        )
        .expect("应提取技能");
    // 自提取技能应即刻作为能力被职能 agent 检索发现（闭合 学习→技能→可发现）。
    let hits = shell.capability_search("task-disco");
    assert!(
        hits.iter().any(|(cid, _, _)| cid == &id),
        "自提取技能应可被 capability_search 发现"
    );
}

#[test]
fn load_external_tools_makes_declared_tools_discoverable() {
    let dir = tempfile::tempdir().unwrap();
    // operator 声明外部工具到 tools/external_tools.json。
    std::fs::create_dir_all(dir.path().join("tools")).unwrap();
    std::fs::write(
        dir.path().join("tools/external_tools.json"),
        r#"[
            {"id":"ffmpeg.clip","name":"视频剪辑","summary":"用 ffmpeg 剪辑视频","source":"cli","keywords":["剪辑","视频"]},
            {"id":"stt.transcribe","name":"语音转文字","summary":"音频转写为文本","source":"api","keywords":["转写","字幕"]}
        ]"#,
    )
    .unwrap();
    let shell = RuntimeShell::new(dir.path().to_path_buf());
    assert_eq!(shell.load_external_tools(), 2, "应加载 2 个外部工具");
    // 职能 agent 可检索发现声明的外部工具。
    assert!(shell.capability_search("剪辑").iter().any(|(id, _, _)| id == "ffmpeg.clip"));
    assert!(shell.capability_search("字幕").iter().any(|(id, _, _)| id == "stt.transcribe"));
    // 缺省（无声明文件）= 0 = 无行为变化。
    let empty_dir = tempfile::tempdir().unwrap();
    let shell2 = RuntimeShell::new(empty_dir.path().to_path_buf());
    assert_eq!(shell2.load_external_tools(), 0);
}

#[test]
fn builtin_workforce_shorthand_spawns_standard_team() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("roster")).unwrap();
    // 简写裸字符串 → 起标准六职能团队（B6·免手写）。
    std::fs::write(
        dir.path().join("roster/functional_agents.json"),
        "\"builtin-workforce\"",
    )
    .unwrap();
    let shell = RuntimeShell::new(dir.path().to_path_buf());
    assert_eq!(shell.load_functional_roster(), 6, "标准团队=六职能");
    let snapshot = shell.functional_roster_snapshot();
    assert_eq!(snapshot.len(), 6);
    // 数组形式仍走原路径（向后兼容）。
    let dir2 = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir2.path().join("roster")).unwrap();
    std::fs::write(
        dir2.path().join("roster/functional_agents.json"),
        r#"[{"function":"finance","name":"小财"}]"#,
    )
    .unwrap();
    let shell2 = RuntimeShell::new(dir2.path().to_path_buf());
    assert_eq!(shell2.load_functional_roster(), 1);
}

// ── WP-F2：职能 agent 真跑 LLM reasoning + 按角色注入能力 ───────────────────────────────

#[test]
fn wpf2_system_prompt_injects_function_identity_and_capabilities() {
    use crate::agent_function::AgentFunction;
    let persona = crate::persona::AgentPersona::default();
    let caps = vec!["office.finance.invoice".to_string(), "office.finance.tax".to_string()];
    let prompt = RuntimeShell::build_self_drive_system_prompt(
        &persona,
        Some(&AgentFunction::Finance),
        &caps,
        &[],
    );
    // 含职能身份（中文名）
    assert!(
        prompt.contains(&AgentFunction::Finance.display_zh()),
        "prompt 必须含职能中文名: {prompt}"
    );
    assert!(prompt.contains("【职能身份】"), "prompt 必须含职能身份段");
    // 含全部 capability_id
    assert!(prompt.contains("office.finance.invoice"));
    assert!(prompt.contains("office.finance.tax"));
    // 指明走 office.dispatch
    assert!(prompt.contains("office.dispatch"));
    // 仍保留自驱铁律段
    assert!(prompt.contains("自驱模式附加铁律"));
}

#[test]
fn wpf2_system_prompt_single_agent_path_has_no_function_block() {
    // 单 agent 路径（function=None）：无职能身份段·行为与重构前一致（回归）。
    let persona = crate::persona::AgentPersona::default();
    let prompt = RuntimeShell::build_self_drive_system_prompt(&persona, None, &[], &[]);
    assert!(!prompt.contains("【职能身份】"), "单 agent 路径不得注入职能身份段");
    assert!(prompt.contains("自驱模式附加铁律"), "单 agent 仍含自驱铁律");
    assert!(prompt.contains(&persona.name), "含 agent 自身人设名字");
    // 无召回技能（learned_skills 空）→ 不注入「学到的技能」段·不爆长。
    assert!(
        !prompt.contains("你过去学到的相关技能"),
        "空技能库不得注入学到的技能段"
    );
}

#[test]
fn wpf2_capabilities_for_function_returns_office_caps() {
    // load_capability_registry 后·某职能能力包注入正确（非空·含办公能力）。
    let dir = tempfile::tempdir().unwrap();
    let shell = RuntimeShell::new(dir.path().to_path_buf());
    let registered = shell.load_capability_registry();
    assert!(registered > 0, "注册表应登记了 builtin + office 能力");
    let caps = shell.capabilities_for_function(&crate::agent_function::AgentFunction::Finance);
    assert!(!caps.is_empty(), "财务职能能力包不应为空");
}

#[tokio::test(flavor = "multi_thread")]
async fn wpf2_reasoning_empty_inbox_is_noop_no_llm_call() {
    // inbox 全空 → 不跑 reasoning（返回 0）·不调 LLM（六 agent 不空转烧配额）。
    let dir = tempfile::tempdir().unwrap();
    let roster_dir = dir.path().join("roster");
    std::fs::create_dir_all(&roster_dir).unwrap();
    std::fs::write(
        roster_dir.join("functional_agents.json"),
        "\"builtin-workforce\"",
    )
    .unwrap();
    let shell = RuntimeShell::new(dir.path().to_path_buf());
    assert_eq!(shell.load_functional_roster(), 6, "起六职能团队");
    // 没有投递任何消息 → 全空 inbox → no-op
    let ran = shell.tick_functional_roster_reasoning(1_000).await;
    assert_eq!(ran, 0, "inbox 全空必须 no-op·不调 LLM");
}

#[tokio::test(flavor = "multi_thread")]
async fn wpf2_reasoning_runs_for_agent_with_inbox() {
    // 有消息的职能 agent → 进入 reasoning（无 llm.json → resilient_for Err →
    // run_agentic_loop_with 返回 llm_not_configured·但确实跑了该 agent → ran=1·写 evidence）。
    let dir = tempfile::tempdir().unwrap();
    let roster_dir = dir.path().join("roster");
    std::fs::create_dir_all(&roster_dir).unwrap();
    std::fs::write(
        roster_dir.join("functional_agents.json"),
        "\"builtin-workforce\"",
    )
    .unwrap();
    let shell = RuntimeShell::new(dir.path().to_path_buf());
    assert_eq!(shell.load_functional_roster(), 6);
    // 给财务派一条任务（落 finance-1 inbox）。
    let chosen = shell
        .dispatch_to_functional_agent(
            &crate::agent_function::AgentFunction::Finance,
            "forge",
            "请处理本月对账",
        )
        .expect("应派到 finance-1");
    assert_eq!(chosen, "finance-1");
    let ran = shell.tick_functional_roster_reasoning(2_000).await;
    assert_eq!(ran, 1, "唯一有消息的 finance-1 应跑 reasoning");
    // 写了 per-agent evidence。
    let ev = dir
        .path()
        .join("evidence")
        .join("functional_reasoning_finance-1.json");
    assert!(ev.exists(), "应写 finance-1 reasoning evidence");
    let body = std::fs::read_to_string(&ev).unwrap();
    assert!(body.contains("\"messages_consumed\": 1"));
    // 再 tick：inbox 已 drain 空 → no-op。
    let ran2 = shell.tick_functional_roster_reasoning(3_000).await;
    assert_eq!(ran2, 0, "drain 后 inbox 空 → 不再跑");
}

// ── 🔴 越用越强：技能召回注入自驱规划 + Draft→Active 晋级 + profile 真派生 ──────────

#[test]
fn self_drive_prompt_injects_recalled_learned_skills() {
    // 接通点 ①：库里有与 goal 契合的技能 → 自驱规划 prompt 注入「学到的技能」段。
    let dir = tempfile::tempdir().unwrap();
    let shell = RuntimeShell::new(dir.path().to_path_buf());
    let now = Utc::now();
    // 抽一条技能（动作序列 set:foo / set:bar）入库。
    shell.extract_and_store_skill(
        &clean_success_trace("task-recall", &["set:foo", "set:bar"]),
        now,
    );
    assert_eq!(shell.skill_count(), 1);

    // goal 含技能步骤动作 → 应被召回。
    let goal = "推进任务：需要 set:foo 然后 set:bar 完成对账";
    let recalled = shell.recall_learned_skills(goal, 3);
    assert_eq!(recalled.len(), 1, "goal 命中步骤动作应召回 1 条技能");

    let lines = RuntimeShell::format_learned_skills(&recalled);
    let persona = crate::persona::AgentPersona::default();
    let prompt = RuntimeShell::build_self_drive_system_prompt(&persona, None, &[], &lines);
    assert!(
        prompt.contains("你过去学到的相关技能"),
        "有匹配技能时 prompt 必须含学到的技能段: {prompt}"
    );
    assert!(prompt.contains("set:foo"), "应含召回技能的动作序列");
}

#[test]
fn self_drive_recall_empty_store_does_not_inject_or_panic() {
    // 接通点 ① 降级：库空 → 召回空 → 不注入·不 panic。
    let dir = tempfile::tempdir().unwrap();
    let shell = RuntimeShell::new(dir.path().to_path_buf());
    let recalled = shell.recall_learned_skills("任意目标 set:nothing", 3);
    assert!(recalled.is_empty(), "空库应召回空");
    let lines = RuntimeShell::format_learned_skills(&recalled);
    let persona = crate::persona::AgentPersona::default();
    let prompt = RuntimeShell::build_self_drive_system_prompt(&persona, None, &[], &lines);
    assert!(
        !prompt.contains("你过去学到的相关技能"),
        "空库不得注入学到的技能段"
    );
}

#[test]
fn skill_reuse_updates_metrics_and_promotes_draft_to_active() {
    // 接通点 ② + D-10：技能被真复用 → update_metrics(成功) + 达阈值（usage>=3 && success_rate>0.7）
    // → Draft→Active 晋级 + persist。旧阈值 1 已废·改 3 防过早晋级伪技能。
    let dir = tempfile::tempdir().unwrap();
    let shell = RuntimeShell::new(dir.path().to_path_buf());
    let now = Utc::now();
    let skill_id = shell
        .extract_and_store_skill(
            &clean_success_trace("task-reuse", &["set:foo", "set:bar"]),
            now,
        )
        .expect("应抽到技能");

    // 抽出时恒 Draft·指标从零。
    {
        let store = shell.skill_store.lock().unwrap();
        let s = store.get_skill(&skill_id).unwrap();
        assert_eq!(s.state, agent_skill::SkillState::Draft);
        assert_eq!(s.metrics.usage_count, 0);
    }

    // D-10：第 1、2 次成功复用 → usage=1/2·未达阈值 3·仍 Draft（不晋级）。
    shell.record_skill_reuse(&skill_id, true, 5);
    shell.record_skill_reuse(&skill_id, true, 6);
    {
        let store = shell.skill_store.lock().unwrap();
        let s = store.get_skill(&skill_id).unwrap();
        assert_eq!(s.metrics.usage_count, 2, "两次复用应 usage=2");
        assert_eq!(s.metrics.total_executions, 2);
        assert_eq!(s.metrics.total_failures, 0);
        assert!((s.metrics.success_rate - 1.0).abs() < f64::EPSILON, "全成功 success_rate=1");
        assert_eq!(
            s.state,
            agent_skill::SkillState::Draft,
            "D-10：未达阈值 3·不得晋级 Active"
        );
    }

    // D-10：第 3 次成功复用 → usage=3·达阈值 + success_rate=1.0>0.7 → 晋级 Active。
    shell.record_skill_reuse(&skill_id, true, 7);
    {
        let store = shell.skill_store.lock().unwrap();
        let s = store.get_skill(&skill_id).unwrap();
        assert_eq!(s.metrics.usage_count, 3, "三次复用应 usage=3");
        assert_eq!(
            s.state,
            agent_skill::SkillState::Active,
            "D-10：达阈值 3 + success_rate>0.7 应晋级 Active"
        );
    }

    // persist 落盘：新 shell 从盘加载得到 Active 技能。
    let shell2 = RuntimeShell::new(dir.path().to_path_buf());
    assert_eq!(shell2.load_skill_store(), 1);
    {
        let store = shell2.skill_store.lock().unwrap();
        let s = store.get_skill(&skill_id).unwrap();
        assert_eq!(s.state, agent_skill::SkillState::Active, "晋级状态应已 persist");
    }
}

// ── D-10：复用判定 step.order 严格递增 + preconditions/postconditions 校验 ────────────────

/// D-10 测试用 SkillEntity 构造器（可定制 steps(order,action) / preconditions / postconditions）。
fn d10_make_skill(
    id: &str,
    steps: Vec<(u32, &str)>,
    preconditions: Vec<&str>,
    postconditions: Vec<&str>,
) -> agent_skill::SkillEntity {
    use agent_skill::*;
    let now = Utc::now();
    let steps: Vec<SkillStep> = steps
        .into_iter()
        .map(|(order, action)| SkillStep {
            step_id: format!("step-{order}"),
            order,
            description: action.to_string(),
            action: action.to_string(),
            validation: String::new(),
            fallback: None,
            estimated_time_ms: None,
            critical: false,
        })
        .collect();
    SkillEntity {
        skill_id: id.to_string(),
        agent_id: "agent-1".to_string(),
        name: format!("d10-skill-{id}"),
        description: "d10 test skill".to_string(),
        version: 1,
        category: SkillCategory::TaskExecution,
        steps,
        preconditions: preconditions.into_iter().map(String::from).collect(),
        postconditions: postconditions.into_iter().map(String::from).collect(),
        metrics: SkillMetrics {
            success_rate: 1.0,
            usage_count: 0,
            last_used_at: now,
            avg_execution_time_ms: 0,
            total_executions: 0,
            total_failures: 0,
        },
        provenance: SkillProvenance {
            source_task_ids: vec![],
            extracted_at: now,
            extraction_method: SkillExtractionMethod::Auto,
            parent_skill_id: None,
        },
        evolution: SkillEvolution {
            patch_history: vec![],
            current_version: 1,
            last_evolved_at: now,
            evolution_score: 0.0,
        },
        state: SkillState::Draft,
        index: SkillIndex {
            semantic_vector: None,
            trigger_keywords: vec![],
            scenario_patterns: vec![],
        },
        metadata: SkillMetadata {
            created_at: now,
            updated_at: now,
            created_by: "agent-1".to_string(),
            tags: vec![],
        },
    }
}

#[test]
fn d10_reuse_accepts_in_order_with_matching_conditions() {
    // 正例：steps [A(order=1), B(order=2)]，执行序 [A, B]，pre 在 goal，post 在 succeeded → 真复用。
    let skill = d10_make_skill(
        "s1",
        vec![(1, "set:foo"), (2, "set:bar")],
        vec!["对账"],
        vec!["set:bar"],
    );
    let succeeded = vec!["set:foo".to_string(), "set:bar".to_string()];
    let goal = "推进任务：需要 set:foo 然后 set:bar 完成对账";
    assert!(
        RuntimeShell::skill_reuse_matches(&skill, &succeeded, goal),
        "顺序正确 + pre/post 匹配应判为真复用"
    );
}

#[test]
fn d10_reuse_rejects_out_of_order_steps() {
    // 反例：steps 定义 [A(order=1), B(order=2)]，但执行序 [B, A]（乱序）→ 拒。
    let skill = d10_make_skill("s2", vec![(1, "set:foo"), (2, "set:bar")], vec![], vec![]);
    let succeeded = vec!["set:bar".to_string(), "set:foo".to_string()]; // 乱序
    assert!(
        !RuntimeShell::skill_reuse_matches(&skill, &succeeded, "任意 goal"),
        "step.order 非严格递增（乱序）应拒·防伪复用"
    );
}

#[test]
fn d10_reuse_rejects_missing_step_action() {
    // 反例：某 step.action 未出现在 succeeded → 拒。
    let skill = d10_make_skill("s3", vec![(1, "set:foo"), (2, "set:baz")], vec![], vec![]);
    let succeeded = vec!["set:foo".to_string()]; // set:baz 未跑
    assert!(
        !RuntimeShell::skill_reuse_matches(&skill, &succeeded, "goal"),
        "step.action 未出现应拒"
    );
}

#[test]
fn d10_reuse_rejects_precondition_mismatch() {
    // 反例：precondition "对账" 不在 goal → 拒（场景不契合）。
    let skill = d10_make_skill(
        "s4",
        vec![(1, "set:foo"), (2, "set:bar")],
        vec!["对账"],
        vec![],
    );
    let succeeded = vec!["set:foo".to_string(), "set:bar".to_string()];
    let goal = "推进任务：完全无关的内容";
    assert!(
        !RuntimeShell::skill_reuse_matches(&skill, &succeeded, goal),
        "precondition 不匹配 goal 应拒"
    );
}

#[test]
fn d10_reuse_rejects_postcondition_mismatch() {
    // 反例：postcondition "set:baz" 不在 succeeded → 拒（期望达成的工具未跑）。
    let skill = d10_make_skill(
        "s5",
        vec![(1, "set:foo"), (2, "set:bar")],
        vec![],
        vec!["set:baz"],
    );
    let succeeded = vec!["set:foo".to_string(), "set:bar".to_string()];
    assert!(
        !RuntimeShell::skill_reuse_matches(&skill, &succeeded, "goal"),
        "postcondition 不在 succeeded 应拒"
    );
}

#[test]
fn d10_reuse_rejects_empty_steps() {
    // 边界：steps 空 → false（无序列可复用）。
    let skill = d10_make_skill("s6", vec![], vec![], vec![]);
    let succeeded = vec!["set:foo".to_string()];
    assert!(
        !RuntimeShell::skill_reuse_matches(&skill, &succeeded, "goal"),
        "空 steps 应拒"
    );
}

#[test]
fn d10_reuse_sorts_steps_by_order_field_not_definition_order() {
    // steps 定义乱序 [(2,B),(1,A)] 但 order 字段标明 1<2 → 按 order 排序后校验·执行序 [A,B] → 通过。
    // 语义：skill 定义里 step 顺序无所谓·以 order 字段为准。
    let skill = d10_make_skill("s7", vec![(2, "set:bar"), (1, "set:foo")], vec![], vec![]);
    let succeeded = vec!["set:foo".to_string(), "set:bar".to_string()];
    assert!(
        RuntimeShell::skill_reuse_matches(&skill, &succeeded, "goal"),
        "step 按 order 排序后顺序匹配应通过"
    );
}

#[test]
fn d10_reuse_allows_duplicate_actions_with_increasing_order() {
    // 边界：两步同 action 但 order 递增·执行序含两次该 action 且递增 → 通过。
    // 防御：position() 取首次出现；第二次须取其后出现·严格递增校验。
    let skill = d10_make_skill(
        "s8",
        vec![(1, "set:foo"), (2, "set:foo")],
        vec![],
        vec![],
    );
    let succeeded = vec!["set:foo".to_string(), "set:foo".to_string()];
    assert!(
        RuntimeShell::skill_reuse_matches(&skill, &succeeded, "goal"),
        "同 action 双步 + 执行序含两次且递增应通过"
    );
}

// ── 🔴 D-11：学习闭环接通 4 路径（record_learning_outcome helper + 原语 + process_task 路径） ──

/// D-11：Failure 轨迹 → record_learning_outcome 落 evidence/learning/{source}_*.json
/// 含 FailureLesson memorable 信号。证明学习闭环 Step 2（评估）真接通。
#[test]
fn d11_record_learning_outcome_failure_produces_evidence() {
    use crate::learning_loop::{ExecutionResult, ExecutionStep, ExecutionTrace};
    let dir = tempfile::tempdir().unwrap();
    let shell = RuntimeShell::new(dir.path().to_path_buf());
    let trace = ExecutionTrace {
        trace_id: "trace-d11-fail".to_string(),
        task_id: "task-d11-fail".to_string(),
        agent_id: "agent-d11".to_string(),
        steps: vec![ExecutionStep {
            step_id: "s1".to_string(),
            order: 1,
            action: "set:foo".to_string(),
            duration_ms: 0,
            success: false,
            skill_id: None,
        }],
        result: ExecutionResult::Failure,
        total_time_ms: 0,
        tools_used: vec!["set:foo".to_string()],
        skills_used: Vec::new(),
        timestamp_ms: 1,
    };
    shell.record_learning_outcome(&trace, "test_fail");
    // Failure → memorable FailureLesson → 1 个 evidence 文件·文件名以 source 开头。
    let ev_dir = dir.path().join("evidence").join("learning");
    let entries: Vec<_> = std::fs::read_dir(&ev_dir).unwrap().flatten().collect();
    assert_eq!(entries.len(), 1, "Failure 轨迹应产 1 条 learning evidence");
    let ev_path = entries[0].path();
    let fname = ev_path.file_name().unwrap().to_str().unwrap();
    assert!(
        fname.starts_with("test_fail_"),
        "evidence 文件名应以 source 开头: {fname}"
    );
    let body = std::fs::read_to_string(entries[0].path()).unwrap();
    assert!(body.contains("test_fail"), "evidence 应记 source 字段");
    // MemorableKind 序列化为 snake_case（failure_lesson）。
    assert!(
        body.contains("failure_lesson"),
        "evidence 应含 failure_lesson memorable 信号: {body}"
    );
    // 失败轨迹不抽技能（extract_skill 需干净成功）。
    assert!(
        !dir.path().join("skills/extracted_skills.json").exists(),
        "失败轨迹不应抽技能"
    );
}

/// D-11：Partial 轨迹 → evidence 含 PartialFailure；不抽技能。
#[test]
fn d11_record_learning_outcome_partial_produces_evidence() {
    use crate::learning_loop::{ExecutionResult, ExecutionStep, ExecutionTrace};
    let dir = tempfile::tempdir().unwrap();
    let shell = RuntimeShell::new(dir.path().to_path_buf());
    let trace = ExecutionTrace {
        trace_id: "trace-d11-partial".to_string(),
        task_id: "task-d11-partial".to_string(),
        agent_id: "agent-d11".to_string(),
        steps: vec![
            ExecutionStep {
                step_id: "s1".into(),
                order: 1,
                action: "set:foo".into(),
                duration_ms: 0,
                success: true,
                skill_id: None,
            },
            ExecutionStep {
                step_id: "s2".into(),
                order: 2,
                action: "set:bar".into(),
                duration_ms: 0,
                success: false,
                skill_id: None,
            },
        ],
        result: ExecutionResult::Partial,
        total_time_ms: 0,
        tools_used: vec!["set:foo".to_string(), "set:bar".to_string()],
        skills_used: Vec::new(),
        timestamp_ms: 2,
    };
    shell.record_learning_outcome(&trace, "test_partial");
    let ev_dir = dir.path().join("evidence").join("learning");
    let entries: Vec<_> = std::fs::read_dir(&ev_dir).unwrap().flatten().collect();
    assert_eq!(entries.len(), 1, "Partial 轨迹应产 1 条 evidence");
    let body = std::fs::read_to_string(entries[0].path()).unwrap();
    assert!(
        body.contains("partial_failure"),
        "evidence 应含 partial_failure 信号: {body}"
    );
    assert!(
        !dir.path().join("skills/extracted_skills.json").exists(),
        "Partial 不抽技能"
    );
}

/// D-11：干净成功 ≥2 步 → 抽技能入库 + 持久化；无 memorable → 不写 evidence。
/// 证明学习闭环 Step 3（抽象）真接通 + SkillStore 向量索引 + persist。
#[test]
fn d11_record_learning_outcome_clean_success_extracts_skill() {
    let dir = tempfile::tempdir().unwrap();
    let shell = RuntimeShell::new(dir.path().to_path_buf());
    let trace = clean_success_trace("task-d11-skill", &["set:foo", "set:bar"]);
    shell.record_learning_outcome(&trace, "test_success");
    // 技能入库（SkillStore upsert_with_embedding）。
    assert_eq!(
        shell.skill_count(),
        1,
        "干净成功≥2步应抽 1 条技能入库"
    );
    // 持久化到 skills/extracted_skills.json。
    let skills_path = dir.path().join("skills/extracted_skills.json");
    assert!(
        skills_path.exists(),
        "技能应持久化到 extracted_skills.json"
    );
    // 干净成功无 memorable → 不写 learning evidence（V5.0 :1164 避免记忆冗余膨胀）。
    let ev_dir = dir.path().join("evidence").join("learning");
    assert!(
        !ev_dir.exists() || std::fs::read_dir(&ev_dir).unwrap().count() == 0,
        "干净成功不应写 learning evidence"
    );
}

/// D-11：build_trace_from_tool_results 分类正确（empty→Success / 全 completed→Success /
/// 混合→Partial / 全失败→Failure）+ tools_used 去重。
#[test]
fn d11_build_trace_from_tool_results_classifies_correctly() {
    use crate::learning_loop::ExecutionResult;

    // 空 → Success（无操作视为干净·与 from_reasoning_outcome 一致）。
    let empty = RuntimeShell::build_trace_from_tool_results(&[], "t1", "a1", 1);
    assert_eq!(empty.result, ExecutionResult::Success);
    assert!(empty.steps.is_empty());

    // 全 completed → Success。
    let all_ok = vec![
        serde_json::json!({"tool_name": "set:foo", "status": "completed"}),
        serde_json::json!({"tool_name": "set:bar", "status": "completed"}),
    ];
    let t = RuntimeShell::build_trace_from_tool_results(&all_ok, "t2", "a1", 2);
    assert_eq!(t.result, ExecutionResult::Success);
    assert_eq!(t.steps.len(), 2);
    assert_eq!(
        t.tools_used,
        vec!["set:foo".to_string(), "set:bar".to_string()]
    );

    // 混合 → Partial。
    let mixed = vec![
        serde_json::json!({"tool_name": "set:foo", "status": "completed"}),
        serde_json::json!({"tool_name": "set:bar", "status": "error"}),
    ];
    let t = RuntimeShell::build_trace_from_tool_results(&mixed, "t3", "a1", 3);
    assert_eq!(t.result, ExecutionResult::Partial);
    assert!(t.steps[0].success);
    assert!(!t.steps[1].success);

    // 全失败 → Failure。
    let all_fail = vec![
        serde_json::json!({"tool_name": "set:foo", "status": "error"}),
        serde_json::json!({"tool_name": "set:bar", "status": "timeout"}),
    ];
    let t = RuntimeShell::build_trace_from_tool_results(&all_fail, "t4", "a1", 4);
    assert_eq!(t.result, ExecutionResult::Failure);

    // tools_used 去重（同 tool 多次出现只记一次）。
    let dup = vec![
        serde_json::json!({"tool_name": "set:foo", "status": "completed"}),
        serde_json::json!({"tool_name": "set:foo", "status": "completed"}),
    ];
    let t = RuntimeShell::build_trace_from_tool_results(&dup, "t5", "a1", 5);
    assert_eq!(t.tools_used, vec!["set:foo".to_string()], "tools_used 应去重");
    assert_eq!(t.steps.len(), 2, "steps 保留每次执行");
}

/// D-11：extract_learning_trace 从 receipt 提取 _learning_trace 字段·round-trip 一致；
/// 字段缺失 → None。
#[test]
fn d11_extract_learning_trace_round_trips() {
    let trace = clean_success_trace("task-rt", &["set:foo", "set:bar"]);
    let receipt = serde_json::json!({
        "status": "completed",
        "_learning_trace": serde_json::to_value(&trace).unwrap(),
    });
    let extracted = RuntimeShell::extract_learning_trace(&receipt).unwrap();
    assert_eq!(extracted, trace, "round-trip 应还原原 trace");

    // 缺 _learning_trace 字段 → None。
    let no_trace = serde_json::json!({"status": "completed"});
    assert!(RuntimeShell::extract_learning_trace(&no_trace).is_none());

    // 字段为 null → None。
    let null_trace = serde_json::json!({"_learning_trace": serde_json::Value::Null});
    assert!(RuntimeShell::extract_learning_trace(&null_trace).is_none());
}

/// D-11：process_task 路径接通验证 —— diagnostic 任务成功 → 合成 1 步 Success 轨迹 →
/// 无 memorable（干净成功）→ 不写 learning evidence；任务归档到 completed。
/// 证明 process_task 末尾的 record_learning_outcome 调用不崩·不污染。
#[tokio::test(flavor = "multi_thread")]
async fn d11_process_task_runs_learning_path_without_crash() {
    let dir = tempfile::tempdir().unwrap();
    let pending_dir = dir.path().join("tasks").join("pending");
    std::fs::create_dir_all(&pending_dir).unwrap();
    let task_path = pending_dir.join("diag.json");
    std::fs::write(
        &task_path,
        serde_json::to_string_pretty(&serde_json::json!({
            "task_id": "task-d11-diag",
            "task_type": "diagnostic",
            "payload": {},
        }))
        .unwrap(),
    )
    .unwrap();
    let shell = RuntimeShell::new(dir.path().to_path_buf());
    shell.process_task(&task_path).await.unwrap();
    // diagnostic 成功 → 1 步 Success → 无 memorable → 无 learning evidence。
    let ev_dir = dir.path().join("evidence").join("learning");
    assert!(
        !ev_dir.exists() || std::fs::read_dir(&ev_dir).unwrap().count() == 0,
        "干净成功任务不应写 learning evidence"
    );
    // 任务归档到 completed。
    assert!(
        dir.path().join("tasks/completed/diag.json").exists(),
        "任务应归档到 completed"
    );
}

#[test]
fn runtime_profile_is_derived_from_assess_not_hardcoded() {
    // 接通点 ③：声明等级 = current_runtime().assess() 真派生（非硬编码字面量）。
    let derived = agentx_soul::drive::SelfDrivingProfile::current_runtime()
        .assess()
        .as_wire_str();
    // manifest l3_local_default 的 profile 串应等于派生值（接线后能力齐 → L3）。
    let manifest = crate::manifest::RuntimeActionManifest::l3_local_default();
    assert_eq!(manifest.profile, derived, "manifest profile 应来自 assess() 派生");
    assert_eq!(derived, "L3", "当前装配能力（学习+监控+召回）诚实自评 L3");
}

// ── A-4：调度器接主循环（ForgeScheduler 集成 RuntimeShell） ───────────────────

/// A-4 测试：`init_forge_scheduler` 在 forge_client 已构造时建 scheduler；
/// `AX_FORGE_API_DISABLED=1` 时 forge_client=None → scheduler=None。
///
/// 合并为单测避免并行 env var 竞争（std::env 是 process-global）。
#[test]
fn a4_init_forge_scheduler_respects_disabled_env() {
    let dir = tempfile::tempdir().unwrap();
    let mut shell = RuntimeShell::new(dir.path().to_path_buf());

    // ── 路径 1：未禁用 → forge_client 构造 → scheduler 构造 ──
    std::env::remove_var("AX_FORGE_API_DISABLED");
    shell.init_forge_client();
    shell.init_forge_scheduler();
    assert!(
        shell.forge_scheduler_is_ready(),
        "forge_client 已构造 → scheduler 应就绪"
    );

    // ── 路径 2：AX_FORGE_API_DISABLED=1 → forge_client=None → scheduler=None ──
    std::env::set_var("AX_FORGE_API_DISABLED", "1");
    shell.init_forge_client(); // forge_client = None
    shell.init_forge_scheduler(); // 依赖 forge_client → None
    assert!(
        !shell.forge_scheduler_is_ready(),
        "AX_FORGE_API_DISABLED=1 → scheduler 应为 None"
    );

    // 清理 env var（避免污染后续测试）
    std::env::remove_var("AX_FORGE_API_DISABLED");
}

/// A-4 测试：空报告不写 evidence（no-op tick 不留证据）。
#[test]
fn a4_write_evidence_skips_empty_report() {
    let dir = tempfile::tempdir().unwrap();
    let shell = RuntimeShell::new(dir.path().to_path_buf());
    let report = crate::forge_scheduler::SchedulerTickReport::default(); // 全零 = empty
    shell.write_forge_scheduler_tick_evidence("agin-test", "daemon", &report);

    let ev_path = dir.path().join("evidence/forge_scheduler_tick.json");
    assert!(!ev_path.exists(), "空报告不应写 evidence 文件");
}

/// A-4 测试：非空报告写 evidence·含全部字段。
#[test]
fn a4_write_evidence_writes_non_empty_report() {
    let dir = tempfile::tempdir().unwrap();
    let shell = RuntimeShell::new(dir.path().to_path_buf());
    let report = crate::forge_scheduler::SchedulerTickReport {
        inbox_pulled: 3,
        dispatched: 2,
        writebacks: 2,
        conflicts: 0,
        no_agent_available: 1,
        skipped: 0,
        errors: 0,
    };
    shell.write_forge_scheduler_tick_evidence("agin-test", "daemon", &report);

    let ev_path = dir.path().join("evidence/forge_scheduler_tick.json");
    assert!(ev_path.exists(), "非空报告应写 evidence 文件");
    let body = std::fs::read_to_string(&ev_path).unwrap();
    assert!(body.contains("\"inbox_pulled\": 3"), "应含 inbox_pulled");
    assert!(body.contains("\"dispatched\": 2"), "应含 dispatched");
    assert!(body.contains("\"daemon_actor\": \"daemon\""), "应含 daemon_actor");
    assert!(body.contains("\"agin\": \"agin-test\""), "应含 agin");
}

/// A-4 测试辅助：构造最小 V2Task JSON（含所有 required serde 字段）。
fn a4_mock_v2task_json(id: &str, seq: u64, name: &str) -> serde_json::Value {
    serde_json::json!({
        "id": id,
        "seq": seq,
        "name": name,
        "body": "",
        "status": "open",
        "content": null,
        "attachments": [],
        "product": "agentx",
        "layer": "product",
        "platform": "desktop",
        "version": "1.0.0",
        "description": ""
    })
}

/// A-4 测试辅助：构造最小 V2TaskEvent JSON（含所有 required serde 字段）。
fn a4_mock_v2task_event_json(task: &serde_json::Value) -> serde_json::Value {
    serde_json::json!({
        "event_seq": 1,
        "event_id": "evt-1",
        "command_id": "cmd-1",
        "event_type": "task_discussed",
        "actor": "daemon",
        "task": task,
        "created_at": "2026-07-02T00:00:00Z"
    })
}

/// A-4 集成测试：wiremock mock forge-api → scheduler tick → 派给本机 finance agent → 写 evidence。
///
/// 验证完整链路：
/// 1. RuntimeShell 的 fleet_roster 与 ForgeScheduler 共享同一 Arc（agents 可见）
/// 2. scheduler.tick() 拉 inbox → 解析 Finance 职能 → 派给 finance-1 → 回写 Discuss
/// 3. write_forge_scheduler_tick_evidence 落盘正确
#[tokio::test]
async fn a4_scheduler_tick_dispatches_to_local_agent() {
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let dir = tempfile::tempdir().unwrap();
    let roster_dir = dir.path().join("roster");
    std::fs::create_dir_all(&roster_dir).unwrap();
    std::fs::write(
        roster_dir.join("functional_agents.json"),
        "\"builtin-workforce\"",
    )
    .unwrap();
    let shell = RuntimeShell::new(dir.path().to_path_buf());
    assert_eq!(shell.load_functional_roster(), 6, "起六职能团队");

    // wiremock 作 forge-api
    let server = MockServer::start().await;

    // mock inbox：1 条 unread finance 任务
    let task = a4_mock_v2task_json("TASK-FIN-001", 0, "finance monthly close");
    let inbox_item = serde_json::json!({
        "id": "inbox-1",
        "task": task,
        "reason": "task_command",
        "state": "unread",
        "sender_actor": "user:alice",
        "recipient_actor": "daemon"
    });
    Mock::given(method("GET"))
        .and(path("/api/v2/inbox"))
        .and(query_param("actor", "daemon"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({ "items": [inbox_item] })),
        )
        .mount(&server)
        .await;

    // mock writeback（task_command discuss 回写）
    let event = a4_mock_v2task_event_json(&task);
    Mock::given(method("POST"))
        .and(path("/api/v2/tasks/commands"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({ "task": task, "event": event })),
        )
        .mount(&server)
        .await;

    // 手动构造 client + scheduler（复用 shell.fleet_roster 的 Arc·证明共享同一 roster）
    let client = std::sync::Arc::new(crate::forge_v2_client::ForgeV2Client::new(
        server.uri(),
        "daemon",
    ));
    let scheduler = crate::forge_scheduler::ForgeScheduler::with_client(
        client,
        shell.fleet_roster.clone(),
    );

    // tick → 拉 inbox → 解析 Finance → 派给 finance-1 → 回写 Discuss
    let report = scheduler.tick().await;

    assert_eq!(report.inbox_pulled, 1, "应拉到 1 条 inbox");
    assert_eq!(report.dispatched, 1, "应成功派单给 finance-1");
    assert_eq!(report.writebacks, 1, "回写 Discuss 应成功");
    assert_eq!(report.errors, 0, "不应有错误");
    assert_eq!(report.no_agent_available, 0, "finance-1 应可用");

    // 写 evidence
    shell.write_forge_scheduler_tick_evidence("daemon", scheduler.daemon_actor(), &report);
    let ev_path = dir.path().join("evidence/forge_scheduler_tick.json");
    assert!(ev_path.exists(), "应写 evidence 文件");
    let body = std::fs::read_to_string(&ev_path).unwrap();
    assert!(body.contains("\"dispatched\": 1"), "evidence 应含 dispatched=1");
    assert!(body.contains("\"inbox_pulled\": 1"), "evidence 应含 inbox_pulled=1");

    // 验证消息已投递到 finance-1 的 inbox（drain 后应空·因 tick 已消费）
    let inbox_msgs = shell.fleet_roster.with_local(|r| r.drain_inbox("finance-1"));
    assert!(
        !inbox_msgs.is_empty(),
        "finance-1 的 inbox 应有调度器派来的消息"
    );
    assert!(
        inbox_msgs[0].payload.contains("TASK-FIN-001")
            || inbox_msgs[0].payload.contains("finance"),
        "消息 payload 应含任务信息"
    );
}

/// A-4 测试：scheduler=None 时 write_forge_scheduler_tick_evidence 仍可独立调用（不依赖 scheduler）。
#[test]
fn a4_evidence_writable_without_scheduler() {
    let dir = tempfile::tempdir().unwrap();
    let shell = RuntimeShell::new(dir.path().to_path_buf());
    // 不调 init_forge_scheduler → forge_scheduler=None
    assert!(!shell.forge_scheduler_is_ready());

    // 但 evidence 写入方法仍可用（独立于 scheduler 字段）
    let report = crate::forge_scheduler::SchedulerTickReport {
        inbox_pulled: 1,
        dispatched: 1,
        ..Default::default()
    };
    shell.write_forge_scheduler_tick_evidence("agin", "daemon", &report);
    let ev_path = dir.path().join("evidence/forge_scheduler_tick.json");
    assert!(ev_path.exists(), "无 scheduler 时 evidence 方法仍应可用");
}
