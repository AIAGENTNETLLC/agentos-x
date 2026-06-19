//! 会议协作 session（白板 / 录制 / 实时文档…）—— **桩 + 风险标注**。
//!
//! 🟡 RISK / STUB（A-13 边界）：协作 session 是 EOS migration 0079 引入的**新功能**，
//! 其真实链路依赖外部协作 provider（白板 / 录制 / 转写服务）+ artifact 存储 + evidence 校验链，
//! 这些在 AgentOS X 单机镜像下尚未选型/落地。本批次**只建领域类型 + 桩 store 方法 + 表**
//! （见 schema.rs），不实现真实协作链路（无 provider 对接 / 无 artifact 上传 / 无 evidence 链）。
//!
//! 重塑可能丢的语义：EOS 0079 带 `checksum_sha256` / `evidence_refs` / `completed_by` 等
//! 审计字段，本桩表精简未保留——接真实链路时需补审计闭环（对齐 office-suite-core evidence 范式）。

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::calendar::{CalendarError, CalendarStore, CALENDAR_SCHEMA};

/// 协作 session 类型（桩·按 EOS 0079 kind 字段·后续按需扩充）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CollaborationKind {
    /// 在线白板。
    Whiteboard,
    /// 会议录制。
    Recording,
    /// 实时协作文档。
    LiveDoc,
}

impl CollaborationKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Whiteboard => "whiteboard",
            Self::Recording => "recording",
            Self::LiveDoc => "live_doc",
        }
    }
}

/// 协作 session（桩·真实链路未实现）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CollaborationSession {
    pub session_id: String,
    pub meeting_id: String,
    pub organization_id: String,
    pub kind: CollaborationKind,
    pub status: String,
    pub provider: String,
    pub artifact_url: Option<String>,
    pub started_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
}

impl CalendarStore {
    /// 🟡 STUB：登记一个协作 session（只落桩表·不对接真实 provider）。
    ///
    /// 真实实现待后续批次：选型 provider（白板/录制服务）+ artifact 上传 + evidence 链。
    /// 当前仅把元数据落桩表，供 UI 占位展示与后续接线锚点。
    pub async fn start_collaboration_session_stub(
        &self,
        meeting_id: &str,
        kind: CollaborationKind,
        provider: &str,
    ) -> Result<CollaborationSession, CalendarError> {
        let now = Utc::now();
        let session_id = format!("collab-{}", Uuid::new_v4());
        sqlx::query(&format!(
            "INSERT INTO {CALENDAR_SCHEMA}.meeting_collaboration_sessions
                (session_id, meeting_id, organization_id, kind, status, provider,
                 started_at, created_at, updated_at)
             VALUES ($1,$2,$3,$4,'active',$5,$6,$6,$6)"
        ))
        .bind(&session_id)
        .bind(meeting_id)
        .bind(&self.organization_id)
        .bind(kind.as_str())
        .bind(provider)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(CollaborationSession {
            session_id,
            meeting_id: meeting_id.to_string(),
            organization_id: self.organization_id.clone(),
            kind,
            status: "active".to_string(),
            provider: provider.to_string(),
            artifact_url: None,
            started_at: now,
            created_at: now,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kind_as_str_stable() {
        assert_eq!(CollaborationKind::Whiteboard.as_str(), "whiteboard");
        assert_eq!(CollaborationKind::Recording.as_str(), "recording");
        assert_eq!(CollaborationKind::LiveDoc.as_str(), "live_doc");
    }
}
