//! WP-1 · 用户人设 + 关系记忆存储（PG·advisory-lock 幂等建表）。
//!
//! # 模型
//!
//! - `ObservedUserPersona`：agent 对某个真实用户的观察记录（蒸馏自对话历史，WP-2 负责写入）。
//! - `Relationship`：一条 (agent_id, user_principal_id) 关系记录，含 observed 人设 + 用户纠正层。
//!
//! # PG 表
//!
//! `agent_user_persona`（主键 agent_id + user_principal_id）：
//! - `observed_persona jsonb`：`ObservedUserPersona` 序列化存储。
//! - `user_corrections jsonb`：用户纠正覆盖层（WP-4 persona.correct 写入，WP-2 蒸馏时尊重）。
//! - `turns_observed int`：该关系历史中已观察的累计对话轮数（辅助冷启动判断）。
//! - `updated_at timestamptz`。
//!
//! # 建表方式
//!
//! 与 context.rs `ensure_schema` 范式一致：advisory lock + `CREATE TABLE IF NOT EXISTS`，
//! 幂等·无需 sqlx migrate 框架·进程启动时调用一次。
//!
//! # WP-2/WP-3 接口说明（供下游 WP 直接使用）
//!
//! ```text
//! // WP-2 蒸馏引擎调用：
//! store.upsert_user_persona(agent_id, user_principal_id, observed_persona).await?;
//!
//! // WP-3 注入时调用：
//! let rel = store.load_relationship(agent_id, user_principal_id).await?;
//! // rel.observed 存在 → 注入用户人设；None → "还不了解这个用户"
//!
//! // WP-4 用户纠正调用：
//! store.set_user_correction(agent_id, user_principal_id, correction_json).await?;
//! ```

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use std::sync::Arc;
use thiserror::Error;

// ─── 错误 ─────────────────────────────────────────────────────────────────────

#[derive(Debug, Error)]
pub enum RelationshipError {
    #[error("database error: {0}")]
    Db(#[from] sqlx::Error),
    #[error("schema initialization failed: {0}")]
    Schema(String),
    #[error("serialization error: {0}")]
    Serialization(#[from] serde_json::Error),
}

// ─── ObservedUserPersona ──────────────────────────────────────────────────────

/// Agent 对某个真实用户的观察人设（由 WP-2 蒸馏引擎写入）。
///
/// 所有字段均为 Option，便于增量更新（WP-2 只更新有变化的字段）。
/// 存储为 jsonb，反序列化时缺字段自动为 None。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ObservedUserPersona {
    /// 对这个人的整体一句话描述（如 "务实的工程师，偏好直接结论"）。
    pub summary: Option<String>,

    /// 这个人的沟通风格（如 "喜欢简洁直接，反感废话，有时用中英混杂"）。
    pub style: Option<String>,

    /// 这个人的偏好（如 "偏好 Rust 实现，喜欢有例子的解释"）。
    pub preferences: Option<String>,

    /// 这个人在意的事（如 "代码质量，交付速度，架构一致性"）。
    pub cares_about: Option<String>,

    /// 常聊的话题 / 上下文（如 "AgentX 部署，EOS 产品边界，MAIL 接线"）。
    pub context: Option<String>,

    /// agent 对该人设的置信度（0.0~1.0）；轮数越多置信越高。
    #[serde(default)]
    pub confidence: f32,

    /// 该人设基于的累计对话轮数（辅助冷启动和蒸馏触发）。
    #[serde(default)]
    pub turns_observed: i32,
}

// ─── Relationship ─────────────────────────────────────────────────────────────

/// 一条 (agent_id, user_principal_id) 关系记录。
///
/// `observed` 为 `None` 表示冷启动（从未蒸馏过），WP-3 注入时应明示"尚不了解这个用户"。
#[derive(Debug, Clone)]
pub struct Relationship {
    /// Agent ID（对应 `AgentXConfig.agent_id`）。
    pub agent_id: String,

    /// 用户的 principal_id（格式 `user:<uuid>` 或 `human:<uuid>`）。
    pub user_principal_id: String,

    /// Agent 对该用户的观察人设。`None` = 冷启动·尚无观察。
    pub observed: Option<ObservedUserPersona>,

    /// 用户纠正覆盖层（用户通过 `persona.correct` 指令写入，WP-2 蒸馏时优先尊重）。
    /// `null` JSON = 无纠正。
    pub user_corrections: serde_json::Value,

    /// 最后更新时间。
    pub updated_at: Option<DateTime<Utc>>,
}

impl Relationship {
    /// 构造一个冷启动空关系（无观察记录）。
    pub fn cold_start(agent_id: impl Into<String>, user_principal_id: impl Into<String>) -> Self {
        Self {
            agent_id: agent_id.into(),
            user_principal_id: user_principal_id.into(),
            observed: None,
            user_corrections: serde_json::Value::Null,
            updated_at: None,
        }
    }
}

// ─── RelationshipStore ────────────────────────────────────────────────────────

/// 用户人设 + 关系记忆的 PG 存储后端。
///
/// 通过 `new(pool)` 构造；调用前先用 `ensure_schema()` 幂等建表。
/// 建议复用 `ConversationContext::shared_pool_from_env()` 返回的共享连接池。
pub struct RelationshipStore {
    pool: PgPool,
}

impl RelationshipStore {
    /// 从已有 `Arc<PgPool>` 构造（复用共享池·零新连接开销）。
    pub fn new(pool: Arc<PgPool>) -> Self {
        Self {
            pool: (*pool).clone(),
        }
    }

    /// 直接从 `PgPool` 构造（测试 / 独立初始化场景）。
    pub fn from_pool(pool: PgPool) -> Self {
        Self { pool }
    }

    // ─── Schema ──────────────────────────────────────────────────────────────

    /// 幂等建表：`agent_user_persona`。
    ///
    /// advisory lock key = `0x61677875_73657200` ("agxuuser\0")，
    /// 与 context.rs 的 `0x61677874_63747800` 不同 key，互不干扰。
    pub async fn ensure_schema(&self) -> Result<(), RelationshipError> {
        const LOCK_KEY: i64 = 0x61677875_73657200_u64 as i64;

        sqlx::query("SELECT pg_advisory_lock($1)")
            .bind(LOCK_KEY)
            .execute(&self.pool)
            .await
            .map_err(|e| RelationshipError::Schema(format!("pg_advisory_lock: {e}")))?;

        let result = self.ensure_schema_inner().await;

        let _ = sqlx::query("SELECT pg_advisory_unlock($1)")
            .bind(LOCK_KEY)
            .execute(&self.pool)
            .await;

        result
    }

    async fn ensure_schema_inner(&self) -> Result<(), RelationshipError> {
        // 主表：按 (agent_id, user_principal_id) 主键存关系记录。
        sqlx::query(
            r#"
            CREATE TABLE IF NOT EXISTS agent_user_persona (
                agent_id           TEXT        NOT NULL,
                user_principal_id  TEXT        NOT NULL,
                observed_persona   JSONB,
                user_corrections   JSONB       NOT NULL DEFAULT 'null'::jsonb,
                turns_observed     INT         NOT NULL DEFAULT 0,
                updated_at         TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                PRIMARY KEY (agent_id, user_principal_id)
            )
            "#,
        )
        .execute(&self.pool)
        .await
        .map_err(|e| RelationshipError::Schema(format!("CREATE TABLE agent_user_persona: {e}")))?;

        // 按 agent_id 查询的普通索引（列出某 agent 对应的所有用户）。
        sqlx::query(
            "CREATE INDEX IF NOT EXISTS idx_agent_user_persona_agent_id \
             ON agent_user_persona (agent_id)",
        )
        .execute(&self.pool)
        .await
        .map_err(|e| {
            RelationshipError::Schema(format!(
                "CREATE INDEX idx_agent_user_persona_agent_id: {e}"
            ))
        })?;

        Ok(())
    }

    // ─── 读取 ─────────────────────────────────────────────────────────────────

    /// 加载 (agent_id, user_principal_id) 关系。
    ///
    /// - 行不存在 → 返回冷启动空 `Relationship`（`observed = None`），**不报错**。
    /// - DB 错误 → 返回 `Err(RelationshipError::Db(...))`。
    ///
    /// # WP-3 使用方式
    /// ```ignore
    /// let rel = store.load_relationship(agent_id, user_id).await?;
    /// match rel.observed {
    ///     Some(p) => inject_user_persona(&p),
    ///     None    => inject_cold_start_notice(), // "还不了解这个用户"
    /// }
    /// ```
    pub async fn load_relationship(
        &self,
        agent_id: &str,
        user_principal_id: &str,
    ) -> Result<Relationship, RelationshipError> {
        let row: Option<(
            Option<serde_json::Value>, // observed_persona jsonb
            serde_json::Value,         // user_corrections jsonb
            i32,                       // turns_observed
            DateTime<Utc>,             // updated_at
        )> = sqlx::query_as(
            r#"
            SELECT observed_persona, user_corrections, turns_observed, updated_at
            FROM agent_user_persona
            WHERE agent_id = $1 AND user_principal_id = $2
            "#,
        )
        .bind(agent_id)
        .bind(user_principal_id)
        .fetch_optional(&self.pool)
        .await?;

        match row {
            None => {
                // 冷启动：行不存在，返回空关系。
                Ok(Relationship::cold_start(agent_id, user_principal_id))
            }
            Some((observed_json, corrections, turns, updated)) => {
                let observed = match observed_json {
                    None => None,
                    Some(v) if v.is_null() => None,
                    Some(v) => {
                        // 反序列化失败记 warn 后降级为 None（不阻断对话）。
                        match serde_json::from_value::<ObservedUserPersona>(v) {
                            Ok(p) => Some(ObservedUserPersona {
                                turns_observed: turns, // 用 DB 列的值（更权威）
                                ..p
                            }),
                            Err(e) => {
                                tracing::warn!(
                                    agent_id = %agent_id,
                                    user = %user_principal_id,
                                    error = %e,
                                    "observed_persona 反序列化失败，降级为冷启动"
                                );
                                None
                            }
                        }
                    }
                };

                Ok(Relationship {
                    agent_id: agent_id.to_string(),
                    user_principal_id: user_principal_id.to_string(),
                    observed,
                    user_corrections: corrections,
                    updated_at: Some(updated),
                })
            }
        }
    }

    // ─── 写入 ─────────────────────────────────────────────────────────────────

    /// Upsert 用户观察人设。
    ///
    /// 按 (agent_id, user_principal_id) 主键 upsert：
    /// - 行不存在 → INSERT。
    /// - 行存在 → 更新 `observed_persona`、`turns_observed`、`updated_at`；
    ///   **不覆盖 `user_corrections`**（用户纠正由 `set_user_correction` 独立管理）。
    ///
    /// # WP-2 使用方式
    /// ```ignore
    /// store.upsert_user_persona(agent_id, user_id, distilled_persona).await?;
    /// ```
    pub async fn upsert_user_persona(
        &self,
        agent_id: &str,
        user_principal_id: &str,
        persona: &ObservedUserPersona,
    ) -> Result<(), RelationshipError> {
        let persona_json = serde_json::to_value(persona)?;
        let turns = persona.turns_observed;

        sqlx::query(
            r#"
            INSERT INTO agent_user_persona
                (agent_id, user_principal_id, observed_persona, turns_observed, updated_at)
            VALUES ($1, $2, $3, $4, NOW())
            ON CONFLICT (agent_id, user_principal_id) DO UPDATE
                SET observed_persona = EXCLUDED.observed_persona,
                    turns_observed   = EXCLUDED.turns_observed,
                    updated_at       = NOW()
            "#,
        )
        .bind(agent_id)
        .bind(user_principal_id)
        .bind(persona_json)
        .bind(turns)
        .execute(&self.pool)
        .await?;

        Ok(())
    }

    /// 写入用户纠正覆盖层（WP-4 `persona.correct` 工具调用入口）。
    ///
    /// 按 (agent_id, user_principal_id) upsert：
    /// - 行不存在 → INSERT（`observed_persona` 为 NULL，冷启动状态）。
    /// - 行存在 → 更新 `user_corrections` + `updated_at`；**不动 `observed_persona`**。
    ///
    /// # WP-2 蒸馏时务必读取并尊重 user_corrections
    /// ```ignore
    /// let rel = store.load_relationship(agent_id, user_id).await?;
    /// // rel.user_corrections 若非 Null → 蒸馏结果必须与其兼容
    /// ```
    pub async fn set_user_correction(
        &self,
        agent_id: &str,
        user_principal_id: &str,
        correction: serde_json::Value,
    ) -> Result<(), RelationshipError> {
        sqlx::query(
            r#"
            INSERT INTO agent_user_persona
                (agent_id, user_principal_id, user_corrections, updated_at)
            VALUES ($1, $2, $3, NOW())
            ON CONFLICT (agent_id, user_principal_id) DO UPDATE
                SET user_corrections = EXCLUDED.user_corrections,
                    updated_at       = NOW()
            "#,
        )
        .bind(agent_id)
        .bind(user_principal_id)
        .bind(correction)
        .execute(&self.pool)
        .await?;

        Ok(())
    }
}

// ─── PG 集成测试（DATABASE_URL 未设则 graceful skip）─────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::postgres::PgPoolOptions;

    /// 辅助：连接 PG（失败则返回 None 触发 skip）。
    async fn connect_for_test() -> Option<RelationshipStore> {
        let url = std::env::var("DATABASE_URL").ok()?;
        let pool = PgPoolOptions::new()
            .max_connections(3)
            .connect(&url)
            .await
            .ok()?;
        let store = RelationshipStore::from_pool(pool);
        store.ensure_schema().await.ok()?;
        Some(store)
    }

    /// 建表幂等：ensure_schema 调两次不报错。
    #[tokio::test]
    async fn integration_schema_idempotent() {
        let Some(store) = connect_for_test().await else {
            eprintln!("[relationship] DATABASE_URL not set — skip");
            return;
        };
        store
            .ensure_schema()
            .await
            .expect("second ensure_schema should not fail");
    }

    /// 冷启动：load_relationship 在行不存在时返回空 Relationship（observed=None）。
    #[tokio::test]
    async fn integration_cold_start_returns_empty() {
        let Some(store) = connect_for_test().await else {
            eprintln!("[relationship] DATABASE_URL not set — skip");
            return;
        };

        let agent_id = format!("test-agent-{}", uuid::Uuid::new_v4());
        let user_id = format!("user:{}", uuid::Uuid::new_v4());

        let rel = store
            .load_relationship(&agent_id, &user_id)
            .await
            .expect("load_relationship should not error on missing row");

        assert!(
            rel.observed.is_none(),
            "冷启动时 observed 应为 None，实际有值"
        );
        assert_eq!(rel.agent_id, agent_id);
        assert_eq!(rel.user_principal_id, user_id);
    }

    /// upsert + load 往返验证：写入观察人设后能正确读回。
    #[tokio::test]
    async fn integration_upsert_load_roundtrip() {
        let Some(store) = connect_for_test().await else {
            eprintln!("[relationship] DATABASE_URL not set — skip");
            return;
        };

        let agent_id = format!("test-agent-{}", uuid::Uuid::new_v4());
        let user_id = format!("user:{}", uuid::Uuid::new_v4());

        let persona = ObservedUserPersona {
            summary: Some("务实的工程师".to_string()),
            style: Some("简洁直接".to_string()),
            preferences: Some("喜欢 Rust".to_string()),
            cares_about: Some("代码质量".to_string()),
            context: Some("AgentX 部署".to_string()),
            confidence: 0.75,
            turns_observed: 10,
        };

        store
            .upsert_user_persona(&agent_id, &user_id, &persona)
            .await
            .expect("upsert_user_persona failed");

        let rel = store
            .load_relationship(&agent_id, &user_id)
            .await
            .expect("load_relationship failed");

        let obs = rel.observed.expect("观察人设应存在");
        assert_eq!(obs.summary.as_deref(), Some("务实的工程师"));
        assert_eq!(obs.style.as_deref(), Some("简洁直接"));
        assert_eq!(obs.turns_observed, 10);
        assert!((obs.confidence - 0.75).abs() < 0.01);

        // 清理
        sqlx::query(
            "DELETE FROM agent_user_persona WHERE agent_id = $1 AND user_principal_id = $2",
        )
        .bind(&agent_id)
        .bind(&user_id)
        .execute(&store.pool)
        .await
        .unwrap();
    }

    /// 两个不同用户隔离：agent 对 user_a 的人设不会污染 user_b。
    #[tokio::test]
    async fn integration_user_isolation() {
        let Some(store) = connect_for_test().await else {
            eprintln!("[relationship] DATABASE_URL not set — skip");
            return;
        };

        let agent_id = format!("test-agent-{}", uuid::Uuid::new_v4());
        let user_a = format!("user:{}", uuid::Uuid::new_v4());
        let user_b = format!("user:{}", uuid::Uuid::new_v4());

        let persona_a = ObservedUserPersona {
            summary: Some("用户 A：激进风格".to_string()),
            turns_observed: 5,
            ..Default::default()
        };

        store
            .upsert_user_persona(&agent_id, &user_a, &persona_a)
            .await
            .unwrap();

        // user_b 未写入 → 冷启动
        let rel_b = store
            .load_relationship(&agent_id, &user_b)
            .await
            .unwrap();
        assert!(rel_b.observed.is_none(), "user_b 应为冷启动状态");

        // user_a 读回正确
        let rel_a = store
            .load_relationship(&agent_id, &user_a)
            .await
            .unwrap();
        let obs_a = rel_a.observed.unwrap();
        assert_eq!(obs_a.summary.as_deref(), Some("用户 A：激进风格"));

        // 清理
        sqlx::query("DELETE FROM agent_user_persona WHERE agent_id = $1")
            .bind(&agent_id)
            .execute(&store.pool)
            .await
            .unwrap();
    }

    /// 用户纠正写入：set_user_correction 后 load 能读到纠正内容。
    #[tokio::test]
    async fn integration_user_correction_persists() {
        let Some(store) = connect_for_test().await else {
            eprintln!("[relationship] DATABASE_URL not set — skip");
            return;
        };

        let agent_id = format!("test-agent-{}", uuid::Uuid::new_v4());
        let user_id = format!("user:{}", uuid::Uuid::new_v4());

        let correction = serde_json::json!({
            "style": "不要称呼我为 '您'，直接说 '你' 就好",
            "dislike": "废话连篇的回答"
        });

        store
            .set_user_correction(&agent_id, &user_id, correction.clone())
            .await
            .expect("set_user_correction failed");

        let rel = store
            .load_relationship(&agent_id, &user_id)
            .await
            .unwrap();

        assert_eq!(
            rel.user_corrections["style"],
            "不要称呼我为 '您'，直接说 '你' 就好"
        );

        // 清理
        sqlx::query(
            "DELETE FROM agent_user_persona WHERE agent_id = $1 AND user_principal_id = $2",
        )
        .bind(&agent_id)
        .bind(&user_id)
        .execute(&store.pool)
        .await
        .unwrap();
    }

    /// upsert 不覆盖用户纠正：写人设后 user_corrections 应保持原值。
    #[tokio::test]
    async fn integration_upsert_preserves_user_corrections() {
        let Some(store) = connect_for_test().await else {
            eprintln!("[relationship] DATABASE_URL not set — skip");
            return;
        };

        let agent_id = format!("test-agent-{}", uuid::Uuid::new_v4());
        let user_id = format!("user:{}", uuid::Uuid::new_v4());

        // 先写纠正
        let correction = serde_json::json!({"note": "keep this"});
        store
            .set_user_correction(&agent_id, &user_id, correction)
            .await
            .unwrap();

        // 再 upsert 观察人设
        let persona = ObservedUserPersona {
            summary: Some("test".to_string()),
            ..Default::default()
        };
        store
            .upsert_user_persona(&agent_id, &user_id, &persona)
            .await
            .unwrap();

        // 纠正层应仍在
        let rel = store
            .load_relationship(&agent_id, &user_id)
            .await
            .unwrap();
        assert_eq!(
            rel.user_corrections["note"],
            "keep this",
            "upsert_user_persona 不应覆盖 user_corrections"
        );

        // 清理
        sqlx::query(
            "DELETE FROM agent_user_persona WHERE agent_id = $1 AND user_principal_id = $2",
        )
        .bind(&agent_id)
        .bind(&user_id)
        .execute(&store.pool)
        .await
        .unwrap();
    }
}
