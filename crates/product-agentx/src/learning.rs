//! Evidence → Procedural Memory 学习闭环（F2）。
//!
//! AgentX 在生产里持续写 `DeliveryEvidence` 到本地文件，记录各种成功 / 失败 / 拒绝 / 健康
//! 事件，但**这些事件从来没有反哺到 agent 的记忆**。结果：agent 每次启动都像金鱼脑，
//! 上次踩过的坑这次接着踩。
//!
//! 本模块解决这个：定期扫描 evidence 目录，把"教训"提取为 `MemoryType::Procedural` 记忆
//! 条目，下次 LLM 推理或 capability 决策时可被召回。
//!
//! 教训提取规则（v1）：
//!
//! | EvidenceType + 额外条件 | 教训类型 | 写入示例 |
//! |---|---|---|
//! | `TaskRejected` + reason=UnsupportedTaskType | runtime 不支持的 task | "task_type X 在此 runtime 未注册" |
//! | `TaskRejected` + reason=RoleMismatch | 角色权限不够 | "执行 X 需要 role Y 以上" |
//! | `TaskRejected` + reason=ExpiredCredential | 凭据过期 | "credential X 已过期，应在 re-register 后再尝试" |
//! | `SelfCheckFailed` | 自检失败 | "self-check 在 X 状态时会失败" |
//! | `UpgradeFailed` / `RollbackFailed` | 升级回滚失败 | "version X→Y 升级失败" |
//! | `SafetyDecision` + accepted | 安全决策已批准 | "command X 在 args Y 下安全" |
//!
//! 去重：每条教训用 `sha256(category + canonical_args)` 作为 key 前缀，重复扫到同
//! evidence 不再写。
//!
//! 调用时机：runtime daemon loop 每 snapshot_counter 周期触发一次（避免每次心跳都扫盘）。

use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;

use crate::evidence::{DeliveryEvidence, EvidenceStore, EvidenceType};
use crate::memory::{MemoryEntry, MemoryError, MemoryManager, MemoryPriority, MemoryType};

/// 扫描 evidence 目录并提取教训的入口。
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct LessonExtractor {
    /// 仅提取最近 N 小时内的 evidence（默认 24h）
    pub window_hours: i64,
    /// 单次扫描最多产出多少条教训，避免内存膨胀（默认 100）
    pub max_lessons_per_run: usize,
}

impl Default for LessonExtractor {
    fn default() -> Self {
        Self {
            window_hours: 24,
            max_lessons_per_run: 100,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct LearningReport {
    pub scanned_evidence_count: usize,
    pub lessons_extracted: usize,
    pub lessons_deduped: usize,
    pub lessons_written: usize,
    pub generated_at: DateTime<Utc>,
}

impl LessonExtractor {
    pub fn new(window_hours: i64, max_lessons_per_run: usize) -> Self {
        Self {
            window_hours: window_hours.max(1),
            max_lessons_per_run: max_lessons_per_run.max(1),
        }
    }

    /// 主入口：从 evidence store 扫描 → 提取教训 → 写入 memory（去重）。
    ///
    /// 返回 `LearningReport`，runtime 调用方可记录到 evidence 自身（套娃，但有意义：
    /// "我学习过了"也是一种 evidence）。
    pub async fn consolidate(
        &self,
        evidence_store: &EvidenceStore,
        memory: &mut MemoryManager,
    ) -> Result<LearningReport, MemoryError> {
        let all_evidence = evidence_store
            .list_evidence()
            .map_err(|e| MemoryError::InvalidSnapshot(format!("evidence list failed: {e}")))?;

        let cutoff = Utc::now() - chrono::Duration::hours(self.window_hours);
        let recent: Vec<&DeliveryEvidence> = all_evidence
            .iter()
            .filter(|e| e.created_at >= cutoff)
            .collect();

        let scanned = recent.len();
        let mut candidates: Vec<MemoryEntry> = Vec::new();
        for evidence in &recent {
            if candidates.len() >= self.max_lessons_per_run {
                break;
            }
            if let Some(entry) = extract_lesson(evidence) {
                candidates.push(entry);
            }
        }
        let extracted = candidates.len();

        // 去重：扫描已有 procedural memory，把 lesson_key 收集起来
        let existing_keys: HashSet<String> = memory
            .search_by_type(MemoryType::Procedural)
            .iter()
            .map(|e| e.key.clone())
            .collect();

        let mut written = 0usize;
        let mut deduped = 0usize;
        for candidate in candidates {
            if existing_keys.contains(&candidate.key) {
                deduped += 1;
                continue;
            }
            // store 可能因 max_entries 满而失败，正确传递错误
            match memory.store(candidate).await {
                Ok(_) => written += 1,
                Err(MemoryError::MemoryFull(_, _)) => {
                    // 记忆满了不阻断主流程，下次 compact 后再写
                    break;
                }
                Err(other) => return Err(other),
            }
        }

        Ok(LearningReport {
            scanned_evidence_count: scanned,
            lessons_extracted: extracted,
            lessons_deduped: deduped,
            lessons_written: written,
            generated_at: Utc::now(),
        })
    }
}

/// 从单条 evidence 提取教训。返回 None 表示这条 evidence 没有 actionable lesson。
pub fn extract_lesson(evidence: &DeliveryEvidence) -> Option<MemoryEntry> {
    let (category, content_summary, tags, priority) = match evidence.evidence_type {
        EvidenceType::TaskRejected => extract_task_rejected_lesson(evidence)?,
        EvidenceType::SafetyDecision => extract_safety_decision_lesson(evidence)?,
        EvidenceType::SelfCheckFailed => (
            "self_check_failed".to_string(),
            format!(
                "self-check failed at {}: details={}",
                evidence.created_at,
                truncate_payload(&evidence.payload, 200)
            ),
            vec!["health".to_string(), "self_check".to_string(), "failure".to_string()],
            MemoryPriority::High,
        ),
        EvidenceType::UpgradeFailed => (
            "upgrade_failed".to_string(),
            format!(
                "upgrade failed at {}: details={}",
                evidence.created_at,
                truncate_payload(&evidence.payload, 200)
            ),
            vec!["upgrade".to_string(), "failure".to_string()],
            MemoryPriority::High,
        ),
        EvidenceType::RollbackFailed => (
            "rollback_failed".to_string(),
            format!(
                "rollback failed at {}: details={}",
                evidence.created_at,
                truncate_payload(&evidence.payload, 200)
            ),
            vec!["rollback".to_string(), "failure".to_string()],
            MemoryPriority::Critical,
        ),
        EvidenceType::CrashReport => (
            "crash".to_string(),
            format!(
                "crash recorded at {}: details={}",
                evidence.created_at,
                truncate_payload(&evidence.payload, 200)
            ),
            vec!["crash".to_string(), "failure".to_string()],
            MemoryPriority::Critical,
        ),
        // 其他 evidence 类型（InstallCompleted / SelfCheckPassed / RuntimeStatus / HealthReport /
        // DeliveryAccepted / RegistrationCompleted / ApprovalRequested / CapabilityGrantRequested
        // 等）当前不产出教训（它们是"事件流水"不是"经验")。
        _ => return None,
    };

    let lesson_key = compute_lesson_key(&category, &content_summary);
    let entry = MemoryEntry::new(
        MemoryType::Procedural,
        &lesson_key,
        &content_summary,
        &format!("learning:{}", evidence.evidence_id),
    )
    .with_priority(priority)
    .with_tags(tags.iter().map(|s| s.as_str()).collect());
    Some(entry)
}

fn extract_task_rejected_lesson(
    evidence: &DeliveryEvidence,
) -> Option<(String, String, Vec<String>, MemoryPriority)> {
    let reason = evidence
        .payload
        .get("reject_reason")
        .and_then(|v| v.as_str())
        .unwrap_or("unknown");
    let task_type = evidence
        .payload
        .get("task_type")
        .and_then(|v| v.as_str())
        .unwrap_or("unknown");
    let summary = format!(
        "task '{task_type}' rejected with reason '{reason}'. avoid retrying without addressing root cause."
    );
    let priority = match reason {
        "role_mismatch" | "authority_missing" | "expired_credential" => MemoryPriority::High,
        "policy_blocked" | "remote_authz_unavailable" => MemoryPriority::High,
        "requires_approval" => MemoryPriority::Normal,
        _ => MemoryPriority::Normal,
    };
    Some((
        format!("task_rejected_{}", reason),
        summary,
        vec![
            "task_rejected".to_string(),
            format!("reason:{reason}"),
            format!("task_type:{task_type}"),
        ],
        priority,
    ))
}

fn extract_safety_decision_lesson(
    evidence: &DeliveryEvidence,
) -> Option<(String, String, Vec<String>, MemoryPriority)> {
    let decision = evidence.payload.get("decision").and_then(|v| v.as_str())?;
    if !matches!(decision, "accepted" | "allow_low_risk_with_receipt") {
        // 只把"被批准的安全决策"作为正向经验记录；否定决策另有 reject 路径
        return None;
    }
    let command = evidence
        .payload
        .get("command_name")
        .or_else(|| evidence.payload.get("command_type"))
        .and_then(|v| v.as_str())
        .unwrap_or("unknown");
    let summary = format!("command '{command}' was previously accepted under safety policy");
    Some((
        format!("safety_accepted_{}", command),
        summary,
        vec![
            "safety_decision".to_string(),
            "accepted".to_string(),
            format!("command:{command}"),
        ],
        MemoryPriority::Normal,
    ))
}

/// 一条教训的稳定 key：sha256(category + canonical content)。
/// 用前缀 `lesson:` 便于 search_by_key 过滤。
fn compute_lesson_key(category: &str, content_summary: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(category.as_bytes());
    hasher.update(b"\x1f");
    hasher.update(content_summary.as_bytes());
    let digest = hasher.finalize();
    format!("lesson:{}:{:x}", category, &digest[..6].iter().fold(0u64, |acc, b| acc * 256 + *b as u64))
}

fn truncate_payload(payload: &serde_json::Value, max_len: usize) -> String {
    let s = serde_json::to_string(payload).unwrap_or_default();
    if s.len() <= max_len {
        s
    } else {
        format!("{}…", &s[..max_len])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tempfile::TempDir;

    fn make_evidence(
        evidence_type: EvidenceType,
        payload: serde_json::Value,
        offset_hours: i64,
    ) -> DeliveryEvidence {
        let mut e = DeliveryEvidence::new(
            evidence_type,
            "agin-test",
            "0.1.0",
            "test evidence",
            payload,
        );
        e.created_at = Utc::now() - chrono::Duration::hours(offset_hours);
        e
    }

    #[test]
    fn extract_task_rejected_produces_procedural_lesson() {
        let evidence = make_evidence(
            EvidenceType::TaskRejected,
            json!({
                "task_type": "shell.exec",
                "reject_reason": "role_mismatch",
            }),
            1,
        );
        let lesson = extract_lesson(&evidence).expect("rejected task → lesson");
        assert_eq!(lesson.memory_type, MemoryType::Procedural);
        assert!(lesson.content.contains("shell.exec"));
        assert!(lesson.content.contains("role_mismatch"));
        assert!(lesson.tags.contains(&"task_rejected".to_string()));
        assert_eq!(lesson.priority, MemoryPriority::High);
    }

    #[test]
    fn extract_safety_decision_accepted_produces_positive_lesson() {
        let evidence = make_evidence(
            EvidenceType::SafetyDecision,
            json!({
                "decision": "accepted",
                "command_name": "diagnostic",
            }),
            2,
        );
        let lesson = extract_lesson(&evidence).expect("accepted safety → lesson");
        assert!(lesson.content.contains("diagnostic"));
        assert!(lesson.tags.contains(&"safety_decision".to_string()));
        assert!(lesson.tags.contains(&"accepted".to_string()));
    }

    #[test]
    fn extract_safety_decision_rejected_returns_none() {
        let evidence = make_evidence(
            EvidenceType::SafetyDecision,
            json!({
                "decision": "rejected",
                "command_name": "shell.exec",
            }),
            1,
        );
        assert!(extract_lesson(&evidence).is_none());
    }

    #[test]
    fn extract_crash_report_produces_critical_lesson() {
        let evidence = make_evidence(
            EvidenceType::CrashReport,
            json!({"signal": "SIGSEGV", "process": "worker"}),
            0,
        );
        let lesson = extract_lesson(&evidence).unwrap();
        assert_eq!(lesson.priority, MemoryPriority::Critical);
        assert!(lesson.tags.contains(&"crash".to_string()));
    }

    #[test]
    fn extract_install_completed_returns_none() {
        // InstallCompleted 不是教训类 evidence，应跳过
        let evidence = make_evidence(EvidenceType::InstallCompleted, json!({}), 0);
        assert!(extract_lesson(&evidence).is_none());
    }

    #[test]
    fn lesson_key_is_stable_for_same_input() {
        let a = compute_lesson_key("task_rejected", "task 'x' rejected with reason 'r'");
        let b = compute_lesson_key("task_rejected", "task 'x' rejected with reason 'r'");
        assert_eq!(a, b);
        assert!(a.starts_with("lesson:task_rejected:"));
    }

    #[test]
    fn lesson_key_differs_for_different_content() {
        let a = compute_lesson_key("task_rejected", "task 'x' rejected");
        let b = compute_lesson_key("task_rejected", "task 'y' rejected");
        assert_ne!(a, b);
    }

    #[tokio::test]
    async fn consolidate_writes_lessons_and_dedups() {
        let dir = TempDir::new().unwrap();
        let evidence_store = EvidenceStore::new(dir.path().to_path_buf());

        // 写两条相同的 rejected evidence（应产出 1 条教训，第二条去重）
        let e1 = make_evidence(
            EvidenceType::TaskRejected,
            json!({"task_type": "shell.exec", "reject_reason": "role_mismatch"}),
            1,
        );
        let e2 = make_evidence(
            EvidenceType::TaskRejected,
            json!({"task_type": "shell.exec", "reject_reason": "role_mismatch"}),
            2,
        );
        evidence_store.save_evidence(&e1).unwrap();
        evidence_store.save_evidence(&e2).unwrap();

        // 加一条 crash
        let crash = make_evidence(EvidenceType::CrashReport, json!({"sig": "SIGABRT"}), 0);
        evidence_store.save_evidence(&crash).unwrap();

        // 加一条 install_completed（应被忽略）
        let install = make_evidence(EvidenceType::InstallCompleted, json!({}), 0);
        evidence_store.save_evidence(&install).unwrap();

        let mut memory = MemoryManager::new(dir.path().to_path_buf());
        memory.init_profile("agin-test");

        let extractor = LessonExtractor::default();
        let report = extractor.consolidate(&evidence_store, &mut memory).await.unwrap();

        assert_eq!(report.scanned_evidence_count, 4);
        assert_eq!(report.lessons_extracted, 3); // 2 rejected + 1 crash (install 跳过)
        // 第二次 consolidate 应全部去重
        let report2 = extractor.consolidate(&evidence_store, &mut memory).await.unwrap();
        assert_eq!(report2.lessons_written, 0);
        assert!(report2.lessons_deduped >= 1);
    }

    #[tokio::test]
    async fn consolidate_skips_evidence_outside_window() {
        let dir = TempDir::new().unwrap();
        let store = EvidenceStore::new(dir.path().to_path_buf());

        let old = make_evidence(
            EvidenceType::TaskRejected,
            json!({"task_type": "x", "reject_reason": "y"}),
            48, // 48h ago，超出默认 24h 窗口
        );
        store.save_evidence(&old).unwrap();

        let mut memory = MemoryManager::new(dir.path().to_path_buf());
        memory.init_profile("agin-test");

        let extractor = LessonExtractor::default();
        let report = extractor.consolidate(&store, &mut memory).await.unwrap();
        assert_eq!(report.scanned_evidence_count, 0);
        assert_eq!(report.lessons_written, 0);
    }

    #[tokio::test]
    async fn consolidate_respects_max_lessons_per_run() {
        let dir = TempDir::new().unwrap();
        let store = EvidenceStore::new(dir.path().to_path_buf());

        for i in 0..50 {
            let e = make_evidence(
                EvidenceType::TaskRejected,
                json!({"task_type": format!("type_{i}"), "reject_reason": "role_mismatch"}),
                1,
            );
            store.save_evidence(&e).unwrap();
        }

        let mut memory = MemoryManager::new(dir.path().to_path_buf());
        memory.init_profile("agin-test");

        let extractor = LessonExtractor::new(24, 10); // 上限 10
        let report = extractor.consolidate(&store, &mut memory).await.unwrap();
        assert_eq!(report.lessons_extracted, 10);
        assert_eq!(report.lessons_written, 10);
    }
}
