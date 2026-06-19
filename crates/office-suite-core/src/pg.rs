//! 内置 PG 连接骨架（office schema）。
//!
//! 复用 product-agentx `pg_embedded` 范式：办公套件不另起 PG 进程，而是**连同一个内置 PG**，
//! 在独立的 `office` schema 下建表（与 memory 的 public schema 隔离，见施工方案 §4）。
//!
//! 本批次只做：连接（external / 同进程内置 PG 的降级 URL）+ `CREATE SCHEMA IF NOT EXISTS office`
//! 骨架。具体业务表（approval/hr/calendar…）由各 office-* crate 自带 migrations 子目录
//! 在后续批次按 schema 独立编号建立（sqlx 前缀位数铁律）。
//!
//! # 查询风格
//! 全部用 `sqlx::query` / `sqlx::query_as` 运行时检查，**禁用 `query!` 编译期宏**，
//! 确保 `cargo build` 不依赖数据库连接（对齐 pg_embedded.rs 风格）。

use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;
use thiserror::Error;

/// 办公套件专用 PG schema 名（与 memory 的 public schema 隔离）。
pub const OFFICE_SCHEMA: &str = "office";

/// 办公 PG 后端操作错误。
#[derive(Debug, Error)]
pub enum OfficePgError {
    #[error("database connection failed: {0}")]
    Connection(#[from] sqlx::Error),
    #[error("schema initialization failed: {0}")]
    Schema(String),
}

/// 办公套件 PG 后端。持有连接池，负责 office schema 确保 + 后续业务模块取池。
///
/// 与内置 PG 的关系：daemon 起内置 PG（product-agentx `connect_embedded`）后，把同一
/// unix socket / DATABASE_URL 交给 `OfficePgBackend::connect`，在 `office` schema 下工作。
/// 本批次不重复实现 embedded spawn（那是 product-agentx 的职责），只接受现成连接串。
#[derive(Debug, Clone)]
pub struct OfficePgBackend {
    pool: PgPool,
}

impl OfficePgBackend {
    /// 连接 PG 实例（external 或内置 PG 的连接串）。
    ///
    /// `database_url` 格式：`postgres://user:pass@host:port/db`，或内置 PG 的降级 URL。
    /// 建立连接池后立即 ping（`SELECT 1`）确认连通。
    pub async fn connect(database_url: &str) -> Result<Self, OfficePgError> {
        let pool = PgPoolOptions::new()
            .min_connections(1)
            .max_connections(5)
            .connect(database_url)
            .await?;
        sqlx::query("SELECT 1").execute(&pool).await?;
        Ok(Self { pool })
    }

    /// 用现成连接池构造（daemon 已建池 / 测试注入场景）。
    pub fn from_pool(pool: PgPool) -> Self {
        Self { pool }
    }

    /// 确保 office schema 存在（幂等·`CREATE SCHEMA IF NOT EXISTS office`）。
    ///
    /// 本批次只建 schema 容器；具体表由各 office-* crate 的 migrations 在 schema 内建立。
    /// 首启幂等自建（对齐施工方案 §4 "空库出厂零数据"）。
    pub async fn ensure_schema(&self) -> Result<(), OfficePgError> {
        sqlx::query(&format!("CREATE SCHEMA IF NOT EXISTS {OFFICE_SCHEMA}"))
            .execute(&self.pool)
            .await
            .map_err(|e| OfficePgError::Schema(format!("CREATE SCHEMA {OFFICE_SCHEMA}: {e}")))?;
        Ok(())
    }

    /// 返回内部连接池（供各办公业务模块复用）。
    pub fn pool(&self) -> &PgPool {
        &self.pool
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// schema 名常量保持稳定（被各 office-* crate migrations 引用，改名会断链）。
    #[test]
    fn office_schema_name_is_stable() {
        assert_eq!(OFFICE_SCHEMA, "office");
    }

    /// DATABASE_URL 未设时自动跳过（graceful skip），不标 ignore。宇 Linux 真测。
    #[tokio::test]
    async fn integration_connect_and_ensure_schema() {
        let url = match std::env::var("OFFICE_DATABASE_URL") {
            Ok(u) => u,
            Err(_) => {
                eprintln!("[integration_connect_and_ensure_schema] OFFICE_DATABASE_URL not set — skipping");
                return;
            }
        };
        let backend = OfficePgBackend::connect(&url)
            .await
            .expect("connect failed");
        // 幂等：重复调用不出错
        backend.ensure_schema().await.expect("ensure_schema first pass");
        backend
            .ensure_schema()
            .await
            .expect("ensure_schema second pass (idempotent)");

        // 验证 schema 存在
        let row: (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM information_schema.schemata WHERE schema_name = $1",
        )
        .bind(OFFICE_SCHEMA)
        .fetch_one(backend.pool())
        .await
        .expect("query schemata");
        assert_eq!(row.0, 1, "office schema should exist");
    }
}
