//! 统一密钥派生机制 — 密码材料「生成机制」单一源（地基）。
//!
//! 上位设计：`docs/UNIFIED_KEY_DERIVATION_MECHANISM.md`（kent 冻结）。
//! 契约：`docs/UNIFIED_KEY_DERIVATION_CONTRACTS.md`。
//!
//! 两面 feature 隔离：
//! - **verify-side**（默认·产品 link·纯函数·不碰 master·无网络）：
//!   [`parse_derivation_path`] / [`validate_derivation_path`] / [`key_id_of`] /
//!   [`parse_key_id`] / [`verify_ed25519`]。
//! - **derive-side**（`feature = "derive"`·树根派生签发服务专属·门控 master 访问）：
//!   [`MasterKey`] / [`derive_secret`] / [`derive_ed25519_keypair`]。
//!
//! 铁律：禁自研 crypto（HKDF-SHA256 / Ed25519 / AES-256-GCM 标准原语）；
//! 产品永不持 master/私钥；secret 留树根；泄一把不漏其它、不漏 master（HKDF 单向 + 域分隔）。

mod path;

pub use path::{key_id_of, parse_derivation_path, parse_key_id, validate_derivation_path, DerivationPath, PathError};

use ed25519_dalek::{Signature, VerifyingKey};

/// Ed25519 公钥验签（边缘本地验·非热路径网络）。
///
/// `pubkey` = 32 字节原始公钥；`sig` = 64 字节原始签名。任何长度/解析/验签失败一律返 `false`
/// （不 panic、不区分失败原因——验签是布尔判定）。使用 `verify_strict` 拒绝弱可锻性签名。
pub fn verify_ed25519(pubkey: &[u8; 32], msg: &[u8], sig: &[u8; 64]) -> bool {
    let vk = match VerifyingKey::from_bytes(pubkey) {
        Ok(vk) => vk,
        Err(_) => return false,
    };
    let signature = Signature::from_bytes(sig);
    vk.verify_strict(msg, &signature).is_ok()
}

// ───────────────────────────── derive-side（树根专属） ─────────────────────────────

#[cfg(feature = "derive")]
mod derive;

#[cfg(feature = "derive")]
pub use derive::{derive_ed25519_keypair, derive_secret, Ed25519Keypair, MasterKey};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verify_rejects_garbage() {
        assert!(!verify_ed25519(&[0u8; 32], b"hi", &[0u8; 64]));
    }

    #[cfg(feature = "derive")]
    #[test]
    fn derive_is_deterministic_and_domain_separated() {
        let master = MasterKey::from_seed_for_test([7u8; 32]);
        let p1 = parse_derivation_path("anlt/v1/identity/agin/sign/v1").unwrap();
        let p2 = parse_derivation_path("anlt/v1/eos/facts/sign/v1").unwrap();

        // 确定性：同 master + 同路径 → 同结果。
        let a = derive_secret(&master, &p1);
        let b = derive_secret(&master, &p1);
        assert_eq!(a, b);

        // 域分隔：不同路径 → 不同密钥。
        let c = derive_secret(&master, &p2);
        assert_ne!(a, c);

        // Ed25519 种子派生确定性 + 公钥可验自签。
        let kp1 = derive_ed25519_keypair(&master, &p1);
        let kp2 = derive_ed25519_keypair(&master, &p1);
        assert_eq!(kp1.verifying_key_bytes(), kp2.verifying_key_bytes());
        assert_ne!(
            kp1.verifying_key_bytes(),
            derive_ed25519_keypair(&master, &p2).verifying_key_bytes()
        );

        let msg = b"unified-key-derivation";
        let sig = kp1.sign(msg);
        assert!(verify_ed25519(&kp1.verifying_key_bytes(), msg, &sig));
    }
}
