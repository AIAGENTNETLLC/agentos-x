//! derive-side（`feature = "derive"`·树根派生签发服务专属）。
//!
//! HKDF-SHA256（RFC5869）：`info` = canonical 派生路径串（域分隔），`salt` = 机制版本盐。
//! 输出 32B：对称秘密直接用；Ed25519 时作私钥种子确定性生成 keypair。
//!
//! 铁律：`MasterKey` 只在树根 KMS/冷根句柄内构造，**永不**有公开 `from_bytes` /
//! Debug / Serialize 泄漏；下游密钥不落盘（存 master 即可重派生）。

use ed25519_dalek::{Signer, SigningKey, VerifyingKey};
use hkdf::Hkdf;
use sha2::Sha256;
use zeroize::Zeroize;

use crate::path::DerivationPath;

/// 机制 schema v1 版本盐（固定常量·schema bump 才换·不进 env）。
const MECHANISM_SALT_V1: &[u8] = b"anlt-unified-key-derivation/v1";

/// 全平台唯一根 master（256-bit 高熵·树根 HSM/KMS·永不出库）。
///
/// 故意**不** derive `Debug`/`Clone`/`Serialize`；Drop 时 zeroize。构造受限：
/// - 生产：从树根 KMS/冷根句柄装载（本类型不提供该构造，由签发服务的 KMS 适配层提供
///   `pub(crate)` 之外的受控入口——此处仅留种子装载用于单测与离线冷根机）。
pub struct MasterKey {
    seed: [u8; 32],
}

impl MasterKey {
    /// 从 32B 种子装载 master（离线冷根机 / 单测用）。生产经 KMS 适配层调用。
    pub fn from_seed(seed: [u8; 32]) -> Self {
        Self { seed }
    }

    /// 单测显式入口（与 `from_seed` 同实现，命名标注用途）。
    #[doc(hidden)]
    pub fn from_seed_for_test(seed: [u8; 32]) -> Self {
        Self { seed }
    }
}

impl Drop for MasterKey {
    fn drop(&mut self) {
        self.seed.zeroize();
    }
}

/// HKDF-SHA256 派生 32B 秘密。`info` = 路径串（域分隔）。
pub fn derive_secret(master: &MasterKey, path: &DerivationPath) -> [u8; 32] {
    let hk = Hkdf::<Sha256>::new(Some(MECHANISM_SALT_V1), &master.seed);
    let mut out = [0u8; 32];
    hk.expand(path.as_str().as_bytes(), &mut out)
        .expect("32B 输出在 HKDF-SHA256 长度上限内");
    out
}

/// 派生确定性 Ed25519 keypair（HKDF 32B 种子 → SigningKey）。
pub fn derive_ed25519_keypair(master: &MasterKey, path: &DerivationPath) -> Ed25519Keypair {
    let mut seed = derive_secret(master, path);
    let signing = SigningKey::from_bytes(&seed);
    seed.zeroize();
    Ed25519Keypair { signing }
}

/// 派生出的 Ed25519 keypair（私钥留树根·只导出公钥 + 签名能力）。
pub struct Ed25519Keypair {
    signing: SigningKey,
}

impl Ed25519Keypair {
    /// 32B 原始公钥（发 JWKS / 嵌镜像验证器）。
    pub fn verifying_key_bytes(&self) -> [u8; 32] {
        self.signing.verifying_key().to_bytes()
    }

    /// 公钥对象。
    pub fn verifying_key(&self) -> VerifyingKey {
        self.signing.verifying_key()
    }

    /// 对消息签名，返 64B 原始签名。
    pub fn sign(&self, msg: &[u8]) -> [u8; 64] {
        self.signing.sign(msg).to_bytes()
    }
}
