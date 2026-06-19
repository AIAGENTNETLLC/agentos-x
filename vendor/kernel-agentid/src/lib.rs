//! AGIN (AgentID) 卡片验签内核 — SUB-1 / Phase B。
//!
//! 两端共用的 AGIN 验签单一权威实现（Root 签发端 / Customer EOS register 验签端 /
//! agentx daemon 离线自验端）。lead G2 强制：**不许各端各写一遍验签**，杜绝
//! signature_invalid 漂移（已废除的旧反验层栽的根因）。
//!
//! 🔴 安全点（lead G2 写死）：第三方验签者（Customer EOS）必须用**独立信任源**
//! （从 Root `/.well-known/agent-id-jwks.json` 拉的 TrustedJwks，按 key_id 查公钥）验签，
//! **绝不用 card 内嵌的 root_public_key**——否则伪造者自签 AGIN + 附自己公钥即自洽通过。
//! card 内嵌公钥只适合 agent 离线自验「自己存的证」。

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use ed25519_dalek::{Signature as EdSignature, Verifier as _, VerifyingKey as EdVerifyingKey};
use rsa::pkcs1v15::Pkcs1v15Sign;
use rsa::{BigUint, RsaPublicKey};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

/// 受信公钥（按 JWK kty 区分信任链与验签算法）。
///
/// Phase 2 RSA→Ed25519 双发布期：同一 JWKS 内 RSA(RS256·现役签名方) 与 Ed25519(EdDSA·派生)
/// 并存，验证方按 card.key_id 查到的 key 类型自动选算法——无需卡内标 alg（防 alg 混淆）。
#[derive(Debug, Clone)]
pub enum TrustedKey {
    /// RS256 RSASSA-PKCS1-v1_5 over SHA-256（现役 AGIN/OIDC 签名方）。
    Rsa(RsaPublicKey),
    /// EdDSA over canonical 裸字节（统一密钥派生 Ed25519·翻签后签名方）。
    Ed25519(EdVerifyingKey),
}

/// AGIN 身份证 DTO（daemon 首启领证存 vault，register 时上报）。
///
/// 单一权威定义在 kernel-contracts（纯 serde，无 rsa），此处 re-export 保持
/// `kernel_agentid::AgentIdCard` 路径不变。验签逻辑（verify_card）仍归本 crate。
pub use kernel_contracts::AgentIdCard;

/// 受信 Root 公钥集（kid → RsaPublicKey）。验证方从 Root JWKS endpoint 拉，作独立信任源。
#[derive(Debug, Clone, Default)]
pub struct TrustedJwks {
    keys: BTreeMap<String, TrustedKey>,
}

impl TrustedJwks {
    /// 从 Root `/.well-known/agent-id-jwks.json` 的 JSON 构造。
    ///
    /// 按 JWK `kty` 解析：`RSA`(n/e) → RS256；`OKP`+`crv=Ed25519`(x) → EdDSA。
    /// 双发布期两类并存（不同 kid）。未知 kty 的 key 跳过（前向兼容·不致整体失败）。
    pub fn from_jwks_json(jwks: &serde_json::Value) -> anyhow::Result<Self> {
        let arr = jwks["keys"]
            .as_array()
            .ok_or_else(|| anyhow::anyhow!("jwks.keys not an array"))?;
        let mut keys = BTreeMap::new();
        for k in arr {
            let kid = k["kid"]
                .as_str()
                .ok_or_else(|| anyhow::anyhow!("jwk missing kid"))?
                .to_string();
            match k["kty"].as_str() {
                Some("RSA") => {
                    keys.insert(kid, TrustedKey::Rsa(jwk_to_rsa_public_key(k)?));
                }
                Some("OKP") if k["crv"].as_str() == Some("Ed25519") => {
                    keys.insert(kid, TrustedKey::Ed25519(jwk_to_ed25519_public_key(k)?));
                }
                // 未知/不支持 kty：跳过（不让一个新类型键拖垮整集解析）。
                _ => continue,
            }
        }
        Ok(Self { keys })
    }
    pub fn get(&self, kid: &str) -> Option<&TrustedKey> {
        self.keys.get(kid)
    }
    pub fn len(&self) -> usize {
        self.keys.len()
    }
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }
}

/// JWK（n/e base64url-no-pad 大端）→ RsaPublicKey。
pub fn jwk_to_rsa_public_key(jwk: &serde_json::Value) -> anyhow::Result<RsaPublicKey> {
    let n_b64 = jwk["n"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("jwk missing n"))?;
    let e_b64 = jwk["e"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("jwk missing e"))?;
    let n = BigUint::from_bytes_be(&URL_SAFE_NO_PAD.decode(n_b64)?);
    let e = BigUint::from_bytes_be(&URL_SAFE_NO_PAD.decode(e_b64)?);
    Ok(RsaPublicKey::new(n, e)?)
}

/// JWK（OKP/Ed25519·`x` = base64url-no-pad 32B 公钥）→ Ed25519 VerifyingKey。
pub fn jwk_to_ed25519_public_key(jwk: &serde_json::Value) -> anyhow::Result<EdVerifyingKey> {
    let x_b64 = jwk["x"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("ed25519 jwk missing x"))?;
    let bytes = URL_SAFE_NO_PAD.decode(x_b64)?;
    let arr: [u8; 32] = bytes
        .as_slice()
        .try_into()
        .map_err(|_| anyhow::anyhow!("ed25519 x must be 32 bytes, got {}", bytes.len()))?;
    EdVerifyingKey::from_bytes(&arr).map_err(|e| anyhow::anyhow!("invalid ed25519 public key: {e}"))
}

#[derive(Debug, Clone)]
pub struct VerifiedAgentId {
    pub agin: String,
    pub principal_id: String,
    pub key_id: String,
    /// 从**签名域 canonical**取的信任等级（绝不取 card 顶层 `#[serde(default)]` 便利字段）。
    /// 缺失/未签发时降级为 `"unsigned"`，授权按最低信任处理。
    pub trust_tier: String,
}

/// 验 AGIN card：用**信任集**的公钥（按 card.key_id 查，非 card 内嵌）验 detached RS256 签名。
///
/// 终态验签流程：
///   1. 按 card.key_id 从 trusted JWKS 查公钥（绝不用 card 内嵌公钥，防伪造自签）。
///   2. base64url-no-pad decode card.signature。
///   3. 验 RS256 SHA256(card.canonical.as_bytes())——直接用卡携带串，不重建。
///   4. serde 解析 card.canonical 取 principal_id / agin 返 VerifiedAgentId。
///
/// 安全点（lead G2）：key_id 必须 ∈ trusted，且用 trusted 公钥验，杜绝伪造自签。
pub fn verify_card(card: &AgentIdCard, trusted: &TrustedJwks) -> anyhow::Result<VerifiedAgentId> {
    let key = trusted.get(&card.key_id).ok_or_else(|| {
        anyhow::anyhow!("card key_id '{}' not in trusted Root JWKS set", card.key_id)
    })?;
    let sig = URL_SAFE_NO_PAD
        .decode(&card.signature)
        .map_err(|e| anyhow::anyhow!("signature base64url decode failed: {e}"))?;
    // 按信任键类型选验签算法（防 alg 混淆：算法由 trusted key 决定·非卡自报）。
    match key {
        TrustedKey::Rsa(pubkey) => {
            let hashed = Sha256::digest(card.canonical.as_bytes());
            pubkey
                .verify(Pkcs1v15Sign::new::<Sha256>(), &hashed, &sig)
                .map_err(|e| anyhow::anyhow!("AGIN card RS256 verify failed: {e}"))?;
        }
        TrustedKey::Ed25519(vk) => {
            // EdDSA over canonical 裸字节（不预 SHA256·与统一密钥派生签发方一致）。
            let sig_arr: [u8; 64] = sig
                .as_slice()
                .try_into()
                .map_err(|_| anyhow::anyhow!("ed25519 signature must be 64 bytes"))?;
            vk.verify(card.canonical.as_bytes(), &EdSignature::from_bytes(&sig_arr))
                .map_err(|e| anyhow::anyhow!("AGIN card Ed25519 verify failed: {e}"))?;
        }
    }
    // 从 canonical 取 principal_id / agin（验签通过后方可信任）。
    let parsed: serde_json::Value = serde_json::from_str(&card.canonical)
        .map_err(|e| anyhow::anyhow!("canonical parse failed: {e}"))?;
    let agin = parsed["agin"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("canonical missing agin"))?
        .to_string();
    let principal_id = parsed["principal_id"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("canonical missing principal_id"))?
        .to_string();
    // trust_tier 从签名域 canonical 取（assurance 双轴线写入），缺失降级 unsigned。
    // 杜绝从 card 顶层未签名便利字段读 → 防 spoofable-field 提权绕过。
    let trust_tier = parsed["trust_tier"]
        .as_str()
        .unwrap_or("unsigned")
        .to_string();
    Ok(VerifiedAgentId {
        agin,
        principal_id,
        key_id: card.key_id.clone(),
        trust_tier,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 过 backend 导的共享 AGIN 向量（两端字节级口径锁）。
    fn load_vector() -> Option<serde_json::Value> {
        let base = env!("CARGO_MANIFEST_DIR");
        let p = format!("{base}/test-vectors/agentid_signing_vector.json");
        std::fs::read_to_string(&p)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
    }

    fn card_from_vector(v: &serde_json::Value) -> AgentIdCard {
        AgentIdCard {
            agin: v["agin"].as_str().unwrap().to_string(),
            principal_id: v["principal_id"].as_str().unwrap().to_string(),
            canonical: v["canonical"].as_str().unwrap().to_string(),
            signature: v["signature"].as_str().unwrap().to_string(),
            key_id: v["key_id"].as_str().unwrap().to_string(),
            trust_tier: v["trust_tier"].as_str().unwrap_or("").to_string(),
            runtime_environment: v["runtime_environment"].as_str().unwrap_or("").to_string(),
            anchor_kind: v["anchor_kind"].as_str().unwrap_or("").to_string(),
        }
    }

    #[test]
    fn card_from_vector_roundtrip() {
        let Some(v) = load_vector() else {
            eprintln!("vector absent — skip");
            return;
        };
        let card = card_from_vector(&v);
        // canonical 串直接来自向量，不重建。
        assert_eq!(card.canonical, v["canonical"].as_str().unwrap());
        assert_eq!(card.agin, v["agin"].as_str().unwrap());
        assert_eq!(card.principal_id, v["principal_id"].as_str().unwrap());
    }

    #[test]
    fn verify_card_passes_shared_vector() {
        let Some(v) = load_vector() else {
            eprintln!("vector absent — skip");
            return;
        };
        let card = card_from_vector(&v);
        // 信任集 = 向量的 root_public_key（模拟 Customer EOS 从 Root JWKS 拉的信任源）
        let jwks = serde_json::json!({ "keys": [ v["root_public_key"] ] });
        let trusted = TrustedJwks::from_jwks_json(&jwks).unwrap();
        let verified = verify_card(&card, &trusted).expect("verify shared vector");
        assert_eq!(verified.agin, card.agin);
        assert_eq!(verified.principal_id, card.principal_id);
        assert_eq!(verified.key_id, v["key_id"].as_str().unwrap());
    }

    #[test]
    fn verify_card_rejects_untrusted_kid() {
        let Some(v) = load_vector() else {
            return;
        };
        let card = card_from_vector(&v);
        // 信任集为空 → key_id 不在集内 → 拒（安全点：防伪造自签）
        let trusted = TrustedJwks::default();
        assert!(verify_card(&card, &trusted).is_err());
    }

    /// SUB-1 / Phase B step5: 共享 register 向量端到端 —
    /// register_request 反序列化进 kernel_contracts::RegisterRuntimeAgentRequest，
    /// 取出内嵌 agent_id_card，用向量 root_public_key 信任集验签。两端共用此向量。
    #[test]
    fn register_vector_card_deserializes_and_verifies() {
        let base = env!("CARGO_MANIFEST_DIR");
        let p = format!("{base}/test-vectors/agentid_register_vector.json");
        let Some(v): Option<serde_json::Value> = std::fs::read_to_string(&p)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
        else {
            eprintln!("register vector absent — skip");
            return;
        };
        let req: kernel_contracts::RegisterRuntimeAgentRequest =
            serde_json::from_value(v["register_request"].clone())
                .expect("register_request deserializes into RegisterRuntimeAgentRequest");
        let card = req
            .agent_id_card
            .expect("register_request carries an agent_id_card");
        // 身份免费·无前置 token；RegisterRuntimeAgentRequest 无反验字段。
        let jwks = serde_json::json!({ "keys": [ v["root_public_key"] ] });
        let trusted = TrustedJwks::from_jwks_json(&jwks).unwrap();
        let verified = verify_card(&card, &trusted).expect("register vector card verifies");
        assert_eq!(verified.agin, req.agent_id);
        assert_eq!(
            verified.agin,
            v["expected_result"]["verified_agin"].as_str().unwrap()
        );
    }

    /// Phase 2 翻签前置：Ed25519 签的 AGIN 卡用 OKP JWK 验签通过（与统一密钥派生签发方口径一致）。
    #[test]
    fn verify_card_passes_ed25519() {
        use ed25519_dalek::{Signer, SigningKey};
        let canonical = serde_json::json!({
            "agin": "agentnet:agnt-ED2551-ED2551-ED2551-ED2551",
            "principal_id": "agent:00000000-0000-4000-8000-0000000000ed",
            "trust_tier": "strong",
        })
        .to_string();
        // 确定性测试密钥（种子派生·同统一密钥派生 Ed25519 形态）。
        let sk = SigningKey::from_bytes(&[42u8; 32]);
        let sig = sk.sign(canonical.as_bytes()); // EdDSA over canonical 裸字节
        let signature = URL_SAFE_NO_PAD.encode(sig.to_bytes());
        let kid = "anlt/v1/identity/agin/sign/v1";
        let card = AgentIdCard {
            agin: "agentnet:agnt-ED2551-ED2551-ED2551-ED2551".to_string(),
            principal_id: "agent:00000000-0000-4000-8000-0000000000ed".to_string(),
            canonical: canonical.clone(),
            signature,
            key_id: kid.to_string(),
            trust_tier: "strong".to_string(),
            runtime_environment: String::new(),
            anchor_kind: String::new(),
        };
        let x = URL_SAFE_NO_PAD.encode(sk.verifying_key().to_bytes());
        let jwks = serde_json::json!({ "keys": [
            { "kty": "OKP", "crv": "Ed25519", "use": "sig", "alg": "EdDSA", "kid": kid, "x": x }
        ]});
        let trusted = TrustedJwks::from_jwks_json(&jwks).unwrap();
        let verified = verify_card(&card, &trusted).expect("ed25519 card verifies");
        assert_eq!(verified.principal_id, card.principal_id);
        assert_eq!(verified.trust_tier, "strong");
        // 篡改 canonical → Ed25519 验签必失败。
        let mut bad = card.clone();
        bad.canonical = bad.canonical.replace("strong", "unsigned");
        assert!(verify_card(&bad, &trusted).is_err(), "篡改 canonical 必须 Ed25519 验签失败");
    }

    /// 双发布期：同一 JWKS 含 RSA + Ed25519 两键，各按 kid 验各自算法。
    #[test]
    fn trusted_jwks_parses_mixed_rsa_and_ed25519() {
        use ed25519_dalek::SigningKey;
        let sk = SigningKey::from_bytes(&[7u8; 32]);
        let x = URL_SAFE_NO_PAD.encode(sk.verifying_key().to_bytes());
        let jwks = serde_json::json!({ "keys": [
            { "kty": "OKP", "crv": "Ed25519", "alg": "EdDSA", "kid": "anlt/v1/identity/agin/sign/v1", "x": x },
            { "kty": "UNKNOWN", "kid": "future-key" }
        ]});
        let trusted = TrustedJwks::from_jwks_json(&jwks).unwrap();
        assert_eq!(trusted.len(), 1, "未知 kty 跳过·Ed25519 收入");
        assert!(matches!(trusted.get("anlt/v1/identity/agin/sign/v1"), Some(TrustedKey::Ed25519(_))));
    }

    #[test]
    fn verify_card_rejects_tampered_canonical() {
        let Some(v) = load_vector() else {
            return;
        };
        let mut card = card_from_vector(&v);
        // 篡改 canonical 串 → SHA256 变 → 验签失败（signature 是对原串的，不匹配）。
        card.canonical = card.canonical.replace(
            card.agin.as_str(),
            "agentnet:agnt-FORGED-FORGED-FORGED-FORGED",
        );
        let jwks = serde_json::json!({ "keys": [ v["root_public_key"] ] });
        let trusted = TrustedJwks::from_jwks_json(&jwks).unwrap();
        assert!(
            verify_card(&card, &trusted).is_err(),
            "篡改 canonical 必须验签失败"
        );
    }

    /// 重生成终态签名+注册向量（#[ignore]，手动执行一次落 json 文件后不再需要常跑）。
    /// 运行: cargo test -p kernel-agentid gen_vectors -- --ignored --nocapture
    #[test]
    #[ignore]
    fn gen_vectors() {
        gen_signing_vector_inner();
    }

    fn gen_signing_vector_inner() {
        use rsa::pkcs8::{EncodePrivateKey, LineEnding};
        use rsa::rand_core::OsRng;
        use rsa::traits::PublicKeyParts;

        let kid = "root-agin-vector-v2";
        let agin = "agentnet:agnt-VECTR2-VECTR2-VECTR2-VECTR2";
        let principal_id = "agent:00000000-0000-4000-8000-000000000002";
        let runtime_uuid = "vector-runtime-uuid-00000000000000002";
        let runtime_environment = "bare_metal";
        let anchor_kind = "board_serial";
        let trust_tier = "strong";

        // dedup_key = null（向量简化：无锚分支）。
        let canonical = serde_json::json!({
            "agin": agin,
            "anchor_kind": anchor_kind,
            "dedup_key": serde_json::Value::Null,
            "principal_id": principal_id,
            "runtime_environment": runtime_environment,
            "runtime_uuid": runtime_uuid,
            "trust_tier": trust_tier,
        })
        .to_string();

        // 生成 2048-bit RSA 测试密钥对。
        let mut rng = OsRng;
        let private_key = rsa::RsaPrivateKey::new(&mut rng, 2048).expect("gen RSA-2048");
        let public_key = rsa::RsaPublicKey::from(&private_key);

        // RS256 分离签名。
        let hashed = sha2::Sha256::digest(canonical.as_bytes());
        let sig_bytes = private_key
            .sign(rsa::pkcs1v15::Pkcs1v15Sign::new::<sha2::Sha256>(), &hashed)
            .expect("sign");
        let signature = URL_SAFE_NO_PAD.encode(&sig_bytes);

        // JWK 公钥分量。
        let jwk_n = URL_SAFE_NO_PAD.encode(public_key.n().to_bytes_be());
        let jwk_e = URL_SAFE_NO_PAD.encode(public_key.e().to_bytes_be());

        // 私钥 PEM（调试用，不进 vector 文件）。
        let _priv_pem = private_key.to_pkcs8_pem(LineEnding::LF).expect("pem");

        let vector = serde_json::json!({
            "_comment": "AGIN signing shared test vector v2 (终态·携带 canonical 串·验签方验卡里的串). TEST KEY ONLY.",
            "agin": agin,
            "principal_id": principal_id,
            "key_id": kid,
            "canonical": canonical,
            "signature": signature,
            "trust_tier": trust_tier,
            "runtime_environment": runtime_environment,
            "anchor_kind": anchor_kind,
            "root_public_key": {
                "kty": "RSA", "use": "sig", "alg": "RS256",
                "kid": kid, "n": jwk_n, "e": jwk_e,
            },
            "wire_spec": {
                "canonical": "serde_json::json! BTreeMap 字母序紧凑 JSON（无 preserve_order）",
                "signature_encoding": "base64url-no-pad; detached RS256 RSASSA-PKCS1-v1_5 over SHA-256",
                "rsa_bits": 2048,
            }
        });

        let base = env!("CARGO_MANIFEST_DIR");
        let path = format!("{base}/test-vectors/agentid_signing_vector.json");
        std::fs::write(&path, serde_json::to_string_pretty(&vector).unwrap())
            .expect("write vector");
        println!("Written: {path}");
        println!("canonical: {canonical}");
        println!("signature: {signature}");
    }
}
