//! 文档（多版本 / 版本历史 / 状态机）+ 本地 ACL（重塑自 EOS enterprise_documents /
//! enterprise_document_acl_entries·删多租户外壳）。
//!
//! 单租户：organization_id 取自 [`InstanceContext`] 实例级常量，不做跨租户 WHERE scope。
//! 版本历史为重塑新增（EOS 文档是单行 JSONB 就地覆盖、无历史）。

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use uuid::Uuid;

use office_suite_core::InstanceContext;

use crate::DocsError;

/// 文档知识库专用 PG schema 名（与 office/fapiao/memory 隔离·改名断链）。
pub const DOCS_SCHEMA: &str = "docs";

// ── 空间 ────────────────────────────────────────────────────────────────────

/// 空间类型（重塑自 EOS space_type）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpaceType {
    /// 个人空间。
    Personal,
    /// 团队空间。
    Team,
    /// 知识库空间。
    KnowledgeBase,
}

impl SpaceType {
    /// 稳定落库字符串。
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Personal => "personal",
            Self::Team => "team",
            Self::KnowledgeBase => "knowledge_base",
        }
    }
    /// 从落库字符串解析。
    pub fn parse(s: &str) -> Result<Self, DocsError> {
        match s {
            "personal" => Ok(Self::Personal),
            "team" => Ok(Self::Team),
            "knowledge_base" => Ok(Self::KnowledgeBase),
            other => Err(DocsError::InvalidEnum(format!("space_type: {other}"))),
        }
    }
}

/// 空间状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpaceStatus {
    Active,
    Archived,
}

impl SpaceStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Archived => "archived",
        }
    }
    pub fn parse(s: &str) -> Result<Self, DocsError> {
        match s {
            "active" => Ok(Self::Active),
            "archived" => Ok(Self::Archived),
            other => Err(DocsError::InvalidEnum(format!("space_status: {other}"))),
        }
    }
}

/// 空间记录。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Space {
    pub space_id: String,
    pub organization_id: String,
    pub name: String,
    pub space_type: SpaceType,
    /// 属主 principal（人/agent 对等）。
    pub owner_principal: String,
    pub status: SpaceStatus,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

// ── 文档 ────────────────────────────────────────────────────────────────────

/// 文档类型（重塑自 EOS doc_type）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DocType {
    /// 富文档。
    Doc,
    /// 表格。
    Sheet,
    /// wiki 页。
    Wiki,
}

impl DocType {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Doc => "doc",
            Self::Sheet => "sheet",
            Self::Wiki => "wiki",
        }
    }
    pub fn parse(s: &str) -> Result<Self, DocsError> {
        match s {
            "doc" => Ok(Self::Doc),
            "sheet" => Ok(Self::Sheet),
            "wiki" => Ok(Self::Wiki),
            other => Err(DocsError::InvalidEnum(format!("doc_type: {other}"))),
        }
    }
}

/// 文档状态机：draft → published →（archived）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DocumentStatus {
    Draft,
    Published,
    Archived,
}

impl DocumentStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Published => "published",
            Self::Archived => "archived",
        }
    }
    pub fn parse(s: &str) -> Result<Self, DocsError> {
        match s {
            "draft" => Ok(Self::Draft),
            "published" => Ok(Self::Published),
            "archived" => Ok(Self::Archived),
            other => Err(DocsError::InvalidEnum(format!("document_status: {other}"))),
        }
    }
    /// 是否终态（archived 终态·不可再转）。
    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Archived)
    }
    /// 状态流转合法性：draft→published / (draft|published)→archived。
    pub fn can_transition_to(&self, to: DocumentStatus) -> bool {
        use DocumentStatus::*;
        matches!(
            (self, to),
            (Draft, Published) | (Draft, Archived) | (Published, Archived)
        )
    }
}

/// 文档头（content 不在头表·在 [`DocumentVersion`]·头表持 current_version 指针）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Document {
    pub document_id: String,
    pub organization_id: String,
    pub space_id: String,
    pub title: String,
    pub slug: String,
    pub doc_type: DocType,
    pub status: DocumentStatus,
    /// 当前版本号（0=尚无内容版本）。
    pub current_version: i32,
    pub author_principal: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 新建文档入参（id/版本/状态/时间由 store 生成）。
#[derive(Debug, Clone)]
pub struct NewDocument {
    pub space_id: String,
    pub title: String,
    pub slug: String,
    pub doc_type: DocType,
    pub author_principal: String,
}

/// 一个不可变文档版本（版本历史·重塑新增·EOS 无）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DocumentVersion {
    pub version_id: String,
    pub document_id: String,
    pub organization_id: String,
    pub version_no: i32,
    pub content: serde_json::Value,
    pub change_note: Option<String>,
    pub edited_by: String,
    pub created_at: DateTime<Utc>,
}

// ── ACL ─────────────────────────────────────────────────────────────────────

/// ACL 授权主体类型（单机本地·删 EOS 多租户 subject_type 继承语义）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubjectKind {
    /// 具体 principal（人/agent）。
    Principal,
    /// 本地角色。
    Role,
    /// 全员。
    Everyone,
}

impl SubjectKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Principal => "principal",
            Self::Role => "role",
            Self::Everyone => "everyone",
        }
    }
    pub fn parse(s: &str) -> Result<Self, DocsError> {
        match s {
            "principal" => Ok(Self::Principal),
            "role" => Ok(Self::Role),
            "everyone" => Ok(Self::Everyone),
            other => Err(DocsError::InvalidEnum(format!("subject_kind: {other}"))),
        }
    }
}

/// 访问级别（有序·viewer < commenter < editor < owner）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccessLevel {
    /// 只读。
    Viewer,
    /// 可评论（含只读）。
    Commenter,
    /// 可编辑（含评论/只读）。
    Editor,
    /// 属主（含全部·可改 ACL / 归档）。
    Owner,
}

impl AccessLevel {
    /// 有序 rank（比较权限高低·派生 Ord 已按定义序·此处给显式数值供落库/审计）。
    pub fn rank(&self) -> u8 {
        match self {
            Self::Viewer => 0,
            Self::Commenter => 1,
            Self::Editor => 2,
            Self::Owner => 3,
        }
    }
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Viewer => "viewer",
            Self::Commenter => "commenter",
            Self::Editor => "editor",
            Self::Owner => "owner",
        }
    }
    pub fn parse(s: &str) -> Result<Self, DocsError> {
        match s {
            "viewer" => Ok(Self::Viewer),
            "commenter" => Ok(Self::Commenter),
            "editor" => Ok(Self::Editor),
            "owner" => Ok(Self::Owner),
            other => Err(DocsError::InvalidEnum(format!("access_level: {other}"))),
        }
    }
    /// 是否满足所需级别（如 editor 满足 commenter 要求）。
    pub fn satisfies(&self, required: AccessLevel) -> bool {
        self.rank() >= required.rank()
    }
}

/// 一条 ACL 授权。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DocumentAclEntry {
    pub acl_id: String,
    pub document_id: String,
    pub organization_id: String,
    pub subject_kind: SubjectKind,
    pub subject_id: String,
    pub access_level: AccessLevel,
    pub granted_by: String,
    pub created_at: DateTime<Utc>,
}

// ── Store ───────────────────────────────────────────────────────────────────

/// 文档 store（持内置 PG 池 + 实例上下文·单租户）。
#[derive(Clone)]
pub struct DocumentStore {
    pool: PgPool,
    organization_id: String,
}

impl DocumentStore {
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

    /// 幂等建 docs schema 及表（与 migrations/0001 一致·首启自建·空库零数据）。
    pub async fn ensure_schema(&self) -> Result<(), DocsError> {
        sqlx::query(&format!("CREATE SCHEMA IF NOT EXISTS {DOCS_SCHEMA}"))
            .execute(&self.pool)
            .await?;
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {DOCS_SCHEMA}.spaces (
                space_id TEXT PRIMARY KEY,
                organization_id TEXT NOT NULL,
                name TEXT NOT NULL,
                space_type TEXT NOT NULL DEFAULT 'team',
                owner_principal TEXT NOT NULL,
                status TEXT NOT NULL DEFAULT 'active',
                created_at TIMESTAMPTZ NOT NULL,
                updated_at TIMESTAMPTZ NOT NULL
            )"
        ))
        .execute(&self.pool)
        .await?;
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {DOCS_SCHEMA}.documents (
                document_id TEXT PRIMARY KEY,
                organization_id TEXT NOT NULL,
                space_id TEXT NOT NULL REFERENCES {DOCS_SCHEMA}.spaces(space_id) ON DELETE CASCADE,
                title TEXT NOT NULL,
                slug TEXT NOT NULL,
                doc_type TEXT NOT NULL DEFAULT 'doc',
                status TEXT NOT NULL DEFAULT 'draft',
                current_version INTEGER NOT NULL DEFAULT 0,
                author_principal TEXT NOT NULL,
                created_at TIMESTAMPTZ NOT NULL,
                updated_at TIMESTAMPTZ NOT NULL,
                UNIQUE (space_id, slug)
            )"
        ))
        .execute(&self.pool)
        .await?;
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {DOCS_SCHEMA}.document_versions (
                version_id TEXT PRIMARY KEY,
                document_id TEXT NOT NULL REFERENCES {DOCS_SCHEMA}.documents(document_id) ON DELETE CASCADE,
                organization_id TEXT NOT NULL,
                version_no INTEGER NOT NULL,
                content JSONB NOT NULL DEFAULT '{{}}'::jsonb,
                change_note TEXT,
                edited_by TEXT NOT NULL,
                created_at TIMESTAMPTZ NOT NULL,
                UNIQUE (document_id, version_no)
            )"
        ))
        .execute(&self.pool)
        .await?;
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {DOCS_SCHEMA}.document_acl (
                acl_id TEXT PRIMARY KEY,
                document_id TEXT NOT NULL REFERENCES {DOCS_SCHEMA}.documents(document_id) ON DELETE CASCADE,
                organization_id TEXT NOT NULL,
                subject_kind TEXT NOT NULL,
                subject_id TEXT NOT NULL DEFAULT '',
                access_level TEXT NOT NULL DEFAULT 'viewer',
                granted_by TEXT NOT NULL,
                created_at TIMESTAMPTZ NOT NULL,
                UNIQUE (document_id, subject_kind, subject_id)
            )"
        ))
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    // — 空间 —

    /// 新建空间。
    pub async fn create_space(
        &self,
        name: &str,
        space_type: SpaceType,
        owner_principal: &str,
    ) -> Result<Space, DocsError> {
        if name.trim().is_empty() {
            return Err(DocsError::Validation("space name must not be empty".into()));
        }
        if owner_principal.trim().is_empty() {
            return Err(DocsError::Validation("owner_principal must not be empty".into()));
        }
        let now = Utc::now();
        let space_id = format!("spc-{}", Uuid::new_v4());
        sqlx::query(&format!(
            "INSERT INTO {DOCS_SCHEMA}.spaces
                (space_id, organization_id, name, space_type, owner_principal, status, created_at, updated_at)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8)"
        ))
        .bind(&space_id)
        .bind(&self.organization_id)
        .bind(name)
        .bind(space_type.as_str())
        .bind(owner_principal)
        .bind(SpaceStatus::Active.as_str())
        .bind(now)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(Space {
            space_id,
            organization_id: self.organization_id.clone(),
            name: name.to_string(),
            space_type,
            owner_principal: owner_principal.to_string(),
            status: SpaceStatus::Active,
            created_at: now,
            updated_at: now,
        })
    }

    /// 按名称读空间（组织内·取第一个匹配·用于自动归档等按名找默认空间）。
    pub async fn get_space_by_name(&self, name: &str) -> Result<Space, DocsError> {
        let row: Option<SpaceRow> = sqlx::query_as(&format!(
            "SELECT space_id, organization_id, name, space_type, owner_principal, status, created_at, updated_at
             FROM {DOCS_SCHEMA}.spaces
             WHERE organization_id = $1 AND name = $2
             LIMIT 1"
        ))
        .bind(&self.organization_id)
        .bind(name)
        .fetch_optional(&self.pool)
        .await?;
        row.ok_or_else(|| DocsError::NotFound(format!("space name={name}")))?
            .into_domain()
    }

    // — 文档头 —

    /// 新建文档（起始 draft·current_version=0·内容由 save_version 写入）。
    pub async fn create_document(&self, new: NewDocument) -> Result<Document, DocsError> {
        if new.title.trim().is_empty() {
            return Err(DocsError::Validation("title must not be empty".into()));
        }
        if new.slug.trim().is_empty() {
            return Err(DocsError::Validation("slug must not be empty".into()));
        }
        let now = Utc::now();
        let document_id = format!("doc-{}", Uuid::new_v4());
        sqlx::query(&format!(
            "INSERT INTO {DOCS_SCHEMA}.documents
                (document_id, organization_id, space_id, title, slug, doc_type, status,
                 current_version, author_principal, created_at, updated_at)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11)"
        ))
        .bind(&document_id)
        .bind(&self.organization_id)
        .bind(&new.space_id)
        .bind(&new.title)
        .bind(&new.slug)
        .bind(new.doc_type.as_str())
        .bind(DocumentStatus::Draft.as_str())
        .bind(0_i32)
        .bind(&new.author_principal)
        .bind(now)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(Document {
            document_id,
            organization_id: self.organization_id.clone(),
            space_id: new.space_id,
            title: new.title,
            slug: new.slug,
            doc_type: new.doc_type,
            status: DocumentStatus::Draft,
            current_version: 0,
            author_principal: new.author_principal,
            created_at: now,
            updated_at: now,
        })
    }

    /// 读文档头。
    pub async fn get_document(&self, document_id: &str) -> Result<Document, DocsError> {
        let row: Option<DocumentRow> = sqlx::query_as(&format!(
            "SELECT document_id, organization_id, space_id, title, slug, doc_type, status,
                    current_version, author_principal, created_at, updated_at
             FROM {DOCS_SCHEMA}.documents
             WHERE document_id = $1 AND organization_id = $2"
        ))
        .bind(document_id)
        .bind(&self.organization_id)
        .fetch_optional(&self.pool)
        .await?;
        row.ok_or_else(|| DocsError::NotFound(document_id.to_string()))?
            .into_domain()
    }

    /// 列出某空间的文档（按 created_at 倒序·limit）。
    pub async fn list_documents(
        &self,
        space_id: &str,
        limit: i64,
    ) -> Result<Vec<Document>, DocsError> {
        let rows: Vec<DocumentRow> = sqlx::query_as(&format!(
            "SELECT document_id, organization_id, space_id, title, slug, doc_type, status,
                    current_version, author_principal, created_at, updated_at
             FROM {DOCS_SCHEMA}.documents
             WHERE organization_id = $1 AND space_id = $2
             ORDER BY created_at DESC LIMIT $3"
        ))
        .bind(&self.organization_id)
        .bind(space_id)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(DocumentRow::into_domain).collect()
    }

    /// 列出组织内全部文档（数据导出用 · 不分空间）。
    pub async fn list_all_documents(&self, limit: i64) -> Result<Vec<Document>, DocsError> {
        let rows: Vec<DocumentRow> = sqlx::query_as(&format!(
            "SELECT document_id, organization_id, space_id, title, slug, doc_type, status,
                    current_version, author_principal, created_at, updated_at
             FROM {DOCS_SCHEMA}.documents
             WHERE organization_id = $1
             ORDER BY created_at DESC LIMIT $2"
        ))
        .bind(&self.organization_id)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(DocumentRow::into_domain).collect()
    }

    /// 文档状态流转（校合法性·拦非法跳变）。
    pub async fn transition_status(
        &self,
        document_id: &str,
        to: DocumentStatus,
    ) -> Result<Document, DocsError> {
        let current = self.get_document(document_id).await?;
        if !current.status.can_transition_to(to) {
            return Err(DocsError::IllegalTransition {
                from: current.status.as_str().to_string(),
                to: to.as_str().to_string(),
            });
        }
        let now = Utc::now();
        sqlx::query(&format!(
            "UPDATE {DOCS_SCHEMA}.documents SET status = $1, updated_at = $2
             WHERE document_id = $3 AND organization_id = $4"
        ))
        .bind(to.as_str())
        .bind(now)
        .bind(document_id)
        .bind(&self.organization_id)
        .execute(&self.pool)
        .await?;
        self.get_document(document_id).await
    }

    // — 版本历史 —

    /// 保存一个新版本（version_no = current_version + 1·递增·更新头表当前版本指针）。
    ///
    /// 不可变追加：每次保存产生一行永久版本历史。重塑新增（EOS 无此能力）。
    pub async fn save_version(
        &self,
        document_id: &str,
        content: serde_json::Value,
        change_note: Option<&str>,
        edited_by: &str,
    ) -> Result<DocumentVersion, DocsError> {
        if edited_by.trim().is_empty() {
            return Err(DocsError::Validation("edited_by must not be empty".into()));
        }
        let doc = self.get_document(document_id).await?;
        if doc.status.is_terminal() {
            return Err(DocsError::Validation(
                "cannot save version on archived document".into(),
            ));
        }
        let next_no = doc.current_version + 1;
        let now = Utc::now();
        let version_id = format!("docv-{}", Uuid::new_v4());
        sqlx::query(&format!(
            "INSERT INTO {DOCS_SCHEMA}.document_versions
                (version_id, document_id, organization_id, version_no, content, change_note, edited_by, created_at)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8)"
        ))
        .bind(&version_id)
        .bind(document_id)
        .bind(&self.organization_id)
        .bind(next_no)
        .bind(&content)
        .bind(change_note)
        .bind(edited_by)
        .bind(now)
        .execute(&self.pool)
        .await?;
        sqlx::query(&format!(
            "UPDATE {DOCS_SCHEMA}.documents SET current_version = $1, updated_at = $2
             WHERE document_id = $3 AND organization_id = $4"
        ))
        .bind(next_no)
        .bind(now)
        .bind(document_id)
        .bind(&self.organization_id)
        .execute(&self.pool)
        .await?;
        Ok(DocumentVersion {
            version_id,
            document_id: document_id.to_string(),
            organization_id: self.organization_id.clone(),
            version_no: next_no,
            content,
            change_note: change_note.map(str::to_string),
            edited_by: edited_by.to_string(),
            created_at: now,
        })
    }

    /// 取某文档的版本历史（按 version_no 倒序）。
    pub async fn list_versions(
        &self,
        document_id: &str,
    ) -> Result<Vec<DocumentVersion>, DocsError> {
        let rows: Vec<DocumentVersionRow> = sqlx::query_as(&format!(
            "SELECT version_id, document_id, organization_id, version_no, content, change_note, edited_by, created_at
             FROM {DOCS_SCHEMA}.document_versions
             WHERE document_id = $1 AND organization_id = $2
             ORDER BY version_no DESC"
        ))
        .bind(document_id)
        .bind(&self.organization_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(DocumentVersionRow::into_domain).collect())
    }

    /// 取指定版本号的内容（版本历史回看 / 比对用）。
    pub async fn get_version(
        &self,
        document_id: &str,
        version_no: i32,
    ) -> Result<DocumentVersion, DocsError> {
        let row: Option<DocumentVersionRow> = sqlx::query_as(&format!(
            "SELECT version_id, document_id, organization_id, version_no, content, change_note, edited_by, created_at
             FROM {DOCS_SCHEMA}.document_versions
             WHERE document_id = $1 AND organization_id = $2 AND version_no = $3"
        ))
        .bind(document_id)
        .bind(&self.organization_id)
        .bind(version_no)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row
            .ok_or_else(|| DocsError::NotFound(format!("{document_id}@v{version_no}")))?
            .into_domain())
    }

    // — ACL —

    /// 授权（幂等·同 (doc,kind,subject) 已存在则更新级别 + granted_by）。
    pub async fn grant_access(
        &self,
        document_id: &str,
        subject_kind: SubjectKind,
        subject_id: &str,
        access_level: AccessLevel,
        granted_by: &str,
    ) -> Result<DocumentAclEntry, DocsError> {
        // everyone 主体 subject_id 强制空串（唯一键稳定）。
        let subject_id = if subject_kind == SubjectKind::Everyone {
            ""
        } else {
            if subject_id.trim().is_empty() {
                return Err(DocsError::Validation("subject_id must not be empty".into()));
            }
            subject_id
        };
        // 确认文档存在于本组织。
        let _ = self.get_document(document_id).await?;
        let now = Utc::now();
        let acl_id = format!("acl-{}", Uuid::new_v4());
        sqlx::query(&format!(
            "INSERT INTO {DOCS_SCHEMA}.document_acl
                (acl_id, document_id, organization_id, subject_kind, subject_id, access_level, granted_by, created_at)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8)
             ON CONFLICT (document_id, subject_kind, subject_id)
             DO UPDATE SET access_level = EXCLUDED.access_level, granted_by = EXCLUDED.granted_by"
        ))
        .bind(&acl_id)
        .bind(document_id)
        .bind(&self.organization_id)
        .bind(subject_kind.as_str())
        .bind(subject_id)
        .bind(access_level.as_str())
        .bind(granted_by)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(DocumentAclEntry {
            acl_id,
            document_id: document_id.to_string(),
            organization_id: self.organization_id.clone(),
            subject_kind,
            subject_id: subject_id.to_string(),
            access_level,
            granted_by: granted_by.to_string(),
            created_at: now,
        })
    }

    /// 列出某文档的全部 ACL。
    pub async fn list_acl(&self, document_id: &str) -> Result<Vec<DocumentAclEntry>, DocsError> {
        let rows: Vec<DocumentAclRow> = sqlx::query_as(&format!(
            "SELECT acl_id, document_id, organization_id, subject_kind, subject_id, access_level, granted_by, created_at
             FROM {DOCS_SCHEMA}.document_acl
             WHERE document_id = $1 AND organization_id = $2
             ORDER BY created_at ASC"
        ))
        .bind(document_id)
        .bind(&self.organization_id)
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(DocumentAclRow::into_domain).collect()
    }

    /// 解析某 principal 对某文档的有效访问级别（单机本地·取 principal 直授 ∪ everyone 的最高级别）。
    ///
    /// 重塑：删 EOS 空间继承 + exception 语义，单机直接取该文档上 principal 行与 everyone 行的较高级别。
    /// role 维度的展开（principal 属于哪些 role）由调用方提供 roles 参数（本 crate 不持有身份系统）。
    pub async fn effective_access(
        &self,
        document_id: &str,
        principal_id: &str,
        roles: &[String],
    ) -> Result<Option<AccessLevel>, DocsError> {
        let entries = self.list_acl(document_id).await?;
        let mut best: Option<AccessLevel> = None;
        for e in entries {
            let matched = match e.subject_kind {
                SubjectKind::Everyone => true,
                SubjectKind::Principal => e.subject_id == principal_id,
                SubjectKind::Role => roles.iter().any(|r| r == &e.subject_id),
            };
            if matched {
                best = Some(match best {
                    Some(cur) if cur >= e.access_level => cur,
                    _ => e.access_level,
                });
            }
        }
        Ok(best)
    }
}

// ── sqlx 行映射 ───────────────────────────────────────────────────────────────

#[derive(sqlx::FromRow)]
struct SpaceRow {
    space_id: String,
    organization_id: String,
    name: String,
    space_type: String,
    owner_principal: String,
    status: String,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl SpaceRow {
    fn into_domain(self) -> Result<Space, DocsError> {
        Ok(Space {
            space_id: self.space_id,
            organization_id: self.organization_id,
            name: self.name,
            space_type: SpaceType::parse(&self.space_type)?,
            owner_principal: self.owner_principal,
            status: SpaceStatus::parse(&self.status)?,
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }
}

#[derive(sqlx::FromRow)]
struct DocumentRow {
    document_id: String,
    organization_id: String,
    space_id: String,
    title: String,
    slug: String,
    doc_type: String,
    status: String,
    current_version: i32,
    author_principal: String,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl DocumentRow {
    fn into_domain(self) -> Result<Document, DocsError> {
        Ok(Document {
            document_id: self.document_id,
            organization_id: self.organization_id,
            space_id: self.space_id,
            title: self.title,
            slug: self.slug,
            doc_type: DocType::parse(&self.doc_type)?,
            status: DocumentStatus::parse(&self.status)?,
            current_version: self.current_version,
            author_principal: self.author_principal,
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }
}

#[derive(sqlx::FromRow)]
struct DocumentVersionRow {
    version_id: String,
    document_id: String,
    organization_id: String,
    version_no: i32,
    content: serde_json::Value,
    change_note: Option<String>,
    edited_by: String,
    created_at: DateTime<Utc>,
}

impl DocumentVersionRow {
    fn into_domain(self) -> DocumentVersion {
        DocumentVersion {
            version_id: self.version_id,
            document_id: self.document_id,
            organization_id: self.organization_id,
            version_no: self.version_no,
            content: self.content,
            change_note: self.change_note,
            edited_by: self.edited_by,
            created_at: self.created_at,
        }
    }
}

#[derive(sqlx::FromRow)]
struct DocumentAclRow {
    acl_id: String,
    document_id: String,
    organization_id: String,
    subject_kind: String,
    subject_id: String,
    access_level: String,
    granted_by: String,
    created_at: DateTime<Utc>,
}

impl DocumentAclRow {
    fn into_domain(self) -> Result<DocumentAclEntry, DocsError> {
        Ok(DocumentAclEntry {
            acl_id: self.acl_id,
            document_id: self.document_id,
            organization_id: self.organization_id,
            subject_kind: SubjectKind::parse(&self.subject_kind)?,
            subject_id: self.subject_id,
            access_level: AccessLevel::parse(&self.access_level)?,
            granted_by: self.granted_by,
            created_at: self.created_at,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enum_roundtrips() {
        for t in [SpaceType::Personal, SpaceType::Team, SpaceType::KnowledgeBase] {
            assert_eq!(SpaceType::parse(t.as_str()).unwrap(), t);
        }
        assert!(SpaceType::parse("bogus").is_err());
        for t in [DocType::Doc, DocType::Sheet, DocType::Wiki] {
            assert_eq!(DocType::parse(t.as_str()).unwrap(), t);
        }
        for s in [DocumentStatus::Draft, DocumentStatus::Published, DocumentStatus::Archived] {
            assert_eq!(DocumentStatus::parse(s.as_str()).unwrap(), s);
        }
        for k in [SubjectKind::Principal, SubjectKind::Role, SubjectKind::Everyone] {
            assert_eq!(SubjectKind::parse(k.as_str()).unwrap(), k);
        }
        for a in [AccessLevel::Viewer, AccessLevel::Commenter, AccessLevel::Editor, AccessLevel::Owner] {
            assert_eq!(AccessLevel::parse(a.as_str()).unwrap(), a);
        }
        assert!(AccessLevel::parse("god").is_err());
    }

    #[test]
    fn document_status_transitions() {
        use DocumentStatus::*;
        assert!(Draft.can_transition_to(Published));
        assert!(Draft.can_transition_to(Archived));
        assert!(Published.can_transition_to(Archived));
        // 非法：倒退 / 终态再转 / 跳回
        assert!(!Published.can_transition_to(Draft));
        assert!(!Archived.can_transition_to(Published));
        assert!(!Archived.can_transition_to(Draft));
        assert!(Archived.is_terminal());
        assert!(!Draft.is_terminal());
    }

    #[test]
    fn access_level_ordering_and_satisfies() {
        // 有序：viewer < commenter < editor < owner
        assert!(AccessLevel::Viewer < AccessLevel::Commenter);
        assert!(AccessLevel::Commenter < AccessLevel::Editor);
        assert!(AccessLevel::Editor < AccessLevel::Owner);
        assert_eq!(AccessLevel::Owner.rank(), 3);
        // editor 满足 commenter 要求·viewer 不满足 editor 要求
        assert!(AccessLevel::Editor.satisfies(AccessLevel::Commenter));
        assert!(AccessLevel::Owner.satisfies(AccessLevel::Owner));
        assert!(!AccessLevel::Viewer.satisfies(AccessLevel::Editor));
    }

    /// 集成：建空间→建文档→存多版本→版本历史→ACL→有效访问解析（DOCS_DATABASE_URL 未设 graceful skip）。
    #[tokio::test]
    async fn integration_document_versions_and_acl() {
        use sqlx::postgres::PgPoolOptions;
        let url = match std::env::var("DOCS_DATABASE_URL") {
            Ok(u) => u,
            Err(_) => {
                eprintln!("[integration_document_versions_and_acl] DOCS_DATABASE_URL not set — skipping");
                return;
            }
        };
        let pool = PgPoolOptions::new().max_connections(2).connect(&url).await.expect("connect");
        let store = DocumentStore::with_organization(pool, "org-test");
        store.ensure_schema().await.expect("ensure_schema");
        store.ensure_schema().await.expect("ensure_schema idempotent");

        let space = store
            .create_space("研发知识库", SpaceType::KnowledgeBase, "person:alice")
            .await
            .expect("create space");
        let doc = store
            .create_document(NewDocument {
                space_id: space.space_id.clone(),
                title: "架构说明".into(),
                slug: "arch".into(),
                doc_type: DocType::Doc,
                author_principal: "person:alice".into(),
            })
            .await
            .expect("create doc");
        assert_eq!(doc.current_version, 0);

        // 多版本
        let v1 = store
            .save_version(&doc.document_id, serde_json::json!({"t": "v1"}), Some("初稿"), "person:alice")
            .await
            .expect("v1");
        assert_eq!(v1.version_no, 1);
        let v2 = store
            .save_version(&doc.document_id, serde_json::json!({"t": "v2"}), Some("补充"), "agent:bot")
            .await
            .expect("v2");
        assert_eq!(v2.version_no, 2);
        let reloaded = store.get_document(&doc.document_id).await.expect("reload");
        assert_eq!(reloaded.current_version, 2);
        let history = store.list_versions(&doc.document_id).await.expect("history");
        assert_eq!(history.len(), 2);
        assert_eq!(history[0].version_no, 2); // 倒序
        let old = store.get_version(&doc.document_id, 1).await.expect("v1 read");
        assert_eq!(old.content, serde_json::json!({"t": "v1"}));

        // 发布 → archived 后不能再存版本
        store.transition_status(&doc.document_id, DocumentStatus::Published).await.expect("publish");
        store.transition_status(&doc.document_id, DocumentStatus::Archived).await.expect("archive");
        assert!(store
            .save_version(&doc.document_id, serde_json::json!({}), None, "person:alice")
            .await
            .is_err());

        // ACL：everyone viewer + alice owner → alice 有效级别 owner
        store
            .grant_access(&doc.document_id, SubjectKind::Everyone, "", AccessLevel::Viewer, "person:alice")
            .await
            .expect("grant everyone");
        store
            .grant_access(&doc.document_id, SubjectKind::Principal, "person:alice", AccessLevel::Owner, "person:alice")
            .await
            .expect("grant alice");
        let eff = store
            .effective_access(&doc.document_id, "person:alice", &[])
            .await
            .expect("eff alice");
        assert_eq!(eff, Some(AccessLevel::Owner));
        // bob 无直授·只吃 everyone → viewer
        let eff_bob = store
            .effective_access(&doc.document_id, "person:bob", &[])
            .await
            .expect("eff bob");
        assert_eq!(eff_bob, Some(AccessLevel::Viewer));
    }
}
