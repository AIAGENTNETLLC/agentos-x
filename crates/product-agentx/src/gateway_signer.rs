//! agent HMAC 签名器（share-llm-gateway 网关模式）。
//!
//! 当 daemon 调 LLM 走 share-llm-gateway 中转时，不再持上游 api_key，
//! 改用 agent HMAC 验签：每请求由 `GatewayHmacSigner` 生成五个头，
//! 网关从中提取 principal_id/timestamp/nonce/signature 转树根验签。
//!
//! 签名构造（单一源·必用 kernel_contracts 函数·不自行拼字符串）：
//!   canonical = im_agent_request(method, path, principal_id, ts, nonce)
//!             = "im_agent_request:POST:/v1/chat/completions:agent:<uuid>:<ts>:<nonce>"
//!   signed_payload = "{ts}.{canonical}"
//!   signature = hex( HMAC-SHA256(api_secret_bytes, signed_payload_bytes) )
//!
//! 安全：api_secret 绝不写入日志（手动 impl Debug 脱敏）。

use agentx_soul::model_access::client::AgentHmacSigner;
use hmac::{Hmac, Mac};
use sha2::Sha256;

type HmacSha256 = Hmac<Sha256>;

/// share-llm-gateway agent HMAC 签名器。
///
/// `api_secret` 字段持 HMAC 密钥，Debug 输出已脱敏。
pub struct GatewayHmacSigner {
    pub principal_id: String,
    /// HMAC 密钥（从 runtime_credential.api_secret 读取）。绝不写入日志。
    api_secret: String,
    /// v5 硬件锚 base64 串（本次接入置 None，接口预留）。
    pub core_anchors: Option<String>,
}

impl std::fmt::Debug for GatewayHmacSigner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GatewayHmacSigner")
            .field("principal_id", &self.principal_id)
            .field("api_secret", &"[REDACTED]")
            .field("core_anchors", &self.core_anchors)
            .finish()
    }
}

impl GatewayHmacSigner {
    pub fn new(principal_id: String, api_secret: String) -> Self {
        Self { principal_id, api_secret, core_anchors: None }
    }
}

impl AgentHmacSigner for GatewayHmacSigner {
    fn sign_headers(&self, method: &str, path: &str) -> Vec<(String, String)> {
        let ts = chrono::Utc::now().timestamp();
        let nonce = {
            use rand::RngCore;
            let mut bytes = [0u8; 16];
            rand::rngs::OsRng.fill_bytes(&mut bytes);
            hex::encode(bytes)
        };

        // 单一源：与 im-api/share-llm-gateway 验签端同一函数，防 drift。
        let canonical = kernel_contracts::runtime_hmac_payloads::im_agent_request(
            method,
            path,
            &self.principal_id,
            ts,
            &nonce,
        );

        // core_anchors 本次为 None → 直接用 base signed_payload。
        // Some 时：signed_payload = with_core_anchors(&base, &anchors_canonical)
        //          再追加 x-agent-core-anchors 头。
        let signed_payload = match &self.core_anchors {
            None => format!("{ts}.{canonical}"),
            Some(anchors) => {
                let base = format!("{ts}.{canonical}");
                kernel_contracts::runtime_hmac_payloads::with_core_anchors(&base, anchors)
            }
        };

        let mut mac = HmacSha256::new_from_slice(self.api_secret.as_bytes())
            .expect("HMAC accepts any key length");
        mac.update(signed_payload.as_bytes());
        let signature = hex::encode(mac.finalize().into_bytes());

        let mut headers = vec![
            ("x-agent-principal-id".to_string(), self.principal_id.clone()),
            ("x-agent-timestamp".to_string(), ts.to_string()),
            ("x-agent-nonce".to_string(), nonce),
            ("x-agent-signature".to_string(), signature),
        ];

        // core_anchors Some → 追加第五个头（本次置 None·此分支不执行）。
        if let Some(anchors) = &self.core_anchors {
            headers.push(("x-agent-core-anchors".to_string(), anchors.clone()));
        }

        headers
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 验证签名可被独立重现（杜绝拼错 canonical/signed_payload）。
    /// 同时验证：4 个头、signature 为 64 字符小写 hex。
    #[test]
    fn gateway_hmac_signer_sign_headers_verifiable() {
        let signer = GatewayHmacSigner::new(
            "agent:test-uuid".to_string(),
            "test-secret".to_string(),
        );

        let headers = signer.sign_headers("POST", "/v1/chat/completions");

        // core_anchors=None → 返回 4 个头（无 x-agent-core-anchors）。
        assert_eq!(headers.len(), 4, "expected 4 headers, got {:?}", headers);

        // 提取各头。
        let get = |name: &str| -> String {
            headers
                .iter()
                .find(|(k, _)| k == name)
                .map(|(_, v)| v.clone())
                .unwrap_or_else(|| panic!("header {name} missing"))
        };

        let principal_id = get("x-agent-principal-id");
        let ts_str = get("x-agent-timestamp");
        let nonce = get("x-agent-nonce");
        let signature = get("x-agent-signature");

        assert_eq!(principal_id, "agent:test-uuid");

        let ts: i64 = ts_str.parse().expect("timestamp must be integer");
        assert!(ts > 0, "timestamp must be positive unix seconds");

        // signature 必须是 64 字符小写 hex（HMAC-SHA256 = 32 bytes = 64 hex chars）。
        assert_eq!(signature.len(), 64, "signature must be 64 hex chars");
        assert!(
            signature.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
            "signature must be lowercase hex, got: {signature}"
        );

        // 独立重算 canonical + signed_payload，断言 == 返回的 signature。
        let canonical = kernel_contracts::runtime_hmac_payloads::im_agent_request(
            "POST",
            "/v1/chat/completions",
            "agent:test-uuid",
            ts,
            &nonce,
        );
        let signed_payload = format!("{ts}.{canonical}");
        let mut mac = HmacSha256::new_from_slice(b"test-secret").unwrap();
        mac.update(signed_payload.as_bytes());
        let expected = hex::encode(mac.finalize().into_bytes());

        assert_eq!(
            signature, expected,
            "signature must match independently computed HMAC-SHA256"
        );
    }

    /// Debug 输出不泄漏 api_secret。
    #[test]
    fn gateway_hmac_signer_debug_redacts_secret() {
        let signer = GatewayHmacSigner::new(
            "agent:test-uuid".to_string(),
            "super-secret-key".to_string(),
        );
        let debug_str = format!("{signer:?}");
        assert!(
            !debug_str.contains("super-secret-key"),
            "Debug must not print api_secret, got: {debug_str}"
        );
        assert!(debug_str.contains("[REDACTED]"));
    }
}
