//! 部门树（闭包表 closure table）。
//!
//! # 为什么用闭包表（重塑增强·非照搬 EOS）
//! EOS control-plane 的 `enterprise_departments` 是**扁平 `parent_id` 邻接表**
//! （migration 0019），没有递归祖先/后代查询、没有防环：要查整棵子树得在应用层递归拉表，
//! `move_department` 也不校验是否把节点挪到自己的后代下（会造成环）。
//!
//! 单租户重塑趁 0 数据做对：除了主表 `hr.departments`（邻接表·存 parent_id 便于 UI 直接显父子），
//! 额外维护**闭包表** `hr.department_closure`（每个 (ancestor, descendant, depth) 一行，含
//! 自反行 depth=0）。闭包表让"取全部祖先 / 取全部后代 / 取子树"都是一条普通 SQL（无递归 CTE），
//! 增删移动时同步维护闭包行，移动前用闭包表 O(1) 判环（目标父若在本节点子树内即拒）。
//!
//! 闭包表维护算法（标准做法）：
//! - **插入根**：只插自反行 (id,id,0)。
//! - **插入子节点 c 到父 p**：对 p 的每个祖先 a（含 p 自身，即 closure 里 descendant=p 的所有行），
//!   插 (a, c, depth_a_to_p + 1)；再插自反行 (c,c,0)。
//! - **移动子树 root 到新父 np**：先删"root 子树各节点"与"root 旧祖先"之间的跨界闭包行，
//!   再对 np 的每个祖先 × root 子树每个节点重建跨界闭包行（深度 = 祖先到np深度 +1 + np到子树节点深度）。
//! - **删除子树**：删 descendant ∈ 子树 的所有闭包行（外加主表 ON DELETE CASCADE）。
//!
//! 组织号取自 [`InstanceContext`]（实例级常量），不再做跨租户 WHERE 过滤。

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use thiserror::Error;
use uuid::Uuid;

use office_suite_core::InstanceContext;

/// HR 专用 PG schema 名（与 office/fapiao/gating/memory 隔离）。
pub const HR_SCHEMA: &str = "hr";

/// 部门状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DepartmentStatus {
    /// 启用。
    Active,
    /// 停用（保留历史·不再分配新员工）。
    Archived,
}

impl DepartmentStatus {
    /// 落库字符串。
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Archived => "archived",
        }
    }

    /// 从落库字符串解析。
    pub fn parse(s: &str) -> Result<Self, HrError> {
        match s {
            "active" => Ok(Self::Active),
            "archived" => Ok(Self::Archived),
            other => Err(HrError::InvalidEnum {
                field: "department_status",
                value: other.to_string(),
            }),
        }
    }
}

/// HR 领域统一错误。
#[derive(Debug, Error)]
pub enum HrError {
    #[error("database error: {0}")]
    Db(#[from] sqlx::Error),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("validation: {0}")]
    Validation(String),
    #[error("invalid {field}: {value}")]
    InvalidEnum {
        field: &'static str,
        value: String,
    },
    #[error("illegal status transition: {from} -> {to}")]
    IllegalTransition { from: String, to: String },
    /// 把部门挪到自己的子树下会成环。
    #[error("moving department {department_id} under {new_parent_id} would create a cycle")]
    DepartmentCycle {
        department_id: String,
        new_parent_id: String,
    },
}

/// 部门（邻接表行·闭包表另存关系）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Department {
    pub department_id: String,
    pub organization_id: String,
    pub name: String,
    /// 直接上级部门（根部门为 None）。
    pub parent_id: Option<String>,
    /// 部门负责人 principal（人或 agent·`person:uuid` / `agent:uuid`）。
    pub manager_principal_id: Option<String>,
    pub status: DepartmentStatus,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 部门 store（单租户·组织号常量取自 InstanceContext）。
#[derive(Clone)]
pub struct DepartmentStore {
    pool: PgPool,
    organization_id: String,
}

impl DepartmentStore {
    /// 用内置 PG 池 + 实例上下文构造。
    pub fn new(pool: PgPool, ctx: &InstanceContext) -> Self {
        Self {
            pool,
            organization_id: ctx.organization_id().to_string(),
        }
    }

    /// 测试 / 无 ctx 场景：显式组织号构造。
    pub fn with_organization(pool: PgPool, organization_id: impl Into<String>) -> Self {
        Self {
            pool,
            organization_id: organization_id.into(),
        }
    }

    /// 幂等建 hr schema + 部门主表 + 闭包表。
    pub async fn ensure_schema(&self) -> Result<(), HrError> {
        sqlx::query(&format!("CREATE SCHEMA IF NOT EXISTS {HR_SCHEMA}"))
            .execute(&self.pool)
            .await?;
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {HR_SCHEMA}.departments (
                department_id TEXT PRIMARY KEY,
                organization_id TEXT NOT NULL,
                name TEXT NOT NULL,
                parent_id TEXT REFERENCES {HR_SCHEMA}.departments(department_id) ON DELETE CASCADE,
                manager_principal_id TEXT,
                status TEXT NOT NULL DEFAULT 'active',
                created_at TIMESTAMPTZ NOT NULL,
                updated_at TIMESTAMPTZ NOT NULL,
                UNIQUE (organization_id, name)
            )"
        ))
        .execute(&self.pool)
        .await?;
        // 闭包表：每条 (ancestor, descendant, depth)·含自反行 depth=0。
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {HR_SCHEMA}.department_closure (
                ancestor_id TEXT NOT NULL REFERENCES {HR_SCHEMA}.departments(department_id) ON DELETE CASCADE,
                descendant_id TEXT NOT NULL REFERENCES {HR_SCHEMA}.departments(department_id) ON DELETE CASCADE,
                depth INTEGER NOT NULL,
                PRIMARY KEY (ancestor_id, descendant_id)
            )"
        ))
        .execute(&self.pool)
        .await?;
        sqlx::query(&format!(
            "CREATE INDEX IF NOT EXISTS idx_hr_department_closure_descendant
                ON {HR_SCHEMA}.department_closure (descendant_id, depth)"
        ))
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// 创建部门并维护闭包表。`parent_id` 为 None 即根部门。
    ///
    /// 闭包维护：对父的所有祖先（含父自身）插跨界行，再插自反行。
    pub async fn create_department(
        &self,
        name: &str,
        parent_id: Option<&str>,
        manager_principal_id: Option<&str>,
    ) -> Result<Department, HrError> {
        if name.trim().is_empty() {
            return Err(HrError::Validation("department name must not be empty".into()));
        }
        // 父存在性校验（同组织内）。
        if let Some(pid) = parent_id {
            self.get_department(pid).await?;
        }
        let now = Utc::now();
        let department_id = format!("dept-{}", Uuid::new_v4());
        let mut tx = self.pool.begin().await?;
        sqlx::query(&format!(
            "INSERT INTO {HR_SCHEMA}.departments
                (department_id, organization_id, name, parent_id, manager_principal_id,
                 status, created_at, updated_at)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$7)"
        ))
        .bind(&department_id)
        .bind(&self.organization_id)
        .bind(name)
        .bind(parent_id)
        .bind(manager_principal_id)
        .bind(DepartmentStatus::Active.as_str())
        .bind(now)
        .execute(&mut *tx)
        .await?;

        // 闭包：对父的每个祖先 a，插 (a, new, depth_a_to_parent + 1)。
        if let Some(pid) = parent_id {
            sqlx::query(&format!(
                "INSERT INTO {HR_SCHEMA}.department_closure (ancestor_id, descendant_id, depth)
                 SELECT ancestor_id, $1, depth + 1
                 FROM {HR_SCHEMA}.department_closure
                 WHERE descendant_id = $2"
            ))
            .bind(&department_id)
            .bind(pid)
            .execute(&mut *tx)
            .await?;
        }
        // 自反行。
        sqlx::query(&format!(
            "INSERT INTO {HR_SCHEMA}.department_closure (ancestor_id, descendant_id, depth)
             VALUES ($1, $1, 0)"
        ))
        .bind(&department_id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;

        Ok(Department {
            department_id,
            organization_id: self.organization_id.clone(),
            name: name.to_string(),
            parent_id: parent_id.map(ToOwned::to_owned),
            manager_principal_id: manager_principal_id.map(ToOwned::to_owned),
            status: DepartmentStatus::Active,
            created_at: now,
            updated_at: now,
        })
    }

    /// 读单个部门（组织内）。
    pub async fn get_department(&self, department_id: &str) -> Result<Department, HrError> {
        let row: Option<DepartmentRow> = sqlx::query_as(&format!(
            "SELECT department_id, organization_id, name, parent_id, manager_principal_id,
                    status, created_at, updated_at
             FROM {HR_SCHEMA}.departments
             WHERE department_id = $1 AND organization_id = $2"
        ))
        .bind(department_id)
        .bind(&self.organization_id)
        .fetch_optional(&self.pool)
        .await?;
        row.ok_or_else(|| HrError::NotFound(department_id.to_string()))?
            .into_domain()
    }

    /// 列出全部部门（组织内·按创建时间）。
    pub async fn list_departments(&self) -> Result<Vec<Department>, HrError> {
        let rows: Vec<DepartmentRow> = sqlx::query_as(&format!(
            "SELECT department_id, organization_id, name, parent_id, manager_principal_id,
                    status, created_at, updated_at
             FROM {HR_SCHEMA}.departments
             WHERE organization_id = $1
             ORDER BY created_at ASC"
        ))
        .bind(&self.organization_id)
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(DepartmentRow::into_domain).collect()
    }

    /// 取某部门的全部祖先（由近到远·不含自身）。闭包表一条 SQL。
    pub async fn ancestors(&self, department_id: &str) -> Result<Vec<Department>, HrError> {
        let rows: Vec<DepartmentRow> = sqlx::query_as(&format!(
            "SELECT d.department_id, d.organization_id, d.name, d.parent_id,
                    d.manager_principal_id, d.status, d.created_at, d.updated_at
             FROM {HR_SCHEMA}.department_closure c
             JOIN {HR_SCHEMA}.departments d ON d.department_id = c.ancestor_id
             WHERE c.descendant_id = $1 AND c.depth > 0 AND d.organization_id = $2
             ORDER BY c.depth ASC"
        ))
        .bind(department_id)
        .bind(&self.organization_id)
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(DepartmentRow::into_domain).collect()
    }

    /// 取某部门的全部后代（由近到远·不含自身）。闭包表一条 SQL。
    pub async fn descendants(&self, department_id: &str) -> Result<Vec<Department>, HrError> {
        let rows: Vec<DepartmentRow> = sqlx::query_as(&format!(
            "SELECT d.department_id, d.organization_id, d.name, d.parent_id,
                    d.manager_principal_id, d.status, d.created_at, d.updated_at
             FROM {HR_SCHEMA}.department_closure c
             JOIN {HR_SCHEMA}.departments d ON d.department_id = c.descendant_id
             WHERE c.ancestor_id = $1 AND c.depth > 0 AND d.organization_id = $2
             ORDER BY c.depth ASC"
        ))
        .bind(department_id)
        .bind(&self.organization_id)
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(DepartmentRow::into_domain).collect()
    }

    /// 取整棵子树（含自身·闭包 depth>=0）。
    pub async fn subtree(&self, department_id: &str) -> Result<Vec<Department>, HrError> {
        let rows: Vec<DepartmentRow> = sqlx::query_as(&format!(
            "SELECT d.department_id, d.organization_id, d.name, d.parent_id,
                    d.manager_principal_id, d.status, d.created_at, d.updated_at
             FROM {HR_SCHEMA}.department_closure c
             JOIN {HR_SCHEMA}.departments d ON d.department_id = c.descendant_id
             WHERE c.ancestor_id = $1 AND d.organization_id = $2
             ORDER BY c.depth ASC"
        ))
        .bind(department_id)
        .bind(&self.organization_id)
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(DepartmentRow::into_domain).collect()
    }

    /// 移动部门到新父（防环·重建闭包行）。`new_parent_id` 为 None 即升为根。
    ///
    /// EOS `move_department` 不防环（直接 UPDATE parent_id）；本重塑用闭包表 O(1) 判环：
    /// 若 new_parent 在本节点子树内（含自身），即拒。
    pub async fn move_department(
        &self,
        department_id: &str,
        new_parent_id: Option<&str>,
    ) -> Result<Department, HrError> {
        let _ = self.get_department(department_id).await?; // 存在性
        if let Some(np) = new_parent_id {
            if np == department_id {
                return Err(HrError::DepartmentCycle {
                    department_id: department_id.to_string(),
                    new_parent_id: np.to_string(),
                });
            }
            self.get_department(np).await?; // 新父存在
            // 判环：new_parent 是否在 department 的子树内（含自身）。
            let in_subtree: Option<(i64,)> = sqlx::query_as(&format!(
                "SELECT 1 FROM {HR_SCHEMA}.department_closure
                 WHERE ancestor_id = $1 AND descendant_id = $2"
            ))
            .bind(department_id)
            .bind(np)
            .fetch_optional(&self.pool)
            .await?;
            if in_subtree.is_some() {
                return Err(HrError::DepartmentCycle {
                    department_id: department_id.to_string(),
                    new_parent_id: np.to_string(),
                });
            }
        }

        let now = Utc::now();
        let mut tx = self.pool.begin().await?;

        // 1) 删跨界闭包行：root 子树各节点 与 root 旧祖先 之间的连接。
        //    跨界 = ancestor ∈ {root 的真祖先}, descendant ∈ {root 子树（含 root）}。
        sqlx::query(&format!(
            "DELETE FROM {HR_SCHEMA}.department_closure
             WHERE descendant_id IN (
                 SELECT descendant_id FROM {HR_SCHEMA}.department_closure WHERE ancestor_id = $1
             )
             AND ancestor_id IN (
                 SELECT ancestor_id FROM {HR_SCHEMA}.department_closure
                 WHERE descendant_id = $1 AND depth > 0
             )"
        ))
        .bind(department_id)
        .execute(&mut *tx)
        .await?;

        // 2) 若有新父，重建跨界行：np 的每个祖先(含np) × root 子树每个节点。
        //    深度 = (祖先→np 深度 + 1) + (root→子树节点 深度)。
        if let Some(np) = new_parent_id {
            sqlx::query(&format!(
                "INSERT INTO {HR_SCHEMA}.department_closure (ancestor_id, descendant_id, depth)
                 SELECT sup.ancestor_id, sub.descendant_id, sup.depth + 1 + sub.depth
                 FROM {HR_SCHEMA}.department_closure sup
                 CROSS JOIN {HR_SCHEMA}.department_closure sub
                 WHERE sup.descendant_id = $1 AND sub.ancestor_id = $2"
            ))
            .bind(np)
            .bind(department_id)
            .execute(&mut *tx)
            .await?;
        }

        // 3) 更新邻接表 parent_id。
        sqlx::query(&format!(
            "UPDATE {HR_SCHEMA}.departments
             SET parent_id = $1, updated_at = $2
             WHERE department_id = $3 AND organization_id = $4"
        ))
        .bind(new_parent_id)
        .bind(now)
        .bind(department_id)
        .bind(&self.organization_id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        self.get_department(department_id).await
    }

    /// 归档部门（active → archived·状态机）。
    pub async fn archive_department(&self, department_id: &str) -> Result<Department, HrError> {
        let dept = self.get_department(department_id).await?;
        if dept.status == DepartmentStatus::Archived {
            return Err(HrError::IllegalTransition {
                from: "archived".into(),
                to: "archived".into(),
            });
        }
        let now = Utc::now();
        sqlx::query(&format!(
            "UPDATE {HR_SCHEMA}.departments SET status = $1, updated_at = $2
             WHERE department_id = $3 AND organization_id = $4"
        ))
        .bind(DepartmentStatus::Archived.as_str())
        .bind(now)
        .bind(department_id)
        .bind(&self.organization_id)
        .execute(&self.pool)
        .await?;
        self.get_department(department_id).await
    }

    /// 删除部门子树（闭包 ON DELETE CASCADE 自动清闭包行）。
    pub async fn delete_subtree(&self, department_id: &str) -> Result<u64, HrError> {
        let _ = self.get_department(department_id).await?;
        // 主表外键 ON DELETE CASCADE：删 root → 子节点级联删 → 闭包行级联删。
        // 但邻接表 parent_id CASCADE 只级联直接子；闭包 descendant CASCADE 才彻底。
        // 故先按闭包列出子树各节点逐删（触发各自闭包 CASCADE）。
        let ids: Vec<(String,)> = sqlx::query_as(&format!(
            "SELECT descendant_id FROM {HR_SCHEMA}.department_closure
             WHERE ancestor_id = $1 ORDER BY depth DESC"
        ))
        .bind(department_id)
        .fetch_all(&self.pool)
        .await?;
        let mut deleted = 0u64;
        let mut tx = self.pool.begin().await?;
        for (id,) in ids {
            let r = sqlx::query(&format!(
                "DELETE FROM {HR_SCHEMA}.departments WHERE department_id = $1 AND organization_id = $2"
            ))
            .bind(&id)
            .bind(&self.organization_id)
            .execute(&mut *tx)
            .await?;
            deleted += r.rows_affected();
        }
        tx.commit().await?;
        Ok(deleted)
    }
}

/// sqlx 行映射（部门·status 以字符串读后解析）。
#[derive(sqlx::FromRow)]
struct DepartmentRow {
    department_id: String,
    organization_id: String,
    name: String,
    parent_id: Option<String>,
    manager_principal_id: Option<String>,
    status: String,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl DepartmentRow {
    fn into_domain(self) -> Result<Department, HrError> {
        Ok(Department {
            department_id: self.department_id,
            organization_id: self.organization_id,
            name: self.name,
            parent_id: self.parent_id,
            manager_principal_id: self.manager_principal_id,
            status: DepartmentStatus::parse(&self.status)?,
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::postgres::PgPoolOptions;

    #[test]
    fn department_status_roundtrip() {
        for s in [DepartmentStatus::Active, DepartmentStatus::Archived] {
            assert_eq!(DepartmentStatus::parse(s.as_str()).unwrap(), s);
        }
        assert!(DepartmentStatus::parse("bogus").is_err());
    }

    async fn connect() -> Option<DepartmentStore> {
        let url = match std::env::var("HR_DATABASE_URL") {
            Ok(u) => u,
            Err(_) => {
                eprintln!("[office-hr department] HR_DATABASE_URL not set — skipping");
                return None;
            }
        };
        let pool = PgPoolOptions::new()
            .max_connections(2)
            .connect(&url)
            .await
            .expect("connect");
        let store = DepartmentStore::with_organization(pool, "org-test");
        store.ensure_schema().await.expect("ensure_schema");
        store.ensure_schema().await.expect("idempotent");
        Some(store)
    }

    /// 闭包表增删 + 祖先/后代查询 + 防环 + 移动 + 删子树。
    #[tokio::test]
    async fn closure_table_full_lifecycle() {
        let Some(store) = connect().await else { return };
        // 清理（隔离·组织内）。
        for (a,) in sqlx::query_as::<_, (String,)>(&format!(
            "SELECT department_id FROM {HR_SCHEMA}.departments WHERE organization_id = $1"
        ))
        .bind("org-test")
        .fetch_all(store.pool())
        .await
        .unwrap()
        {
            let _ = sqlx::query(&format!(
                "DELETE FROM {HR_SCHEMA}.departments WHERE department_id = $1"
            ))
            .bind(&a)
            .execute(store.pool())
            .await;
        }

        // 建树：总部 → 研发 → 后端组；总部 → 市场。
        let hq = store.create_department("总部", None, None).await.unwrap();
        let rd = store
            .create_department("研发部", Some(&hq.department_id), None)
            .await
            .unwrap();
        let backend = store
            .create_department("后端组", Some(&rd.department_id), None)
            .await
            .unwrap();
        let market = store
            .create_department("市场部", Some(&hq.department_id), None)
            .await
            .unwrap();

        // 祖先：后端组 → [研发部, 总部]（由近到远）。
        let anc = store.ancestors(&backend.department_id).await.unwrap();
        let anc_ids: Vec<&str> = anc.iter().map(|d| d.department_id.as_str()).collect();
        assert_eq!(anc_ids, vec![rd.department_id.as_str(), hq.department_id.as_str()]);

        // 后代：总部 → 含 研发/市场/后端组 三个。
        let desc = store.descendants(&hq.department_id).await.unwrap();
        assert_eq!(desc.len(), 3);

        // 子树：研发部（含自身 + 后端组）= 2。
        let sub = store.subtree(&rd.department_id).await.unwrap();
        assert_eq!(sub.len(), 2);

        // 防环：把研发部挪到后端组（自己的后代）下 → 拒。
        let err = store
            .move_department(&rd.department_id, Some(&backend.department_id))
            .await
            .unwrap_err();
        assert!(matches!(err, HrError::DepartmentCycle { .. }));
        // 挪到自己下 → 拒。
        assert!(matches!(
            store
                .move_department(&rd.department_id, Some(&rd.department_id))
                .await
                .unwrap_err(),
            HrError::DepartmentCycle { .. }
        ));

        // 合法移动：后端组 从 研发部 → 市场部。
        store
            .move_department(&backend.department_id, Some(&market.department_id))
            .await
            .unwrap();
        let backend_anc = store.ancestors(&backend.department_id).await.unwrap();
        let backend_anc_ids: Vec<&str> =
            backend_anc.iter().map(|d| d.department_id.as_str()).collect();
        assert_eq!(
            backend_anc_ids,
            vec![market.department_id.as_str(), hq.department_id.as_str()]
        );
        // 研发部子树现在只剩自己。
        assert_eq!(store.subtree(&rd.department_id).await.unwrap().len(), 1);

        // 升为根：市场部升根 → 后端组祖先变 [市场部]。
        store.move_department(&market.department_id, None).await.unwrap();
        let bk_anc2 = store.ancestors(&backend.department_id).await.unwrap();
        assert_eq!(bk_anc2.len(), 1);
        assert_eq!(bk_anc2[0].department_id, market.department_id);

        // 归档状态机。
        let archived = store.archive_department(&rd.department_id).await.unwrap();
        assert_eq!(archived.status, DepartmentStatus::Archived);
        assert!(store.archive_department(&rd.department_id).await.is_err());

        // 删子树：删市场部（含后端组）→ 删 2 个；后端组祖先查询为空（节点没了）。
        let deleted = store.delete_subtree(&market.department_id).await.unwrap();
        assert_eq!(deleted, 2);
        assert!(store.get_department(&backend.department_id).await.is_err());
    }
}

// 测试辅助：暴露 pool（仅 crate 内测试用）。
impl DepartmentStore {
    #[cfg(test)]
    fn pool(&self) -> &PgPool {
        &self.pool
    }
}
