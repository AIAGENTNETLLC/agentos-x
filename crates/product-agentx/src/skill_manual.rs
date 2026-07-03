//! D-9 人工写技能入口：CLI `agentx skill create` → SkillEntity + embedding → pg `skill_embeddings`。
//!
//! 流程：
//! 1. CLI 交互式收集 name/description/steps/functions（[`ManualSkillInput`]）；
//! 2. [`build_skill_entity`] 把输入组装成完整 [`agent_skill::SkillEntity`]（state=Active·
//!    provenance.extraction_method=Manual·metrics 归零·version=1）；
//! 3. [`embed_skill`] 优先用 D-2 [`OnnxEmbeddingProvider`]（真语义向量）·不可用时降级
//!    [`LocalDeterministicEmbedding`]（hash-trick 占位·非语义但可写库）；
//! 4. [`create_manual_skill`] 把 entity_json + embedding 写入 pg `skill_embeddings`（D-6
//!    [`PgMemoryBackend::upsert_skill`]·幂等 ON CONFLICT DO UPDATE）。
//!
//! ## 降级链
//!
//! - **pg 不可用**（DATABASE_URL/AX_DATABASE_URL 未设或连不上）→ 返回 [`ManualSkillError::PgUnavailable`]·
//!   CLI 提示用户先配 pg 或起 embedded PG（`agentx` daemon 启动时自动起）。
//! - **ONNX runtime 不可用**（ORT_DYLIB_PATH 未设 + model.onnx 缺失）→ 降级
//!   [`LocalDeterministicEmbedding`]（hash-trick·非语义但可写库·后续 D-2 就绪后 upsert 覆盖）。
//!
//! ## 不做
//!
//! - 不做交互式 prompt（CLI 层负责 stdin 读取·本模块只接结构化 [`ManualSkillInput`]）；
//! - 不做 capability_registry 注册（CLI 调完 create 后 daemon 下次启动 `load_skill_store_with_pg`
//!   自然 read-through 加载·无需本模块耦合 registry）。

use std::path::Path;

use agent_skill::{
    SkillCategory, SkillEntity, SkillEvolution, SkillExtractionMethod, SkillIndex, SkillMetadata,
    SkillMetrics, SkillProvenance, SkillState, SkillStep,
};
use chrono::Utc;

use crate::embedding::{EmbeddingProvider, LocalDeterministicEmbedding, DEFAULT_EMBEDDING_DIM};
use crate::pg_embedded::PgMemoryBackend;

/// 人工录入一条 skill 的步骤输入（CLI 收集后传入）。
#[derive(Debug, Clone)]
pub struct ManualSkillStepInput {
    /// 步骤描述（人话·如 "搜索客户工单"）。
    pub description: String,
    /// 步骤动作（工具名·如 `office.customerservice.ticket.search`）。
    pub action: String,
    /// 校验条件（如 "返回非空数组"）。
    pub validation: String,
    /// 失败 fallback（可空）。
    pub fallback: Option<String>,
    /// 是否关键步骤（失败即中断）。
    pub critical: bool,
}

/// 人工录入一条 skill 的完整输入。
#[derive(Debug, Clone)]
pub struct ManualSkillInput {
    pub skill_id: String,
    pub agent_id: String,
    pub name: String,
    pub description: String,
    pub steps: Vec<ManualSkillStepInput>,
    /// 适用职能（CLI 传 `Vec<AgentFunction>`·空=通用）。
    pub functions: Vec<crate::agent_function::AgentFunction>,
    /// 触发关键词（用于 keyword 匹配·非语义路径）。
    pub trigger_keywords: Vec<String>,
    /// 场景模式（用于 pattern 匹配）。
    pub scenario_patterns: Vec<String>,
    /// 前置条件（人话·空 vec 无前置）。
    pub preconditions: Vec<String>,
    /// 后置条件（人话·空 vec 无后置）。
    pub postconditions: Vec<String>,
    /// 标签。
    pub tags: Vec<String>,
    /// 创建人（人 principal id·CLI 传 `user:xxx`）。
    pub created_by: String,
}

/// D-9 错误模型。
#[derive(Debug, thiserror::Error)]
pub enum ManualSkillError {
    #[error("skill_id must not be empty")]
    EmptySkillId,
    #[error("name must not be empty")]
    EmptyName,
    #[error("description must not be empty")]
    EmptyDescription,
    #[error("pg unavailable: set DATABASE_URL/AX_DATABASE_URL or start embedded pg (run `agentx` daemon first)")]
    PgUnavailable,
    #[error("pg connect failed: {0}")]
    PgConnect(String),
    #[error("pg schema init failed: {0}")]
    PgSchema(String),
    #[error("pg upsert failed: {0}")]
    PgUpsert(String),
    #[error("embedding failed (both onnx + local): {0}")]
    EmbeddingFailed(String),
    #[error("serialize entity_json failed: {0}")]
    Serialize(String),
}

/// 把 [`ManualSkillInput`] 组装成完整 [`SkillEntity`]。
///
/// 默认值：
/// - `version: 1`（首次创建·后续 patch 在 D-10 晋级时递增）
/// - `category: TaskExecution`（人工录入默认任务执行类·调用方可不关心）
/// - `state: Active`（人工录入即生效·不经 draft 验证·与自提取路径区分）
/// - `provenance.extraction_method: Manual`（标记人工录入·与 Auto/Evolved 区分）
/// - `metrics`: 全零（首次创建·后续 D-10 复用判定时累计）
/// - `evolution.current_version: 1` + 空 patch_history
pub fn build_skill_entity(input: &ManualSkillInput) -> Result<SkillEntity, ManualSkillError> {
    if input.skill_id.trim().is_empty() {
        return Err(ManualSkillError::EmptySkillId);
    }
    if input.name.trim().is_empty() {
        return Err(ManualSkillError::EmptyName);
    }
    if input.description.trim().is_empty() {
        return Err(ManualSkillError::EmptyDescription);
    }

    let now = Utc::now();
    let steps: Vec<SkillStep> = input
        .steps
        .iter()
        .enumerate()
        .map(|(idx, s)| SkillStep {
            step_id: format!("step-{}", idx + 1),
            order: (idx + 1) as u32,
            description: s.description.clone(),
            action: s.action.clone(),
            validation: s.validation.clone(),
            fallback: s.fallback.clone(),
            estimated_time_ms: None,
            critical: s.critical,
        })
        .collect();

    Ok(SkillEntity {
        skill_id: input.skill_id.clone(),
        agent_id: input.agent_id.clone(),
        name: input.name.clone(),
        description: input.description.clone(),
        version: 1,
        category: SkillCategory::TaskExecution,
        steps,
        preconditions: input.preconditions.clone(),
        postconditions: input.postconditions.clone(),
        metrics: SkillMetrics {
            success_rate: 0.0,
            usage_count: 0,
            last_used_at: now,
            avg_execution_time_ms: 0,
            total_executions: 0,
            total_failures: 0,
        },
        provenance: SkillProvenance {
            source_task_ids: Vec::new(),
            extracted_at: now,
            extraction_method: SkillExtractionMethod::Manual,
            parent_skill_id: None,
        },
        evolution: SkillEvolution {
            patch_history: Vec::new(),
            current_version: 1,
            last_evolved_at: now,
            evolution_score: 0.0,
        },
        state: SkillState::Active,
        index: SkillIndex {
            // D-9 不在 entity 内存向量（向量进 pg skill_embeddings.embedding 列·
            // entity_json 只存结构化字段·避免冗余 + 维度漂移）。
            semantic_vector: None,
            trigger_keywords: input.trigger_keywords.clone(),
            scenario_patterns: input.scenario_patterns.clone(),
        },
        metadata: SkillMetadata {
            created_at: now,
            updated_at: now,
            created_by: input.created_by.clone(),
            tags: input.tags.clone(),
        },
    })
}

/// 为 skill 生成 embedding。
///
/// 优先用 D-2 [`OnnxEmbeddingProvider`]（真语义向量·384 维）·不可用时降级
/// [`LocalDeterministicEmbedding`]（hash-trick 占位·非语义但可写库）。
///
/// `home` 是 agentx home 目录（用于定位 `runtime/models/all-MiniLM-L6-v2/`）。
/// embedding 输入 = `name + description`（让相似技能有相近向量·与 D-6 回填路径一致）。
pub fn embed_skill(skill: &SkillEntity, home: &Path) -> Result<Vec<f32>, ManualSkillError> {
    let embed_input = format!("{} {}", skill.name, skill.description);

    // 优先 D-2 OnnxEmbeddingProvider（真语义向量）。
    // model_dir 候选：AGENTX_MINILM_MODEL_DIR env > home/runtime/models/all-MiniLM-L6-v2。
    let model_dir = std::env::var("AGENTX_MINILM_MODEL_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| home.join("runtime/models/all-MiniLM-L6-v2"));

    if model_dir.join("model.onnx").exists() {
        match crate::embedding_onnx::OnnxEmbeddingProvider::new(&model_dir) {
            Ok(provider) => {
                match EmbeddingProvider::embed(&provider, &embed_input) {
                    Ok(v) => {
                        tracing::info!(
                            "[skill-manual] D-2 onnx embedding 生成成功 dim={} skill_id={}",
                            v.len(),
                            skill.skill_id
                        );
                        return Ok(v);
                    }
                    Err(e) => {
                        tracing::warn!(
                            "[skill-manual] D-2 onnx embed 失败·降级 local: {e}"
                        );
                    }
                }
            }
            Err(e) => {
                tracing::debug!(
                    "[skill-manual] D-2 onnx provider 不可用·降级 local: {e}"
                );
            }
        }
    }

    // 降级 LocalDeterministicEmbedding（hash-trick·非语义但可写库）。
    let local = LocalDeterministicEmbedding::default();
    EmbeddingProvider::embed(&local, &embed_input).map_err(|e| {
        ManualSkillError::EmbeddingFailed(format!("local determinstic embed: {e}"))
    })
}

/// D-9 完整入口：构造 SkillEntity → 生成 embedding → 写入 pg。
///
/// 返回 `(skill, embedding_dim)` 供 CLI 打印确认。
///
/// ## 流程
///
/// 1. [`build_skill_entity`] 组装 entity；
/// 2. [`embed_skill`] 生成 embedding（onnx 优先·local 降级）；
/// 3. 连 pg（`DATABASE_URL`/`AX_DATABASE_URL`）→ `ensure_schema` → `upsert_skill`。
///
/// ## 降级
///
/// - pg 未配/连不上 → [`ManualSkillError::PgUnavailable`]（CLI 提示用户起 daemon 或配 env）；
/// - onnx 不可用 → local hash-trick embedding（非语义但可写库·后续 D-2 就绪后 upsert 覆盖）。
pub async fn create_manual_skill(
    input: &ManualSkillInput,
    home: &Path,
) -> Result<(SkillEntity, usize), ManualSkillError> {
    let skill = build_skill_entity(input)?;

    let embedding = embed_skill(&skill, home)?;
    let dim = embedding.len();

    // 连 pg。
    let db_url = std::env::var("DATABASE_URL")
        .ok()
        .or_else(|| std::env::var("AX_DATABASE_URL").ok());
    let url = db_url.ok_or(ManualSkillError::PgUnavailable)?;

    let backend = PgMemoryBackend::connect_external(&url)
        .await
        .map_err(|e| ManualSkillError::PgConnect(e.to_string()))?;

    backend
        .ensure_schema(DEFAULT_EMBEDDING_DIM)
        .await
        .map_err(|e| ManualSkillError::PgSchema(e.to_string()))?;

    // 序列化 entity_json（完整 SkillEntity·D-6 load_all_skills_raw 反序列化回同结构）。
    let entity_json = serde_json::to_string(&skill)
        .map_err(|e| ManualSkillError::Serialize(e.to_string()))?;

    // function 取第一个（pg skill_embeddings.function 是单值列·与 D-6 回填路径一致）。
    let function = input
        .functions
        .first()
        .map(|f| format!("{f:?}"));

    backend
        .upsert_skill(&skill.skill_id, &embedding, function.as_deref(), &entity_json)
        .await
        .map_err(|e| ManualSkillError::PgUpsert(e.to_string()))?;

    tracing::info!(
        "[skill-manual] D-9 人工录入 skill 写入 pg 成功 skill_id={} dim={} function={:?}",
        skill.skill_id,
        dim,
        input.functions
    );

    Ok((skill, dim))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_input() -> ManualSkillInput {
        ManualSkillInput {
            skill_id: "manual-test-001".to_string(),
            agent_id: "agin-test".to_string(),
            name: "客服工单搜索".to_string(),
            description: "按关键词搜索客户工单并返回列表".to_string(),
            steps: vec![
                ManualSkillStepInput {
                    description: "调用工单搜索 API".to_string(),
                    action: "office.customerservice.ticket.search".to_string(),
                    validation: "返回非空数组".to_string(),
                    fallback: Some("提示无工单".to_string()),
                    critical: true,
                },
                ManualSkillStepInput {
                    description: "格式化结果".to_string(),
                    action: "office.customerservice.ticket.format".to_string(),
                    validation: "JSON 格式合法".to_string(),
                    fallback: None,
                    critical: false,
                },
            ],
            functions: vec![crate::agent_function::AgentFunction::CustomerService],
            trigger_keywords: vec!["工单".to_string(), "ticket".to_string()],
            scenario_patterns: vec!["客服搜索".to_string()],
            preconditions: vec![],
            postconditions: vec!["返回工单列表".to_string()],
            tags: vec!["客服".to_string(), "手动".to_string()],
            created_by: "user:test-uuid".to_string(),
        }
    }

    #[test]
    fn d9_build_skill_entity_produces_valid_active_manual_skill() {
        let input = sample_input();
        let skill = build_skill_entity(&input).expect("build_skill_entity should succeed");

        assert_eq!(skill.skill_id, "manual-test-001");
        assert_eq!(skill.agent_id, "agin-test");
        assert_eq!(skill.name, "客服工单搜索");
        assert_eq!(skill.version, 1);
        assert_eq!(skill.category, SkillCategory::TaskExecution);
        assert_eq!(skill.state, SkillState::Active);
        assert_eq!(skill.provenance.extraction_method, SkillExtractionMethod::Manual);
        assert_eq!(skill.steps.len(), 2);
        assert_eq!(skill.steps[0].step_id, "step-1");
        assert_eq!(skill.steps[0].order, 1);
        assert_eq!(skill.steps[0].critical, true);
        assert_eq!(skill.steps[1].step_id, "step-2");
        assert_eq!(skill.steps[1].order, 2);
        assert_eq!(skill.steps[1].critical, false);
        assert_eq!(skill.index.trigger_keywords, vec!["工单", "ticket"]);
        assert_eq!(skill.index.scenario_patterns, vec!["客服搜索"]);
        assert_eq!(skill.metadata.created_by, "user:test-uuid");
        assert_eq!(skill.metadata.tags, vec!["客服", "手动"]);
        // metrics 归零（首次创建）。
        assert_eq!(skill.metrics.usage_count, 0);
        assert_eq!(skill.metrics.total_executions, 0);
        assert_eq!(skill.metrics.success_rate, 0.0);
        // evolution 初始。
        assert_eq!(skill.evolution.current_version, 1);
        assert!(skill.evolution.patch_history.is_empty());
        // entity 内不存向量（向量进 pg 列）。
        assert!(skill.index.semantic_vector.is_none());
    }

    #[test]
    fn d9_build_skill_entity_rejects_empty_fields() {
        let mut input = sample_input();

        input.skill_id = "".to_string();
        assert!(matches!(
            build_skill_entity(&input),
            Err(ManualSkillError::EmptySkillId)
        ));

        input.skill_id = "x".to_string();
        input.name = "".to_string();
        assert!(matches!(
            build_skill_entity(&input),
            Err(ManualSkillError::EmptyName)
        ));

        input.name = "x".to_string();
        input.description = "".to_string();
        assert!(matches!(
            build_skill_entity(&input),
            Err(ManualSkillError::EmptyDescription)
        ));
    }

    #[test]
    fn d9_embed_skill_falls_back_to_local_deterministic_without_onnx() {
        // 没有 ONNX model 目录 → 降级 LocalDeterministicEmbedding。
        // 用 tempdir 作 home（保证 model.onnx 不存在）。
        let tmp = tempfile::tempdir().expect("tempdir");
        std::env::remove_var("AGENTX_MINILM_MODEL_DIR");
        let input = sample_input();
        let skill = build_skill_entity(&input).expect("build");
        let embedding = embed_skill(&skill, tmp.path()).expect("embed should succeed via local");

        assert_eq!(embedding.len(), DEFAULT_EMBEDDING_DIM);
        // L2 normalized → 模 1.0。
        let norm: f32 = embedding.iter().map(|v| v * v).sum::<f32>().sqrt();
        assert!((norm - 1.0).abs() < 0.01, "embedding should be L2 normalized, norm={norm}");
    }

    #[test]
    fn d9_embed_skill_is_deterministic_via_local() {
        // 同 skill 两次 embed（local 路径）→ 同向量（hash 确定性）。
        let tmp = tempfile::tempdir().expect("tempdir");
        std::env::remove_var("AGENTX_MINILM_MODEL_DIR");
        let input = sample_input();
        let skill = build_skill_entity(&input).expect("build");
        let v1 = embed_skill(&skill, tmp.path()).expect("embed 1");
        let v2 = embed_skill(&skill, tmp.path()).expect("embed 2");
        assert_eq!(v1, v2, "local deterministic embedding should be stable");
    }

    #[tokio::test]
    async fn d9_create_manual_skill_returns_pg_unavailable_without_db() {
        // 无 DATABASE_URL/AX_DATABASE_URL → PgUnavailable。
        let saved_db = std::env::var("DATABASE_URL").ok();
        let saved_ax = std::env::var("AX_DATABASE_URL").ok();
        std::env::remove_var("DATABASE_URL");
        std::env::remove_var("AX_DATABASE_URL");

        let tmp = tempfile::tempdir().expect("tempdir");
        let input = sample_input();
        let result = create_manual_skill(&input, tmp.path()).await;

        // 还原 env。
        if let Some(v) = saved_db { std::env::set_var("DATABASE_URL", v); }
        if let Some(v) = saved_ax { std::env::set_var("AX_DATABASE_URL", v); }

        assert!(
            matches!(result, Err(ManualSkillError::PgUnavailable)),
            "without DATABASE_URL should return PgUnavailable, got: {:?}",
            result
        );
    }

    /// DATABASE_URL 设置时跑真实 pg round-trip（graceful skip 无 DB）。
    #[tokio::test]
    async fn d9_create_manual_skill_round_trip_with_pg() {
        let url = match std::env::var("DATABASE_URL") {
            Ok(u) => u,
            Err(_) => {
                eprintln!("[d9_create_manual_skill_round_trip_with_pg] DATABASE_URL not set — skipping");
                return;
            }
        };

        let tmp = tempfile::tempdir().expect("tempdir");
        std::env::remove_var("AGENTX_MINILM_MODEL_DIR");
        let mut input = sample_input();
        // 唯一 skill_id 避免与其它测试冲突。
        input.skill_id = format!("manual-rt-{}", chrono::Utc::now().timestamp());

        let (skill, dim) = create_manual_skill(&input, tmp.path())
            .await
            .expect("create_manual_skill should succeed with pg");

        assert_eq!(skill.skill_id, input.skill_id);
        assert_eq!(dim, DEFAULT_EMBEDDING_DIM);

        // 读回验证。
        let backend = PgMemoryBackend::connect_external(&url)
            .await
            .expect("connect for verify");
        backend.ensure_schema(DEFAULT_EMBEDDING_DIM)
            .await
            .expect("ensure_schema");
        let rows = backend.load_all_skills_raw().await.expect("load_all_skills_raw");
        let found = rows.iter().find(|(id, _, _)| id == &input.skill_id);
        assert!(found.is_some(), "created skill should be in pg");
        let (_, entity_json, function) = found.unwrap();
        let loaded: SkillEntity = serde_json::from_str(entity_json).expect("deserialize entity_json");
        assert_eq!(loaded.name, input.name);
        assert_eq!(loaded.provenance.extraction_method, SkillExtractionMethod::Manual);
        assert_eq!(function.as_deref(), Some("CustomerService"));

        // 清理测试数据。
        let _ = sqlx::query("DELETE FROM skill_embeddings WHERE skill_id = $1")
            .bind(&input.skill_id)
            .execute(backend.pool())
            .await;
    }
}
