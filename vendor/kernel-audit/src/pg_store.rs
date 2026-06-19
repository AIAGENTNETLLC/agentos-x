// shared/rust/crates/kernel-audit/src/pg_store.rs
//! Postgres-backed AuditStore，操作 enterprise_audit_logs 表。
//! 启用 feature = "store-sqlx" 后可用。
//!
//! 表结构（来自 EOS migrations/0001_control_plane.sql:54-66）：
//!   id TEXT PK, action TEXT, severity TEXT, actor_principal_id TEXT,
//!   actor_principal_type TEXT, actor_source TEXT, resource_type TEXT,
//!   resource_id TEXT, organization_id TEXT NULL, metadata JSONB, created_at TIMESTAMPTZ

use kernel_contracts::{AuditActor, AuditLogEntry, PrincipalRef};
use serde::Serialize;
use sqlx::{PgPool, Row};

use crate::store::{AuditStore, AuditStoreError};

fn encode_enum<T: Serialize>(value: &T) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .expect("enum 必须序列化为字符串")
}

fn decode_enum<T>(s: &str) -> T
where
    T: for<'de> serde::Deserialize<'de>,
{
    serde_json::from_value(serde_json::Value::String(s.to_string()))
        .expect("enum 反序列化失败")
}

pub struct PgAuditStore {
    pool: PgPool,
}

impl PgAuditStore {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    pub async fn append_async(&self, entry: &AuditLogEntry) -> Result<(), AuditStoreError> {
        sqlx::query(
            r#"
            INSERT INTO enterprise_audit_logs
            (id, action, severity, actor_principal_id, actor_principal_type, actor_source,
             resource_type, resource_id, organization_id, metadata, created_at)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
            ON CONFLICT (id) DO NOTHING
            "#,
        )
        .bind(&entry.id)
        .bind(encode_enum(&entry.action))
        .bind(encode_enum(&entry.severity))
        .bind(&entry.actor.principal.principal_id)
        .bind(encode_enum(&entry.actor.principal.principal_type))
        .bind(&entry.actor.source)
        .bind(encode_enum(&entry.resource_type))
        .bind(&entry.resource_id)
        .bind(&entry.organization_id)
        .bind(&entry.metadata)
        .bind(entry.created_at)
        .execute(&self.pool)
        .await
        .map_err(|e| AuditStoreError::Storage(e.to_string()))?;
        Ok(())
    }

    pub async fn query_async(
        &self,
        organization_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<AuditLogEntry>, AuditStoreError> {
        let rows = match organization_id {
            Some(org_id) => sqlx::query(
                r#"
                SELECT id, action, severity, actor_principal_id, actor_principal_type,
                       actor_source, resource_type, resource_id, organization_id,
                       metadata, created_at
                FROM enterprise_audit_logs
                WHERE organization_id = $1
                ORDER BY created_at DESC
                LIMIT $2
                "#,
            )
            .bind(org_id)
            .bind(limit as i64)
            .fetch_all(&self.pool)
            .await
            .map_err(|e| AuditStoreError::Storage(e.to_string()))?,

            None => sqlx::query(
                r#"
                SELECT id, action, severity, actor_principal_id, actor_principal_type,
                       actor_source, resource_type, resource_id, organization_id,
                       metadata, created_at
                FROM enterprise_audit_logs
                ORDER BY created_at DESC
                LIMIT $1
                "#,
            )
            .bind(limit as i64)
            .fetch_all(&self.pool)
            .await
            .map_err(|e| AuditStoreError::Storage(e.to_string()))?,
        };

        rows.into_iter()
            .map(|row| {
                Ok(AuditLogEntry {
                    id: row.get("id"),
                    action: decode_enum(&row.get::<String, _>("action")),
                    severity: decode_enum(&row.get::<String, _>("severity")),
                    actor: AuditActor {
                        principal: PrincipalRef {
                            principal_id: row.get("actor_principal_id"),
                            principal_type: decode_enum(
                                &row.get::<String, _>("actor_principal_type"),
                            ),
                        },
                        source: row.get("actor_source"),
                    },
                    resource_type: decode_enum(&row.get::<String, _>("resource_type")),
                    resource_id: row.get("resource_id"),
                    organization_id: row.get("organization_id"),
                    metadata: row.get("metadata"),
                    created_at: row.get("created_at"),
                })
            })
            .collect::<Result<Vec<_>, AuditStoreError>>()
    }
}

impl AuditStore for PgAuditStore {
    fn append(&self, entry: &AuditLogEntry) -> Result<(), AuditStoreError> {
        // 同步接口包 block_in_place（供非 async 调用方使用）
        tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(self.append_async(entry))
        })
    }

    fn query(
        &self,
        organization_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<AuditLogEntry>, AuditStoreError> {
        tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(self.query_async(organization_id, limit))
        })
    }
}
