use crate::{EventPayload, EventType};

// ── DatasourceRegistered ──────────────────────────────────────────────────────

/// 数据源注册事件。
///
/// 字段来自 `EventType::DatasourceRegistered.code()` 对应的 outbox 写入：
/// `{ "datasource": datasource_summary, "actor": actor }`
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DatasourceRegisteredPayload {
    /// 数据源记录 ID（enterprise_datasources.id）。
    pub datasource_id: String,
    /// 所属组织。
    pub organization_id: String,
    /// 数据源名称。
    pub name: String,
    /// 数据源类型（postgres / mysql / s3 / …）。
    pub datasource_type: String,
    /// 访问模式（readonly / readwrite）。
    pub access_mode: String,
    /// 注册时间。
    pub registered_at: chrono::DateTime<chrono::Utc>,
}

impl EventPayload for DatasourceRegisteredPayload {
    fn event_type() -> EventType {
        EventType::DatasourceRegistered
    }
}

// ── RepositoryRegistered ──────────────────────────────────────────────────────

/// 代码仓注册事件。
///
/// 字段来自 `EventType::RepositoryRegistered.code()` 对应的 outbox 写入：
/// `{ "repository": code_repository_summary, "actor": actor }`
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RepositoryRegisteredPayload {
    /// 代码仓记录 ID（enterprise_code_repositories.id）。
    pub repository_id: String,
    /// 所属组织。
    pub organization_id: String,
    /// 仓库名称。
    pub name: String,
    /// 代码托管平台（github / gitlab / gitea / …）。
    pub provider: String,
    /// 远端 URL（脱敏指纹即可）。
    pub remote_url_fingerprint: Option<String>,
    /// 默认分支。
    pub default_branch: Option<String>,
    /// 注册时间。
    pub registered_at: chrono::DateTime<chrono::Utc>,
}

impl EventPayload for RepositoryRegisteredPayload {
    fn event_type() -> EventType {
        EventType::RepositoryRegistered
    }
}

// ── SpaceCreated ──────────────────────────────────────────────────────────────

/// 工作区空间创建事件。
///
/// 字段来自 `EventType::SpaceCreated.code()` 对应的 outbox 写入：
/// `{ "space": space_summary, "actor": actor }`
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SpaceCreatedPayload {
    /// 空间记录 ID（enterprise_spaces.id）。
    pub space_id: String,
    /// 所属组织。
    pub organization_id: String,
    /// 空间名称。
    pub name: String,
    /// 空间类型（project / team / personal）。
    pub space_type: Option<String>,
    /// 创建时间。
    pub created_at: chrono::DateTime<chrono::Utc>,
}

impl EventPayload for SpaceCreatedPayload {
    fn event_type() -> EventType {
        EventType::SpaceCreated
    }
}

// ── TodoGenerated ─────────────────────────────────────────────────────────────

/// 待办项自动生成事件（审批 / 工作流驱动）。
///
/// 字段来自 `EventType::TodoGenerated.code()` 对应的 outbox 写入：
/// `{ "todo": todo_summary, "approval_id": approval.id, "actor": actor }`
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TodoGeneratedPayload {
    /// 待办项记录 ID（enterprise_todos.id）。
    pub todo_id: String,
    /// 所属组织。
    pub organization_id: String,
    /// 待办标题。
    pub title: String,
    /// 关联审批 ID（触发来源，可选）。
    #[serde(default)]
    pub approval_id: Option<String>,
    /// 指派给的 principal ID。
    #[serde(default)]
    pub assignee_principal_id: Option<String>,
    /// 生成时间。
    pub generated_at: chrono::DateTime<chrono::Utc>,
}

impl EventPayload for TodoGeneratedPayload {
    fn event_type() -> EventType {
        EventType::TodoGenerated
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn datasource_registered_roundtrip() {
        let p = DatasourceRegisteredPayload {
            datasource_id: "ds-1".into(),
            organization_id: "org-1".into(),
            name: "prod-pg".into(),
            datasource_type: "postgres".into(),
            access_mode: "readonly".into(),
            registered_at: chrono::Utc::now(),
        };
        let json = serde_json::to_string(&p).unwrap();
        let p2: DatasourceRegisteredPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(p.datasource_type, p2.datasource_type);
        assert_eq!(
            DatasourceRegisteredPayload::event_type(),
            EventType::DatasourceRegistered
        );
    }

    #[test]
    fn repository_registered_roundtrip() {
        let p = RepositoryRegisteredPayload {
            repository_id: "repo-1".into(),
            organization_id: "org-1".into(),
            name: "agentnet".into(),
            provider: "gitea".into(),
            remote_url_fingerprint: Some("sha256:abc".into()),
            default_branch: Some("main".into()),
            registered_at: chrono::Utc::now(),
        };
        let json = serde_json::to_string(&p).unwrap();
        let p2: RepositoryRegisteredPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(p.provider, p2.provider);
        assert_eq!(
            RepositoryRegisteredPayload::event_type(),
            EventType::RepositoryRegistered
        );
    }

    #[test]
    fn space_created_roundtrip() {
        let p = SpaceCreatedPayload {
            space_id: "space-1".into(),
            organization_id: "org-1".into(),
            name: "Engineering".into(),
            space_type: Some("team".into()),
            created_at: chrono::Utc::now(),
        };
        let json = serde_json::to_string(&p).unwrap();
        let p2: SpaceCreatedPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(p.name, p2.name);
        assert_eq!(SpaceCreatedPayload::event_type(), EventType::SpaceCreated);
    }

    #[test]
    fn todo_generated_roundtrip() {
        let p = TodoGeneratedPayload {
            todo_id: "todo-1".into(),
            organization_id: "org-1".into(),
            title: "Review deployment plan".into(),
            approval_id: Some("appr-1".into()),
            assignee_principal_id: Some("user:principal-1".into()),
            generated_at: chrono::Utc::now(),
        };
        let json = serde_json::to_string(&p).unwrap();
        let p2: TodoGeneratedPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(p.title, p2.title);
        assert_eq!(TodoGeneratedPayload::event_type(), EventType::TodoGenerated);
    }
}
