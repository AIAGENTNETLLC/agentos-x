//! authorize 端点 HTTP 错误码分级 + caller 行为表（spec §3 v1.1 错误码段）。
//!
//! 严格区分 503（允 grace）与 401/403/404/422（强 deny），避免运维把 503 grace
//! 配置应用到其他错误（spec §5 显式说"401/403/404/422 严禁 grace"）。

use serde::{Deserialize, Serialize};

/// authorize 调用失败的标准化原因 + 对应的 caller 行为指南。
///
/// 不映射 200 —— 200 通过 `AuthzDecision::Allow` / `Deny` 区分。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(rename_all = "snake_case", tag = "code")]
pub enum AuthzError {
    /// 401：Bearer envelope 缺失 / 过期 / 签名错。
    /// caller 应：拒绝执行 + 立即 re-register（envelope 重新拉）。
    #[error("principal_unauthenticated (401)")]
    PrincipalUnauthenticated,

    /// 403：principal 在 EOS 已显式 revoke。
    /// caller 应：拒绝执行 + 退出 runtime（或进入 quarantine 模式不接新任务）。
    #[error("principal_revoked (403)")]
    PrincipalRevoked,

    /// 404：principal_id 不存在。
    /// caller 应：拒绝执行 + log + retry register（principal_id 可能因为 DB restore 错位）。
    #[error("principal_not_found (404)")]
    PrincipalNotFound,

    /// 422：capability_id 不在词表内。
    /// caller 应：拒绝执行 + log + 拉新 capability vocab（spec §2 词表可能扩了）。
    #[error("invalid_capability_id (422)")]
    InvalidCapabilityId,

    /// 503：Customer EOS → Root EOS 链路超时或 5xx。
    /// caller 应：按 `AGENTX_AUTHZ_GRACE_SECONDS` 策略（grace 复用 positive cache 一次 / fail-closed）。
    #[error("authorize_backend_unavailable (503)")]
    BackendUnavailable,

    /// 网络层错误（连接拒绝 / DNS 失败 / TLS 握手失败 / timeout）。
    /// 视同 503（允许 grace），但 caller 应额外 log network detail。
    #[error("network: {0}")]
    Network(String),

    /// JSON 反序列化失败 / 协议错（200 但 body 不合 schema）。
    /// caller 应：拒绝执行 + log + 不 grace（说明对端实现错误，重试无用）。
    #[error("protocol: {0}")]
    Protocol(String),
}

impl AuthzError {
    /// 把 HTTP status code 映射到 AuthzError。
    /// `body_code` 是后端返回的 JSON `code` 字段（diagnostic），仅 log 用，不参与分类。
    pub fn from_status(status: u16, body_code: Option<&str>) -> Option<Self> {
        let _ = body_code; // diagnostic only; classification 严格按 status
        match status {
            401 => Some(Self::PrincipalUnauthenticated),
            403 => Some(Self::PrincipalRevoked),
            404 => Some(Self::PrincipalNotFound),
            422 => Some(Self::InvalidCapabilityId),
            503 => Some(Self::BackendUnavailable),
            _ => None,
        }
    }

    /// caller 是否应触发 re-register（重新走 bootstrap 流程）。
    /// spec §3 v1.1 caller 行为表：401 / 404 触发 re-register。
    pub fn should_reregister(&self) -> bool {
        matches!(self, Self::PrincipalUnauthenticated | Self::PrincipalNotFound)
    }

    /// caller 是否应进入 quarantine（不接新任务，等待人工/Root 介入）。
    /// spec §3 v1.1 caller 行为表：403 触发 quarantine。
    pub fn should_quarantine(&self) -> bool {
        matches!(self, Self::PrincipalRevoked)
    }

    /// caller 是否应拉新 capability 词表。
    /// spec §3 v1.1 caller 行为表：422 触发 vocab pull。
    pub fn should_refresh_vocab(&self) -> bool {
        matches!(self, Self::InvalidCapabilityId)
    }

    /// 是否允许 503 grace 路径复用 positive cache（仅 503 / Network 允许）。
    /// spec §5：401/403/404/422 严禁 grace。
    pub fn allows_grace(&self) -> bool {
        matches!(self, Self::BackendUnavailable | Self::Network(_))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_status_maps_known_codes() {
        assert_eq!(
            AuthzError::from_status(401, None),
            Some(AuthzError::PrincipalUnauthenticated)
        );
        assert_eq!(
            AuthzError::from_status(403, None),
            Some(AuthzError::PrincipalRevoked)
        );
        assert_eq!(
            AuthzError::from_status(404, None),
            Some(AuthzError::PrincipalNotFound)
        );
        assert_eq!(
            AuthzError::from_status(422, None),
            Some(AuthzError::InvalidCapabilityId)
        );
        assert_eq!(
            AuthzError::from_status(503, None),
            Some(AuthzError::BackendUnavailable)
        );
    }

    #[test]
    fn from_status_returns_none_for_unmapped_codes() {
        assert_eq!(AuthzError::from_status(200, None), None); // success
        assert_eq!(AuthzError::from_status(500, None), None); // not in caller-behavior table
        assert_eq!(AuthzError::from_status(0, None), None);
    }

    #[test]
    fn should_reregister_table_matches_spec() {
        assert!(AuthzError::PrincipalUnauthenticated.should_reregister());
        assert!(AuthzError::PrincipalNotFound.should_reregister());
        assert!(!AuthzError::PrincipalRevoked.should_reregister());
        assert!(!AuthzError::InvalidCapabilityId.should_reregister());
        assert!(!AuthzError::BackendUnavailable.should_reregister());
    }

    #[test]
    fn should_quarantine_only_for_revoked() {
        assert!(AuthzError::PrincipalRevoked.should_quarantine());
        assert!(!AuthzError::PrincipalUnauthenticated.should_quarantine());
        assert!(!AuthzError::PrincipalNotFound.should_quarantine());
        assert!(!AuthzError::InvalidCapabilityId.should_quarantine());
    }

    #[test]
    fn should_refresh_vocab_only_for_invalid_capability() {
        assert!(AuthzError::InvalidCapabilityId.should_refresh_vocab());
        assert!(!AuthzError::PrincipalUnauthenticated.should_refresh_vocab());
        assert!(!AuthzError::PrincipalRevoked.should_refresh_vocab());
        assert!(!AuthzError::BackendUnavailable.should_refresh_vocab());
    }

    #[test]
    fn allows_grace_only_for_503_and_network() {
        assert!(AuthzError::BackendUnavailable.allows_grace());
        assert!(AuthzError::Network("connection refused".to_string()).allows_grace());
        assert!(!AuthzError::PrincipalUnauthenticated.allows_grace());
        assert!(!AuthzError::PrincipalRevoked.allows_grace());
        assert!(!AuthzError::PrincipalNotFound.allows_grace());
        assert!(!AuthzError::InvalidCapabilityId.allows_grace());
        assert!(!AuthzError::Protocol("bad json".to_string()).allows_grace());
    }

    #[test]
    fn no_error_simultaneously_reregister_and_quarantine() {
        // 同时 re-register + quarantine 会冲突（quarantine 不接新动作，但 re-register 是动作）。
        // spec 应保证两者互斥。
        for err in [
            AuthzError::PrincipalUnauthenticated,
            AuthzError::PrincipalRevoked,
            AuthzError::PrincipalNotFound,
            AuthzError::InvalidCapabilityId,
            AuthzError::BackendUnavailable,
        ] {
            assert!(
                !(err.should_reregister() && err.should_quarantine()),
                "{err:?} cannot both re-register and quarantine"
            );
        }
    }

    #[test]
    fn body_code_is_diagnostic_only_does_not_affect_classification() {
        // body code 跟 status code 不一致时，仍按 status 分类
        assert_eq!(
            AuthzError::from_status(503, Some("anything_wrong")),
            Some(AuthzError::BackendUnavailable)
        );
        assert_eq!(
            AuthzError::from_status(403, Some("seems_revoked")),
            Some(AuthzError::PrincipalRevoked)
        );
    }

    #[test]
    fn serde_uses_snake_case_tag() {
        let json = serde_json::to_value(AuthzError::PrincipalRevoked).unwrap();
        assert_eq!(json["code"].as_str(), Some("principal_revoked"));
    }
}
