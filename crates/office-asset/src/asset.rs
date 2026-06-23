//! 资产（asset）+ 资产域统一错误 + schema 常量。
//!
//! 资产状态机：active → retired（retired 为终态·简单二态）。
//! 资产类型：file / device / license / credential_ref / other。
//! 组织号取自 [`InstanceContext`]（实例级常量），不做跨租户 WHERE 过滤。

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use thiserror::Error;
use uuid::Uuid;

use office_suite_core::InstanceContext;

/// 统一资产库专用 PG schema 名（与 hr/recruiting/customerservice/office/… 隔离）。
pub const ASSET_LIBRARY_SCHEMA: &str = "asset_library";

/// 资产领域统一错误。
#[derive(Debug, Error)]
pub enum AssetError {
    #[error("database error: {0}")]
    Db(#[from] sqlx::Error),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("validation: {0}")]
    Validation(String),
    #[error("invalid {field}: {value}")]
    InvalidEnum { field: &'static str, value: String },
    #[error("illegal status transition: {from} -> {to}")]
    IllegalTransition { from: String, to: String },
}

/// 资产状态机（active → retired）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssetStatus {
    /// 在用。
    Active,
    /// 退役（终态）。
    Retired,
}

impl AssetStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Retired => "retired",
        }
    }

    pub fn parse(s: &str) -> Result<Self, AssetError> {
        match s {
            "active" => Ok(Self::Active),
            "retired" => Ok(Self::Retired),
            other => Err(AssetError::InvalidEnum {
                field: "asset_status",
                value: other.to_string(),
            }),
        }
    }

    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Retired)
    }

    /// 合法流转：active → retired（不可复活）。
    pub fn can_transition_to(&self, to: AssetStatus) -> bool {
        matches!((self, to), (AssetStatus::Active, AssetStatus::Retired))
    }
}

/// 资产类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssetType {
    /// 文件（含 office-docs doc_ref）。
    File,
    /// 设备。
    Device,
    /// 许可证。
    License,
    /// 凭证引用（指针·不存明文凭证）。
    CredentialRef,
    /// 其它。
    Other,
}

impl AssetType {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::File => "file",
            Self::Device => "device",
            Self::License => "license",
            Self::CredentialRef => "credential_ref",
            Self::Other => "other",
        }
    }

    pub fn parse(s: &str) -> Result<Self, AssetError> {
        match s {
            "file" => Ok(Self::File),
            "device" => Ok(Self::Device),
            "license" => Ok(Self::License),
            "credential_ref" => Ok(Self::CredentialRef),
            "other" => Ok(Self::Other),
            other => Err(AssetError::InvalidEnum {
                field: "asset_type",
                value: other.to_string(),
            }),
        }
    }
}

/// 资产。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Asset {
    pub asset_id: String,
    pub organization_id: String,
    pub name: String,
    pub asset_type: AssetType,
    /// 软指向被登记资源（文件 / 凭证·含 office-docs doc_ref·可空）。
    pub ref_uri: Option<String>,
    /// 软关联负责人（person:uuid / agent:uuid·可空）。
    pub owner_principal_id: Option<String>,
    pub status: AssetStatus,
    pub tags: Vec<String>,
    pub metadata: serde_json::Value,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 资产 store。
#[derive(Clone)]
pub struct AssetStore {
    pool: PgPool,
    organization_id: String,
}

impl AssetStore {
    /// 用内置 PG 池 + 实例上下文构造。
    pub fn new(pool: PgPool, ctx: &InstanceContext) -> Self {
        Self {
            pool,
            organization_id: ctx.organization_id().to_string(),
        }
    }

    /// 测试 / 无 ctx 场景。
    pub fn with_organization(pool: PgPool, organization_id: impl Into<String>) -> Self {
        Self {
            pool,
            organization_id: organization_id.into(),
        }
    }

    /// 幂等建 asset 表。
    pub async fn ensure_schema(&self) -> Result<(), AssetError> {
        sqlx::query(&format!("CREATE SCHEMA IF NOT EXISTS {ASSET_LIBRARY_SCHEMA}"))
            .execute(&self.pool)
            .await?;
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {ASSET_LIBRARY_SCHEMA}.asset (
                asset_id TEXT PRIMARY KEY,
                organization_id TEXT NOT NULL,
                name TEXT NOT NULL,
                asset_type TEXT NOT NULL DEFAULT 'other',
                ref_uri TEXT,
                owner_principal_id TEXT,
                status TEXT NOT NULL DEFAULT 'active',
                tags JSONB NOT NULL DEFAULT '[]'::jsonb,
                metadata JSONB NOT NULL DEFAULT '{{}}'::jsonb,
                created_at TIMESTAMPTZ NOT NULL,
                updated_at TIMESTAMPTZ NOT NULL
            )"
        ))
        .execute(&self.pool)
        .await?;
        sqlx::query(&format!(
            "CREATE INDEX IF NOT EXISTS idx_asset_library_asset_org
                ON {ASSET_LIBRARY_SCHEMA}.asset (organization_id, status, asset_type, created_at DESC)"
        ))
        .execute(&self.pool)
        .await?;
        sqlx::query(&format!(
            "CREATE INDEX IF NOT EXISTS idx_asset_library_asset_owner
                ON {ASSET_LIBRARY_SCHEMA}.asset (organization_id, owner_principal_id)"
        ))
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// 登记资产（asset.register）：起 active。
    #[allow(clippy::too_many_arguments)]
    pub async fn register(
        &self,
        name: &str,
        asset_type: AssetType,
        ref_uri: Option<&str>,
        owner_principal_id: Option<&str>,
        tags: &[String],
        metadata: Option<&serde_json::Value>,
    ) -> Result<Asset, AssetError> {
        if name.trim().is_empty() {
            return Err(AssetError::Validation("name must not be empty".into()));
        }
        let tags_json = serde_json::to_value(tags)
            .map_err(|e| AssetError::Validation(format!("tags: {e}")))?;
        let metadata_json = metadata.cloned().unwrap_or_else(|| serde_json::json!({}));
        let now = Utc::now();
        let asset_id = format!("asset-{}", Uuid::new_v4());
        sqlx::query(&format!(
            "INSERT INTO {ASSET_LIBRARY_SCHEMA}.asset
                (asset_id, organization_id, name, asset_type, ref_uri, owner_principal_id,
                 status, tags, metadata, created_at, updated_at)
             VALUES ($1,$2,$3,$4,$5,$6,'active',$7,$8,$9,$9)"
        ))
        .bind(&asset_id)
        .bind(&self.organization_id)
        .bind(name)
        .bind(asset_type.as_str())
        .bind(ref_uri)
        .bind(owner_principal_id)
        .bind(&tags_json)
        .bind(&metadata_json)
        .bind(now)
        .execute(&self.pool)
        .await?;
        self.get_asset(&asset_id).await
    }

    /// 读资产。
    pub async fn get_asset(&self, asset_id: &str) -> Result<Asset, AssetError> {
        let row: Option<AssetRow> = sqlx::query_as(&format!(
            "SELECT asset_id, organization_id, name, asset_type, ref_uri, owner_principal_id,
                    status, tags, metadata, created_at, updated_at
             FROM {ASSET_LIBRARY_SCHEMA}.asset
             WHERE asset_id = $1 AND organization_id = $2"
        ))
        .bind(asset_id)
        .bind(&self.organization_id)
        .fetch_optional(&self.pool)
        .await?;
        row.ok_or_else(|| AssetError::NotFound(asset_id.to_string()))?
            .into_domain()
    }

    /// 更新资产（asset.update）：改 name / ref_uri / tags / metadata（不改 status·走 retire；不改 owner·走 assign）。
    pub async fn update(
        &self,
        asset_id: &str,
        name: Option<&str>,
        ref_uri: Option<&str>,
        tags: Option<&[String]>,
        metadata: Option<&serde_json::Value>,
    ) -> Result<Asset, AssetError> {
        let asset = self.get_asset(asset_id).await?;
        if asset.status.is_terminal() {
            return Err(AssetError::Validation(format!(
                "cannot update retired asset {asset_id}"
            )));
        }
        let new_name = name.unwrap_or(&asset.name);
        if new_name.trim().is_empty() {
            return Err(AssetError::Validation("name must not be empty".into()));
        }
        let new_ref_uri = ref_uri.or(asset.ref_uri.as_deref());
        let new_tags = match tags {
            Some(t) => serde_json::to_value(t)
                .map_err(|e| AssetError::Validation(format!("tags: {e}")))?,
            None => serde_json::to_value(&asset.tags)
                .map_err(|e| AssetError::Validation(format!("tags: {e}")))?,
        };
        let new_metadata = metadata.cloned().unwrap_or(asset.metadata);
        let now = Utc::now();
        sqlx::query(&format!(
            "UPDATE {ASSET_LIBRARY_SCHEMA}.asset
             SET name = $1, ref_uri = $2, tags = $3, metadata = $4, updated_at = $5
             WHERE asset_id = $6 AND organization_id = $7"
        ))
        .bind(new_name)
        .bind(new_ref_uri)
        .bind(&new_tags)
        .bind(&new_metadata)
        .bind(now)
        .bind(asset_id)
        .bind(&self.organization_id)
        .execute(&self.pool)
        .await?;
        self.get_asset(asset_id).await
    }

    /// 分配资产（asset.assign）：设 owner_principal_id（资产分配给某 principal）。
    pub async fn assign(
        &self,
        asset_id: &str,
        owner_principal_id: &str,
    ) -> Result<Asset, AssetError> {
        if owner_principal_id.trim().is_empty() {
            return Err(AssetError::Validation(
                "owner_principal_id must not be empty".into(),
            ));
        }
        let asset = self.get_asset(asset_id).await?;
        if asset.status.is_terminal() {
            return Err(AssetError::Validation(format!(
                "cannot assign retired asset {asset_id}"
            )));
        }
        let now = Utc::now();
        sqlx::query(&format!(
            "UPDATE {ASSET_LIBRARY_SCHEMA}.asset
             SET owner_principal_id = $1, updated_at = $2
             WHERE asset_id = $3 AND organization_id = $4"
        ))
        .bind(owner_principal_id)
        .bind(now)
        .bind(asset_id)
        .bind(&self.organization_id)
        .execute(&self.pool)
        .await?;
        self.get_asset(asset_id).await
    }

    /// 退役资产（asset.retire）：active → retired（状态机校）。
    pub async fn retire(&self, asset_id: &str) -> Result<Asset, AssetError> {
        let asset = self.get_asset(asset_id).await?;
        if !asset.status.can_transition_to(AssetStatus::Retired) {
            return Err(AssetError::IllegalTransition {
                from: asset.status.as_str().to_string(),
                to: AssetStatus::Retired.as_str().to_string(),
            });
        }
        let now = Utc::now();
        sqlx::query(&format!(
            "UPDATE {ASSET_LIBRARY_SCHEMA}.asset
             SET status = 'retired', updated_at = $1
             WHERE asset_id = $2 AND organization_id = $3"
        ))
        .bind(now)
        .bind(asset_id)
        .bind(&self.organization_id)
        .execute(&self.pool)
        .await?;
        self.get_asset(asset_id).await
    }

    /// 列资产（asset.list·按 type / status 可选过滤·组织内·创建倒序）。
    pub async fn list(
        &self,
        asset_type: Option<AssetType>,
        status: Option<AssetStatus>,
        limit: i64,
    ) -> Result<Vec<Asset>, AssetError> {
        // 用动态 WHERE 拼装（参数化绑定·避免组合爆炸）。
        let mut sql = format!(
            "SELECT asset_id, organization_id, name, asset_type, ref_uri, owner_principal_id,
                    status, tags, metadata, created_at, updated_at
             FROM {ASSET_LIBRARY_SCHEMA}.asset
             WHERE organization_id = $1"
        );
        let mut idx = 2;
        if asset_type.is_some() {
            sql.push_str(&format!(" AND asset_type = ${idx}"));
            idx += 1;
        }
        if status.is_some() {
            sql.push_str(&format!(" AND status = ${idx}"));
            idx += 1;
        }
        sql.push_str(&format!(" ORDER BY created_at DESC LIMIT ${idx}"));
        let mut q = sqlx::query_as::<_, AssetRow>(&sql).bind(&self.organization_id);
        if let Some(t) = asset_type {
            q = q.bind(t.as_str());
        }
        if let Some(s) = status {
            q = q.bind(s.as_str());
        }
        let rows: Vec<AssetRow> = q.bind(limit).fetch_all(&self.pool).await?;
        rows.into_iter().map(AssetRow::into_domain).collect()
    }

    /// 检索资产（asset.query·按关键词 ILIKE name·或 tag 包含·空关键词列全部 active）。
    pub async fn query(
        &self,
        keyword: Option<&str>,
        limit: i64,
    ) -> Result<Vec<Asset>, AssetError> {
        let rows: Vec<AssetRow> = match keyword.filter(|k| !k.trim().is_empty()) {
            Some(k) => {
                let pat = format!("%{k}%");
                // name ILIKE 或 tags 文本里命中关键词（tags::text ILIKE·简单包含）。
                sqlx::query_as(&format!(
                    "SELECT asset_id, organization_id, name, asset_type, ref_uri, owner_principal_id,
                            status, tags, metadata, created_at, updated_at
                     FROM {ASSET_LIBRARY_SCHEMA}.asset
                     WHERE organization_id = $1
                       AND (name ILIKE $2 OR tags::text ILIKE $2)
                     ORDER BY created_at DESC LIMIT $3"
                ))
                .bind(&self.organization_id)
                .bind(&pat)
                .bind(limit)
                .fetch_all(&self.pool)
                .await?
            }
            None => {
                sqlx::query_as(&format!(
                    "SELECT asset_id, organization_id, name, asset_type, ref_uri, owner_principal_id,
                            status, tags, metadata, created_at, updated_at
                     FROM {ASSET_LIBRARY_SCHEMA}.asset
                     WHERE organization_id = $1
                     ORDER BY created_at DESC LIMIT $2"
                ))
                .bind(&self.organization_id)
                .bind(limit)
                .fetch_all(&self.pool)
                .await?
            }
        };
        rows.into_iter().map(AssetRow::into_domain).collect()
    }
}

#[derive(sqlx::FromRow)]
struct AssetRow {
    asset_id: String,
    organization_id: String,
    name: String,
    asset_type: String,
    ref_uri: Option<String>,
    owner_principal_id: Option<String>,
    status: String,
    tags: serde_json::Value,
    metadata: serde_json::Value,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl AssetRow {
    fn into_domain(self) -> Result<Asset, AssetError> {
        let tags: Vec<String> = serde_json::from_value(self.tags).unwrap_or_default();
        Ok(Asset {
            asset_id: self.asset_id,
            organization_id: self.organization_id,
            name: self.name,
            asset_type: AssetType::parse(&self.asset_type)?,
            ref_uri: self.ref_uri,
            owner_principal_id: self.owner_principal_id,
            status: AssetStatus::parse(&self.status)?,
            tags,
            metadata: self.metadata,
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asset_status_roundtrip() {
        for s in [AssetStatus::Active, AssetStatus::Retired] {
            assert_eq!(AssetStatus::parse(s.as_str()).unwrap(), s);
        }
        assert!(AssetStatus::parse("x").is_err());
    }

    #[test]
    fn asset_status_machine() {
        use AssetStatus::*;
        assert!(Active.can_transition_to(Retired));
        // 非法。
        assert!(!Retired.can_transition_to(Active));
        assert!(!Active.can_transition_to(Active));
        assert!(!Retired.can_transition_to(Retired));
        // 终态。
        assert!(Retired.is_terminal());
        assert!(!Active.is_terminal());
    }

    #[test]
    fn asset_type_roundtrip() {
        for t in [
            AssetType::File,
            AssetType::Device,
            AssetType::License,
            AssetType::CredentialRef,
            AssetType::Other,
        ] {
            assert_eq!(AssetType::parse(t.as_str()).unwrap(), t);
        }
        assert!(AssetType::parse("x").is_err());
    }
}
