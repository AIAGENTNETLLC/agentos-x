//! T-MEM-1：纠偏自动记忆固化（Wave 7 · 协作闭环）。
//!
//! 让人类纠偏被自动提取为偏好规则，写入 persona 记忆。
//!
//! ## 设计
//! - 不修改 `persona.rs` 核心逻辑（保持稳定）
//! - 提供 `PreferenceStore` 管理偏好规则
//! - 4 个 API：record_correction / extract_preference / list_preferences / apply_preferences
//! - 偏好规则可被 LLM 增强提取（从"颜色再暖一点"提取为结构化规则）
//! - 与 T-PROJ-1 联动：从 projection_manager 的 HumanFeedback 提取偏好
//!
//! ## 安全
//! - 偏好规则按 user_id 隔离
//! - confidence < 0.5 的规则不自动应用
//! - apply_preferences 只调整 plan 的 params·不删除步骤

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

/// 偏好规则错误。
#[derive(Debug, thiserror::Error)]
pub enum PreferenceError {
    #[error("storage dir not available")]
    StorageDirNotAvailable,
    #[error("invalid user id")]
    InvalidUserId,
    #[error("invalid rule id `{0}`")]
    InvalidRuleId(String),
    #[error("preference rule `{0}` not found")]
    NotFound(String),
    #[error("io error: {0}")]
    Io(String),
    #[error("serialize error: {0}")]
    Serialize(String),
    #[error("deserialize error: {0}")]
    Deserialize(String),
}

/// 偏好规则。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreferenceRule {
    pub id: String,
    pub user_id: String,
    /// 规则文本（如"此用户偏好暖色调"）。
    pub rule: String,
    /// 来源纠偏（原始反馈文本）。
    pub source_correction: String,
    /// 置信度（0.0-1.0·低于 0.5 不自动应用）。
    pub confidence: f32,
    pub created_at: u64,
    pub applied_count: u32,
    /// 关联的任务上下文（可选）。
    pub context_tags: Vec<String>,
    /// 规则类别（如"visual" / "code_style" / "workflow"）。
    pub category: String,
}

/// 纠偏反馈（简化版·对应 projection_manager 的 HumanFeedback）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CorrectionFeedback {
    pub decision: String, // approve/reject/modify
    pub comment: Option<String>,
    pub modifications: Vec<String>,
    pub task_id: String,
    pub step_id: Option<String>,
}

/// 任务上下文。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskContext {
    pub task_id: String,
    pub goal: String,
    pub current_step: Option<String>,
    pub params: serde_json::Value,
}

// ─── 校验 ────────────────────────────────────────────────────────────────────

fn validate_user_id(user_id: &str) -> Result<(), PreferenceError> {
    if user_id.is_empty() {
        return Err(PreferenceError::InvalidUserId);
    }
    Ok(())
}

fn validate_rule_id(id: &str) -> Result<(), PreferenceError> {
    if id.is_empty() || id.len() > 128 {
        return Err(PreferenceError::InvalidRuleId(id.to_string()));
    }
    let valid = id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    if !valid {
        return Err(PreferenceError::InvalidRuleId(id.to_string()));
    }
    Ok(())
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn generate_rule_id(counter: u64) -> String {
    format!("pref_{}_{}", unix_now(), counter)
}

// ─── 偏好提取（规则式） ──────────────────────────────────────────────────────

/// 从纠偏反馈中提取偏好规则。
///
/// 规则式提取：
/// - "太" + 形容词 → 偏好相反方向
/// - "不要" / "别" → 禁止类规则
/// - "希望" / "想要" / "prefer" → 偏好类规则
/// - "always" / "总是" → 强规则
pub fn extract_preference(
    user_id: &str,
    correction: &CorrectionFeedback,
    _context: &TaskContext,
    counter: u64,
) -> Option<PreferenceRule> {
    let comment = correction.comment.as_deref().unwrap_or("");
    if comment.is_empty() && correction.modifications.is_empty() {
        return None;
    }

    let raw_text = if !comment.is_empty() {
        comment.to_string()
    } else {
        correction.modifications.join("; ")
    };

    let lower = raw_text.to_lowercase();

    // 分类 + 提取
    let (rule, category, confidence) = if lower.contains("颜色") || lower.contains("color") {
        (extract_color_preference(&raw_text), "visual", 0.8)
    } else if lower.contains("格式") || lower.contains("format") || lower.contains("markdown") {
        (extract_format_preference(&raw_text), "format", 0.75)
    } else if lower.contains("代码") || lower.contains("code") {
        (extract_code_style_preference(&raw_text), "code_style", 0.75)
    } else if lower.contains("速度") || lower.contains("快") || lower.contains("slow") || lower.contains("fast") {
        (extract_speed_preference(&raw_text), "performance", 0.7)
    } else if lower.contains("不要") || lower.contains("别") || lower.contains("don't") || lower.contains("do not") {
        (format!("禁止：{}", raw_text), "constraint", 0.85)
    } else if lower.contains("希望") || lower.contains("想要") || lower.contains("prefer") || lower.contains("want") {
        (format!("偏好：{}", raw_text), "preference", 0.8)
    } else if lower.contains("总是") || lower.contains("always") {
        (format!("强规则：{}", raw_text), "constraint", 0.9)
    } else {
        // 通用提取
        (format!("偏好：{}", raw_text), "general", 0.6)
    };

    let context_tags = vec![correction.task_id.clone()];

    Some(PreferenceRule {
        id: generate_rule_id(counter),
        user_id: user_id.to_string(),
        rule,
        source_correction: raw_text,
        confidence,
        created_at: unix_now(),
        applied_count: 0,
        context_tags,
        category: category.to_string(),
    })
}

fn extract_color_preference(text: &str) -> String {
    let lower = text.to_lowercase();
    if lower.contains("暖") {
        format!("此用户偏好暖色调（来源：{text}）")
    } else if lower.contains("冷") {
        format!("此用户偏好冷色调（来源：{text}）")
    } else if lower.contains("深") {
        format!("此用户偏好深色系（来源：{text}）")
    } else if lower.contains("浅") {
        format!("此用户偏好浅色系（来源：{text}）")
    } else {
        format!("此用户对颜色有偏好：{text}")
    }
}

fn extract_format_preference(text: &str) -> String {
    let lower = text.to_lowercase();
    if lower.contains("json") {
        format!("此用户偏好 JSON 格式输出（来源：{text}）")
    } else if lower.contains("markdown") || lower.contains("md") {
        format!("此用户偏好 Markdown 格式输出（来源：{text}）")
    } else if lower.contains("表格") || lower.contains("table") {
        format!("此用户偏好表格形式展示（来源：{text}）")
    } else {
        format!("此用户对格式有偏好：{text}")
    }
}

fn extract_code_style_preference(text: &str) -> String {
    let lower = text.to_lowercase();
    if lower.contains("注释") || lower.contains("comment") {
        format!("此用户偏好代码含详细注释（来源：{text}）")
    } else if lower.contains("简洁") || lower.contains("concise") {
        format!("此用户偏好简洁代码风格（来源：{text}）")
    } else if lower.contains("类型") || lower.contains("type") {
        format!("此用户偏好显式类型标注（来源：{text}）")
    } else {
        format!("此用户对代码风格有偏好：{text}")
    }
}

fn extract_speed_preference(text: &str) -> String {
    let lower = text.to_lowercase();
    if lower.contains("快") || lower.contains("fast") {
        format!("此用户偏好快速响应（来源：{text}）")
    } else {
        format!("此用户对速度有偏好：{text}")
    }
}

// ══════════════════════════════════════════════════════════════════════════════
// PreferenceStore
// ══════════════════════════════════════════════════════════════════════════════

/// 偏好规则存储：`<storage_dir>/persona/preferences.json`
#[derive(Debug, Clone, Serialize, Deserialize)]
struct PreferenceStoreData {
    rules: Vec<PreferenceRule>,
    counter: u64,
}

impl Default for PreferenceStoreData {
    fn default() -> Self {
        Self {
            rules: Vec::new(),
            counter: 0,
        }
    }
}

pub struct PreferenceStore {
    path: PathBuf,
    data: PreferenceStoreData,
}

impl PreferenceStore {
    /// 打开偏好存储：`<storage_dir>/persona/preferences.json`
    pub fn open(storage_dir: PathBuf) -> Self {
        let path = storage_dir.join("persona").join("preferences.json");
        let data = std::fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str::<PreferenceStoreData>(&raw).ok())
            .unwrap_or_default();
        Self { path, data }
    }

    fn save(&self) -> Result<(), PreferenceError> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| PreferenceError::Io(e.to_string()))?;
        }
        let serialized = serde_json::to_string_pretty(&self.data)
            .map_err(|e| PreferenceError::Serialize(e.to_string()))?;
        std::fs::write(&self.path, serialized.as_bytes())
            .map_err(|e| PreferenceError::Io(e.to_string()))
    }

    /// 记录纠偏反馈 → 提取偏好规则 → 存储。
    ///
    /// 返回提取的偏好规则（如果成功提取）。
    pub fn record_correction(
        &mut self,
        user_id: &str,
        correction: &CorrectionFeedback,
        context: &TaskContext,
    ) -> Result<Option<PreferenceRule>, PreferenceError> {
        validate_user_id(user_id)?;
        self.data.counter += 1;
        let rule = extract_preference(user_id, correction, context, self.data.counter);
        if let Some(ref r) = rule {
            self.data.rules.push(r.clone());
            self.save()?;
        }
        Ok(rule)
    }

    /// 手动添加偏好规则。
    pub fn add_rule(&mut self, rule: PreferenceRule) -> Result<(), PreferenceError> {
        tracing::info!(rule_id = %rule.id, user_id = %rule.user_id, "add_rule: adding");
        validate_rule_id(&rule.id)?;
        validate_user_id(&rule.user_id)?;
        self.data.rules.push(rule);
        let result = self.save();
        match &result {
            Ok(()) => tracing::info!("add_rule: ok"),
            Err(e) => tracing::warn!(error = %e, "add_rule: failed"),
        }
        result
    }

    /// 列出用户的所有偏好规则（按 confidence 降序）。
    pub fn list_preferences(&self, user_id: &str) -> Vec<&PreferenceRule> {
        tracing::debug!(user_id = %user_id, "list_preferences: querying");
        let mut rules: Vec<&PreferenceRule> = self
            .data
            .rules
            .iter()
            .filter(|r| r.user_id == user_id)
            .collect();
        rules.sort_by(|a, b| b.confidence.partial_cmp(&a.confidence).unwrap_or(std::cmp::Ordering::Equal));
        tracing::debug!(user_id = %user_id, count = rules.len(), "list_preferences: ok");
        rules
    }

    /// 列出所有用户的全部偏好规则（按 confidence 降序）。
    pub fn list_all_preferences(&self) -> Vec<&PreferenceRule> {
        tracing::debug!("list_all_preferences: querying");
        let mut rules: Vec<&PreferenceRule> = self.data.rules.iter().collect();
        rules.sort_by(|a, b| b.confidence.partial_cmp(&a.confidence).unwrap_or(std::cmp::Ordering::Equal));
        tracing::debug!(count = rules.len(), "list_all_preferences: ok");
        rules
    }

    /// 列出可应用的偏好规则（confidence >= 阈值）。
    pub fn list_applicable(&self, user_id: &str, min_confidence: f32) -> Vec<&PreferenceRule> {
        tracing::debug!(user_id = %user_id, min_confidence = min_confidence, "list_applicable: querying");
        let result: Vec<&PreferenceRule> = self.list_preferences(user_id)
            .into_iter()
            .filter(|r| r.confidence >= min_confidence)
            .collect();
        tracing::debug!(user_id = %user_id, count = result.len(), "list_applicable: ok");
        result
    }

    /// 获取偏好规则。
    pub fn get_rule(&self, rule_id: &str) -> Option<&PreferenceRule> {
        tracing::info!(rule_id = %rule_id, "get_rule: querying");
        let result = self.data.rules.iter().find(|r| r.id == rule_id);
        tracing::info!(rule_id = %rule_id, found = result.is_some(), "get_rule: done");
        result
    }

    /// 删除偏好规则。
    pub fn delete_rule(&mut self, rule_id: &str) -> Result<bool, PreferenceError> {
        tracing::info!(rule_id = %rule_id, "delete_rule: deleting");
        let before = self.data.rules.len();
        self.data.rules.retain(|r| r.id != rule_id);
        let deleted = self.data.rules.len() < before;
        if deleted {
            let result = self.save();
            match &result {
                Ok(()) => tracing::info!(rule_id = %rule_id, deleted = true, "delete_rule: ok"),
                Err(e) => tracing::warn!(error = %e, "delete_rule: failed"),
            }
            result.map(|_| true)
        } else {
            tracing::info!(rule_id = %rule_id, deleted = false, "delete_rule: not found");
            Ok(false)
        }
    }

    /// 标记规则已应用（applied_count + 1）。
    pub fn mark_applied(&mut self, rule_id: &str) -> Result<(), PreferenceError> {
        let rule = self
            .data
            .rules
            .iter_mut()
            .find(|r| r.id == rule_id)
            .ok_or_else(|| PreferenceError::NotFound(rule_id.to_string()))?;
        rule.applied_count += 1;
        self.save()
    }

    /// 将偏好规则应用到 plan 的 params（简化版）。
    ///
    /// 把偏好规则作为 `user_preferences` 字段注入 params。
    pub fn apply_preferences(
        &self,
        user_id: &str,
        params: &mut serde_json::Value,
        min_confidence: f32,
    ) -> Result<usize, PreferenceError> {
        let rules = self.list_applicable(user_id, min_confidence);
        if rules.is_empty() {
            return Ok(0);
        }

        let prefs: Vec<serde_json::Value> = rules
            .iter()
            .map(|r| {
                serde_json::json!({
                    "rule": r.rule,
                    "category": r.category,
                    "confidence": r.confidence,
                })
            })
            .collect();

        if let Some(obj) = params.as_object_mut() {
            obj.insert("user_preferences".to_string(), serde_json::Value::Array(prefs));
        } else if params.is_null() {
            *params = serde_json::json!({ "user_preferences": prefs });
        }
        // 如果 params 不是 object 也不是 null，不改

        Ok(rules.len())
    }

    /// 统计。
    pub fn count(&self) -> usize {
        self.data.rules.len()
    }

    /// 按用户统计。
    pub fn count_for_user(&self, user_id: &str) -> usize {
        self.data.rules.iter().filter(|r| r.user_id == user_id).count()
    }

    /// 按类别查询。
    pub fn query_by_category(&self, user_id: &str, category: &str) -> Vec<&PreferenceRule> {
        self.data
            .rules
            .iter()
            .filter(|r| r.user_id == user_id && r.category == category)
            .collect()
    }
}

// ══════════════════════════════════════════════════════════════════════════════
// 单元测试
// ══════════════════════════════════════════════════════════════════════════════

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn make_correction(comment: &str, task_id: &str) -> CorrectionFeedback {
        CorrectionFeedback {
            decision: "modify".to_string(),
            comment: Some(comment.to_string()),
            modifications: vec![],
            task_id: task_id.to_string(),
            step_id: None,
        }
    }

    fn make_context(task_id: &str, goal: &str) -> TaskContext {
        TaskContext {
            task_id: task_id.to_string(),
            goal: goal.to_string(),
            current_step: None,
            params: json!({}),
        }
    }

    fn store() -> (PreferenceStore, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        (PreferenceStore::open(dir.path().to_path_buf()), dir)
    }

    // ─── 校验 ─────────────────────────────────────────────────────────────────

    #[test]
    fn validate_user_id_rejects_empty() {
        assert!(validate_user_id("").is_err());
        assert!(validate_user_id("user-1").is_ok());
    }

    #[test]
    fn validate_rule_id_rejects_invalid() {
        assert!(validate_rule_id("").is_err());
        assert!(validate_rule_id("rule with space").is_err());
        assert!(validate_rule_id("rule/1").is_err());
        assert!(validate_rule_id("pref_1").is_ok());
        assert!(validate_rule_id("pref-1").is_ok());
    }

    #[test]
    fn rule_id_has_prefix() {
        let id = generate_rule_id(1);
        assert!(id.starts_with("pref_"));
        assert!(id.contains("_1"));
    }

    // ─── extract_preference ───────────────────────────────────────────────────

    #[test]
    fn extract_color_preference_warm() {
        let correction = make_correction("颜色太冷了，要暖一点", "task-1");
        let context = make_context("task-1", "design");
        let rule = extract_preference("user-1", &correction, &context, 1).unwrap();
        assert!(rule.rule.contains("暖色调"));
        assert_eq!(rule.category, "visual");
        assert!(rule.confidence >= 0.7);
    }

    #[test]
    fn extract_color_preference_cool() {
        let correction = make_correction("太暖了，冷色调更好", "task-1");
        let context = make_context("task-1", "design");
        let rule = extract_preference("user-1", &correction, &context, 1).unwrap();
        assert!(rule.rule.contains("冷色调"));
    }

    #[test]
    fn extract_format_preference_json() {
        let correction = make_correction("输出格式用 JSON", "task-1");
        let context = make_context("task-1", "api");
        let rule = extract_preference("user-1", &correction, &context, 1).unwrap();
        assert!(rule.rule.contains("JSON"));
        assert_eq!(rule.category, "format");
    }

    #[test]
    fn extract_format_preference_markdown() {
        let correction = make_correction("给我 markdown 格式", "task-1");
        let context = make_context("task-1", "doc");
        let rule = extract_preference("user-1", &correction, &context, 1).unwrap();
        assert!(rule.rule.contains("Markdown"));
    }

    #[test]
    fn extract_code_style_preference() {
        let correction = make_correction("代码注释多写点", "task-1");
        let context = make_context("task-1", "coding");
        let rule = extract_preference("user-1", &correction, &context, 1).unwrap();
        assert!(rule.rule.contains("注释"));
        assert_eq!(rule.category, "code_style");
    }

    #[test]
    fn extract_constraint_from_dont() {
        let correction = make_correction("不要用全局变量", "task-1");
        let context = make_context("task-1", "coding");
        let rule = extract_preference("user-1", &correction, &context, 1).unwrap();
        assert!(rule.rule.contains("禁止"));
        assert_eq!(rule.category, "constraint");
        assert!(rule.confidence >= 0.8);
    }

    #[test]
    fn extract_strong_rule_from_always() {
        let correction = make_correction("总是先检查空指针", "task-1");
        let context = make_context("task-1", "coding");
        let rule = extract_preference("user-1", &correction, &context, 1).unwrap();
        assert!(rule.rule.contains("强规则"));
        assert!(rule.confidence >= 0.9);
    }

    #[test]
    fn extract_general_preference() {
        let correction = make_correction("报告写长一点", "task-1");
        let context = make_context("task-1", "writing");
        let rule = extract_preference("user-1", &correction, &context, 1).unwrap();
        assert!(rule.rule.contains("偏好"));
        assert_eq!(rule.category, "general");
    }

    #[test]
    fn extract_returns_none_for_empty() {
        let correction = CorrectionFeedback {
            decision: "approve".to_string(),
            comment: None,
            modifications: vec![],
            task_id: "t1".to_string(),
            step_id: None,
        };
        let context = make_context("t1", "g");
        assert!(extract_preference("u1", &correction, &context, 1).is_none());
    }

    #[test]
    fn extract_uses_modifications_when_no_comment() {
        let correction = CorrectionFeedback {
            decision: "modify".to_string(),
            comment: None,
            modifications: vec!["颜色用暖色".to_string()],
            task_id: "t1".to_string(),
            step_id: None,
        };
        let context = make_context("t1", "g");
        let rule = extract_preference("u1", &correction, &context, 1).unwrap();
        assert!(rule.rule.contains("暖色调"));
    }

    // ─── PreferenceStore ──────────────────────────────────────────────────────

    #[test]
    fn record_correction_stores_rule() {
        let (mut store, _d) = store();
        let correction = make_correction("颜色暖一点", "task-1");
        let context = make_context("task-1", "design");

        let rule = store.record_correction("user-1", &correction, &context).unwrap();
        assert!(rule.is_some());
        assert_eq!(store.count(), 1);
        assert_eq!(store.count_for_user("user-1"), 1);
    }

    #[test]
    fn record_correction_empty_comment_stores_none() {
        let (mut store, _d) = store();
        let correction = CorrectionFeedback {
            decision: "approve".to_string(),
            comment: None,
            modifications: vec![],
            task_id: "t1".to_string(),
            step_id: None,
        };
        let context = make_context("t1", "g");
        let rule = store.record_correction("user-1", &correction, &context).unwrap();
        assert!(rule.is_none());
        assert_eq!(store.count(), 0);
    }

    #[test]
    fn list_preferences_sorted_by_confidence() {
        let (mut store, _d) = store();

        // 添加不同 confidence 的规则
        let mut rule1 = PreferenceRule {
            id: "pref_low".to_string(),
            user_id: "u1".to_string(),
            rule: "low confidence".to_string(),
            source_correction: "test".to_string(),
            confidence: 0.3,
            created_at: 0,
            applied_count: 0,
            context_tags: vec![],
            category: "general".to_string(),
        };

        let mut rule2 = rule1.clone();
        rule2.id = "pref_high".to_string();
        rule2.confidence = 0.9;

        let mut rule3 = rule1.clone();
        rule3.id = "pref_mid".to_string();
        rule3.confidence = 0.6;

        store.add_rule(rule1).unwrap();
        store.add_rule(rule2).unwrap();
        store.add_rule(rule3).unwrap();

        let rules = store.list_preferences("u1");
        assert_eq!(rules.len(), 3);
        // 按置信度降序
        assert_eq!(rules[0].id, "pref_high");
        assert_eq!(rules[1].id, "pref_mid");
        assert_eq!(rules[2].id, "pref_low");
    }

    #[test]
    fn list_applicable_filters_by_confidence() {
        let (mut store, _d) = store();
        let mut rule = PreferenceRule {
            id: "r1".to_string(),
            user_id: "u1".to_string(),
            rule: "test".to_string(),
            source_correction: "test".to_string(),
            confidence: 0.3,
            created_at: 0,
            applied_count: 0,
            context_tags: vec![],
            category: "general".to_string(),
        };
        store.add_rule(rule.clone()).unwrap();

        rule.id = "r2".to_string();
        rule.confidence = 0.8;
        store.add_rule(rule).unwrap();

        let applicable = store.list_applicable("u1", 0.5);
        assert_eq!(applicable.len(), 1);
        assert_eq!(applicable[0].id, "r2");
    }

    #[test]
    fn list_preferences_isolated_by_user() {
        let (mut store, _d) = store();
        let correction1 = make_correction("颜色暖一点", "t1");
        let correction2 = make_correction("格式用 JSON", "t2");
        let ctx1 = make_context("t1", "g");
        let ctx2 = make_context("t2", "g");

        store.record_correction("user-A", &correction1, &ctx1).unwrap();
        store.record_correction("user-B", &correction2, &ctx2).unwrap();

        assert_eq!(store.count_for_user("user-A"), 1);
        assert_eq!(store.count_for_user("user-B"), 1);
        assert_eq!(store.list_preferences("user-A").len(), 1);
        assert_eq!(store.list_preferences("user-B").len(), 1);
    }

    #[test]
    fn delete_rule_removes_it() {
        let (mut store, _d) = store();
        let correction = make_correction("颜色暖一点", "t1");
        let ctx = make_context("t1", "g");
        let rule = store.record_correction("u1", &correction, &ctx).unwrap().unwrap();

        assert!(store.delete_rule(&rule.id).unwrap());
        assert!(!store.delete_rule(&rule.id).unwrap());
        assert_eq!(store.count(), 0);
    }

    #[test]
    fn mark_applied_increments_count() {
        let (mut store, _d) = store();
        let correction = make_correction("颜色暖一点", "t1");
        let ctx = make_context("t1", "g");
        let rule = store.record_correction("u1", &correction, &ctx).unwrap().unwrap();

        assert_eq!(rule.applied_count, 0);
        store.mark_applied(&rule.id).unwrap();
        store.mark_applied(&rule.id).unwrap();

        let updated = store.get_rule(&rule.id).unwrap();
        assert_eq!(updated.applied_count, 2);
    }

    #[test]
    fn mark_applied_nonexistent_fails() {
        let (mut store, _d) = store();
        assert!(store.mark_applied("nonexistent").is_err());
    }

    // ─── apply_preferences ────────────────────────────────────────────────────

    #[test]
    fn apply_preferences_injects_into_params() {
        let (mut store, _d) = store();
        let correction = make_correction("颜色暖一点", "t1");
        let ctx = make_context("t1", "g");
        store.record_correction("u1", &correction, &ctx).unwrap();

        let mut params = json!({"task": "design"});
        let count = store.apply_preferences("u1", &mut params, 0.5).unwrap();

        assert_eq!(count, 1);
        assert!(params.get("user_preferences").is_some());
        let prefs = params["user_preferences"].as_array().unwrap();
        assert_eq!(prefs.len(), 1);
        assert!(prefs[0]["rule"].as_str().unwrap().contains("暖色调"));
    }

    #[test]
    fn apply_preferences_with_null_params() {
        let (mut store, _d) = store();
        let correction = make_correction("格式用 JSON", "t1");
        let ctx = make_context("t1", "g");
        store.record_correction("u1", &correction, &ctx).unwrap();

        let mut params = serde_json::Value::Null;
        let count = store.apply_preferences("u1", &mut params, 0.5).unwrap();
        assert_eq!(count, 1);
        assert!(params.is_object());
    }

    #[test]
    fn apply_preferences_no_rules_returns_zero() {
        let (store, _d) = store();
        let mut params = json!({});
        let count = store.apply_preferences("u1", &mut params, 0.5).unwrap();
        assert_eq!(count, 0);
        assert!(params.get("user_preferences").is_none());
    }

    #[test]
    fn apply_preferences_respects_confidence_threshold() {
        let (mut store, _d) = store();
        let mut rule = PreferenceRule {
            id: "r1".to_string(),
            user_id: "u1".to_string(),
            rule: "test".to_string(),
            source_correction: "test".to_string(),
            confidence: 0.4,
            created_at: 0,
            applied_count: 0,
            context_tags: vec![],
            category: "general".to_string(),
        };
        store.add_rule(rule.clone()).unwrap();

        rule.id = "r2".to_string();
        rule.confidence = 0.8;
        store.add_rule(rule).unwrap();

        let mut params = json!({});
        // 阈值 0.5 → 只有 r2 满足
        let count = store.apply_preferences("u1", &mut params, 0.5).unwrap();
        assert_eq!(count, 1);
    }

    // ─── query_by_category ────────────────────────────────────────────────────

    #[test]
    fn query_by_category_filters() {
        let (mut store, _d) = store();

        let mut correction1 = make_correction("颜色暖一点", "t1");
        correction1.comment = Some("颜色暖一点".to_string());
        let ctx1 = make_context("t1", "g");
        store.record_correction("u1", &correction1, &ctx1).unwrap();

        let mut correction2 = make_correction("格式用 JSON", "t2");
        correction2.comment = Some("格式用 JSON".to_string());
        let ctx2 = make_context("t2", "g");
        store.record_correction("u1", &correction2, &ctx2).unwrap();

        let visual = store.query_by_category("u1", "visual");
        assert_eq!(visual.len(), 1);
        assert!(visual[0].rule.contains("暖色调"));

        let format = store.query_by_category("u1", "format");
        assert_eq!(format.len(), 1);
        assert!(format[0].rule.contains("JSON"));
    }

    // ─── 持久化 ───────────────────────────────────────────────────────────────

    #[test]
    fn persists_across_reopen() {
        let dir = tempfile::tempdir().unwrap();

        let rule_id = {
            let mut store = PreferenceStore::open(dir.path().to_path_buf());
            let correction = make_correction("颜色暖一点", "t1");
            let ctx = make_context("t1", "g");
            let rule = store.record_correction("u1", &correction, &ctx).unwrap().unwrap();
            rule.id
        };

        let store2 = PreferenceStore::open(dir.path().to_path_buf());
        assert_eq!(store2.count(), 1);
        assert!(store2.get_rule(&rule_id).is_some());
        let rules = store2.list_preferences("u1");
        assert_eq!(rules.len(), 1);
        assert!(rules[0].rule.contains("暖色调"));
    }

    #[test]
    fn empty_store_returns_empty_list() {
        let (store, _d) = store();
        assert!(store.list_preferences("u1").is_empty());
        assert_eq!(store.count(), 0);
    }

    // ─── 端到端 ───────────────────────────────────────────────────────────────

    #[test]
    fn end_to_end_correction_to_preference_to_application() {
        let (mut store, _d) = store();

        // 1. 记录纠偏
        let correction = make_correction("颜色太冷了，要暖一点", "task-1");
        let ctx = make_context("task-1", "design page");
        let rule = store.record_correction("user-1", &correction, &ctx).unwrap().unwrap();

        assert!(rule.confidence >= 0.5);
        assert_eq!(rule.category, "visual");

        // 2. 再次纠偏
        let correction2 = make_correction("格式用 markdown", "task-2");
        let ctx2 = make_context("task-2", "write doc");
        store.record_correction("user-1", &correction2, &ctx2).unwrap();

        // 3. 列出偏好
        let prefs = store.list_preferences("user-1");
        assert_eq!(prefs.len(), 2);

        // 4. 应用到新任务 params
        let mut new_params = json!({"task": "new design"});
        let applied = store.apply_preferences("user-1", &mut new_params, 0.5).unwrap();
        assert_eq!(applied, 2);
        assert!(new_params.get("user_preferences").is_some());

        // 5. 标记已应用
        store.mark_applied(&rule.id).unwrap();
        let updated = store.get_rule(&rule.id).unwrap();
        assert_eq!(updated.applied_count, 1);
    }

    #[test]
    fn multiple_users_isolated() {
        let (mut store, _d) = store();

        for i in 0..3 {
            let correction = make_correction(&format!("颜色暖一点 v{i}"), &format!("task-{i}"));
            let ctx = make_context(&format!("task-{i}"), "design");
            store.record_correction("user-A", &correction, &ctx).unwrap();
        }

        for i in 0..2 {
            let correction = make_correction(&format!("格式用 JSON v{i}"), &format!("task-{}", i));
            let ctx = make_context(&format!("task-{i}"), "api");
            store.record_correction("user-B", &correction, &ctx).unwrap();
        }

        assert_eq!(store.count_for_user("user-A"), 3);
        assert_eq!(store.count_for_user("user-B"), 2);

        let a_prefs = store.list_preferences("user-A");
        assert!(a_prefs.iter().all(|r| r.category == "visual"));

        let b_prefs = store.list_preferences("user-B");
        assert!(b_prefs.iter().all(|r| r.category == "format"));
    }
}
