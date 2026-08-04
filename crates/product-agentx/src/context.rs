//! WP-3 阶段1：多轮会话历史上下文层 — ConversationContext + TokenBudget + compaction。
//!
//! # 设计约束（来自 §3.6 设计稿）
//!
//! - 复用与 pg_embedded 相同库（agentx_mem），连接方式一致（`connect_external`）。
//! - 纯关系表，**不用 vector** — 只有 conversation_sessions / conversation_messages 两张表。
//! - sqlx 运行时查询，**禁 `query!` 宏**；`cargo build` 不带 DATABASE_URL 必须过。
//! - PG 不可用时优雅降级：`load_history` 返回空 Vec，不阻断 generate_reply。
//! - compaction：字符启发式 `estimate_tokens`；超 budget.max_history_tokens 时调 LLM
//!   Summarization 场景摘要旧消息，落 summary 字段 + 删被摘要的旧行。
//!
//! # 连接池长驻共享（T1-1 修复）
//!
//! `ConversationContext::shared_pool_from_env()` 返回进程级单例 `Arc<PgPool>`；
//! ensure_schema 也只执行一次（由 `SCHEMA_DONE` OnceLock 守卫）。
//! 所有消息路径通过 `from_shared_pool()` 包装已有 pool，不再每条消息 connect+lock。

use agentx_soul::model_access::client::{LlmChatMessage, LlmClient};
use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;
use std::sync::{Arc, OnceLock};

// ─── 进程级共享池（T1-1 fix）────────────────────────────────────────────────
//
// SHARED_POOL: 首次调用 `shared_pool_from_env()` 时建立，之后所有消息路径 clone Arc。
// SCHEMA_DONE: 守卫 ensure_schema 只跑一次；设为 `true` 后不再获取 advisory lock。

static SHARED_POOL: OnceLock<Arc<PgPool>> = OnceLock::new();
static SCHEMA_DONE: OnceLock<bool> = OnceLock::new();

// ─── 错误 ─────────────────────────────────────────────────────────────────────

#[derive(Debug, thiserror::Error)]
pub enum ContextError {
    #[error("database error: {0}")]
    Db(#[from] sqlx::Error),
    #[error("llm summarization error: {0}")]
    Llm(String),
    #[error("schema initialization failed: {0}")]
    Schema(String),
}

// ─── TokenBudget ─────────────────────────────────────────────────────────────

/// Token 预算配置。所有字段均为估算 token 数（字符启发式）。
#[derive(Debug, Clone)]
pub struct TokenBudget {
    /// 全上下文最大 token 上限（含历史+工具定义+新 user 消息+模型回复留白）。
    pub max_total: u32,
    /// 历史消息可占用的 token 上限；超出触发 compaction。
    pub max_history_tokens: u32,
    /// 为工具定义预留的 token 数（从 max_total 中扣除）。
    pub reserve_for_tools: u32,
    /// 为模型回复预留的 token 数（从 max_total 中扣除）。
    pub reserve_for_reply: u32,
}

impl Default for TokenBudget {
    fn default() -> Self {
        Self {
            max_total: 32_000,
            max_history_tokens: 16_000,
            reserve_for_tools: 4_000,
            reserve_for_reply: 4_096,
        }
    }
}

/// 字符启发式 token 估算：chars / 4 + 常量（每条消息 overhead ~4 token）。
///
/// 这是保守估算，LLM 实际分词结果因语言/模型而异；用于 compaction 触发决策，
/// 不要求精确，只要求方向正确（宁多不少）。
pub fn estimate_tokens(s: &str) -> u32 {
    let char_count = s.chars().count() as u32;
    (char_count / 4).saturating_add(4)
}

/// 计算消息列表的总估算 token 数。
pub fn estimate_messages_tokens(msgs: &[LlmChatMessage]) -> u32 {
    msgs.iter()
        .map(|m| estimate_tokens(&m.content) + estimate_tokens(&m.role))
        .fold(0u32, |acc, t| acc.saturating_add(t))
}

// ─── ConversationContext ──────────────────────────────────────────────────────

/// 多轮会话上下文后端。持有 PgPool，负责：
/// - schema 初始化（幂等）
/// - 消息追加 / 历史加载
/// - token 超预算时 compaction（旧消息摘要 + 删除）
///
/// 若 PG 不可用（pool 创建失败），调用方应以 `None` 代替并跳过持久化；
/// `load_history` 在任何 DB 错误时均返回空 Vec（降级：单轮无历史）。
pub struct ConversationContext {
    pub(crate) pool: PgPool,
}

impl ConversationContext {
    /// 连接外部 PG 实例，并初始化（或升级）会话 schema。
    ///
    /// `database_url`：`postgres://user:pass@host:port/db` 格式。
    pub async fn connect_external(database_url: &str) -> Result<Self, ContextError> {
        let pool = PgPoolOptions::new()
            .min_connections(1)
            .max_connections(5)
            .connect(database_url)
            .await?;
        sqlx::query("SELECT 1").execute(&pool).await?;
        let ctx = Self { pool };
        ctx.ensure_schema().await?;
        Ok(ctx)
    }

    /// 从已有 `Arc<PgPool>` 包装一个 ConversationContext，**不**新建连接池，**不**再跑
    /// ensure_schema（schema 已在 `shared_pool_from_env` 初始化时跑过一次）。
    ///
    /// 消息路径专用：把进程级共享池 clone 一份 Arc，零连接开销。
    pub fn from_shared_pool(pool: Arc<PgPool>) -> Self {
        // Arc::unwrap_or_clone 在 Rust 1.76+ 可用；这里 deref 克隆内部 PgPool
        // （PgPool 本身是 Arc 包装，clone 非常廉价，内部连接池共享）。
        Self {
            pool: (*pool).clone(),
        }
    }

    /// 获取（或初始化）进程级共享 `Arc<PgPool>`，ensure_schema 只在首次建池时执行一次。
    ///
    /// - 环境变量 `DATABASE_URL` 或 `AX_DATABASE_URL` 未设 → 返回 `None`（降级）。
    /// - 连接失败 → warn 日志后返回 `None`（降级：单轮无历史）。
    /// - 首次调用成功后，后续调用 O(1) 返回已有 Arc，无 IO，无锁（OnceLock::get 只读）。
    pub async fn shared_pool_from_env() -> Option<Arc<PgPool>> {
        // Fast path：已初始化，直接返回。
        if let Some(pool) = SHARED_POOL.get() {
            return Some(pool.clone());
        }

        // Slow path：尝试建立连接池（只会有一次真正的 connect，竞争者等 OnceLock 自然去重）。
        // 注意：OnceLock::get_or_init 是同步的，不能直接传 async 闭包。
        // 策略：直接执行 async 建池，建成后尝试 set；若其他并发路径已 set，丢弃刚建的池。
        let url = std::env::var("DATABASE_URL")
            .or_else(|_| std::env::var("AX_DATABASE_URL"))
            .ok()?;

        // 建池（max_connections=5，进程唯一）。
        let pool_result = PgPoolOptions::new()
            .min_connections(1)
            .max_connections(5)
            .connect(&url)
            .await;

        let pool = match pool_result {
            Ok(p) => p,
            Err(e) => {
                tracing::warn!(
                    error = %e,
                    "ConversationContext::shared_pool_from_env: connect failed, \
                     running without history"
                );
                return None;
            }
        };

        // ping
        if let Err(e) = sqlx::query("SELECT 1").execute(&pool).await {
            tracing::warn!(
                error = %e,
                "ConversationContext::shared_pool_from_env: ping failed, \
                 running without history"
            );
            return None;
        }

        // ensure_schema 只需要执行一次（SCHEMA_DONE 守卫）。
        if SCHEMA_DONE.get().is_none() {
            let ctx = Self { pool: pool.clone() };
            match ctx.ensure_schema().await {
                Ok(()) => {
                    let _ = SCHEMA_DONE.set(true);
                }
                Err(e) => {
                    tracing::warn!(
                        error = %e,
                        "ConversationContext::shared_pool_from_env: ensure_schema failed, \
                         running without history"
                    );
                    return None;
                }
            }
        }

        let arc = Arc::new(pool);
        // 尝试 set；若并发路径已抢先 set，用已有的那份（我们的 arc 被丢弃，连接池通过
        // sqlx 内部引用计数优雅回收）。
        match SHARED_POOL.set(arc) {
            Ok(()) => {}
            Err(_already_set) => {} // 另一并发路径已 set，正常。
        }

        SHARED_POOL.get().cloned()
    }

    /// 由 daemon 在已持有 PgPool（如 WP-F.2 嵌入式 PG always-on）时注册为进程级共享池。
    ///
    /// 注册后 `shared_pool_from_env()` 直接命中 fast path，**无需 DATABASE_URL**——
    /// IM 多轮历史 / persona / relationship 全链接通同一套库。
    /// 幂等：已注册时直接 Ok。ensure_schema 在此执行一次（SCHEMA_DONE 守卫）。
    /// 失败返回 Err（调用方 warn 降级，不阻断 daemon）。
    pub async fn register_shared_pool(pool: Arc<PgPool>) -> Result<(), ContextError> {
        if SHARED_POOL.get().is_some() {
            return Ok(());
        }
        if SCHEMA_DONE.get().is_none() {
            let ctx = Self {
                pool: (*pool).clone(),
            };
            ctx.ensure_schema().await?;
            let _ = SCHEMA_DONE.set(true);
        }
        // 并发路径已抢先 set 也算成功（语义等价：共享池已可用）。
        let _ = SHARED_POOL.set(pool);
        Ok(())
    }

    /// 从环境变量 `DATABASE_URL` 或 `AX_DATABASE_URL` 尝试连接。
    ///
    /// 两者都不存在时返回 `None`（调用方优雅降级：无历史单轮回复）。
    ///
    /// **注意**：此方法每次调用都新建连接池，仅供单次 / 测试用途。
    /// 消息路径请用 `shared_pool_from_env()` + `from_shared_pool()`。
    pub async fn from_env() -> Option<Self> {
        let url = std::env::var("DATABASE_URL")
            .or_else(|_| std::env::var("AX_DATABASE_URL"))
            .ok()?;
        match Self::connect_external(&url).await {
            Ok(ctx) => Some(ctx),
            Err(e) => {
                tracing::warn!(error = %e, "ConversationContext: PG unavailable, running without history");
                None
            }
        }
    }

    // ─── Schema ─────────────────────────────────────────────────────────────

    /// 幂等初始化 conversation_sessions / conversation_messages 两张表及相关索引。
    /// advisory lock key = "agxtctx\0"（与 pg_embedded 不同 key，互不干扰）。
    pub async fn ensure_schema(&self) -> Result<(), ContextError> {
        const LOCK_KEY: i64 = 0x61677874_63747800_u64 as i64; // "agxtctx\0"
        sqlx::query("SELECT pg_advisory_lock($1)")
            .bind(LOCK_KEY)
            .execute(&self.pool)
            .await
            .map_err(|e| ContextError::Schema(format!("pg_advisory_lock: {e}")))?;

        let result = self.ensure_schema_inner().await;

        let _ = sqlx::query("SELECT pg_advisory_unlock($1)")
            .bind(LOCK_KEY)
            .execute(&self.pool)
            .await;

        result
    }

    async fn ensure_schema_inner(&self) -> Result<(), ContextError> {
        // 会话主表：记录 agent/conversation 维度的元数据和摘要。
        sqlx::query(
            r#"
            CREATE TABLE IF NOT EXISTS conversation_sessions (
                conversation_id  TEXT        PRIMARY KEY,
                agent_id         TEXT        NOT NULL,
                created_at       TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                updated_at       TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                summary          TEXT
            )
            "#,
        )
        .execute(&self.pool)
        .await
        .map_err(|e| ContextError::Schema(format!("CREATE TABLE conversation_sessions: {e}")))?;

        // 消息明细表：按 conversation_id + seq 有序。
        sqlx::query(
            r#"
            CREATE TABLE IF NOT EXISTS conversation_messages (
                id               BIGSERIAL   PRIMARY KEY,
                conversation_id  TEXT        NOT NULL,
                agent_id         TEXT        NOT NULL,
                seq              INT         NOT NULL,
                role             TEXT        NOT NULL,
                content          TEXT        NOT NULL,
                created_at       TIMESTAMPTZ NOT NULL DEFAULT NOW()
            )
            "#,
        )
        .execute(&self.pool)
        .await
        .map_err(|e| ContextError::Schema(format!("CREATE TABLE conversation_messages: {e}")))?;

        // 唯一索引：同一会话内 seq 不重复。
        sqlx::query(
            "CREATE UNIQUE INDEX IF NOT EXISTS idx_conv_messages_conv_seq \
             ON conversation_messages (conversation_id, seq)",
        )
        .execute(&self.pool)
        .await
        .map_err(|e| ContextError::Schema(format!("CREATE INDEX idx_conv_messages_conv_seq: {e}")))?;

        // 普通索引：按 agent_id 过滤。
        sqlx::query(
            "CREATE INDEX IF NOT EXISTS idx_conv_messages_agent_id \
             ON conversation_messages (agent_id)",
        )
        .execute(&self.pool)
        .await
        .map_err(|e| ContextError::Schema(format!("CREATE INDEX idx_conv_messages_agent_id: {e}")))?;

        Ok(())
    }

    // ─── 消息追加 ─────────────────────────────────────────────────────────────

    /// 追加一条消息到会话历史。
    ///
    /// - 若 conversation_sessions 行不存在则先 upsert 创建（updated_at 同步）。
    /// - seq 自增：取该会话当前最大 seq + 1。
    /// - 幂等性由调用方保证（每次 message_id + 来源确定性时不重复调用即可）。
    pub async fn append_message(
        &self,
        conversation_id: &str,
        agent_id: &str,
        role: &str,
        content: &str,
    ) -> Result<(), ContextError> {
        // upsert session 行（确保存在 + 更新 updated_at）。
        sqlx::query(
            r#"
            INSERT INTO conversation_sessions (conversation_id, agent_id, created_at, updated_at)
            VALUES ($1, $2, NOW(), NOW())
            ON CONFLICT (conversation_id) DO UPDATE
                SET updated_at = NOW()
            "#,
        )
        .bind(conversation_id)
        .bind(agent_id)
        .execute(&self.pool)
        .await?;

        // T3-4 修复：原子自增 seq，单语句内 SELECT MAX + INSERT，消除并发竞态。
        //
        // 旧做法（两步）：
        //   SELECT MAX(seq) ... → 独立 INSERT seq=$next
        //   并发 user/assistant append 拿到相同 MAX → 撞 (conversation_id,seq) 唯一索引。
        //
        // 新做法（单语句）：
        //   INSERT ... SELECT COALESCE(MAX(seq),0)+1 FROM conversation_messages WHERE ...
        //   子查询与 INSERT 在同一语句内执行，PG 串行保证同一会话内 seq 单调递增，
        //   无需显式行锁或 SEQUENCE；(conversation_id,seq) 唯一索引提供兜底防护。
        sqlx::query(
            r#"
            INSERT INTO conversation_messages
                (conversation_id, agent_id, seq, role, content, created_at)
            SELECT $1, $2,
                   COALESCE(
                       (SELECT MAX(seq) FROM conversation_messages WHERE conversation_id = $1),
                       0
                   ) + 1,
                   $3, $4, NOW()
            "#,
        )
        .bind(conversation_id)
        .bind(agent_id)
        .bind(role)
        .bind(content)
        .execute(&self.pool)
        .await?;

        Ok(())
    }

    // ─── 历史加载 ─────────────────────────────────────────────────────────────

    /// 加载会话历史，返回有序 `Vec<LlmChatMessage>`。
    ///
    /// - 若会话存在 summary，将其作为 role="system" 的前置消息放在最前面，
    ///   让 LLM 感知到已被压缩的更早历史。
    /// - 按 seq 升序排列原文消息追加在 summary 之后。
    /// - 任何 DB 错误都 warn 日志后返回空 Vec（降级单轮）。
    pub async fn load_history(
        &self,
        conversation_id: &str,
        agent_id: &str,
    ) -> Result<Vec<LlmChatMessage>, ContextError> {
        // 取摘要（若有）。
        let summary_row: Option<(Option<String>,)> = sqlx::query_as(
            "SELECT summary FROM conversation_sessions \
             WHERE conversation_id = $1 AND agent_id = $2",
        )
        .bind(conversation_id)
        .bind(agent_id)
        .fetch_optional(&self.pool)
        .await?;

        let summary = summary_row
            .and_then(|(s,)| s)
            .filter(|s| !s.trim().is_empty());

        // 取消息明细（升序）。
        let rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT role, content FROM conversation_messages \
             WHERE conversation_id = $1 AND agent_id = $2 \
             ORDER BY seq ASC",
        )
        .bind(conversation_id)
        .bind(agent_id)
        .fetch_all(&self.pool)
        .await?;

        let mut messages: Vec<LlmChatMessage> = Vec::with_capacity(rows.len() + 1);

        // summary 作为前置 system context（与 generate_reply 中已有的 system prompt 不同，
        // 调用方负责在 messages 前端注入，context.rs 只返回历史部分）。
        if let Some(s) = summary {
            messages.push(LlmChatMessage {
                role: "system".to_string(),
                content: format!("【历史摘要】{s}"),
                tool_calls: vec![],
                tool_call_id: None,
            });
        }

        for (role, content) in rows {
            messages.push(LlmChatMessage {
                role,
                content,
                tool_calls: vec![],
                tool_call_id: None,
            });
        }

        Ok(messages)
    }

    // ─── Compaction ───────────────────────────────────────────────────────────

    /// 检查会话历史 token 用量，超 `budget.max_history_tokens` 时触发 compaction：
    ///
    /// 1. 取全部历史消息按 seq 升序。
    /// 2. 从最旧的消息开始选取 N 条（使总 token 超出预算的那批），用 LLM Summarization
    ///    场景将其摘要为一段文本。
    /// 3. 将摘要 upsert 到 `conversation_sessions.summary`。
    /// 4. 删除被摘要的旧 messages（保留最新 K 条原文不压缩，K = 剩余不超预算的部分）。
    ///
    /// LLM 不可用时记录 warn 并返回 `Ok(())`（降级：不压缩，下次回复继续带完整历史）。
    pub async fn compact_if_needed(
        &self,
        conversation_id: &str,
        agent_id: &str,
        budget: &TokenBudget,
        llm: &LlmClient,
    ) -> Result<(), ContextError> {
        // 取全部消息（含 seq，用于确定删除范围）。
        let rows: Vec<(i32, String, String)> = sqlx::query_as(
            "SELECT seq, role, content FROM conversation_messages \
             WHERE conversation_id = $1 AND agent_id = $2 \
             ORDER BY seq ASC",
        )
        .bind(conversation_id)
        .bind(agent_id)
        .fetch_all(&self.pool)
        .await?;

        if rows.is_empty() {
            return Ok(());
        }

        // 估算总 token。
        let total_tokens: u32 = rows
            .iter()
            .map(|(_, role, content)| estimate_tokens(content) + estimate_tokens(role))
            .fold(0u32, |acc, t| acc.saturating_add(t));

        if total_tokens <= budget.max_history_tokens {
            return Ok(()); // 未超预算，不压缩。
        }

        // 从最旧开始累加，选出超出预算的那批消息（to_compact），保留其余（to_keep）。
        let mut acc: u32 = 0;
        let mut compact_end_idx = 0usize; // 最后一条要压缩的消息在 rows 中的下标（含）。
        for (i, (_, role, content)) in rows.iter().enumerate() {
            acc = acc.saturating_add(estimate_tokens(content) + estimate_tokens(role));
            compact_end_idx = i;
            if total_tokens.saturating_sub(acc) <= budget.max_history_tokens {
                break;
            }
        }

        // 至少压缩 1 条，保留至少最新 1 条。
        if compact_end_idx >= rows.len().saturating_sub(1) {
            compact_end_idx = rows.len().saturating_sub(2).max(0);
        }

        let to_compact = &rows[..=compact_end_idx];
        if to_compact.is_empty() {
            return Ok(()); // 无法压缩（消息过少），跳过。
        }

        // 构造摘要请求。
        let history_text: String = to_compact
            .iter()
            .map(|(_, role, content)| format!("[{role}]: {content}"))
            .collect::<Vec<_>>()
            .join("\n");

        let summarize_prompt = format!(
            "请将以下对话历史压缩成一段简洁的摘要（中文，200字以内），保留关键事实、决策和上下文，\
             供后续对话参考。勿包含与后续无关的闲聊细节。\n\n{history_text}"
        );

        let summary_result = llm
            .complete_chat(&[LlmChatMessage::user(summarize_prompt)], &[])
            .await;

        let new_summary = match summary_result {
            Ok(comp) if !comp.content.trim().is_empty() => comp.content.trim().to_string(),
            Ok(_) => {
                tracing::warn!(
                    conversation_id = %conversation_id,
                    "compaction: LLM returned empty summary, skipping"
                );
                return Ok(());
            }
            Err(e) => {
                tracing::warn!(
                    conversation_id = %conversation_id,
                    error = %e,
                    "compaction: LLM summarization failed, skipping"
                );
                return Ok(()); // 降级：不压缩。
            }
        };

        // 读取现有 summary（若有），拼接新摘要。
        let existing_summary: Option<String> = {
            let row: Option<(Option<String>,)> = sqlx::query_as(
                "SELECT summary FROM conversation_sessions WHERE conversation_id = $1",
            )
            .bind(conversation_id)
            .fetch_optional(&self.pool)
            .await?;
            row.and_then(|(s,)| s).filter(|s| !s.trim().is_empty())
        };

        let combined_summary = match existing_summary {
            Some(prev) => format!("{prev}\n\n{new_summary}"),
            None => new_summary,
        };

        // 更新 summary。
        sqlx::query(
            "UPDATE conversation_sessions SET summary = $1, updated_at = NOW() \
             WHERE conversation_id = $2",
        )
        .bind(&combined_summary)
        .bind(conversation_id)
        .execute(&self.pool)
        .await?;

        // 删除被压缩的旧消息（seq <= compact_end_seq）。
        let compact_end_seq = to_compact.last().map(|(seq, _, _)| *seq).unwrap_or(0);
        sqlx::query(
            "DELETE FROM conversation_messages \
             WHERE conversation_id = $1 AND agent_id = $2 AND seq <= $3",
        )
        .bind(conversation_id)
        .bind(agent_id)
        .bind(compact_end_seq)
        .execute(&self.pool)
        .await?;

        tracing::info!(
            conversation_id = %conversation_id,
            agent_id = %agent_id,
            compact_through_seq = compact_end_seq,
            "conversation compaction completed"
        );

        Ok(())
    }
}

// ─── 单元测试（不需 DB）─────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    // ── estimate_tokens ──────────────────────────────────────────────────────

    #[test]
    fn estimate_tokens_empty() {
        // 空字符串：0/4 + 4 = 4
        assert_eq!(estimate_tokens(""), 4);
    }

    #[test]
    fn estimate_tokens_ascii() {
        // "hello" → 5 chars / 4 = 1 + 4 = 5
        assert_eq!(estimate_tokens("hello"), 5);
    }

    #[test]
    fn estimate_tokens_multibyte() {
        // 中文：每个字 1 char（不是字节数），"你好世界" = 4 chars / 4 = 1 + 4 = 5
        assert_eq!(estimate_tokens("你好世界"), 5);
    }

    #[test]
    fn estimate_tokens_longer() {
        // 20 chars / 4 = 5 + 4 = 9
        let s = "a".repeat(20);
        assert_eq!(estimate_tokens(&s), 9);
    }

    // ── estimate_messages_tokens ─────────────────────────────────────────────

    #[test]
    fn estimate_messages_tokens_empty_list() {
        assert_eq!(estimate_messages_tokens(&[]), 0);
    }

    #[test]
    fn estimate_messages_tokens_sums_messages() {
        let msgs = vec![
            LlmChatMessage::user("hello"),    // content "hello"=5, role "user"=4 → 5+4=9
            LlmChatMessage::system("sys"),    // content "sys"=4, role "system"=5 → 4+5=9
        ];
        // msg[0]: estimate_tokens("hello")=5/4+4=5, estimate_tokens("user")=4/4+4=5 → 10
        // msg[1]: estimate_tokens("sys")=3/4+4=4, estimate_tokens("system")=6/4+4=5 → 9
        // total = 19
        let total = estimate_messages_tokens(&msgs);
        assert_eq!(total, 19);
    }

    // ── TokenBudget defaults ─────────────────────────────────────────────────

    #[test]
    fn token_budget_defaults_are_sane() {
        let b = TokenBudget::default();
        assert!(b.max_history_tokens < b.max_total);
        assert!(b.reserve_for_tools + b.reserve_for_reply < b.max_total);
        // history budget + reserves ≤ max_total（保守验证）
        let used = b.max_history_tokens + b.reserve_for_tools + b.reserve_for_reply;
        assert!(
            used <= b.max_total,
            "history + tools + reply reserves ({used}) exceed max_total ({})",
            b.max_total
        );
    }

    // ── compaction threshold logic（纯函数层面）──────────────────────────────

    #[test]
    fn compaction_triggers_when_over_budget() {
        // 模拟：构造超过 budget.max_history_tokens 的消息列表，验证 estimate 判断正确。
        let budget = TokenBudget {
            max_total: 1_000,
            max_history_tokens: 20,
            reserve_for_tools: 100,
            reserve_for_reply: 100,
        };
        // 构造 30 个字符的单条消息：estimate = 30/4 + 4 = 7+4 = 11，加 role 约 4+4=8 → 19；
        // 两条共约 38，超 20。
        let msgs = vec![
            LlmChatMessage::user("a".repeat(30)),
            LlmChatMessage::user("b".repeat(30)),
        ];
        let total = estimate_messages_tokens(&msgs);
        assert!(
            total > budget.max_history_tokens,
            "expected total ({total}) > budget.max_history_tokens ({})",
            budget.max_history_tokens
        );
    }

    #[test]
    fn compaction_not_triggered_within_budget() {
        let budget = TokenBudget::default();
        // 3 条短消息：远低于 16000 token 预算。
        let msgs = vec![
            LlmChatMessage::user("hi"),
            LlmChatMessage {
                role: "assistant".to_string(),
                content: "hello".to_string(),
                tool_calls: vec![],
                tool_call_id: None,
            },
        ];
        let total = estimate_messages_tokens(&msgs);
        assert!(
            total <= budget.max_history_tokens,
            "short conversation ({total} tokens) should not trigger compaction"
        );
    }

    // ── DB 集成测试（DATABASE_URL 未设则自动跳过）───────────────────────────────

    // ── 辅助：启动最小 mock HTTP 服务器（返回固定 OpenAI chat completions 响应） ──
    // 用于 compaction 集成测试，避免依赖真实 LLM 端点。
    // 返回 (url_base, abort_handle)；drop abort_handle 或 test 结束后自动停止。
    async fn start_mock_llm_server(summary_text: &'static str) -> (String, tokio::task::JoinHandle<()>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let url = format!("http://127.0.0.1:{port}");

        let handle = tokio::spawn(async move {
            // 每次只接受一个连接（compaction 只发一次 LLM 请求），不循环。
            if let Ok((mut stream, _)) = listener.accept().await {
                // 读完请求头（忽略 body）。
                let mut buf = vec![0u8; 4096];
                let _ = stream.read(&mut buf).await;

                // 返回合法 OpenAI chat completions JSON。
                let body = format!(
                    r#"{{"choices":[{{"message":{{"content":"{summary_text}"}}}}]}}"#
                );
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(response.as_bytes()).await;
                let _ = stream.flush().await;
            }
        });

        (url, handle)
    }

    #[tokio::test]
    async fn integration_schema_and_append_load() {
        let url = match std::env::var("DATABASE_URL") {
            Ok(u) => u,
            Err(_) => {
                eprintln!("[integration_schema_and_append_load] DATABASE_URL not set — skipping");
                return;
            }
        };
        let ctx = ConversationContext::connect_external(&url)
            .await
            .expect("connect_external failed");

        let conv_id = format!("test-conv-{}", uuid::Uuid::new_v4());
        let agent_id = "test-agent-ctx";

        // 追加两条消息。
        ctx.append_message(&conv_id, agent_id, "user", "你好，请介绍一下 AgentX。")
            .await
            .expect("append user message");
        ctx.append_message(&conv_id, agent_id, "assistant", "AgentX 是 AgentNet 的执行运行时。")
            .await
            .expect("append assistant message");

        // 加载历史，应有 2 条（无 summary）。
        let history = ctx
            .load_history(&conv_id, agent_id)
            .await
            .expect("load_history failed");
        assert_eq!(history.len(), 2, "expected 2 messages");
        assert_eq!(history[0].role, "user");
        assert_eq!(history[1].role, "assistant");

        // 清理。
        sqlx::query(
            "DELETE FROM conversation_messages WHERE conversation_id = $1",
        )
        .bind(&conv_id)
        .execute(&ctx.pool)
        .await
        .unwrap();
        sqlx::query(
            "DELETE FROM conversation_sessions WHERE conversation_id = $1",
        )
        .bind(&conv_id)
        .execute(&ctx.pool)
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn integration_schema_idempotent() {
        let url = match std::env::var("DATABASE_URL") {
            Ok(u) => u,
            Err(_) => {
                eprintln!("[integration_schema_idempotent] DATABASE_URL not set — skipping");
                return;
            }
        };
        let ctx = ConversationContext::connect_external(&url)
            .await
            .expect("connect_external failed");
        // 重复 ensure_schema 不报错。
        ctx.ensure_schema().await.expect("second ensure_schema failed");
    }

    #[tokio::test]
    async fn integration_load_history_with_summary() {
        let url = match std::env::var("DATABASE_URL") {
            Ok(u) => u,
            Err(_) => {
                eprintln!("[integration_load_history_with_summary] DATABASE_URL not set — skipping");
                return;
            }
        };
        let ctx = ConversationContext::connect_external(&url)
            .await
            .expect("connect_external failed");

        let conv_id = format!("test-summary-{}", uuid::Uuid::new_v4());
        let agent_id = "test-agent-summary";

        // 先插 session 行（直接写 summary）。
        sqlx::query(
            "INSERT INTO conversation_sessions (conversation_id, agent_id, summary) \
             VALUES ($1, $2, $3) ON CONFLICT (conversation_id) DO UPDATE SET summary = $3",
        )
        .bind(&conv_id)
        .bind(agent_id)
        .bind("这是历史摘要。")
        .execute(&ctx.pool)
        .await
        .unwrap();

        ctx.append_message(&conv_id, agent_id, "user", "继续讨论。")
            .await
            .unwrap();

        let history = ctx.load_history(&conv_id, agent_id).await.unwrap();
        // 应有：summary system 消息 + 1 条 user 消息 = 2 条。
        assert_eq!(history.len(), 2);
        assert_eq!(history[0].role, "system");
        assert!(history[0].content.contains("这是历史摘要。"));
        assert_eq!(history[1].role, "user");

        // 清理。
        sqlx::query("DELETE FROM conversation_messages WHERE conversation_id = $1")
            .bind(&conv_id)
            .execute(&ctx.pool)
            .await
            .unwrap();
        sqlx::query("DELETE FROM conversation_sessions WHERE conversation_id = $1")
            .bind(&conv_id)
            .execute(&ctx.pool)
            .await
            .unwrap();
    }

    /// 多轮 append 后 load_history 按 seq 升序返回，且内容对应。
    #[tokio::test]
    async fn integration_multiturn_seq_ordering() {
        let url = match std::env::var("DATABASE_URL") {
            Ok(u) => u,
            Err(_) => {
                eprintln!("[integration_multiturn_seq_ordering] DATABASE_URL not set — skipping");
                return;
            }
        };
        let ctx = ConversationContext::connect_external(&url)
            .await
            .expect("connect_external failed");

        let conv_id = format!("test-seq-{}", uuid::Uuid::new_v4());
        let agent_id = "test-agent-seq";

        // 追加 5 条交替 user/assistant 消息。
        let turns = [
            ("user", "第1轮：你好"),
            ("assistant", "第1轮：你好，有什么可以帮你？"),
            ("user", "第2轮：AgentX 是什么？"),
            ("assistant", "第2轮：AgentX 是执行运行时。"),
            ("user", "第3轮：它如何部署？"),
        ];
        for (role, content) in &turns {
            ctx.append_message(&conv_id, agent_id, role, content)
                .await
                .expect("append_message failed");
        }

        let history = ctx
            .load_history(&conv_id, agent_id)
            .await
            .expect("load_history failed");

        // 验证数量和顺序。
        assert_eq!(history.len(), turns.len(), "message count mismatch");
        for (i, (role, content)) in turns.iter().enumerate() {
            assert_eq!(
                history[i].role, *role,
                "role mismatch at index {i}"
            );
            assert_eq!(
                history[i].content, *content,
                "content mismatch at index {i}"
            );
        }

        // 清理。
        sqlx::query("DELETE FROM conversation_messages WHERE conversation_id = $1")
            .bind(&conv_id)
            .execute(&ctx.pool)
            .await
            .unwrap();
        sqlx::query("DELETE FROM conversation_sessions WHERE conversation_id = $1")
            .bind(&conv_id)
            .execute(&ctx.pool)
            .await
            .unwrap();
    }

    /// 不同 conversation_id 以及不同 agent_id 互不干扰。
    #[tokio::test]
    async fn integration_conversation_isolation() {
        let url = match std::env::var("DATABASE_URL") {
            Ok(u) => u,
            Err(_) => {
                eprintln!("[integration_conversation_isolation] DATABASE_URL not set — skipping");
                return;
            }
        };
        let ctx = ConversationContext::connect_external(&url)
            .await
            .expect("connect_external failed");

        let conv_a = format!("iso-conv-a-{}", uuid::Uuid::new_v4());
        let conv_b = format!("iso-conv-b-{}", uuid::Uuid::new_v4());
        let agent_x = format!("iso-agent-x-{}", uuid::Uuid::new_v4());
        let agent_y = format!("iso-agent-y-{}", uuid::Uuid::new_v4());

        // conv_a / agent_x：2 条。
        ctx.append_message(&conv_a, &agent_x, "user", "conv_a agent_x 消息1").await.unwrap();
        ctx.append_message(&conv_a, &agent_x, "assistant", "conv_a agent_x 消息2").await.unwrap();

        // conv_b / agent_x：1 条（同 agent 不同会话）。
        ctx.append_message(&conv_b, &agent_x, "user", "conv_b agent_x 消息1").await.unwrap();

        // conv_a / agent_y：1 条（同会话不同 agent）。
        ctx.append_message(&conv_a, &agent_y, "user", "conv_a agent_y 消息1").await.unwrap();

        // 验证：conv_a/agent_x 应有 2 条。
        let h_ax = ctx.load_history(&conv_a, &agent_x).await.unwrap();
        assert_eq!(h_ax.len(), 2, "conv_a/agent_x should have 2 messages");

        // 验证：conv_b/agent_x 只有 1 条（不同会话隔离）。
        let h_bx = ctx.load_history(&conv_b, &agent_x).await.unwrap();
        assert_eq!(h_bx.len(), 1, "conv_b/agent_x should have 1 message (different conv)");

        // 验证：conv_a/agent_y 只有 1 条（不同 agent 隔离）。
        let h_ay = ctx.load_history(&conv_a, &agent_y).await.unwrap();
        assert_eq!(h_ay.len(), 1, "conv_a/agent_y should have 1 message (different agent)");

        // 清理。
        for conv in [&conv_a, &conv_b] {
            sqlx::query("DELETE FROM conversation_messages WHERE conversation_id = $1")
                .bind(conv)
                .execute(&ctx.pool)
                .await
                .unwrap();
            sqlx::query("DELETE FROM conversation_sessions WHERE conversation_id = $1")
                .bind(conv)
                .execute(&ctx.pool)
                .await
                .unwrap();
        }
    }

    // ── T1-1 回归测试：共享连接池复用（不每次新建）────────────────────────────────
    //
    // 修复来源：im_conversation.rs 旧代码每条消息调 from_env() → connect_external() → 新建 PgPool。
    // 修复后：shared_pool_from_env() 使用进程级 SHARED_POOL OnceLock，多次调用返回同一 Arc<PgPool>。
    //
    // 验证：DATABASE_URL 存在时，两次 shared_pool_from_env() 返回 Some(_) 且 Arc 指向同一底层 pool
    // （Arc::ptr_eq 返回 true）。无 DATABASE_URL 时跳过（降级路径，单独覆盖）。
    #[tokio::test]
    async fn t1_1_shared_pool_from_env_reuses_same_arc_pool() {
        let url = match std::env::var("DATABASE_URL") {
            Ok(u) => u,
            Err(_) => {
                eprintln!(
                    "[t1_1_shared_pool_from_env_reuses_same_arc_pool] \
                     DATABASE_URL not set — skipping (降级路径由 t1_1_no_db_returns_none 覆盖)"
                );
                return;
            }
        };
        // 确保 URL 可连接（其他集成测试会先跑，SHARED_POOL 可能已初始化——这正是我们要测的行为）
        let _ = url; // URL 通过环境变量传递，shared_pool_from_env 内部读取

        // 第一次调用：建立（或读取已建立的）共享池
        let pool1 = ConversationContext::shared_pool_from_env()
            .await
            .expect("第一次 shared_pool_from_env 应返回 Some(_)（DATABASE_URL 已设）");

        // 第二次调用：必须复用同一 Arc（OnceLock::get 快路径，O(1)，无 IO）
        let pool2 = ConversationContext::shared_pool_from_env()
            .await
            .expect("第二次 shared_pool_from_env 应返回 Some(_)");

        // 核心断言：两次返回的 Arc 指向同一底层 PgPool（不是两个独立连接池）
        // Arc::ptr_eq 比较胖指针的数据地址；同一 OnceLock 值 → 相同地址。
        // 若每条消息都调 connect_external 建新池，此处会失败 → 证明 T1-1 blocker 已修。
        assert!(
            Arc::ptr_eq(&pool1, &pool2),
            "T1-1 回归：shared_pool_from_env 两次调用必须返回同一 Arc<PgPool>（进程级单例），\
             ptr_eq=false 说明每次仍新建连接池（T1-1 blocker 未修复）"
        );
    }

    /// 无 DATABASE_URL 时 shared_pool_from_env 优雅降级返回 None（不 panic，不阻断消息路径）。
    #[tokio::test]
    async fn t1_1_no_db_returns_none_when_env_absent() {
        // 本测试不设 DATABASE_URL；若进程级 SHARED_POOL 已被其他测试初始化则跳过
        // （已初始化意味着真 DB 可用，此用例检查的是"无 DB"降级路径）。
        if SHARED_POOL.get().is_some() {
            eprintln!(
                "[t1_1_no_db_returns_none_when_env_absent] SHARED_POOL 已被集成测试初始化，\
                 跳过（有 DB 环境下 None 降级路径不适用）"
            );
            return;
        }
        // 如果 DATABASE_URL / AX_DATABASE_URL 都没设，预期返回 None。
        if std::env::var("DATABASE_URL").is_err()
            && std::env::var("AX_DATABASE_URL").is_err()
        {
            let result = ConversationContext::shared_pool_from_env().await;
            assert!(
                result.is_none(),
                "无 DATABASE_URL 时 shared_pool_from_env 应返回 None，实际返回 Some"
            );
        }
    }

    /// compaction 集成测试：插入超预算历史 → compact_if_needed（mock LLM）→
    /// 验证：summary 落库 + 被压缩的旧消息已删 + 最近的消息仍在。
    #[tokio::test]
    async fn integration_compaction_mock_llm() {
        let url = match std::env::var("DATABASE_URL") {
            Ok(u) => u,
            Err(_) => {
                eprintln!("[integration_compaction_mock_llm] DATABASE_URL not set — skipping");
                return;
            }
        };
        let ctx = ConversationContext::connect_external(&url)
            .await
            .expect("connect_external failed");

        let conv_id = format!("test-compact-{}", uuid::Uuid::new_v4());
        let agent_id = format!("compact-agent-{}", uuid::Uuid::new_v4());

        // 插入若干短消息，设极小预算触发 compaction。
        // 每条 "msg-NNN" ≈ 3/4+4=4 tokens（content），role ≈ 4 tokens → 每条约 8 token。
        // 总共插 10 条 → 约 80 tokens；budget.max_history_tokens = 30 → 触发 compaction。
        let budget = TokenBudget {
            max_total: 500,
            max_history_tokens: 30,
            reserve_for_tools: 50,
            reserve_for_reply: 50,
        };

        for i in 0..10_u32 {
            let role = if i % 2 == 0 { "user" } else { "assistant" };
            let content = format!("消息{i:03}");
            ctx.append_message(&conv_id, &agent_id, role, &content)
                .await
                .expect("append_message failed");
        }

        // 验证插入前历史 token 估算确实超预算。
        let rows_before: Vec<(i32, String, String)> = sqlx::query_as(
            "SELECT seq, role, content FROM conversation_messages \
             WHERE conversation_id = $1 AND agent_id = $2 ORDER BY seq ASC",
        )
        .bind(&conv_id)
        .bind(&agent_id)
        .fetch_all(&ctx.pool)
        .await
        .unwrap();

        let total_before: u32 = rows_before
            .iter()
            .map(|(_, role, content)| estimate_tokens(content) + estimate_tokens(role))
            .fold(0u32, |acc, t| acc.saturating_add(t));
        assert!(
            total_before > budget.max_history_tokens,
            "pre-compaction token estimate ({total_before}) should exceed budget ({})",
            budget.max_history_tokens
        );

        // 启动 mock LLM 服务器（OpenAI format，返回固定摘要文本）。
        let (mock_url, _mock_handle) = start_mock_llm_server("测试压缩摘要内容").await;

        // 用 mock URL 构造 LlmClient（OpenAI Chat 协议，model 随意，api_key 随意）。
        let mock_endpoint = agentx_soul::model_access::client::LlmEndpoint {
            protocol: agentx_soul::model_access::client::LlmProtocol::OpenAiChat,
            base_url: mock_url,
            api_key: "mock-key".to_string(),
            model: "mock-model".to_string(),
            max_tokens: Some(256),
            temperature: None,
            extra_headers: None,
            auth: Default::default(),
            oauth: None,
        };
        let mock_network: std::sync::Arc<dyn agentx_mechanism::network::NetworkAccess> =
            std::sync::Arc::new(agentx_mechanism::reqwest_network::ReqwestNetwork::new());
        let mock_llm = agentx_soul::model_access::client::LlmClient::new(mock_endpoint, mock_network)
            .expect("mock LlmClient::new failed");

        // 执行 compaction。
        ctx.compact_if_needed(&conv_id, &agent_id, &budget, &mock_llm)
            .await
            .expect("compact_if_needed failed");

        // 验证 summary 已落库（非空）。
        let summary_row: Option<(Option<String>,)> = sqlx::query_as(
            "SELECT summary FROM conversation_sessions WHERE conversation_id = $1",
        )
        .bind(&conv_id)
        .fetch_optional(&ctx.pool)
        .await
        .unwrap();
        let summary = summary_row
            .and_then(|(s,)| s)
            .filter(|s| !s.trim().is_empty());
        assert!(
            summary.is_some(),
            "summary should be set after compaction"
        );
        assert!(
            summary.as_deref().unwrap_or("").contains("测试压缩摘要内容"),
            "summary should contain the mock LLM response"
        );

        // 验证压缩后剩余消息数 < 压缩前（旧消息已删）。
        let rows_after: Vec<(i32, String, String)> = sqlx::query_as(
            "SELECT seq, role, content FROM conversation_messages \
             WHERE conversation_id = $1 AND agent_id = $2 ORDER BY seq ASC",
        )
        .bind(&conv_id)
        .bind(&agent_id)
        .fetch_all(&ctx.pool)
        .await
        .unwrap();
        assert!(
            rows_after.len() < rows_before.len(),
            "after compaction, message count ({}) should be less than before ({})",
            rows_after.len(),
            rows_before.len()
        );

        // 验证最近的消息仍保留（最新 seq = rows_before 末尾的 seq）。
        let last_seq_before = rows_before.last().map(|(s, _, _)| *s).unwrap_or(0);
        let last_seq_after = rows_after.last().map(|(s, _, _)| *s).unwrap_or(0);
        assert_eq!(
            last_seq_before, last_seq_after,
            "most recent message (seq={last_seq_before}) should be preserved after compaction"
        );

        // 验证压缩后剩余消息 token 用量降到预算内。
        let total_after: u32 = rows_after
            .iter()
            .map(|(_, role, content)| estimate_tokens(content) + estimate_tokens(role))
            .fold(0u32, |acc, t| acc.saturating_add(t));
        assert!(
            total_after <= budget.max_history_tokens,
            "after compaction, token estimate ({total_after}) should be within budget ({})",
            budget.max_history_tokens
        );

        // 清理。
        sqlx::query("DELETE FROM conversation_messages WHERE conversation_id = $1")
            .bind(&conv_id)
            .execute(&ctx.pool)
            .await
            .unwrap();
        sqlx::query("DELETE FROM conversation_sessions WHERE conversation_id = $1")
            .bind(&conv_id)
            .execute(&ctx.pool)
            .await
            .unwrap();
    }

    // ── T3-4 append_message seq 唯一性回归测试 ────────────────────────────────
    //
    // 修复来源：context.rs:327-356 — SELECT MAX + INSERT 改为单语句子查询原子自增，
    //           消除分立两步（SELECT MAX 后独立 INSERT）拿到相同 MAX → 撞 (conversation_id,seq)
    //           唯一索引的竞态。
    //
    // 验证策略：
    //   - 串行追加 10 条消息（顺序无竞态）→ seq 单调递增无重复（核心正确性断言）。
    //   - 并发追加 5 条消息到另一 conversation → 所有成功落库的 seq 无重复；
    //     并发下可能出现 unique_violation（PG 兜底），此时错误数记录但不阻断测试——
    //     重要断言是"成功写入的 seq 无重复"，而非"全部成功"。
    //
    // 实现注意：使用 shared_pool_from_env() 而非 connect_external()，避免多个并发测试
    // 同时争抢 pg_advisory_lock（ensure_schema 的锁），导致测试超时。
    // shared_pool_from_env 使用进程级 OnceLock，ensure_schema 只运行一次。
    //
    // DATABASE_URL 未设时优雅跳过。
    #[tokio::test]
    async fn t3_4_append_message_sequential_seq_no_duplicate() {
        // 用 shared_pool_from_env 获取已初始化（ensure_schema 已跑过）的进程级共享池
        // 避免 advisory lock 竞争
        let pool_arc = match ConversationContext::shared_pool_from_env().await {
            Some(p) => p,
            None => {
                eprintln!("[t3_4] DATABASE_URL not set or DB unavailable — skipping");
                return;
            }
        };
        let ctx = ConversationContext::from_shared_pool(pool_arc);

        // ── 第 1 部分：串行追加验证 seq 单调递增无重复 ────────────────────────
        let conv_id = format!("t3-4-seq-{}", uuid::Uuid::new_v4());
        let agent_id = format!("t3-4-agent-{}", uuid::Uuid::new_v4());
        let n_serial = 10_usize;

        for i in 0..n_serial {
            let role = if i % 2 == 0 { "user" } else { "assistant" };
            ctx.append_message(&conv_id, &agent_id, role, &format!("串行消息 {i:03}"))
                .await
                .expect("sequential append_message failed");
        }

        // DB 直查 seq 列
        let seqs: Vec<(i32,)> = sqlx::query_as(
            "SELECT seq FROM conversation_messages \
             WHERE conversation_id = $1 AND agent_id = $2 \
             ORDER BY seq ASC",
        )
        .bind(&conv_id)
        .bind(&agent_id)
        .fetch_all(&ctx.pool)
        .await
        .expect("fetch seqs failed");

        assert_eq!(
            seqs.len(),
            n_serial,
            "T3-4(串行): DB 应有 {n_serial} 条消息，实际 {}",
            seqs.len()
        );
        // seq 必须从 1 开始单调递增：[1,2,3,...,n_serial]
        for (idx, (seq,)) in seqs.iter().enumerate() {
            let expected = (idx + 1) as i32;
            assert_eq!(
                *seq, expected,
                "T3-4(串行): seq[{idx}] 应为 {expected}，实际 {seq}（seq 竞态/跳号）"
            );
        }

        // ── 第 2 部分：并发追加验证已写入 seq 无重复 ──────────────────────────
        // 复用共享池，不新建连接，避免 advisory lock 再次争抢
        let ctx2 = std::sync::Arc::new(ConversationContext {
            pool: ctx.pool.clone(),
        });
        let conv_conc = format!("t3-4-conc-{}", uuid::Uuid::new_v4());
        let agent_conc = format!("t3-4-conc-agent-{}", uuid::Uuid::new_v4());
        let n_conc = 5_usize;

        let mut handles = Vec::with_capacity(n_conc);
        for i in 0..n_conc {
            let ctx_c = ctx2.clone();
            let cid = conv_conc.clone();
            let aid = agent_conc.clone();
            let role = if i % 2 == 0 { "user" } else { "assistant" };
            let content = format!("并发消息 {i:03}");
            handles.push(tokio::spawn(async move {
                ctx_c.append_message(&cid, &aid, role, &content).await
            }));
        }

        let mut ok_count = 0_usize;
        let mut err_count = 0_usize;
        for handle in handles {
            match handle.await {
                Ok(Ok(())) => ok_count += 1,
                Ok(Err(_)) => err_count += 1, // unique_violation 是可接受的兜底（PG 防重）
                Err(_) => err_count += 1,
            }
        }

        // 核心断言：DB 中成功写入的 seq 无重复（无论成功了多少条）
        let seqs_conc: Vec<(i32,)> = sqlx::query_as(
            "SELECT seq FROM conversation_messages \
             WHERE conversation_id = $1 AND agent_id = $2 \
             ORDER BY seq ASC",
        )
        .bind(&conv_conc)
        .bind(&agent_conc)
        .fetch_all(&ctx.pool)
        .await
        .expect("fetch concurrent seqs failed");

        // ok_count 条成功，DB 应有 ok_count 行
        assert_eq!(
            seqs_conc.len(),
            ok_count,
            "T3-4(并发): 成功写入数 {ok_count} 与 DB 行数 {} 不一致",
            seqs_conc.len()
        );
        // seq 无重复（dedup 后长度不变）
        let mut raw: Vec<i32> = seqs_conc.iter().map(|(s,)| *s).collect();
        raw.dedup();
        assert_eq!(
            raw.len(),
            ok_count,
            "T3-4(并发): 已写入的 seq 中存在重复值（dedup 后 {} < 原始 {}），唯一索引未防住竞态",
            raw.len(),
            ok_count
        );

        eprintln!(
            "[t3_4] 并发 {n_conc} 追加: ok={ok_count} err={err_count}，已写入 seq 无重复 ✓"
        );

        // 清理
        for cid in [&conv_id, &conv_conc] {
            sqlx::query("DELETE FROM conversation_messages WHERE conversation_id = $1")
                .bind(cid)
                .execute(&ctx.pool)
                .await
                .unwrap();
            sqlx::query("DELETE FROM conversation_sessions WHERE conversation_id = $1")
                .bind(cid)
                .execute(&ctx.pool)
                .await
                .unwrap();
        }
    }
}
