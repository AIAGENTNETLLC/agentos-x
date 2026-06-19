//! Agent 运行时健康门控（纯策略层）。
//!
//! 所有 gate 通过 [`GateContext`] 接收依赖注入：
//! - `state`：通过 `agentx_mechanism::state_store::RuntimeStateStore` trait 读取状态文件
//! - `verifier`：通过 [`ManifestArtifactVerifier`] trait 注入碰 fs 的制品二进制校验
//!
//! 禁止直接出现 std::fs / std::process / reqwest，见 `tests/architecture_layering.rs` 护栏。

/// 碰 fs 的制品二进制校验注入接口；product 层实现，soul 层通过 trait 使用。
pub trait ManifestArtifactVerifier: Send + Sync {
    /// 计算发布清单透明度报告（可选本地 artifact 目录校验）。
    /// `rel_artifact_root`：相对 storage_path 的目录（如 `"releases"`）；实现侧 resolve→abs 后做 fs 校验。
    fn release_transparency(
        &self,
        manifest: &crate::lifecycle::ReleaseManifest,
        rel_artifact_root: &std::path::Path,
    ) -> crate::lifecycle::ManifestTransparencyReport;

    /// 校验 HostGuardianPackageManifest 当前主机的制品文件（碰 fs）。
    fn validate_host_guardian(
        &self,
        manifest: &crate::lifecycle::HostGuardianPackageManifest,
    ) -> Result<(), String>;

    /// 校验 delivery evidence 的内容校验和是否自洽（防篡改）。
    /// product 实现：反序列化 DeliveryEvidence 调 checksum_valid()（纯 sha2，但类型在 product）。
    /// 解析失败/校验和不符返回 false（与原 gate `!evidence.checksum_valid()` 跳过语义一致）。
    fn evidence_checksum_valid(&self, raw_json: &str) -> bool;
}

/// 最小依赖注入容器；gate 函数通过它接收所有外部依赖。
pub struct GateContext<'a> {
    /// 运行时文件状态窄口（只读/列目录，不碰绝对路径）。
    pub state: &'a dyn agentx_mechanism::state_store::RuntimeStateStore,
    /// 制品二进制校验注入（碰 fs 的 manifest 验证）。
    pub verifier: &'a dyn ManifestArtifactVerifier,
}

// ─────────────────────────────────────────────────────────────────────────────
// 升级证据完整性检查（纯函数·无外部依赖）
// ─────────────────────────────────────────────────────────────────────────────

/// 判断一条升级/回滚验收证据是否完整。
pub fn upgrade_evidence_is_complete(evidence: &crate::lifecycle::UpgradeAcceptanceEvidence) -> bool {
    let plan_ok = match evidence.kind {
        crate::lifecycle::UpgradeEvidenceKind::UpgradeCompleted => {
            evidence
                .plan_id
                .as_ref()
                .map(|v| !v.trim().is_empty())
                == Some(true)
        }
        crate::lifecycle::UpgradeEvidenceKind::RollbackCompleted => true,
        _ => false,
    };
    evidence.success
        && plan_ok
        && evidence
            .checkpoint_id
            .as_ref()
            .map(|v| !v.trim().is_empty())
            == Some(true)
        && !evidence.from_version.trim().is_empty()
        && !evidence.to_version.trim().is_empty()
        && evidence.steps_total > 0
        && evidence.steps_completed == evidence.steps_total
        && evidence.blockers.is_empty()
}

// ─────────────────────────────────────────────────────────────────────────────
// 辅助：明文凭据检测（纯 JSON 逻辑，无 fs）
// ─────────────────────────────────────────────────────────────────────────────

fn plaintext_secret_json(data: &str) -> bool {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(data) else {
        return false;
    };
    json_contains_plaintext_secret(&value)
}

fn json_contains_plaintext_secret(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Object(map) => map.iter().any(|(key, value)| {
            let key = key.to_ascii_lowercase();
            let sensitive_key = matches!(
                key.as_str(),
                "token" | "refresh_token" | "api_key" | "api_secret" | "secret" | "password"
            );
            if sensitive_key
                && value
                    .as_str()
                    .map(|secret| !secret.trim().is_empty())
                    .unwrap_or(false)
            {
                return true;
            }
            json_contains_plaintext_secret(value)
        }),
        serde_json::Value::Array(values) => values.iter().any(json_contains_plaintext_secret),
        _ => false,
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// 升级/回滚证据配对检查（纯函数）
// ─────────────────────────────────────────────────────────────────────────────

fn upgrade_rollback_evidence_matches(
    upgrades: &[crate::lifecycle::UpgradeAcceptanceEvidence],
    rollbacks: &[crate::lifecycle::UpgradeAcceptanceEvidence],
) -> bool {
    upgrades.iter().any(|upgrade| {
        rollbacks
            .iter()
            .any(|rollback| upgrade_rollback_pair_matches(upgrade, rollback))
    })
}

fn upgrade_rollback_pair_matches(
    upgrade: &crate::lifecycle::UpgradeAcceptanceEvidence,
    rollback: &crate::lifecycle::UpgradeAcceptanceEvidence,
) -> bool {
    let checkpoint_matches = upgrade.checkpoint_id.as_deref().map(str::trim)
        == rollback.checkpoint_id.as_deref().map(str::trim);
    let versions_reverse = upgrade.from_version.trim() == rollback.to_version.trim()
        && upgrade.to_version.trim() == rollback.from_version.trim();
    let plan_matches = match (
        upgrade.plan_id.as_deref().map(str::trim),
        rollback.plan_id.as_deref().map(str::trim),
    ) {
        (Some(upgrade_plan), Some(rollback_plan)) => upgrade_plan == rollback_plan,
        (_, None) => true,
        _ => false,
    };
    checkpoint_matches && versions_reverse && plan_matches
}

// ─────────────────────────────────────────────────────────────────────────────
// 8 个 gate 函数
// ─────────────────────────────────────────────────────────────────────────────

/// 注册证据门：验证 registration.json 存在且状态为 registered，且含必要字段。
pub fn registration_gate(ctx: &GateContext) -> (bool, Option<String>) {
    let candidate_rels = [
        std::path::Path::new("registration/registration.json"),
        std::path::Path::new("registration.json"),
    ];
    let Some(rel) = candidate_rels
        .iter()
        .find(|rel| ctx.state.exists(rel))
    else {
        return (
            false,
            Some("Registration evidence file is missing".to_string()),
        );
    };
    let Some(data) = ctx.state.read_to_string(rel) else {
        return (
            false,
            Some("Registration evidence cannot be read".to_string()),
        );
    };
    if data.trim().is_empty() {
        return (false, Some("Registration evidence is empty".to_string()));
    }
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&data) else {
        return (
            false,
            Some("Registration evidence is not valid JSON".to_string()),
        );
    };
    let status = value
        .get("status")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if !matches!(status.as_str(), "registered") {
        return (
            false,
            Some(format!("Registration status is not registered: {}", status)),
        );
    }
    for field in [
        "platform_endpoint",
        "receipt_id",
        "binding_id",
        "credential_ref",
    ] {
        if value
            .get(field)
            .and_then(|v| v.as_str())
            .map(|s| !s.trim().is_empty())
            != Some(true)
        {
            return (
                false,
                Some(format!("Registration evidence missing {}", field)),
            );
        }
    }
    if value
        .get("organization_id")
        .and_then(|v| v.as_str())
        .map(|s| !s.trim().is_empty())
        != Some(true)
    {
        return (
            false,
            Some("Registration evidence missing organization_id".to_string()),
        );
    }
    (true, None)
}

/// 凭据安全门：检查明文凭据未持久化，且存在合法凭据证据（vault/sidecar）。
pub fn credential_security_gate(ctx: &GateContext) -> (bool, Option<String>) {
    let plaintext_rels = [
        std::path::Path::new("credentials.json"),
        std::path::Path::new("agent.credentials.json"),
        std::path::Path::new("platform_session.json"),
    ];
    for rel in plaintext_rels {
        if !ctx.state.exists(rel) {
            continue;
        }
        let Some(data) = ctx.state.read_to_string(rel) else {
            return (
                false,
                Some(format!(
                    "Credential file cannot be read: {}",
                    rel.display()
                )),
            );
        };
        if plaintext_secret_json(&data) {
            return (
                false,
                Some(format!(
                    "Plaintext credential material is present in {}",
                    rel.display()
                )),
            );
        }
    }

    // M-4(lead review·no-master-key):新机走 0600 明文 sidecar,无 token_vault/vault.json/token_ref。
    let tokens_sidecar_rel = std::path::Path::new("platform/platform_session_tokens.json");
    let runtime_cred_sidecar_rel =
        std::path::Path::new("credentials/runtime_credential.json");

    let token_ref_rel = std::path::Path::new("platform_session_token_ref.json");
    if ctx.state.exists(token_ref_rel) {
        let Some(data) = ctx.state.read_to_string(token_ref_rel) else {
            return (
                false,
                Some("Platform token reference cannot be read".to_string()),
            );
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&data) else {
            return (
                false,
                Some("Platform token reference is not valid JSON".to_string()),
            );
        };
        if value.get("vault_path").is_some() {
            return (
                false,
                Some("Platform token reference must not persist local vault paths".to_string()),
            );
        }
        if value
            .get("credential_ref")
            .and_then(|value| value.as_str())
            .map(|value| !value.trim().is_empty())
            != Some(true)
        {
            return (
                false,
                Some("Platform token reference missing credential_ref".to_string()),
            );
        }
    }

    if ctx
        .state
        .exists(std::path::Path::new("token_vault/vault.json"))
        || ctx.state.exists(token_ref_rel)
        || ctx.state.exists(tokens_sidecar_rel)
        || ctx.state.exists(runtime_cred_sidecar_rel)
    {
        return (true, None);
    }
    (
        false,
        Some("credential evidence missing (no vault, no 0600 sidecar)".to_string()),
    )
}

/// 系统集成门：验证系统服务安装/autostart 证据存在。
pub fn system_integration_gate(ctx: &GateContext) -> (bool, Option<String>) {
    let candidate_rels = [
        std::path::Path::new("system/system_integration.json"),
        std::path::Path::new("system_integration.json"),
    ];
    let Some(rel) = candidate_rels
        .iter()
        .find(|rel| ctx.state.exists(rel))
    else {
        return (
            false,
            Some("System integration evidence file is missing".to_string()),
        );
    };
    let Some(data) = ctx.state.read_to_string(rel) else {
        return (
            false,
            Some("System integration evidence cannot be read".to_string()),
        );
    };
    if data.trim().is_empty() {
        return (
            false,
            Some("System integration evidence is empty".to_string()),
        );
    }
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&data) else {
        return (
            false,
            Some("System integration evidence is not valid JSON".to_string()),
        );
    };
    let status = value
        .get("status")
        .or_else(|| value.get("service_status"))
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let installed = value
        .get("installed")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if installed || matches!(status.as_str(), "installed" | "enabled" | "running") {
        (true, None)
    } else {
        (
            false,
            Some(
                "System integration evidence does not prove installed service/autostart"
                    .to_string(),
            ),
        )
    }
}

/// 升级/回滚证据门：验证存在成对的 UpgradeCompleted+RollbackCompleted 证据。
pub fn upgrade_rollback_gate(ctx: &GateContext) -> (bool, Option<String>) {
    let dir_rels = [
        std::path::Path::new("upgrade/upgrade_evidence"),
        std::path::Path::new("upgrade_evidence"),
    ];
    let mut completed_upgrades = Vec::new();
    let mut completed_rollbacks = Vec::new();
    let mut saw_json = false;
    for dir_rel in dir_rels {
        for rel in ctx.state.list_dir(dir_rel) {
            if rel.file_name().and_then(|n| n.to_str()) == Some("runtime_startup.json") {
                continue;
            }
            if rel.extension().and_then(|ext| ext.to_str()) != Some("json") {
                continue;
            }
            saw_json = true;
            let Some(data) = ctx.state.read_to_string(&rel) else {
                continue;
            };
            if data.trim().is_empty() {
                continue;
            }
            let Ok(value) = serde_json::from_str::<serde_json::Value>(&data) else {
                continue;
            };
            let Ok(evidence) =
                serde_json::from_value::<crate::lifecycle::UpgradeAcceptanceEvidence>(value)
            else {
                continue;
            };
            if !upgrade_evidence_is_complete(&evidence) {
                continue;
            }
            match evidence.kind {
                crate::lifecycle::UpgradeEvidenceKind::UpgradeCompleted => {
                    completed_upgrades.push(evidence)
                }
                crate::lifecycle::UpgradeEvidenceKind::RollbackCompleted => {
                    completed_rollbacks.push(evidence)
                }
                _ => {}
            }
        }
    }
    if !saw_json {
        return (
            false,
            Some("Upgrade evidence directory has no valid acceptance evidence".to_string()),
        );
    }
    match (
        completed_upgrades.is_empty(),
        completed_rollbacks.is_empty(),
    ) {
        (true, false) => {
            return (
                false,
                Some("UpgradeCompleted success evidence is missing".to_string()),
            );
        }
        (false, true) => {
            return (
                false,
                Some("RollbackCompleted success evidence is missing".to_string()),
            );
        }
        (true, true) => {
            return (
                false,
                Some(
                    "Upgrade/rollback evidence contains no successful completion evidence"
                        .to_string(),
                ),
            );
        }
        (false, false) => {}
    }
    if upgrade_rollback_evidence_matches(&completed_upgrades, &completed_rollbacks) {
        (true, None)
    } else {
        (
            false,
            Some(
                "UpgradeCompleted and RollbackCompleted evidence do not form a matching version/checkpoint loop"
                    .to_string(),
            ),
        )
    }
}

/// Runtime 心跳/状态门：通过 JSON 字段检验存活心跳或运行时状态证据。
pub fn runtime_heartbeat_gate(ctx: &GateContext) -> (bool, Option<String>) {
    let heartbeat_dir_rel = std::path::Path::new("heartbeat");
    let heartbeat_entries = ctx.state.list_dir(heartbeat_dir_rel);
    if ctx.state.exists(heartbeat_dir_rel) {
        if heartbeat_entries.is_empty()
            && !ctx.state.list_dir(heartbeat_dir_rel).is_empty()
        {
            return (
                false,
                Some("Runtime heartbeat directory cannot be read".to_string()),
            );
        }
        for rel in heartbeat_entries {
            if rel.extension().and_then(|ext| ext.to_str()) != Some("json") {
                continue;
            }
            let Some(data) = ctx.state.read_to_string(&rel) else {
                continue;
            };
            let Ok(value) = serde_json::from_str::<serde_json::Value>(&data) else {
                continue;
            };
            let agin_ok = value
                .get("agin")
                .and_then(|v| v.as_str())
                .map(|s| !s.trim().is_empty())
                .unwrap_or(false);
            let instance_id_ok = value
                .get("instance_id")
                .and_then(|v| v.as_str())
                .map(|s| !s.trim().is_empty())
                .unwrap_or(false);
            let status_ok = value
                .get("status")
                .and_then(|v| v.as_str())
                .map(|s| matches!(s, "idle" | "busy" | "starting"))
                .unwrap_or(false);
            if agin_ok && instance_id_ok && status_ok {
                return (true, None);
            }
        }
    }

    let status_rel = std::path::Path::new("runtime_status.json");
    if ctx.state.exists(status_rel) {
        let Some(data) = ctx.state.read_to_string(status_rel) else {
            return (
                false,
                Some("Runtime status evidence cannot be read".to_string()),
            );
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&data) else {
            return (
                false,
                Some("Runtime status evidence is not valid JSON".to_string()),
            );
        };
        let agin_ok = value
            .get("agin")
            .and_then(|v| v.as_str())
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false);
        let instance_id_ok = value
            .get("instance_id")
            .and_then(|v| v.as_str())
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false);
        let health_ok = value
            .get("health_status")
            .and_then(|v| v.as_str())
            .map(|s| s == "healthy")
            .unwrap_or(false);
        let process_alive = value
            .get("process")
            .and_then(|v| v.get("alive"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if agin_ok && instance_id_ok && health_ok && process_alive {
            return (true, None);
        }
    }

    (
        false,
        Some("Runtime heartbeat/status evidence is missing".to_string()),
    )
}

/// 安全决策门：通过 JSON 字段检验存在允许执行的安全决策证据。
pub fn safety_decision_gate(ctx: &GateContext) -> (bool, Option<String>) {
    let evidence_dir_rel = std::path::Path::new("evidence");
    if !ctx.state.exists(evidence_dir_rel) {
        return (
            false,
            Some("Safety decision evidence directory is missing".to_string()),
        );
    }
    for rel in ctx.state.list_dir(evidence_dir_rel) {
        if rel.extension().and_then(|ext| ext.to_str()) != Some("json") {
            continue;
        }
        let Some(data) = ctx.state.read_to_string(&rel) else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&data) else {
            continue;
        };
        let is_safety_decision = value
            .get("evidence_type")
            .and_then(|v| v.as_str())
            .map(|s| s == "safety_decision")
            .unwrap_or(false);
        // 原 gate：`evidence_type != SafetyDecision || !checksum_valid()` 则跳过。
        // checksum 防篡改校验经 verifier 注入（DeliveryEvidence::checksum_valid 是纯 sha2，类型在 product）。
        if !is_safety_decision || !ctx.verifier.evidence_checksum_valid(&data) {
            continue;
        }
        let Some(decision) = value.get("safety_decision") else {
            continue;
        };
        let command_id_ok = decision
            .get("command_id")
            .and_then(|v| v.as_str())
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false);
        let command_name_ok = decision
            .get("command_name")
            .and_then(|v| v.as_str())
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false);
        let allows_execution = decision
            .get("decision")
            .and_then(|d| d.get("status"))
            .and_then(|v| v.as_str())
            .map(|s| s == "allowed")
            .unwrap_or(false);
        if command_id_ok && command_name_ok && allows_execution {
            return (true, None);
        }
    }
    (
        false,
        Some("Allowed safety decision evidence is missing".to_string()),
    )
}

/// 商业发布清单门：验证 releases/manifests/ 中存在可发布的 ReleaseManifest。
pub fn commercial_release_manifest_gate(ctx: &GateContext) -> (bool, Option<String>) {
    let dir_rel = std::path::Path::new("releases/manifests");
    if !ctx.state.exists(dir_rel) {
        return (
            false,
            Some("Commercial all-platform release manifests directory is missing".to_string()),
        );
    }
    let releases_rel = std::path::Path::new("releases");
    for rel in ctx.state.list_dir(dir_rel) {
        if rel.extension().and_then(|ext| ext.to_str()) != Some("json") {
            continue;
        }
        let Some(data) = ctx.state.read_to_string(&rel) else {
            continue;
        };
        let Ok(manifest) = serde_json::from_str::<crate::lifecycle::ReleaseManifest>(&data)
        else {
            continue;
        };
        let report = ctx.verifier.release_transparency(&manifest, releases_rel);
        if report.ready_for_distribution {
            return (true, None);
        }
        return (
            false,
            Some(format!(
                "Commercial release manifest is not distribution ready: {}",
                report.blockers.join("; ")
            )),
        );
    }
    (
        false,
        Some("Commercial all-platform release manifest is missing".to_string()),
    )
}

/// 包清单门：验证 releases/manifests/ 或 manifests/ 中存在合法的制品清单。
pub fn package_manifest_gate(ctx: &GateContext) -> (bool, Option<String>) {
    // (dir_rel, parent_rel_for_artifact_root)
    let dir_specs: &[(&std::path::Path, &std::path::Path)] = &[
        (
            std::path::Path::new("releases/manifests"),
            std::path::Path::new("releases"),
        ),
        (
            std::path::Path::new("manifests"),
            std::path::Path::new(""),
        ),
    ];
    let mut saw_manifest = false;
    for (dir_rel, parent_rel) in dir_specs {
        for rel in ctx.state.list_dir(dir_rel) {
            if rel.extension().and_then(|ext| ext.to_str()) != Some("json") {
                continue;
            }
            saw_manifest = true;
            let Some(data) = ctx.state.read_to_string(&rel) else {
                continue;
            };
            if data.trim().is_empty() {
                return (false, Some("Package manifest file is empty".to_string()));
            }
            if let Ok(manifest) =
                serde_json::from_str::<crate::lifecycle::HostGuardianPackageManifest>(&data)
            {
                return match ctx.verifier.validate_host_guardian(&manifest) {
                    Ok(()) => (true, None),
                    Err(reason) => (false, Some(reason)),
                };
            }
            let Ok(manifest) =
                serde_json::from_str::<crate::lifecycle::ReleaseManifest>(&data)
            else {
                return (
                    false,
                    Some("Package manifest is neither a valid host guardian manifest nor a valid release manifest".to_string()),
                );
            };
            let effective_parent_rel = if parent_rel.as_os_str().is_empty() {
                std::path::Path::new(".")
            } else {
                parent_rel
            };
            let report = ctx.verifier.release_transparency(&manifest, effective_parent_rel);
            if report.ready_for_distribution {
                return (true, None);
            }
            return (
                false,
                Some(format!(
                    "Package manifest is not distribution ready: {}",
                    report.blockers.join("; ")
                )),
            );
        }
    }
    if saw_manifest {
        (false, Some("No valid package manifest found".to_string()))
    } else {
        (
            false,
            Some("Package manifests directory is missing or empty".to_string()),
        )
    }
}
