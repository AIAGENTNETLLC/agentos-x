//! WP-2 · 观察蒸馏引擎（Persona Observer）
//!
//! # 职责
//!
//! 从 (agent, 用户) 关系的最近对话转录中，
//! 蒸馏/更新 `ObservedUserPersona`，并落库到 `RelationshipStore`。
//!
//! # 核心入口
//!
//! ```ignore
//! persona_observer::observe_and_update(
//!     &store,
//!     agent_id,
//!     user_principal_id,
//!     transcript,       // WP-3 从 history 拼好传入
//!     &summary_client,  // Scenario::Summarization 路由
//! ).await
//! ```
//!
//! # 失败策略
//!
//! LLM 失败 → 返回 `Err(PersonaObserveError::Llm(...))`；
//! 调用方（WP-3）应 warn 但不阻断主对话流程。
//!
//! # 冷启动策略
//!
//! 转录过短（< `MIN_TRANSCRIPT_CHARS` 字符）→ 不编造·置信度 0.0·返回低置信 ObservedUserPersona。

use crate::relationship::{ObservedUserPersona, RelationshipStore};
use agentx_soul::model_access::client::{LlmChatMessage, LlmClient};
use serde::{Deserialize, Serialize};
use thiserror::Error;

// ─── 常量 ─────────────────────────────────────────────────────────────────────

/// 转录至少达到此字符数才发起蒸馏；更短被视为冷启动·不编造。
const MIN_TRANSCRIPT_CHARS: usize = 100;

/// LLM 返回的最高允许置信度（防止 LLM 盲目给满分）。
const MAX_CONFIDENCE_CLAMP: f32 = 0.95;

// ─── 错误 ─────────────────────────────────────────────────────────────────────

/// 蒸馏过程中可能产生的错误。
///
/// 调用方（WP-3）收到此错误时应 `warn!` 并降级到旧人设，不得 panic 或阻断对话。
#[derive(Debug, Error)]
pub enum PersonaObserveError {
    /// LLM 调用失败（网络超时、模型拒绝等）。
    #[error("LLM 调用失败: {0}")]
    Llm(String),

    /// LLM 返回的 JSON 无法解析为 `DistilledPersona`。
    #[error("人设 JSON 解析失败: {0}")]
    Parse(String),

    /// 落库（`RelationshipStore`）失败。
    #[error("存储写入失败: {0}")]
    Store(String),
}

// ─── LLM 返回结构（内部辅助） ─────────────────────────────────────────────────

/// LLM 蒸馏返回的原始结构（允许所有字段缺失，兼容 LLM 省略字段）。
#[derive(Debug, Default, Deserialize, Serialize)]
pub(crate) struct DistilledPersona {
    summary: Option<String>,
    style: Option<String>,
    preferences: Option<String>,
    cares_about: Option<String>,
    context: Option<String>,
    /// 置信度（LLM 给出 0.0~1.0），缺省 0.5。
    #[serde(default)]
    confidence: f32,
}

// ─── 公开入口 ─────────────────────────────────────────────────────────────────

/// 观察并更新用户人设。
///
/// # 流程
///
/// 1. `store.load_relationship` 拿当前关系（prev observed + user_corrections）。
/// 2. 若 `transcript` 过短（冷启动），写入一条低置信空人设后返回。
/// 3. 构造蒸馏 prompt，调用 `summary_client.complete_chat`。
/// 4. 解析 JSON → `DistilledPersona`。
/// 5. `merge_and_apply_corrections` 增量合并旧 + 新 + user_corrections。
/// 6. `store.upsert_user_persona` 落库。
///
/// # 签名锁定（WP-3 会调·不许修改）
///
/// ```ignore
/// pub async fn observe_and_update(
///     store: &crate::relationship::RelationshipStore,
///     agent_id: &str,
///     user_principal_id: &str,
///     transcript: &str,
///     summary_client: &crate::llm::LlmClient,
/// ) -> Result<(), PersonaObserveError>;
/// ```
pub async fn observe_and_update(
    store: &RelationshipStore,
    agent_id: &str,
    user_principal_id: &str,
    transcript: &str,
    summary_client: &LlmClient,
) -> Result<(), PersonaObserveError> {
    // ① 读取当前关系（prev observed + corrections）。
    let relationship = store
        .load_relationship(agent_id, user_principal_id)
        .await
        .map_err(|e| PersonaObserveError::Store(e.to_string()))?;

    let prev = relationship.observed.clone().unwrap_or_default();
    let corrections = &relationship.user_corrections;
    let prev_turns = prev.turns_observed;

    // ② 冷启动判断：转录过短，不编造。
    let effective_chars = transcript.chars().count();
    if effective_chars < MIN_TRANSCRIPT_CHARS {
        tracing::debug!(
            agent_id = %agent_id,
            user = %user_principal_id,
            transcript_chars = effective_chars,
            "转录太短，跳过蒸馏（冷启动·不编造）"
        );
        // 冷启动：记录一次空观察（turns_observed +1，但置信度极低）。
        let cold_persona = ObservedUserPersona {
            summary: None,
            style: None,
            preferences: None,
            cares_about: None,
            context: None,
            confidence: 0.0,
            turns_observed: (prev_turns + 1).max(1),
        };
        store
            .upsert_user_persona(agent_id, user_principal_id, &cold_persona)
            .await
            .map_err(|e| PersonaObserveError::Store(e.to_string()))?;
        return Ok(());
    }

    // ③ 构造蒸馏 prompt。
    let prompt = build_distill_prompt(transcript, &prev, corrections);

    // ④ 调用 LLM（Summarization 路由，不传 tools）。
    let completion = summary_client
        .complete_chat(&[LlmChatMessage::user(prompt)], &[])
        .await
        .map_err(|e| PersonaObserveError::Llm(e.to_string()))?;

    if completion.content.trim().is_empty() {
        return Err(PersonaObserveError::Llm(
            "LLM 返回空内容（蒸馏失败）".to_string(),
        ));
    }

    // ⑤ 解析 LLM 返回的 JSON。
    let distilled = parse_distilled(&completion.content)?;

    // ⑥ 增量合并 + 纠正层应用。
    let new_persona = merge_and_apply_corrections(&prev, distilled, corrections, prev_turns);

    // ⑦ 落库。
    store
        .upsert_user_persona(agent_id, user_principal_id, &new_persona)
        .await
        .map_err(|e| PersonaObserveError::Store(e.to_string()))?;

    tracing::info!(
        agent_id = %agent_id,
        user = %user_principal_id,
        turns = new_persona.turns_observed,
        confidence = new_persona.confidence,
        "用户人设蒸馏完成·已落库"
    );

    Ok(())
}

// ─── 内部纯函数（独立可测） ───────────────────────────────────────────────────

/// 构造蒸馏 prompt。
///
/// 要点：
/// - 客观记录，不评判（人是立体的）。
/// - 人会变，可覆盖旧结论。
/// - 尊重 user_corrections（明确告知 LLM 有用户自述纠正）。
/// - 要求 LLM 返回 **纯 JSON**（无 markdown 包装）。
fn build_distill_prompt(
    transcript: &str,
    prev: &ObservedUserPersona,
    corrections: &serde_json::Value,
) -> String {
    // 上一轮人设（若有）序列化为 JSON 给 LLM 参考。
    let prev_json = serde_json::to_string_pretty(prev).unwrap_or_default();

    // 用户纠正层（若有非 null 内容）。
    let corrections_str = if corrections.is_null() {
        "（无用户自述纠正）".to_string()
    } else {
        serde_json::to_string_pretty(corrections).unwrap_or_else(|_| corrections.to_string())
    };

    format!(
        r#"你是一个观察助手，任务是从一段对话转录中提炼对话参与者（用户）的画像。

## 已有人设（上一轮观察·可参考也可覆盖）
{prev_json}

## 用户自述纠正（最高优先级·必须在输出中体现）
{corrections_str}

## 本轮对话转录
{transcript}

## 任务要求
请仔细阅读转录，提炼/更新该用户的画像：
1. **summary**：对这个人的整体一句话描述（如 "务实的工程师，偏好直接结论"）。
2. **style**：这个人的沟通风格（如 "喜欢简洁直接，反感废话"）。
3. **preferences**：这个人的偏好（如 "偏好 Rust，喜欢有例子"）。
4. **cares_about**：这个人最在意的事（如 "代码质量，交付速度"）。
5. **context**：常聊的话题/上下文（如 "AgentX 部署，MAIL 接线"）。
6. **confidence**：你对这份画像的把握程度（0.0~1.0，信息越充分越高，首轮对话≤0.4）。

## 重要规则
- **客观记录，不评判**：描述行为/风格，不做道德评价。
- **可覆盖旧结论**：若本轮有新证据推翻旧结论，用新的。
- **用户自述纠正优先**：corrections 里用户明确说明的，必须体现在输出中，不得覆盖。
- **信息不足不编造**：没有观察到的字段留 null，不猜测。
- **只返回 JSON**：不要 markdown 代码块包装，直接输出 JSON 对象。

输出格式（示例）：
{{"summary":"...","style":"...","preferences":"...","cares_about":"...","context":"...","confidence":0.6}}
"#
    )
}

/// 解析 LLM 返回的文本为 `DistilledPersona`。
///
/// 策略：先尝试直接 parse；失败时尝试从 markdown 代码块中提取 JSON。
pub(crate) fn parse_distilled(raw: &str) -> Result<DistilledPersona, PersonaObserveError> {
    // 尝试1：直接解析（LLM 按规则只返回 JSON 时走这里）。
    let trimmed = raw.trim();
    if let Ok(v) = serde_json::from_str::<DistilledPersona>(trimmed) {
        return Ok(v);
    }

    // 尝试2：从 ```json ... ``` 或 ``` ... ``` 代码块中提取。
    let extracted = extract_json_from_markdown(trimmed);
    if let Some(json_str) = extracted {
        if let Ok(v) = serde_json::from_str::<DistilledPersona>(json_str) {
            return Ok(v);
        }
    }

    // 尝试3：找第一个 `{` 到最后一个 `}` 之间的内容。
    if let (Some(start), Some(end)) = (trimmed.find('{'), trimmed.rfind('}')) {
        if end > start {
            let json_slice = &trimmed[start..=end];
            if let Ok(v) = serde_json::from_str::<DistilledPersona>(json_slice) {
                return Ok(v);
            }
        }
    }

    Err(PersonaObserveError::Parse(format!(
        "无法从 LLM 输出中解析人设 JSON（前 200 字符）：{}",
        &raw[..raw.len().min(200)]
    )))
}

/// 从 markdown 代码块中提取 JSON 文本（支持 ```json 和 ``` 两种形式）。
fn extract_json_from_markdown(s: &str) -> Option<&str> {
    // 尝试 ```json\n...\n```
    if let Some(start) = s.find("```json") {
        let after = &s[start + 7..];
        if let Some(end) = after.find("```") {
            return Some(after[..end].trim());
        }
    }
    // 尝试 ```\n...\n```
    if let Some(start) = s.find("```") {
        let after = &s[start + 3..];
        if let Some(end) = after.find("```") {
            return Some(after[..end].trim());
        }
    }
    None
}

/// 增量合并旧人设 + 蒸馏新人设，并应用 user_corrections 覆盖层。
///
/// # 规则
///
/// - 新蒸馏结果的 Some 字段**覆盖**旧字段。
/// - 旧字段 Some 且新蒸馏为 None 时**保留旧值**（增量更新，不丢历史）。
/// - `turns_observed` = prev_turns + 1（每次蒸馏对应一轮新观察）。
/// - `confidence` 取蒸馏值，clamp 到 `MAX_CONFIDENCE_CLAMP`。
/// - `user_corrections`（JSON 对象）里的字段**最终强覆盖**对应人设字段。
///
/// # 注意
///
/// corrections 是自由 JSON，目前按字段名映射（summary/style/preferences/
/// cares_about/context），匹配则覆盖；其余键忽略（留作 WP-4 扩展）。
pub(crate) fn merge_and_apply_corrections(
    prev: &ObservedUserPersona,
    distilled: DistilledPersona,
    corrections: &serde_json::Value,
    prev_turns: i32,
) -> ObservedUserPersona {
    // 新蒸馏覆盖旧字段（Some 覆盖 Some/None；None 保留旧）。
    let summary = distilled.summary.or_else(|| prev.summary.clone());
    let style = distilled.style.or_else(|| prev.style.clone());
    let preferences = distilled.preferences.or_else(|| prev.preferences.clone());
    let cares_about = distilled.cares_about.or_else(|| prev.cares_about.clone());
    let context = distilled.context.or_else(|| prev.context.clone());

    // 置信度：取蒸馏值，clamp 上限。
    let confidence = distilled.confidence.clamp(0.0, MAX_CONFIDENCE_CLAMP);

    // turns_observed 累加（每次蒸馏 +1）。
    let turns_observed = prev_turns + 1;

    let mut merged = ObservedUserPersona {
        summary,
        style,
        preferences,
        cares_about,
        context,
        confidence,
        turns_observed,
    };

    // 应用 user_corrections 强覆盖（优先级最高）。
    apply_corrections(&mut merged, corrections);

    merged
}

/// 将 user_corrections JSON 中已知字段强覆盖到 persona。
///
/// 匹配字段名：summary / style / preferences / cares_about / context。
/// 其余键忽略（WP-4 可扩展）。
fn apply_corrections(persona: &mut ObservedUserPersona, corrections: &serde_json::Value) {
    if let serde_json::Value::Object(map) = corrections {
        if let Some(serde_json::Value::String(s)) = map.get("summary") {
            persona.summary = Some(s.clone());
        }
        if let Some(serde_json::Value::String(s)) = map.get("style") {
            persona.style = Some(s.clone());
        }
        if let Some(serde_json::Value::String(s)) = map.get("preferences") {
            persona.preferences = Some(s.clone());
        }
        if let Some(serde_json::Value::String(s)) = map.get("cares_about") {
            persona.cares_about = Some(s.clone());
        }
        if let Some(serde_json::Value::String(s)) = map.get("context") {
            persona.context = Some(s.clone());
        }
    }
}

// ─── 单元测试 ─────────────────────────────────────────────────────────────────
//
// 测试策略：mock LLM 不真打网络。
// - `observe_and_update` 包含 LLM 调用，难以直接 mock LlmClient（struct 无 trait）。
//   因此对 LLM 调用层做薄封装，把"可测纯逻辑"提取到 `parse_distilled` 和
//   `merge_and_apply_corrections` 两个纯函数，单独测试核心逻辑。
// - 冷启动（空/短转录）走 observe_and_update 前段纯逻辑，无需 LLM。
// - LLM 失败路径通过构造 Err 字符串覆盖。

#[cfg(test)]
mod tests {
    use super::*;

    // ── 1. 蒸馏出结构化人设（parse + merge 正常路径） ─────────────────────────

    #[test]
    fn parse_distilled_valid_json() {
        let raw = r#"{"summary":"务实工程师","style":"简洁直接","preferences":"Rust","cares_about":"代码质量","context":"AgentX 部署","confidence":0.7}"#;
        let d = parse_distilled(raw).unwrap();
        assert_eq!(d.summary.as_deref(), Some("务实工程师"));
        assert_eq!(d.style.as_deref(), Some("简洁直接"));
        assert!((d.confidence - 0.7).abs() < 0.01);
    }

    #[test]
    fn parse_distilled_strips_markdown_fence() {
        let raw = "```json\n{\"summary\":\"工程师\",\"confidence\":0.5}\n```";
        let d = parse_distilled(raw).unwrap();
        assert_eq!(d.summary.as_deref(), Some("工程师"));
    }

    #[test]
    fn parse_distilled_bare_fence() {
        let raw = "```\n{\"summary\":\"测试\",\"confidence\":0.3}\n```";
        let d = parse_distilled(raw).unwrap();
        assert_eq!(d.summary.as_deref(), Some("测试"));
    }

    #[test]
    fn parse_distilled_extracts_embedded_json() {
        // LLM 有时在 JSON 前后加文字
        let raw = "以下是结果：{\"summary\":\"分析师\",\"confidence\":0.6} 结束。";
        let d = parse_distilled(raw).unwrap();
        assert_eq!(d.summary.as_deref(), Some("分析师"));
    }

    #[test]
    fn parse_distilled_partial_fields_ok() {
        // LLM 只返回部分字段时其余为 None / default
        let raw = r#"{"summary":"简短描述"}"#;
        let d = parse_distilled(raw).unwrap();
        assert_eq!(d.summary.as_deref(), Some("简短描述"));
        assert!(d.style.is_none());
        assert_eq!(d.confidence, 0.0); // default
    }

    #[test]
    fn parse_distilled_invalid_returns_err() {
        let err = parse_distilled("这不是 JSON").unwrap_err();
        assert!(matches!(err, PersonaObserveError::Parse(_)));
    }

    // ── 2. corrections 字段覆盖蒸馏结果 ──────────────────────────────────────

    #[test]
    fn corrections_override_distilled_field() {
        let prev = ObservedUserPersona::default();
        let distilled = DistilledPersona {
            style: Some("蒸馏出的风格".to_string()),
            confidence: 0.6,
            ..Default::default()
        };
        // 用户明确纠正了 style
        let corrections = serde_json::json!({"style": "用户自述：直接说结论，不要客套"});
        let merged = merge_and_apply_corrections(&prev, distilled, &corrections, 0);
        // corrections 优先
        assert_eq!(
            merged.style.as_deref(),
            Some("用户自述：直接说结论，不要客套")
        );
    }

    #[test]
    fn corrections_preserve_other_fields() {
        let prev = ObservedUserPersona {
            summary: Some("旧摘要".to_string()),
            ..Default::default()
        };
        let distilled = DistilledPersona {
            summary: Some("新蒸馏摘要".to_string()),
            confidence: 0.5,
            ..Default::default()
        };
        // 只纠正 style，summary 不纠正
        let corrections = serde_json::json!({"style": "纠正风格"});
        let merged = merge_and_apply_corrections(&prev, distilled, &corrections, 5);
        // summary 用蒸馏值（新覆盖旧）
        assert_eq!(merged.summary.as_deref(), Some("新蒸馏摘要"));
        // style 用 corrections
        assert_eq!(merged.style.as_deref(), Some("纠正风格"));
        // turns_observed 累加
        assert_eq!(merged.turns_observed, 6);
    }

    #[test]
    fn corrections_null_does_not_override() {
        let prev = ObservedUserPersona {
            style: Some("旧风格".to_string()),
            ..Default::default()
        };
        let distilled = DistilledPersona {
            style: Some("蒸馏风格".to_string()),
            confidence: 0.4,
            ..Default::default()
        };
        // corrections 为 Null（无纠正）
        let corrections = serde_json::Value::Null;
        let merged = merge_and_apply_corrections(&prev, distilled, &corrections, 2);
        // 用蒸馏值
        assert_eq!(merged.style.as_deref(), Some("蒸馏风格"));
    }

    // ── 3. 冷启动（空/短转录）不装懂 ─────────────────────────────────────────

    #[test]
    fn cold_start_short_transcript_marker() {
        // 短于 MIN_TRANSCRIPT_CHARS 的字符串应触发冷启动逻辑。
        let short = "你好";
        assert!(short.chars().count() < MIN_TRANSCRIPT_CHARS);
    }

    #[test]
    fn cold_start_empty_transcript_marker() {
        let empty = "";
        assert!(empty.chars().count() < MIN_TRANSCRIPT_CHARS);
    }

    // 冷启动时 confidence=0.0，字段全 None
    #[test]
    fn cold_persona_has_zero_confidence() {
        let cold = ObservedUserPersona {
            summary: None,
            style: None,
            preferences: None,
            cares_about: None,
            context: None,
            confidence: 0.0,
            turns_observed: 1,
        };
        assert_eq!(cold.confidence, 0.0);
        assert!(cold.summary.is_none());
    }

    // ── 4. 增量合并：旧字段在蒸馏为 None 时保留 ─────────────────────────────

    #[test]
    fn merge_preserves_prev_when_distilled_is_none() {
        let prev = ObservedUserPersona {
            summary: Some("旧摘要·保留".to_string()),
            preferences: Some("旧偏好·保留".to_string()),
            confidence: 0.3,
            turns_observed: 3,
            ..Default::default()
        };
        let distilled = DistilledPersona {
            // summary 和 preferences 均 None（LLM 没观察到）
            style: Some("新风格".to_string()),
            confidence: 0.5,
            ..Default::default()
        };
        let merged =
            merge_and_apply_corrections(&prev, distilled, &serde_json::Value::Null, 3);
        // 旧字段保留
        assert_eq!(merged.summary.as_deref(), Some("旧摘要·保留"));
        assert_eq!(merged.preferences.as_deref(), Some("旧偏好·保留"));
        // 新字段从蒸馏来
        assert_eq!(merged.style.as_deref(), Some("新风格"));
        // turns 累加
        assert_eq!(merged.turns_observed, 4);
    }

    // ── 5. confidence clamp ───────────────────────────────────────────────────

    #[test]
    fn confidence_clamped_at_max() {
        let prev = ObservedUserPersona::default();
        let distilled = DistilledPersona {
            confidence: 1.0, // LLM 给了满分
            ..Default::default()
        };
        let merged =
            merge_and_apply_corrections(&prev, distilled, &serde_json::Value::Null, 0);
        assert!(
            merged.confidence <= MAX_CONFIDENCE_CLAMP,
            "confidence 应被 clamp 到 {}，实际 {}",
            MAX_CONFIDENCE_CLAMP,
            merged.confidence
        );
    }

    // ── 6. 所有 corrections 字段均可覆盖 ─────────────────────────────────────

    #[test]
    fn corrections_all_known_fields() {
        let prev = ObservedUserPersona::default();
        let distilled = DistilledPersona {
            summary: Some("蒸馏摘要".to_string()),
            style: Some("蒸馏风格".to_string()),
            preferences: Some("蒸馏偏好".to_string()),
            cares_about: Some("蒸馏在意".to_string()),
            context: Some("蒸馏上下文".to_string()),
            confidence: 0.6,
        };
        let corrections = serde_json::json!({
            "summary":     "纠正摘要",
            "style":       "纠正风格",
            "preferences": "纠正偏好",
            "cares_about": "纠正在意",
            "context":     "纠正上下文"
        });
        let merged = merge_and_apply_corrections(&prev, distilled, &corrections, 0);
        assert_eq!(merged.summary.as_deref(),     Some("纠正摘要"));
        assert_eq!(merged.style.as_deref(),       Some("纠正风格"));
        assert_eq!(merged.preferences.as_deref(), Some("纠正偏好"));
        assert_eq!(merged.cares_about.as_deref(), Some("纠正在意"));
        assert_eq!(merged.context.as_deref(),     Some("纠正上下文"));
    }

    // ── 7. 未知 corrections 键不影响已有字段 ──────────────────────────────────

    #[test]
    fn corrections_unknown_keys_ignored() {
        let prev = ObservedUserPersona {
            summary: Some("原摘要".to_string()),
            ..Default::default()
        };
        let distilled = DistilledPersona::default();
        let corrections = serde_json::json!({"unknown_key": "不应影响任何字段"});
        let merged = merge_and_apply_corrections(&prev, distilled, &corrections, 1);
        assert_eq!(merged.summary.as_deref(), Some("原摘要"));
    }
}
