//! 知识库（文章 / 分类树 / 搜索骨架·重塑自 EOS enterprise_knowledge_articles /
//! enterprise_knowledge_search_logs·删多租户外壳）。
//!
//! 分类树（[`KnowledgeCategory`]·parent_id 自引用）为重塑新增（EOS 文章直挂 space·无独立分类树）。
//! 搜索当前是关键词 ILIKE 骨架（[`KnowledgeStore::search_articles`]），全文 / 向量语义检索后置。

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use uuid::Uuid;

use office_suite_core::InstanceContext;

use crate::document::DOCS_SCHEMA;
use crate::DocsError;

/// 文章状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArticleStatus {
    Published,
    Archived,
}

impl ArticleStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Published => "published",
            Self::Archived => "archived",
        }
    }
    pub fn parse(s: &str) -> Result<Self, DocsError> {
        match s {
            "published" => Ok(Self::Published),
            "archived" => Ok(Self::Archived),
            other => Err(DocsError::InvalidEnum(format!("article_status: {other}"))),
        }
    }
}

/// 检索模式（搜索骨架·keyword 当前实现·semantic 后置）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RetrievalMode {
    /// 关键词检索（ILIKE 骨架）。
    Keyword,
    /// 向量语义检索（后置·当前未实现）。
    Semantic,
}

impl RetrievalMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Keyword => "keyword",
            Self::Semantic => "semantic",
        }
    }
    pub fn parse(s: &str) -> Result<Self, DocsError> {
        match s {
            "keyword" => Ok(Self::Keyword),
            "semantic" => Ok(Self::Semantic),
            other => Err(DocsError::InvalidEnum(format!("retrieval_mode: {other}"))),
        }
    }
}

/// 知识库分类（树形·parent_id 自引用·重塑新增）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KnowledgeCategory {
    pub category_id: String,
    pub organization_id: String,
    pub name: String,
    pub parent_id: Option<String>,
    pub sort_order: i32,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 新建分类入参。
#[derive(Debug, Clone)]
pub struct NewCategory {
    pub name: String,
    pub parent_id: Option<String>,
    pub sort_order: i32,
}

/// 知识库文章。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KnowledgeArticle {
    pub article_id: String,
    pub organization_id: String,
    /// 来源文档（可空·独立录入时 None）。
    pub document_id: Option<String>,
    pub category_id: Option<String>,
    pub title: String,
    pub labels: Vec<String>,
    pub status: ArticleStatus,
    pub published_by: String,
    pub published_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 新建文章入参。
#[derive(Debug, Clone)]
pub struct NewArticle {
    pub document_id: Option<String>,
    pub category_id: Option<String>,
    pub title: String,
    pub labels: Vec<String>,
    pub published_by: String,
}

/// 搜索命中（骨架·只返回文章头·正文/高亮后置）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchHit {
    pub article_id: String,
    pub title: String,
    pub category_id: Option<String>,
}

/// 知识库 store（持内置 PG 池 + 实例上下文·与 document 同库同 docs schema）。
#[derive(Clone)]
pub struct KnowledgeStore {
    pool: PgPool,
    organization_id: String,
}

impl KnowledgeStore {
    /// 用现成内置 PG 池 + 实例上下文构造。
    pub fn new(pool: PgPool, ctx: &InstanceContext) -> Self {
        Self {
            pool,
            organization_id: ctx.organization_id().to_string(),
        }
    }

    /// 用现成池 + 显式组织号构造（测试 / 无 ctx 场景）。
    pub fn with_organization(pool: PgPool, organization_id: impl Into<String>) -> Self {
        Self {
            pool,
            organization_id: organization_id.into(),
        }
    }

    /// 幂等建知识库表（与 migrations/0001 一致·依赖 docs schema + documents 表已存在·
    /// 由 [`crate::DocumentStore::ensure_schema`] 先建）。
    pub async fn ensure_schema(&self) -> Result<(), DocsError> {
        sqlx::query(&format!("CREATE SCHEMA IF NOT EXISTS {DOCS_SCHEMA}"))
            .execute(&self.pool)
            .await?;
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {DOCS_SCHEMA}.knowledge_categories (
                category_id TEXT PRIMARY KEY,
                organization_id TEXT NOT NULL,
                name TEXT NOT NULL,
                parent_id TEXT REFERENCES {DOCS_SCHEMA}.knowledge_categories(category_id) ON DELETE SET NULL,
                sort_order INTEGER NOT NULL DEFAULT 0,
                created_at TIMESTAMPTZ NOT NULL,
                updated_at TIMESTAMPTZ NOT NULL
            )"
        ))
        .execute(&self.pool)
        .await?;
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {DOCS_SCHEMA}.knowledge_articles (
                article_id TEXT PRIMARY KEY,
                organization_id TEXT NOT NULL,
                document_id TEXT REFERENCES {DOCS_SCHEMA}.documents(document_id) ON DELETE SET NULL,
                category_id TEXT REFERENCES {DOCS_SCHEMA}.knowledge_categories(category_id) ON DELETE SET NULL,
                title TEXT NOT NULL,
                labels JSONB NOT NULL DEFAULT '[]'::jsonb,
                status TEXT NOT NULL DEFAULT 'published',
                published_by TEXT NOT NULL,
                published_at TIMESTAMPTZ NOT NULL,
                updated_at TIMESTAMPTZ NOT NULL
            )"
        ))
        .execute(&self.pool)
        .await?;
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {DOCS_SCHEMA}.knowledge_search_logs (
                log_id TEXT PRIMARY KEY,
                organization_id TEXT NOT NULL,
                query TEXT NOT NULL,
                result_count INTEGER NOT NULL DEFAULT 0,
                asked_by TEXT NOT NULL,
                retrieval_mode TEXT NOT NULL DEFAULT 'keyword',
                created_at TIMESTAMPTZ NOT NULL
            )"
        ))
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    // — 分类树 —

    /// 新建分类（parent_id=None 为根分类）。
    pub async fn create_category(&self, new: NewCategory) -> Result<KnowledgeCategory, DocsError> {
        if new.name.trim().is_empty() {
            return Err(DocsError::Validation("category name must not be empty".into()));
        }
        let now = Utc::now();
        let category_id = format!("kcat-{}", Uuid::new_v4());
        sqlx::query(&format!(
            "INSERT INTO {DOCS_SCHEMA}.knowledge_categories
                (category_id, organization_id, name, parent_id, sort_order, created_at, updated_at)
             VALUES ($1,$2,$3,$4,$5,$6,$7)"
        ))
        .bind(&category_id)
        .bind(&self.organization_id)
        .bind(&new.name)
        .bind(&new.parent_id)
        .bind(new.sort_order)
        .bind(now)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(KnowledgeCategory {
            category_id,
            organization_id: self.organization_id.clone(),
            name: new.name,
            parent_id: new.parent_id,
            sort_order: new.sort_order,
            created_at: now,
            updated_at: now,
        })
    }

    /// 列出某父分类下的直接子分类（parent_id=None 列根分类·按 sort_order 升序）。
    pub async fn list_categories(
        &self,
        parent_id: Option<&str>,
    ) -> Result<Vec<KnowledgeCategory>, DocsError> {
        let rows: Vec<CategoryRow> = match parent_id {
            Some(pid) => {
                sqlx::query_as(&format!(
                    "SELECT category_id, organization_id, name, parent_id, sort_order, created_at, updated_at
                     FROM {DOCS_SCHEMA}.knowledge_categories
                     WHERE organization_id = $1 AND parent_id = $2
                     ORDER BY sort_order ASC, created_at ASC"
                ))
                .bind(&self.organization_id)
                .bind(pid)
                .fetch_all(&self.pool)
                .await?
            }
            None => {
                sqlx::query_as(&format!(
                    "SELECT category_id, organization_id, name, parent_id, sort_order, created_at, updated_at
                     FROM {DOCS_SCHEMA}.knowledge_categories
                     WHERE organization_id = $1 AND parent_id IS NULL
                     ORDER BY sort_order ASC, created_at ASC"
                ))
                .bind(&self.organization_id)
                .fetch_all(&self.pool)
                .await?
            }
        };
        rows.into_iter().map(CategoryRow::into_domain).collect()
    }

    // — 文章 —

    /// 发布一篇文章（起始 published）。
    pub async fn publish_article(&self, new: NewArticle) -> Result<KnowledgeArticle, DocsError> {
        if new.title.trim().is_empty() {
            return Err(DocsError::Validation("article title must not be empty".into()));
        }
        if new.published_by.trim().is_empty() {
            return Err(DocsError::Validation("published_by must not be empty".into()));
        }
        let now = Utc::now();
        let article_id = format!("kart-{}", Uuid::new_v4());
        let labels_json = serde_json::to_value(&new.labels)
            .map_err(|e| DocsError::Validation(format!("labels serialize: {e}")))?;
        sqlx::query(&format!(
            "INSERT INTO {DOCS_SCHEMA}.knowledge_articles
                (article_id, organization_id, document_id, category_id, title, labels, status, published_by, published_at, updated_at)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)"
        ))
        .bind(&article_id)
        .bind(&self.organization_id)
        .bind(&new.document_id)
        .bind(&new.category_id)
        .bind(&new.title)
        .bind(&labels_json)
        .bind(ArticleStatus::Published.as_str())
        .bind(&new.published_by)
        .bind(now)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(KnowledgeArticle {
            article_id,
            organization_id: self.organization_id.clone(),
            document_id: new.document_id,
            category_id: new.category_id,
            title: new.title,
            labels: new.labels,
            status: ArticleStatus::Published,
            published_by: new.published_by,
            published_at: now,
            updated_at: now,
        })
    }

    /// 列出某分类下的已发布文章（category_id=None 列未分类·按 published_at 倒序·limit）。
    pub async fn list_articles(
        &self,
        category_id: Option<&str>,
        limit: i64,
    ) -> Result<Vec<KnowledgeArticle>, DocsError> {
        let rows: Vec<ArticleRow> = match category_id {
            Some(cid) => {
                sqlx::query_as(&format!(
                    "SELECT article_id, organization_id, document_id, category_id, title, labels, status, published_by, published_at, updated_at
                     FROM {DOCS_SCHEMA}.knowledge_articles
                     WHERE organization_id = $1 AND category_id = $2 AND status = 'published'
                     ORDER BY published_at DESC LIMIT $3"
                ))
                .bind(&self.organization_id)
                .bind(cid)
                .bind(limit)
                .fetch_all(&self.pool)
                .await?
            }
            None => {
                sqlx::query_as(&format!(
                    "SELECT article_id, organization_id, document_id, category_id, title, labels, status, published_by, published_at, updated_at
                     FROM {DOCS_SCHEMA}.knowledge_articles
                     WHERE organization_id = $1 AND category_id IS NULL AND status = 'published'
                     ORDER BY published_at DESC LIMIT $2"
                ))
                .bind(&self.organization_id)
                .bind(limit)
                .fetch_all(&self.pool)
                .await?
            }
        };
        rows.into_iter().map(ArticleRow::into_domain).collect()
    }

    // — 搜索骨架 —

    /// 关键词搜索文章（标题 + labels JSON 文本 ILIKE·只返回已发布·记搜索日志）。
    ///
    /// 全文向量语义检索（[`RetrievalMode::Semantic`]）后置。
    /// 与 EOS enterprise_knowledge_search_logs 对齐：每次搜索记一条日志（query + result_count）。
    pub async fn search_articles(
        &self,
        query: &str,
        asked_by: &str,
        limit: i64,
    ) -> Result<Vec<SearchHit>, DocsError> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Err(DocsError::Validation("query must not be empty".into()));
        }
        let pattern = format!("%{trimmed}%");
        let rows: Vec<SearchHitRow> = sqlx::query_as(&format!(
            "SELECT article_id, title, category_id
             FROM {DOCS_SCHEMA}.knowledge_articles
             WHERE organization_id = $1 AND status = 'published'
               AND (title ILIKE $2 OR labels::text ILIKE $2)
             ORDER BY published_at DESC LIMIT $3"
        ))
        .bind(&self.organization_id)
        .bind(&pattern)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        let hits: Vec<SearchHit> = rows
            .into_iter()
            .map(|r| SearchHit {
                article_id: r.article_id,
                title: r.title,
                category_id: r.category_id,
            })
            .collect();
        // 记搜索日志（骨架·keyword 模式）。
        self.log_search(trimmed, hits.len() as i32, asked_by, RetrievalMode::Keyword)
            .await?;
        Ok(hits)
    }

    /// 记一条搜索日志。
    pub async fn log_search(
        &self,
        query: &str,
        result_count: i32,
        asked_by: &str,
        mode: RetrievalMode,
    ) -> Result<(), DocsError> {
        let now = Utc::now();
        let log_id = format!("ksl-{}", Uuid::new_v4());
        sqlx::query(&format!(
            "INSERT INTO {DOCS_SCHEMA}.knowledge_search_logs
                (log_id, organization_id, query, result_count, asked_by, retrieval_mode, created_at)
             VALUES ($1,$2,$3,$4,$5,$6,$7)"
        ))
        .bind(&log_id)
        .bind(&self.organization_id)
        .bind(query)
        .bind(result_count)
        .bind(asked_by)
        .bind(mode.as_str())
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}

// ── sqlx 行映射 ───────────────────────────────────────────────────────────────

#[derive(sqlx::FromRow)]
struct CategoryRow {
    category_id: String,
    organization_id: String,
    name: String,
    parent_id: Option<String>,
    sort_order: i32,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl CategoryRow {
    fn into_domain(self) -> Result<KnowledgeCategory, DocsError> {
        Ok(KnowledgeCategory {
            category_id: self.category_id,
            organization_id: self.organization_id,
            name: self.name,
            parent_id: self.parent_id,
            sort_order: self.sort_order,
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }
}

#[derive(sqlx::FromRow)]
struct ArticleRow {
    article_id: String,
    organization_id: String,
    document_id: Option<String>,
    category_id: Option<String>,
    title: String,
    labels: serde_json::Value,
    status: String,
    published_by: String,
    published_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl ArticleRow {
    fn into_domain(self) -> Result<KnowledgeArticle, DocsError> {
        let labels: Vec<String> = serde_json::from_value(self.labels).unwrap_or_default();
        Ok(KnowledgeArticle {
            article_id: self.article_id,
            organization_id: self.organization_id,
            document_id: self.document_id,
            category_id: self.category_id,
            title: self.title,
            labels,
            status: ArticleStatus::parse(&self.status)?,
            published_by: self.published_by,
            published_at: self.published_at,
            updated_at: self.updated_at,
        })
    }
}

#[derive(sqlx::FromRow)]
struct SearchHitRow {
    article_id: String,
    title: String,
    category_id: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enum_roundtrips() {
        for s in [ArticleStatus::Published, ArticleStatus::Archived] {
            assert_eq!(ArticleStatus::parse(s.as_str()).unwrap(), s);
        }
        assert!(ArticleStatus::parse("draft").is_err());
        for m in [RetrievalMode::Keyword, RetrievalMode::Semantic] {
            assert_eq!(RetrievalMode::parse(m.as_str()).unwrap(), m);
        }
        assert!(RetrievalMode::parse("magic").is_err());
    }

    /// 集成：分类树 + 发文章 + 关键词搜索骨架（DOCS_DATABASE_URL 未设 graceful skip）。
    #[tokio::test]
    async fn integration_categories_articles_search() {
        use crate::document::DocumentStore;
        use sqlx::postgres::PgPoolOptions;
        let url = match std::env::var("DOCS_DATABASE_URL") {
            Ok(u) => u,
            Err(_) => {
                eprintln!("[integration_categories_articles_search] DOCS_DATABASE_URL not set — skipping");
                return;
            }
        };
        let pool = PgPoolOptions::new().max_connections(2).connect(&url).await.expect("connect");
        // document store 先建 schema（含 documents 表·knowledge_articles FK 依赖）。
        DocumentStore::with_organization(pool.clone(), "org-test")
            .ensure_schema()
            .await
            .expect("doc ensure_schema");
        let store = KnowledgeStore::with_organization(pool, "org-test");
        store.ensure_schema().await.expect("ensure_schema");
        store.ensure_schema().await.expect("idempotent");

        // 分类树：根 → 子
        let root = store
            .create_category(NewCategory { name: "工程".into(), parent_id: None, sort_order: 0 })
            .await
            .expect("root cat");
        let child = store
            .create_category(NewCategory {
                name: "部署".into(),
                parent_id: Some(root.category_id.clone()),
                sort_order: 0,
            })
            .await
            .expect("child cat");
        let roots = store.list_categories(None).await.expect("roots");
        assert!(roots.iter().any(|c| c.category_id == root.category_id));
        let children = store.list_categories(Some(&root.category_id)).await.expect("children");
        assert_eq!(children.len(), 1);
        assert_eq!(children[0].category_id, child.category_id);

        // 发文章 + 搜索
        store
            .publish_article(NewArticle {
                document_id: None,
                category_id: Some(child.category_id.clone()),
                title: "宇上部署手册".into(),
                labels: vec!["deploy".into(), "ops".into()],
                published_by: "person:alice".into(),
            })
            .await
            .expect("publish");
        let hits = store.search_articles("部署", "person:bob", 10).await.expect("search");
        assert_eq!(hits.len(), 1);
        assert!(hits[0].title.contains("部署"));
        // 空 query 拒绝
        assert!(store.search_articles("  ", "person:bob", 10).await.is_err());
        // 不命中
        let none = store.search_articles("zzz不存在", "person:bob", 10).await.expect("no hit");
        assert!(none.is_empty());
    }
}
