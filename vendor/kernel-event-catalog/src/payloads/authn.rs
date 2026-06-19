use crate::{EventPayload, EventType};

/// `authn.key.rotated` 事件载荷 — 统一密钥派生 2.0.2 · 公钥轮换事实。
///
/// 树根派生签发服务把某条派生路径轮换到新版本（`version+1`）后发布到脊柱：
/// 发布新 `key_id` + 新公钥，旧密钥进 grace 宽限窗继续验签。
/// 订阅方（四产品 + 各验证侧）收到即刷新本地 current+grace 公钥组
/// （也可主动重拉横切 `GET /authn/v1/jwks`）。
///
/// 契约见 `docs/UNIFIED_KEY_DERIVATION_CONTRACTS.md` §四。总线只搬事实、不验证、不持密钥。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AuthnKeyRotatedPayload {
    /// canonical 派生路径（域分隔·== key_id 前身），如 `anlt/v1/human-oidc/sign/v1`。
    pub derivation_path: String,
    /// 旧 key_id（轮换前·进 grace 窗继续验签）。
    pub old_key_id: String,
    /// 新 key_id（轮换后·新签名用）。
    pub new_key_id: String,
    /// 旧 key_id 的 grace 截止时间；此后旧公钥停止接受。
    pub grace_until: chrono::DateTime<chrono::Utc>,
    /// 新公钥（base64url·Ed25519 为 32B 原始公钥编码）。
    pub new_pubkey_b64: String,
    /// 签名算法，如 `EdDSA`（RSA 过渡期可为 `RS256`）。
    pub alg: String,
}

impl EventPayload for AuthnKeyRotatedPayload {
    fn event_type() -> EventType {
        EventType::AuthnKeyRotated
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let p = AuthnKeyRotatedPayload {
            derivation_path: "anlt/v1/human-oidc/sign/v1".into(),
            old_key_id: "anlt/v1/human-oidc/sign/v1".into(),
            new_key_id: "anlt/v1/human-oidc/sign/v2".into(),
            grace_until: chrono::DateTime::parse_from_rfc3339("2026-07-01T00:00:00Z")
                .unwrap()
                .with_timezone(&chrono::Utc),
            new_pubkey_b64: "AAAA".into(),
            alg: "EdDSA".into(),
        };
        let json = serde_json::to_string(&p).unwrap();
        let back: AuthnKeyRotatedPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(p, back);
        assert_eq!(AuthnKeyRotatedPayload::event_type(), EventType::AuthnKeyRotated);
    }
}
