//! 办公审计 evidence 骨架。
//!
//! 对齐 product-agentx `evidence.rs` 范式：每条办公审计 evidence 自带 SHA256 校验和
//! （`tamper-evidence`），用于审批留痕、财税开票留痕、操作审计等。本批次提供构造 +
//! 校验骨架；具体落库、链式审计、审计查询是后续批次的事。

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// 办公审计 evidence 类型（按业务动作·后续批次按需扩充）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OfficeEvidenceType {
    /// 审批流程被提交。
    ApprovalSubmitted,
    /// 审批节点被决策（通过 / 驳回）。
    ApprovalDecided,
    /// 发票被开具。
    FapiaoIssued,
    /// 记账分录被登记。
    LedgerEntryRecorded,
    /// 文档被创建 / 变更。
    DocumentChanged,
    /// gating 许可证状态变更（激活 / 续期 / 进入 grace / 软锁）。
    LicenseStateChanged,
    /// 通用办公操作留痕。
    OfficeAction,
}

/// 一条办公审计 evidence（自带 SHA256 校验和，tamper-evidence）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OfficeEvidence {
    /// 全局唯一 id（`oev-<uuid>`）。
    pub evidence_id: String,
    /// 审计类型。
    pub evidence_type: OfficeEvidenceType,
    /// 组织号（实例级常量·来自 InstanceContext）。
    pub organization_id: String,
    /// 发起人 principal id（人 / agent 对等·`person:<uuid>` / `agent:<uuid>`）。
    pub actor: String,
    /// 人类可读描述（中文）。
    pub description: String,
    /// 业务载荷。
    pub payload: serde_json::Value,
    /// 创建时间。
    pub created_at: DateTime<Utc>,
    /// SHA256 校验和（防篡改）。
    pub checksum: String,
}

impl OfficeEvidence {
    /// 构造一条 evidence，自动计算 checksum。
    pub fn new(
        evidence_type: OfficeEvidenceType,
        organization_id: impl Into<String>,
        actor: impl Into<String>,
        description: impl Into<String>,
        payload: serde_json::Value,
    ) -> Self {
        let organization_id = organization_id.into();
        let actor = actor.into();
        let description = description.into();
        let created_at = Utc::now();
        let checksum = Self::compute_checksum(
            evidence_type,
            &organization_id,
            &actor,
            &description,
            &payload,
            created_at,
        );
        Self {
            evidence_id: format!("oev-{}", uuid::Uuid::new_v4()),
            evidence_type,
            organization_id,
            actor,
            description,
            payload,
            created_at,
            checksum,
        }
    }

    /// 重新计算 checksum（校验用）。
    pub fn recompute_checksum(&self) -> String {
        Self::compute_checksum(
            self.evidence_type,
            &self.organization_id,
            &self.actor,
            &self.description,
            &self.payload,
            self.created_at,
        )
    }

    /// checksum 是否仍然有效（未被篡改）。
    pub fn checksum_valid(&self) -> bool {
        self.checksum == self.recompute_checksum()
    }

    fn compute_checksum(
        evidence_type: OfficeEvidenceType,
        organization_id: &str,
        actor: &str,
        description: &str,
        payload: &serde_json::Value,
        created_at: DateTime<Utc>,
    ) -> String {
        use sha2::{Digest, Sha256};
        let mut hasher = Sha256::new();
        hasher.update(format!("{:?}", evidence_type).as_bytes());
        hasher.update(organization_id.as_bytes());
        hasher.update(actor.as_bytes());
        hasher.update(description.as_bytes());
        hasher.update(payload.to_string().as_bytes());
        hasher.update(created_at.timestamp_millis().to_le_bytes());
        hex_encode(&hasher.finalize())
    }
}

/// 小工具：bytes → 小写 hex（避免拉 hex crate 进 core）。
fn hex_encode(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evidence_checksum_is_valid_on_construction() {
        let ev = OfficeEvidence::new(
            OfficeEvidenceType::ApprovalSubmitted,
            "org-acme",
            "person:abc",
            "提交报销审批",
            serde_json::json!({"amount": 100}),
        );
        assert!(ev.evidence_id.starts_with("oev-"));
        assert!(ev.checksum_valid(), "freshly built evidence must validate");
    }

    #[test]
    fn tampering_payload_invalidates_checksum() {
        let mut ev = OfficeEvidence::new(
            OfficeEvidenceType::FapiaoIssued,
            "org-acme",
            "agent:xyz",
            "开具发票",
            serde_json::json!({"amount": 0.01}),
        );
        // 篡改载荷 → checksum 失效
        ev.payload = serde_json::json!({"amount": 999999});
        assert!(!ev.checksum_valid(), "tampered evidence must fail validation");
    }
}
