//! office-docs — AgentOS X 办公套件 · 文档知识库（A-3·部分重塑自 EOS docs 域）。
//!
//! 从 EOS control-plane 的 docs 域（migration 0018 docs_knowledge / 0080
//! document_collaboration_closure / 0082 knowledge_search_closure）**提取领域逻辑重塑成单租户**：
//! 删多租户外壳（每表 organization_id WHERE scope / Root↔Customer 同步 / 跨租户 RBAC），
//! organization_id 退化为 [`office_suite_core::InstanceContext`] 实例级常量。
//!
//! # 模块
//! - [`document`]：文档（多版本 / 版本历史 / 状态机）+ 本地 ACL（单机本地角色·非多租户 scope）。
//! - [`knowledge`]：知识库（文章 / 分类树 / 搜索骨架）。
//!
//! # 边界（方案 §2.4）
//! 本 crate 只做**业务知识库**。代码 / 工程文档让位 Forgejo + Forge，不重造代码托管。
//!
//! # 重塑诚实标注
//! - EOS docs 源**未生产验证**，重塑可能丢语义。
//! - 版本历史（[`document::DocumentVersion`]）**在 EOS 不存在**——EOS 文档是单行 JSONB（`content`
//!   就地覆盖、只留 `updated_at`，无历史）。本 crate 按单租户**新增** `docs.document_versions` 表
//!   做不可变版本历史，属重塑新增·非照搬。
//! - ACL 删 EOS 的 `inherited_from_space` / `exception` 多租户空间继承语义，改单机本地角色直授。
//! - 搜索（[`knowledge::KnowledgeStore::search_articles`]）当前是**关键词 ILIKE 骨架**，
//!   全文 / 向量语义检索后置。
//!
//! # schema 策略
//! 独立 `docs` schema（同内置 PG 进程·与 office/fapiao/gating/memory 隔离）。首启幂等自建
//! （各 store `ensure_schema`·与 `migrations/0001_docs_schema.sql` 一致）。查询全用
//! `sqlx::query` / `sqlx::query_as` 运行时检查·禁 `query!` 编译期宏（对齐 pg_embedded 风格）。

pub mod capability;
pub mod document;
pub mod knowledge;

pub use capability::register_docs_capabilities;
pub use document::{
    AccessLevel, Document, DocumentAclEntry, DocumentStatus, DocumentStore, DocumentVersion,
    DocType, NewDocument, Space, SpaceStatus, SpaceType, SubjectKind, DOCS_SCHEMA,
};
pub use knowledge::{
    ArticleStatus, KnowledgeArticle, KnowledgeCategory, KnowledgeStore, NewArticle, NewCategory,
    RetrievalMode, SearchHit,
};

use thiserror::Error;

/// 文档知识库统一错误。
#[derive(Debug, Error)]
pub enum DocsError {
    /// 内置 PG 错误。
    #[error("database error: {0}")]
    Db(#[from] sqlx::Error),
    /// 资源未找到（document/space/article/category id）。
    #[error("not found: {0}")]
    NotFound(String),
    /// 入参校验失败。
    #[error("validation: {0}")]
    Validation(String),
    /// 非法状态流转。
    #[error("illegal status transition: {from} -> {to}")]
    IllegalTransition { from: String, to: String },
    /// 落库枚举值无法解析（数据损坏 / 跨版本不兼容）。
    #[error("invalid enum value: {0}")]
    InvalidEnum(String),
}

// ── capability dispatch ───────────────────────────────────────────────────────

/// 文档知识库 capability 路由入口。
///
/// args 结构：
/// - `office.docs.document.create`：`{"space_id":str, "title":str, "slug":str, "doc_type"?:"doc"|"sheet"|"wiki", "author_principal":str}`
/// - `office.docs.document.update`：`{"document_id":str, "content":Value, "change_note"?:str, "edited_by":str}`
///   注：update 只写新版本（save_version）；状态流转用 action="transition"：`{"document_id":str, "action":"transition", "to":"published"|"archived"}`
/// - `office.docs.document.acl`：`{"document_id":str, "subject_kind":"principal"|"role"|"everyone", "subject_id"?:str, "access_level":"viewer"|"commenter"|"editor"|"owner", "granted_by":str}`
/// - `office.docs.knowledge.write`：`{"title":str, "published_by":str, "document_id"?:str, "category_id"?:str, "labels"?:[str]}`
/// - `office.docs.search`：`{"query":str, "asked_by":str, "limit"?:i64}`
pub async fn dispatch(
    cap_id: &str,
    args: serde_json::Value,
    ctx: &office_suite_core::InstanceContext,
    backend: &office_suite_core::OfficePgBackend,
) -> Result<serde_json::Value, office_suite_core::OfficeDispatchError> {
    use capability::capability_ids as ids;
    use document::{AccessLevel, DocType, DocumentStatus, NewDocument, SubjectKind};
    use knowledge::NewArticle;
    use office_suite_core::OfficeDispatchError;

    let pool = backend.pool().clone();

    match cap_id {
        // ── 新建文档 ──────────────────────────────────────────────────────────
        ids::CREATE_DOCUMENT => {
            let store = DocumentStore::new(pool, ctx);
            let space_id = args["space_id"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("space_id required".into()))?;
            let title = args["title"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("title required".into()))?;
            let slug = args["slug"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("slug required".into()))?;
            let doc_type_str = args["doc_type"].as_str().unwrap_or("doc");
            let doc_type = DocType::parse(doc_type_str)
                .map_err(|e| OfficeDispatchError::Validation(e.to_string()))?;
            let author_principal = args["author_principal"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("author_principal required".into()))?;
            let doc = store
                .create_document(NewDocument {
                    space_id: space_id.to_string(),
                    title: title.to_string(),
                    slug: slug.to_string(),
                    doc_type,
                    author_principal: author_principal.to_string(),
                })
                .await
                .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
            Ok(serde_json::to_value(doc)?)
        }

        // ── 更新文档（保存新版本 or 状态流转） ────────────────────────────────
        ids::UPDATE_DOCUMENT => {
            let store = DocumentStore::new(pool, ctx);
            let document_id = args["document_id"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("document_id required".into()))?;
            // action="transition" 走状态流转；其余（含缺省）走 save_version
            let action = args["action"].as_str().unwrap_or("save_version");
            match action {
                "transition" => {
                    let to_str = args["to"]
                        .as_str()
                        .ok_or_else(|| OfficeDispatchError::Validation("to required".into()))?;
                    let to = DocumentStatus::parse(to_str)
                        .map_err(|e| OfficeDispatchError::Validation(e.to_string()))?;
                    let doc = store
                        .transition_status(document_id, to)
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(doc)?)
                }
                _ => {
                    let content = args["content"].clone();
                    let change_note = args["change_note"].as_str();
                    let edited_by = args["edited_by"]
                        .as_str()
                        .ok_or_else(|| OfficeDispatchError::Validation("edited_by required".into()))?;
                    let version = store
                        .save_version(document_id, content, change_note, edited_by)
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(version)?)
                }
            }
        }

        // ── 文档 ACL 管理（幂等授权） ─────────────────────────────────────────
        ids::MANAGE_ACL => {
            let store = DocumentStore::new(pool, ctx);
            let document_id = args["document_id"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("document_id required".into()))?;
            let subject_kind_str = args["subject_kind"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("subject_kind required".into()))?;
            let subject_kind = SubjectKind::parse(subject_kind_str)
                .map_err(|e| OfficeDispatchError::Validation(e.to_string()))?;
            // everyone 时 subject_id 可省
            let subject_id = args["subject_id"].as_str().unwrap_or("");
            let access_level_str = args["access_level"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("access_level required".into()))?;
            let access_level = AccessLevel::parse(access_level_str)
                .map_err(|e| OfficeDispatchError::Validation(e.to_string()))?;
            let granted_by = args["granted_by"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("granted_by required".into()))?;
            let entry = store
                .grant_access(document_id, subject_kind, subject_id, access_level, granted_by)
                .await
                .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
            Ok(serde_json::to_value(entry)?)
        }

        // ── 知识库文章（发布） ────────────────────────────────────────────────
        ids::WRITE_ARTICLE => {
            let store = KnowledgeStore::new(pool, ctx);
            let title = args["title"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("title required".into()))?;
            let published_by = args["published_by"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("published_by required".into()))?;
            let document_id = args["document_id"].as_str().map(str::to_string);
            let category_id = args["category_id"].as_str().map(str::to_string);
            let labels: Vec<String> = args["labels"]
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            let article = store
                .publish_article(NewArticle {
                    document_id,
                    category_id,
                    title: title.to_string(),
                    labels,
                    published_by: published_by.to_string(),
                })
                .await
                .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
            Ok(serde_json::to_value(article)?)
        }

        // ── 检索（知识库关键词搜索·骨架·ILIKE·全文/语义后置） ────────────────
        ids::SEARCH => {
            let store = KnowledgeStore::new(pool, ctx);
            let query = args["query"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("query required".into()))?;
            let asked_by = args["asked_by"].as_str().unwrap_or("system");
            let limit = args["limit"].as_i64().unwrap_or(20);
            // 诚实标桩：search_articles 当前是标题 ILIKE 骨架·语义检索后置
            let hits = store
                .search_articles(query, asked_by, limit)
                .await
                .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
            Ok(serde_json::to_value(hits)?)
        }

        _ => Err(office_suite_core::OfficeDispatchError::UnknownCapability(cap_id.to_string())),
    }
}
