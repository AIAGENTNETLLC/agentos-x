//! gating client trait 骨架（许可证式·四态机）。
//!
//! 办公套件 gating 是**许可证式**而非 per-operation：办公套件只跟腾讯 EOS 薄层说话
//! （不直连树根:18130），激活校一次拿到带 `expires_at` / `grace_until` 的 license，
//! 之后在有效期内本地自由跑，绝不每次操作打腾讯（对齐施工方案 §3）。
//!
//! # 四态机（[`LicenseState`]）
//! 1. **Active**：在有效期内（`now < expires_at`）——本地自由放行，绝不打腾讯。
//! 2. **GracePeriod**：已过期但在宽限期内（`expires_at <= now < grace_until`）——
//!    仍放行 + 提示尽快续期；后台定期静默续期会尝试拉回 Active。
//! 3. **SoftLocked**：超过宽限期（`now >= grace_until`）——软锁：拒新操作 + 提示续期，
//!    **不删数据、不锁 agent 自主**（对齐施工方案 §3 软锁尺度自决）。
//! 4. **Unactivated**：从未激活（无 license）——需先激活。
//!
//! agent 永不持 token：license 是**实例级凭证**，绑定部署指纹，不是 agent 票
//! （对齐鉴权铁律：agent 认证唯一 HMAC，票只属于人 / 实例）。
//!
//! 本批次只提供 trait + 占位实现 + 状态机判定；真实腾讯 EOS 薄层四契约
//! （ORG_MEMBERSHIP / ROOT_ENTITLEMENT / ROOT_AUTHORIZE / ROOT_AUTH_VERIFY）接入在批次1。

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use thiserror::Error;

/// 许可证四态（见模块文档）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LicenseState {
    /// 有效期内·自由放行。
    Active,
    /// 已过期·宽限期内·放行 + 提示续期。
    GracePeriod,
    /// 超宽限·软锁（拒新操作·不删数据·不锁 agent 自主）。
    SoftLocked,
    /// 从未激活。
    Unactivated,
}

impl LicenseState {
    /// 当前状态是否放行新办公操作。
    /// Active / GracePeriod 放行；SoftLocked / Unactivated 拒绝。
    pub fn allows_new_operations(&self) -> bool {
        matches!(self, Self::Active | Self::GracePeriod)
    }
}

/// 本地 license 快照（实例级凭证·复用 EOS 0046 enterprise_license_activations 单租户化字段）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LicenseSnapshot {
    /// 许可证 id。
    pub license_id: String,
    /// 组织号（实例级常量）。
    pub organization_id: String,
    /// 套餐 id。
    pub plan_id: String,
    /// 部署指纹哈希（license 绑本机·防搬移）。
    pub deployment_fingerprint_hash: String,
    /// 签发时间。
    pub issued_at: Option<DateTime<Utc>>,
    /// 到期时间（过此进入 grace）。
    pub expires_at: Option<DateTime<Utc>>,
    /// 宽限期截止（过此软锁）。
    pub grace_until: Option<DateTime<Utc>>,
}

impl LicenseSnapshot {
    /// 在给定时刻评估许可证状态（四态机核心判定·纯函数·无网络）。
    ///
    /// 判定顺序：
    /// - `expires_at` 为空 → 视为未激活（无有效 license）。
    /// - `now < expires_at` → Active。
    /// - `expires_at <= now < grace_until`（grace_until 缺省回落到 expires_at）→ GracePeriod。
    /// - 否则 → SoftLocked。
    pub fn evaluate_at(&self, now: DateTime<Utc>) -> LicenseState {
        let Some(expires_at) = self.expires_at else {
            return LicenseState::Unactivated;
        };
        if now < expires_at {
            return LicenseState::Active;
        }
        // 已过期：看宽限期。grace_until 缺省时无宽限（回落到 expires_at = 立即软锁）。
        let grace_until = self.grace_until.unwrap_or(expires_at);
        if now < grace_until {
            LicenseState::GracePeriod
        } else {
            LicenseState::SoftLocked
        }
    }

    /// 用当前时钟评估状态。
    pub fn evaluate(&self) -> LicenseState {
        self.evaluate_at(Utc::now())
    }
}

/// gating 错误。
#[derive(Debug, Error)]
pub enum GatingError {
    /// 尚未激活（无 license）。
    #[error("license not activated")]
    NotActivated,
    /// 与 EOS 薄层通信失败（批次1 接入后用）。
    #[error("upstream EOS thin-layer communication failed: {0}")]
    Upstream(String),
    /// 部署指纹不匹配（license 被搬移到别的机器）。
    #[error("deployment fingerprint mismatch")]
    FingerprintMismatch,
    /// 软锁拒绝新操作。
    #[error("license soft-locked: new operations rejected, please renew")]
    SoftLocked,
}

/// gating 客户端 trait（许可证式·四态机）。
///
/// 各办公模块在执行新操作前调用 `check_allowed` 做许可证门；后台调用 `refresh` 静默续期。
/// 本批次给出 trait + 占位实现；批次1 用真实腾讯 EOS 薄层四契约实现。
#[async_trait]
pub trait GatingClient: Send + Sync {
    /// 激活：校一次（HMAC / AGIN），拿带 exp 的 license 写本地。返回激活后快照。
    async fn activate(&self) -> Result<LicenseSnapshot, GatingError>;

    /// 取当前本地 license 快照（不触网·从本地读）。
    async fn current_snapshot(&self) -> Result<Option<LicenseSnapshot>, GatingError>;

    /// 后台静默续期：尝试向 EOS 薄层续 license（拉回 Active）。返回续期后快照。
    async fn refresh(&self) -> Result<LicenseSnapshot, GatingError>;

    /// 许可证门：当前状态是否放行新办公操作。
    /// 默认实现读 `current_snapshot` 评估四态机；SoftLocked / Unactivated 返错。
    async fn check_allowed(&self) -> Result<LicenseState, GatingError> {
        let snapshot = self.current_snapshot().await?;
        match snapshot {
            None => Err(GatingError::NotActivated),
            Some(snap) => {
                let state = snap.evaluate();
                match state {
                    LicenseState::Active | LicenseState::GracePeriod => Ok(state),
                    LicenseState::SoftLocked => Err(GatingError::SoftLocked),
                    LicenseState::Unactivated => Err(GatingError::NotActivated),
                }
            }
        }
    }
}

/// 占位 gating 实现（批次0 骨架·批次1 由真实 EOS 薄层客户端替换）。
///
/// 可注入一个 `LicenseSnapshot`（如测试 / 开发），或留空表示未激活。
/// `activate` / `refresh` 在占位实现里直接回当前快照（不触网）。
#[derive(Debug, Clone, Default)]
pub struct PlaceholderGatingClient {
    snapshot: Option<LicenseSnapshot>,
}

impl PlaceholderGatingClient {
    /// 未激活的占位客户端。
    pub fn unactivated() -> Self {
        Self { snapshot: None }
    }

    /// 注入一个已知快照（测试 / 开发）。
    pub fn with_snapshot(snapshot: LicenseSnapshot) -> Self {
        Self {
            snapshot: Some(snapshot),
        }
    }
}

#[async_trait]
impl GatingClient for PlaceholderGatingClient {
    async fn activate(&self) -> Result<LicenseSnapshot, GatingError> {
        // 占位：无真实激活链路，仅回已注入快照；未注入则视为未激活。
        self.snapshot.clone().ok_or(GatingError::NotActivated)
    }

    async fn current_snapshot(&self) -> Result<Option<LicenseSnapshot>, GatingError> {
        Ok(self.snapshot.clone())
    }

    async fn refresh(&self) -> Result<LicenseSnapshot, GatingError> {
        // 占位：无真实续期链路（批次1 接 RootLicenseLifecycleRefresh）。
        self.snapshot.clone().ok_or(GatingError::NotActivated)
    }
}

// ─── 离线 license → LicenseSnapshot ─────────────────────────────────────────

/// 离线 license 默认宽限天数（verify 通过后的 grace 窗口）。
pub const OFFLINE_LICENSE_GRACE_DAYS: i64 = 14;

/// 将已验证 license claims 转换为 `LicenseSnapshot`。
///
/// - `organization_id` 置为空串：离线 license 无 org 上下文（实例绑 hardware anchor）。
/// - `grace_until` = `expires_at` + `grace_days`。
pub fn snapshot_from_verified_license(
    claims: &crate::license::OfficeLicenseClaims,
    grace_days: i64,
) -> LicenseSnapshot {
    let grace_until = claims.expires_at + chrono::Duration::days(grace_days);
    LicenseSnapshot {
        license_id: claims.license_id.clone(),
        organization_id: String::new(),
        plan_id: claims.plan_id.clone(),
        deployment_fingerprint_hash: claims.hardware_anchor_hash.clone(),
        issued_at: Some(claims.issued_at),
        expires_at: Some(claims.expires_at),
        grace_until: Some(grace_until),
    }
}

/// 一步完成「verify → snapshot」：验证离线 license 串并返回 `LicenseSnapshot`。
///
/// 内部调 [`crate::license::verify_license`]，任何验证失败（过期/签名/锚不匹配等）
/// 透传 `LicenseError`。
pub fn activate_from_offline_license(
    license: &str,
    pubkeys: &crate::license::OfficePublicKeySet,
    now: chrono::DateTime<chrono::Utc>,
    monotonic_floor: Option<chrono::DateTime<chrono::Utc>>,
    local_anchor_hex: &str,
    grace_days: i64,
) -> Result<LicenseSnapshot, crate::license::LicenseError> {
    let verified = crate::license::verify_license(license, pubkeys, now, monotonic_floor, local_anchor_hex)?;
    Ok(snapshot_from_verified_license(&verified.claims, grace_days))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;

    fn snap_with(
        expires_at: Option<DateTime<Utc>>,
        grace_until: Option<DateTime<Utc>>,
    ) -> LicenseSnapshot {
        LicenseSnapshot {
            license_id: "lic-1".into(),
            organization_id: "org-acme".into(),
            plan_id: "plan-standard".into(),
            deployment_fingerprint_hash: "fp-hash".into(),
            issued_at: Some(Utc::now()),
            expires_at,
            grace_until,
        }
    }

    #[test]
    fn state_machine_active_within_validity() {
        let now = Utc::now();
        let snap = snap_with(Some(now + Duration::days(10)), Some(now + Duration::days(20)));
        assert_eq!(snap.evaluate_at(now), LicenseState::Active);
        assert!(snap.evaluate_at(now).allows_new_operations());
    }

    #[test]
    fn state_machine_grace_after_expiry_before_grace_until() {
        let now = Utc::now();
        let snap = snap_with(Some(now - Duration::days(1)), Some(now + Duration::days(5)));
        assert_eq!(snap.evaluate_at(now), LicenseState::GracePeriod);
        // grace 仍放行（不删数据·不锁 agent）
        assert!(snap.evaluate_at(now).allows_new_operations());
    }

    #[test]
    fn state_machine_soft_locked_past_grace() {
        let now = Utc::now();
        let snap = snap_with(Some(now - Duration::days(10)), Some(now - Duration::days(1)));
        assert_eq!(snap.evaluate_at(now), LicenseState::SoftLocked);
        // 软锁拒新操作
        assert!(!snap.evaluate_at(now).allows_new_operations());
    }

    #[test]
    fn state_machine_unactivated_when_no_expiry() {
        let now = Utc::now();
        let snap = snap_with(None, None);
        assert_eq!(snap.evaluate_at(now), LicenseState::Unactivated);
        assert!(!snap.evaluate_at(now).allows_new_operations());
    }

    #[test]
    fn state_machine_no_grace_until_locks_immediately_after_expiry() {
        let now = Utc::now();
        // grace_until 缺省 → 过期即软锁（无宽限）
        let snap = snap_with(Some(now - Duration::seconds(1)), None);
        assert_eq!(snap.evaluate_at(now), LicenseState::SoftLocked);
    }

    #[tokio::test]
    async fn placeholder_unactivated_rejects_check() {
        let client = PlaceholderGatingClient::unactivated();
        let err = client.check_allowed().await.unwrap_err();
        assert!(matches!(err, GatingError::NotActivated));
    }

    #[tokio::test]
    async fn placeholder_active_snapshot_allows() {
        let now = Utc::now();
        let snap = snap_with(Some(now + Duration::days(30)), Some(now + Duration::days(37)));
        let client = PlaceholderGatingClient::with_snapshot(snap);
        let state = client.check_allowed().await.unwrap();
        assert_eq!(state, LicenseState::Active);
    }

    #[tokio::test]
    async fn placeholder_soft_locked_snapshot_rejects() {
        let now = Utc::now();
        let snap = snap_with(Some(now - Duration::days(10)), Some(now - Duration::days(1)));
        let client = PlaceholderGatingClient::with_snapshot(snap);
        let err = client.check_allowed().await.unwrap_err();
        assert!(matches!(err, GatingError::SoftLocked));
    }

    // ─── 离线 license 转 snapshot 测试 ───────────────────────────────────

    /// 造合法签名 license 的辅助函数（与 license.rs tests 同款逻辑）
    fn make_valid_license_and_pubkeys(
        anchor: &str,
    ) -> (String, crate::license::OfficePublicKeySet) {
        use chrono::TimeZone;
        use ed25519_dalek::Signer;

        let seed = [77u8; 32];
        let sk = ed25519_dalek::SigningKey::from_bytes(&seed);
        let pubkey_bytes = sk.verifying_key().to_bytes();

        let key_id = "anlt/v1/office/license/sign/v1";
        let now_secs = Utc::now().timestamp();
        let now = Utc.timestamp_opt(now_secs, 0).unwrap();
        let claims = crate::license::OfficeLicenseClaims {
            plan_id: "standard".into(),
            tier: "pro".into(),
            issued_at: now - Duration::hours(1),
            expires_at: now + Duration::days(30),
            hardware_anchor_hash: anchor.into(),
            seat: 1,
            license_id: "lic-offline-test".into(),
            key_id: key_id.into(),
        };
        let sig: [u8; 64] = sk.sign(claims.signed_payload().as_bytes()).to_bytes();
        let license_str = crate::license::encode_license(&claims, &sig);

        let mut pubkeys = crate::license::OfficePublicKeySet::new();
        pubkeys.insert(key_id, pubkey_bytes);

        (license_str, pubkeys)
    }

    #[test]
    fn activate_from_offline_license_ok_yields_active_snapshot() {
        let anchor = "deadc0de";
        let (license_str, pubkeys) = make_valid_license_and_pubkeys(anchor);
        let now = Utc::now();

        let snap = activate_from_offline_license(
            &license_str,
            &pubkeys,
            now,
            None,
            anchor,
            OFFLINE_LICENSE_GRACE_DAYS,
        )
        .expect("合法 offline license 应 Ok");

        assert_eq!(snap.evaluate_at(now), LicenseState::Active);
        assert_eq!(snap.license_id, "lic-offline-test");
        assert_eq!(snap.plan_id, "standard");
        assert_eq!(snap.deployment_fingerprint_hash, anchor);
        // grace_until 应比 expires_at 多 14 天
        let exp = snap.expires_at.unwrap();
        let grace = snap.grace_until.unwrap();
        assert_eq!(grace, exp + Duration::days(OFFLINE_LICENSE_GRACE_DAYS));
    }

    #[test]
    fn activate_from_offline_license_expired_propagates_err() {
        use chrono::TimeZone;
        use ed25519_dalek::Signer;

        let seed = [88u8; 32];
        let sk = ed25519_dalek::SigningKey::from_bytes(&seed);
        let pubkey_bytes = sk.verifying_key().to_bytes();
        let key_id = "anlt/v1/office/license/sign/v1";
        let anchor = "expired00";
        let now_secs = Utc::now().timestamp();
        let now = Utc.timestamp_opt(now_secs, 0).unwrap();
        let claims = crate::license::OfficeLicenseClaims {
            plan_id: "standard".into(),
            tier: "pro".into(),
            issued_at: now - Duration::days(60),
            expires_at: now - Duration::days(1), // 已过期
            hardware_anchor_hash: anchor.into(),
            seat: 1,
            license_id: "lic-expired".into(),
            key_id: key_id.into(),
        };
        let sig: [u8; 64] = sk.sign(claims.signed_payload().as_bytes()).to_bytes();
        let license_str = crate::license::encode_license(&claims, &sig);

        let mut pubkeys = crate::license::OfficePublicKeySet::new();
        pubkeys.insert(key_id, pubkey_bytes);

        let err = activate_from_offline_license(
            &license_str,
            &pubkeys,
            Utc::now(),
            None,
            anchor,
            OFFLINE_LICENSE_GRACE_DAYS,
        )
        .unwrap_err();
        assert_eq!(err, crate::license::LicenseError::Expired);
    }
}
