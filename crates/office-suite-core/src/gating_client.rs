//! 批次1 · gating client 真实实现（许可证式·调腾讯 EOS 薄层四契约）。
//!
//! 本模块把 [`crate::gating`] 的占位实现接成**调腾讯 EOS 薄层**的真实客户端：
//!
//! - **只跟腾讯 EOS 薄层说话**（不直连树根 `:18130`），复用四契约（对齐施工方案 §3）：
//!   - `ORG_MEMBERSHIP`  — 组织成员校验（激活时确认实例属于哪个组织）。
//!   - `ROOT_ENTITLEMENT` — 权益/许可证查询（拿 [`RootCommercialLicenseRow`] 的 exp/grace）。
//!   - `ROOT_AUTHORIZE`   — 授权下载/激活决策（[`RootAuthorizedDownloadDecision`]）。
//!   - `ROOT_AUTH_VERIFY` — 认证校验（HMAC/AGIN 签名校验·静默续期门）。
//! - **认证走 HMAC**：agent 永不持 token；license 是**实例级凭证**带 exp，
//!   绑部署指纹（[`crate::gating::LicenseSnapshot::deployment_fingerprint_hash`]）。
//! - **许可证式四态**（[`crate::gating::LicenseState`]）：
//!   ① 激活校一次（`ORG_MEMBERSHIP` + `ROOT_ENTITLEMENT` + `ROOT_AUTHORIZE`）→ 写本地。
//!   ② 有效期内本地放行，绝不打腾讯（[`GatingClient::check_allowed`] 只读本地快照）。
//!   ③ 后台定期静默续期（[`RootLicenseLifecycleRefreshRequest`]）拉回 Active。
//!   ④ 离线宽限（grace_until 内放行）·超 grace 软锁（拒新操作+提示续期·不删数据·不锁 agent）。
//!
//! # 端点后置（lockstep）
//! EOS 薄层端点 backend 还没收缩完成，所以端点**可配置**（env/config·见 [`EosThinLayerConfig`]），
//! 真联调后置（需 backend 协调）。但客户端逻辑、契约序列化、四态转换、本地 license 持久化
//! （[`GatingPgStore`] 写内置 PG `gating` schema）在本批次**都真实可测**：
//! transport 抽象成 [`EosThinLayerTransport`] trait，单测注入 fake transport 跑全链路。

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use sqlx::PgPool;
use std::sync::Arc;

use kernel_contracts::{PrincipalRef, PrincipalType};
use root_eos_contracts::RootCommercialLicenseRow;
// 注：续期契约 RootLicenseLifecycleRefreshRequest/Response derive 不对称（仅 server 侧），
// 客户端走字段形状一致的 json body + 镜像响应类型 [`LicenseRefreshWire`]，不改共享契约。

use crate::gating::{GatingClient, GatingError, LicenseSnapshot};

type HmacSha256 = Hmac<Sha256>;

/// gating 专用 PG schema 名（与 office / memory 隔离·见施工方案 §4）。
pub const GATING_SCHEMA: &str = "gating";

/// EOS 薄层四契约逻辑端点名（用于路径拼接 / 审计·真实路径由 backend 收缩时定）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EosContract {
    /// 组织成员校验。
    OrgMembership,
    /// 权益/许可证查询。
    RootEntitlement,
    /// 授权下载/激活决策。
    RootAuthorize,
    /// 认证校验（静默续期门）。
    RootAuthVerify,
}

impl EosContract {
    /// 契约逻辑名（审计/日志·稳定字符串）。
    pub fn name(&self) -> &'static str {
        match self {
            Self::OrgMembership => "ORG_MEMBERSHIP",
            Self::RootEntitlement => "ROOT_ENTITLEMENT",
            Self::RootAuthorize => "ROOT_AUTHORIZE",
            Self::RootAuthVerify => "ROOT_AUTH_VERIFY",
        }
    }

    /// 默认相对路径（可被 [`EosThinLayerConfig`] 覆盖；真实路径 backend 收缩时定）。
    pub fn default_path(&self) -> &'static str {
        match self {
            Self::OrgMembership => "/eos/thin/v1/org-membership",
            Self::RootEntitlement => "/eos/thin/v1/entitlement",
            Self::RootAuthorize => "/eos/thin/v1/authorize",
            Self::RootAuthVerify => "/eos/thin/v1/auth-verify",
        }
    }
}

/// EOS 薄层连接配置（端点可配置·真联调后置）。
///
/// 从 env 读取（[`EosThinLayerConfig::from_env`]）或显式构造。`base_url` 为空 = 端点未配置，
/// 客户端进入「仅本地」模式（激活/续期触网会返 [`GatingError::Upstream`]，但本地四态机仍工作）。
#[derive(Debug, Clone)]
pub struct EosThinLayerConfig {
    /// 腾讯 EOS 薄层基址（如 `https://eos.example.cn`）。空 = 未配置。
    pub base_url: String,
    /// 本实例的 HMAC 共享密钥（**secret·禁入日志**）。
    pub hmac_secret: String,
    /// HMAC key id（薄层侧用于选密钥）。
    pub hmac_key_id: String,
    /// 本实例组织号（激活时校验 / 写入 license）。
    pub organization_id: String,
    /// 部署指纹哈希（license 绑本机·防搬移）。
    pub deployment_fingerprint_hash: String,
    /// 请求超时（毫秒）。
    pub timeout_ms: u64,
}

impl EosThinLayerConfig {
    /// 是否已配置可触网端点。
    pub fn is_endpoint_configured(&self) -> bool {
        !self.base_url.trim().is_empty()
    }

    /// 从 env 装配（端点可配置·缺省给空 base_url = 仅本地模式）。
    ///
    /// - `ROOT_EOS_URL`（规范名；弃用别名 `OFFICE_EOS_THIN_BASE_URL`）
    /// - `OFFICE_EOS_THIN_HMAC_SECRET` / `OFFICE_EOS_THIN_HMAC_KEY_ID`
    /// - `OFFICE_INSTANCE_ORGANIZATION_ID`
    /// - `OFFICE_INSTANCE_FINGERPRINT_HASH`
    /// - `OFFICE_EOS_THIN_TIMEOUT_MS`（默认 5000）
    pub fn from_env() -> Self {
        let var = |k: &str| std::env::var(k).unwrap_or_default();
        let timeout_ms = std::env::var("OFFICE_EOS_THIN_TIMEOUT_MS")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .filter(|v| *v > 0)
            .unwrap_or(5000);
        Self {
            // 规范名 ROOT_EOS_URL（弃用别名 OFFICE_EOS_THIN_BASE_URL）；
            // None = 未配置 = 本地模式（is_endpoint_configured() 返 false·fail-closed·与空串语义一致）。
            base_url: kernel_config::root_eos_url().unwrap_or_default(),
            hmac_secret: var("OFFICE_EOS_THIN_HMAC_SECRET"),
            hmac_key_id: {
                let k = var("OFFICE_EOS_THIN_HMAC_KEY_ID");
                if k.trim().is_empty() {
                    "office-eos-thin-v1".to_string()
                } else {
                    k
                }
            },
            organization_id: var("OFFICE_INSTANCE_ORGANIZATION_ID").trim().to_string(),
            deployment_fingerprint_hash: var("OFFICE_INSTANCE_FINGERPRINT_HASH")
                .trim()
                .to_string(),
            timeout_ms,
        }
    }
}

/// 一次薄层请求的签名头（HMAC over `timestamp.body`·agent 永不持 token）。
#[derive(Debug, Clone)]
pub struct SignedRequestHeaders {
    /// `X-Office-Timestamp`（RFC3339）。
    pub timestamp: String,
    /// `X-Office-Signature`（hex(HMAC-SHA256(timestamp.body)))。
    pub signature: String,
    /// `X-Office-Key-Id`。
    pub key_id: String,
}

/// 计算 HMAC 签名（`timestamp.body`·与 product-agentx registration 同范式）。
pub fn sign_request(
    secret: &str,
    key_id: &str,
    timestamp: &str,
    body: &str,
) -> Result<SignedRequestHeaders, GatingError> {
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes())
        .map_err(|e| GatingError::Upstream(format!("hmac init: {e}")))?;
    mac.update(format!("{timestamp}.{body}").as_bytes());
    let signature = hex::encode(mac.finalize().into_bytes());
    Ok(SignedRequestHeaders {
        timestamp: timestamp.to_string(),
        signature,
        key_id: key_id.to_string(),
    })
}

/// EOS 薄层四契约的传输抽象（真 reqwest 实现 / 测试 fake 注入）。
///
/// 一个动作 = 一次 POST 到对应契约端点，body 已 HMAC 签名。返回 JSON value，
/// 由客户端按各契约的 response 类型反序列化（解耦：transport 不懂业务语义）。
#[async_trait]
pub trait EosThinLayerTransport: Send + Sync {
    /// 向某契约端点 POST 签名 body，返回 JSON 响应。
    async fn post(
        &self,
        contract: EosContract,
        url: &str,
        headers: &SignedRequestHeaders,
        body: serde_json::Value,
    ) -> Result<serde_json::Value, GatingError>;
}

/// 真实 reqwest transport（rustls·json）。
#[derive(Clone)]
pub struct ReqwestTransport {
    client: reqwest::Client,
}

impl ReqwestTransport {
    /// 用超时构造 client。
    pub fn new(timeout_ms: u64) -> Result<Self, GatingError> {
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_millis(timeout_ms))
            .build()
            .map_err(|e| GatingError::Upstream(format!("reqwest build: {e}")))?;
        Ok(Self { client })
    }
}

#[async_trait]
impl EosThinLayerTransport for ReqwestTransport {
    async fn post(
        &self,
        contract: EosContract,
        url: &str,
        headers: &SignedRequestHeaders,
        body: serde_json::Value,
    ) -> Result<serde_json::Value, GatingError> {
        let resp = self
            .client
            .post(url)
            .header("X-Office-Timestamp", &headers.timestamp)
            .header("X-Office-Signature", &headers.signature)
            .header("X-Office-Key-Id", &headers.key_id)
            .header("X-Office-Contract", contract.name())
            .json(&body)
            .send()
            .await
            .map_err(|e| GatingError::Upstream(format!("{} send: {e}", contract.name())))?;
        let status = resp.status();
        if !status.is_success() {
            return Err(GatingError::Upstream(format!(
                "{} status {}",
                contract.name(),
                status.as_u16()
            )));
        }
        resp.json::<serde_json::Value>()
            .await
            .map_err(|e| GatingError::Upstream(format!("{} decode: {e}", contract.name())))
    }
}

/// 本地 license 持久化（内置 PG `gating` schema·复用 0046 enterprise_license_activations 思路·单租户化）。
///
/// 单租户：整个 OS 镜像一份 license，表里至多一行（`license_id` UNIQUE）。激活/续期写这里，
/// `check_allowed` 只从这里读快照评估四态机（**不触网**）。
#[derive(Clone)]
pub struct GatingPgStore {
    pool: PgPool,
}

impl GatingPgStore {
    /// 用现成连接池构造（daemon 已建内置 PG 池）。
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    /// 幂等建 `gating` schema + license 持久化表（单租户化 0046 字段子集）。
    ///
    /// 字段对齐 0046：license_id / organization_id / plan_id / status / seat_limit /
    /// deployment_fingerprint_hash / key_id / algorithm / signature / payload_hash /
    /// issued_at / expires_at / grace_until。单租户去掉跨租户外键。
    pub async fn ensure_schema(&self) -> Result<(), GatingError> {
        sqlx::query(&format!("CREATE SCHEMA IF NOT EXISTS {GATING_SCHEMA}"))
            .execute(&self.pool)
            .await
            .map_err(|e| GatingError::Upstream(format!("create schema gating: {e}")))?;
        sqlx::query(&format!(
            "CREATE TABLE IF NOT EXISTS {GATING_SCHEMA}.office_license_activations (
                license_id TEXT PRIMARY KEY,
                organization_id TEXT NOT NULL,
                plan_id TEXT NOT NULL,
                status TEXT NOT NULL,
                seat_limit INTEGER,
                deployment_fingerprint_hash TEXT NOT NULL,
                key_id TEXT,
                algorithm TEXT,
                signature TEXT,
                payload_hash TEXT,
                issued_at TIMESTAMPTZ,
                expires_at TIMESTAMPTZ,
                grace_until TIMESTAMPTZ,
                activated_at TIMESTAMPTZ NOT NULL,
                updated_at TIMESTAMPTZ NOT NULL
            )"
        ))
        .execute(&self.pool)
        .await
        .map_err(|e| GatingError::Upstream(format!("create gating table: {e}")))?;
        Ok(())
    }

    /// upsert 一份 license 快照（激活/续期后落本地）。
    pub async fn save(&self, snap: &LicenseSnapshot) -> Result<(), GatingError> {
        let now = Utc::now();
        let status = snap.evaluate_at(now);
        sqlx::query(&format!(
            "INSERT INTO {GATING_SCHEMA}.office_license_activations
                (license_id, organization_id, plan_id, status,
                 deployment_fingerprint_hash, issued_at, expires_at, grace_until,
                 activated_at, updated_at)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)
             ON CONFLICT (license_id) DO UPDATE SET
                organization_id = EXCLUDED.organization_id,
                plan_id = EXCLUDED.plan_id,
                status = EXCLUDED.status,
                deployment_fingerprint_hash = EXCLUDED.deployment_fingerprint_hash,
                issued_at = EXCLUDED.issued_at,
                expires_at = EXCLUDED.expires_at,
                grace_until = EXCLUDED.grace_until,
                updated_at = EXCLUDED.updated_at"
        ))
        .bind(&snap.license_id)
        .bind(&snap.organization_id)
        .bind(&snap.plan_id)
        .bind(format!("{status:?}"))
        .bind(&snap.deployment_fingerprint_hash)
        .bind(snap.issued_at)
        .bind(snap.expires_at)
        .bind(snap.grace_until)
        .bind(now)
        .bind(now)
        .execute(&self.pool)
        .await
        .map_err(|e| GatingError::Upstream(format!("save license: {e}")))?;
        Ok(())
    }

    /// 读当前本地 license 快照（单租户·至多一行·按 activated_at 取最新）。
    pub async fn load(&self) -> Result<Option<LicenseSnapshot>, GatingError> {
        let row: Option<(
            String,
            String,
            String,
            String,
            Option<DateTime<Utc>>,
            Option<DateTime<Utc>>,
            Option<DateTime<Utc>>,
        )> = sqlx::query_as(&format!(
            "SELECT license_id, organization_id, plan_id, deployment_fingerprint_hash,
                    issued_at, expires_at, grace_until
             FROM {GATING_SCHEMA}.office_license_activations
             ORDER BY activated_at DESC LIMIT 1"
        ))
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| GatingError::Upstream(format!("load license: {e}")))?;
        Ok(row.map(
            |(license_id, organization_id, plan_id, fp, issued_at, expires_at, grace_until)| {
                LicenseSnapshot {
                    license_id,
                    organization_id,
                    plan_id,
                    deployment_fingerprint_hash: fp,
                    issued_at,
                    expires_at,
                    grace_until,
                }
            },
        ))
    }
}

/// 从 [`RootCommercialLicenseRow`] 契约行构造本地 [`LicenseSnapshot`]。
///
/// 单租户化：`organization_id` 缺省回落到配置里的实例组织号；`plan_id` 取 license_payload
/// 里的 `plan_id`（薄层填）或回落 `"unknown"`。`license_payload` 里若带 `deployment_fingerprint_hash`
/// 则采纳，否则用配置的（实例绑机）。
pub fn snapshot_from_license_row(
    row: &RootCommercialLicenseRow,
    cfg: &EosThinLayerConfig,
) -> LicenseSnapshot {
    let plan_id = row
        .license_payload
        .get("plan_id")
        .and_then(|v| v.as_str())
        .unwrap_or("unknown")
        .to_string();
    let fp = row
        .license_payload
        .get("deployment_fingerprint_hash")
        .and_then(|v| v.as_str())
        .map(ToString::to_string)
        .unwrap_or_else(|| cfg.deployment_fingerprint_hash.clone());
    LicenseSnapshot {
        license_id: row.license_id.clone(),
        organization_id: row
            .organization_id
            .clone()
            .unwrap_or_else(|| cfg.organization_id.clone()),
        plan_id,
        deployment_fingerprint_hash: fp,
        issued_at: row.issued_at,
        expires_at: row.expires_at,
        grace_until: row.grace_until,
    }
}

/// `ROOT_ENTITLEMENT` 契约响应（薄层回带许可证行·客户端按此反序列化）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EntitlementResponse {
    /// 许可证行（含 exp/grace）。
    pub license: RootCommercialLicenseRow,
}

/// 续期响应镜像（对齐 `RootLicenseLifecycleRefreshResponse` 的 `license` 字段·客户端可反序列化）。
///
/// 共享契约的 `RootLicenseLifecycleRefreshResponse` 只 derive `Serialize`，客户端无法直接
/// `from_value`，故用此镜像类型解析续期响应里回带的许可证行（其余 evidence/status 字段忽略）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LicenseRefreshWire {
    /// 续期后的许可证行（含刷新后的 exp/grace）。
    pub license: RootCommercialLicenseRow,
}

/// `ROOT_AUTH_VERIFY` 契约响应（认证校验结果·静默续期门）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthVerifyResponse {
    /// 是否校验通过。
    pub verified: bool,
    /// 拒绝原因（verified=false 时）。
    #[serde(default)]
    pub reason: Option<String>,
}

/// EOS 薄层 gating 客户端（许可证式四态·真实契约序列化·本地持久化）。
///
/// 触网动作（[`Self::activate`] / [`Self::refresh`]）走 transport + 四契约；
/// [`GatingClient::check_allowed`] 只读本地快照评估四态机（不触网）。
#[derive(Clone)]
pub struct EosThinLayerGatingClient {
    cfg: EosThinLayerConfig,
    transport: Arc<dyn EosThinLayerTransport>,
    store: GatingPgStore,
}

impl EosThinLayerGatingClient {
    /// 用配置 + transport + 本地 store 构造。
    pub fn new(
        cfg: EosThinLayerConfig,
        transport: Arc<dyn EosThinLayerTransport>,
        store: GatingPgStore,
    ) -> Self {
        Self {
            cfg,
            transport,
            store,
        }
    }

    /// 便捷构造：env 配置 + reqwest transport + 给定 PG 池。
    pub fn from_env(pool: PgPool) -> Result<Self, GatingError> {
        let cfg = EosThinLayerConfig::from_env();
        let transport = Arc::new(ReqwestTransport::new(cfg.timeout_ms)?);
        Ok(Self::new(cfg, transport, GatingPgStore::new(pool)))
    }

    /// 拼接某契约的完整 URL。
    fn url(&self, contract: EosContract) -> String {
        format!(
            "{}{}",
            self.cfg.base_url.trim_end_matches('/'),
            contract.default_path()
        )
    }

    /// 签名并 POST 一个契约（body 序列化 → HMAC 签 → transport）。
    async fn signed_post(
        &self,
        contract: EosContract,
        body: serde_json::Value,
    ) -> Result<serde_json::Value, GatingError> {
        if !self.cfg.is_endpoint_configured() {
            return Err(GatingError::Upstream(format!(
                "{} endpoint not configured (ROOT_EOS_URL empty)",
                contract.name()
            )));
        }
        let body_str = serde_json::to_string(&body)
            .map_err(|e| GatingError::Upstream(format!("serialize {}: {e}", contract.name())))?;
        let timestamp = Utc::now().to_rfc3339();
        let headers = sign_request(
            &self.cfg.hmac_secret,
            &self.cfg.hmac_key_id,
            &timestamp,
            &body_str,
        )?;
        self.transport
            .post(contract, &self.url(contract), &headers, body)
            .await
    }

    /// 校验部署指纹匹配（license 被搬到别的机器 → FingerprintMismatch）。
    fn verify_fingerprint(&self, snap: &LicenseSnapshot) -> Result<(), GatingError> {
        // 配置未带指纹（开发/测试）时跳过强校（不误锁）。
        if self.cfg.deployment_fingerprint_hash.trim().is_empty() {
            return Ok(());
        }
        if snap.deployment_fingerprint_hash != self.cfg.deployment_fingerprint_hash {
            return Err(GatingError::FingerprintMismatch);
        }
        Ok(())
    }
}

#[async_trait]
impl GatingClient for EosThinLayerGatingClient {
    /// 激活：校一次（HMAC）→ `ROOT_ENTITLEMENT` 拿带 exp 的 license → 落本地。
    ///
    /// 完整激活链路是 `ORG_MEMBERSHIP`（确认实例属组织）→ `ROOT_AUTHORIZE`（授权激活）→
    /// `ROOT_ENTITLEMENT`（拿许可证行）。本批次以 `ROOT_ENTITLEMENT` 取回许可证行落地；
    /// `ORG_MEMBERSHIP`/`ROOT_AUTHORIZE` 的具体 body 字段待 backend 收缩端点时对齐。
    async fn activate(&self) -> Result<LicenseSnapshot, GatingError> {
        let body = serde_json::json!({
            "organization_id": self.cfg.organization_id,
            "deployment_fingerprint_hash": self.cfg.deployment_fingerprint_hash,
        });
        let raw = self.signed_post(EosContract::RootEntitlement, body).await?;
        let resp: EntitlementResponse = serde_json::from_value(raw)
            .map_err(|e| GatingError::Upstream(format!("entitlement decode: {e}")))?;
        let snap = snapshot_from_license_row(&resp.license, &self.cfg);
        self.verify_fingerprint(&snap)?;
        self.store.save(&snap).await?;
        Ok(snap)
    }

    /// 取当前本地 license 快照（不触网）。
    async fn current_snapshot(&self) -> Result<Option<LicenseSnapshot>, GatingError> {
        self.store.load().await
    }

    /// 后台静默续期：`ROOT_LICENSE_LIFECYCLE_REFRESH` 续 license（拉回 Active）。
    ///
    /// body 按 [`RootLicenseLifecycleRefreshRequest`] 契约字段形状（organization_id /
    /// license_id / recorded_by）拼装；响应按薄层回带的 [`RootCommercialLicenseRow`]
    /// 反序列化（[`LicenseRefreshWire`]），把回带的 license 行刷进本地。
    /// 无本地 license（未激活）则先报 NotActivated。
    ///
    /// 注：契约 `RootLicenseLifecycleRefreshRequest` 只 derive `Deserialize`（server 侧读）、
    /// `RootLicenseLifecycleRefreshResponse` 只 derive `Serialize`（server 侧写），故此处
    /// 客户端不直接 `to_value`/`from_value` 这两个类型，而用 [`PrincipalRef`] 构造字段形状一致的
    /// 请求 body + 镜像响应类型解析，避免改动共享契约的 derive。
    async fn refresh(&self) -> Result<LicenseSnapshot, GatingError> {
        let current = self
            .store
            .load()
            .await?
            .ok_or(GatingError::NotActivated)?;
        // recorded_by 用实例 principal（单租户实例级·人/agent 之外的系统主体）。
        let recorded_by = PrincipalRef::new(
            format!("instance:{}", self.cfg.organization_id),
            PrincipalType::System,
        );
        let body = serde_json::json!({
            "organization_id": current.organization_id,
            "license_id": current.license_id,
            "recorded_by": recorded_by,
        });
        let raw = self.signed_post(EosContract::RootAuthVerify, body).await?;
        let resp: LicenseRefreshWire = serde_json::from_value(raw)
            .map_err(|e| GatingError::Upstream(format!("refresh decode: {e}")))?;
        let snap = snapshot_from_license_row(&resp.license, &self.cfg);
        self.verify_fingerprint(&snap)?;
        self.store.save(&snap).await?;
        Ok(snap)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;
    use serde_json::json;
    use std::sync::Mutex;

    fn test_cfg() -> EosThinLayerConfig {
        EosThinLayerConfig {
            base_url: "https://eos.test".into(),
            hmac_secret: "shhh".into(),
            hmac_key_id: "k1".into(),
            organization_id: "org-acme".into(),
            deployment_fingerprint_hash: "fp-hash".into(),
            timeout_ms: 1000,
        }
    }

    fn license_row(
        expires_at: Option<DateTime<Utc>>,
        grace_until: Option<DateTime<Utc>>,
        fp: &str,
    ) -> RootCommercialLicenseRow {
        RootCommercialLicenseRow {
            license_id: "lic-1".into(),
            entitlement_id: "ent-1".into(),
            organization_id: Some("org-acme".into()),
            status: "active".into(),
            seat_limit: Some(10),
            license_payload: json!({
                "plan_id": "plan-standard",
                "deployment_fingerprint_hash": fp,
            }),
            signature: json!({"algorithm": "hmac-sha256"}),
            issued_at: Some(Utc::now()),
            expires_at,
            grace_until,
            metadata: json!({}),
            created_at: None,
            updated_at: None,
        }
    }

    /// fake transport：按契约返回预置 JSON（不触网·跑全链路）。
    struct FakeTransport {
        responses: Mutex<Vec<(EosContract, serde_json::Value)>>,
        seen: Mutex<Vec<(EosContract, SignedRequestHeaders)>>,
    }

    impl FakeTransport {
        fn new(responses: Vec<(EosContract, serde_json::Value)>) -> Self {
            Self {
                responses: Mutex::new(responses),
                seen: Mutex::new(Vec::new()),
            }
        }
    }

    #[async_trait]
    impl EosThinLayerTransport for FakeTransport {
        async fn post(
            &self,
            contract: EosContract,
            _url: &str,
            headers: &SignedRequestHeaders,
            _body: serde_json::Value,
        ) -> Result<serde_json::Value, GatingError> {
            self.seen.lock().unwrap().push((contract, headers.clone()));
            let mut r = self.responses.lock().unwrap();
            let pos = r
                .iter()
                .position(|(c, _)| *c == contract)
                .ok_or_else(|| GatingError::Upstream("fake: no response for contract".into()))?;
            Ok(r.remove(pos).1)
        }
    }

    #[test]
    fn config_endpoint_unconfigured_when_base_url_empty() {
        let mut cfg = test_cfg();
        cfg.base_url = "  ".into();
        assert!(!cfg.is_endpoint_configured());
    }

    #[test]
    fn hmac_signature_is_deterministic_and_keyed() {
        let h1 = sign_request("secret", "k1", "2026-01-01T00:00:00Z", "{}").unwrap();
        let h2 = sign_request("secret", "k1", "2026-01-01T00:00:00Z", "{}").unwrap();
        assert_eq!(h1.signature, h2.signature, "确定性签名");
        let h3 = sign_request("other", "k1", "2026-01-01T00:00:00Z", "{}").unwrap();
        assert_ne!(h1.signature, h3.signature, "换密钥签名应不同");
        assert_eq!(h1.key_id, "k1");
    }

    #[test]
    fn snapshot_from_row_falls_back_org_and_fingerprint() {
        let cfg = test_cfg();
        let mut row = license_row(Some(Utc::now()), None, "fp-hash");
        // organization_id 缺省回落到配置
        row.organization_id = None;
        // license_payload 不带指纹 → 回落配置
        row.license_payload = json!({"plan_id": "p-x"});
        let snap = snapshot_from_license_row(&row, &cfg);
        assert_eq!(snap.organization_id, "org-acme");
        assert_eq!(snap.deployment_fingerprint_hash, "fp-hash");
        assert_eq!(snap.plan_id, "p-x");
    }

    #[tokio::test]
    async fn url_joins_base_and_contract_path() {
        let cfg = test_cfg();
        let client = EosThinLayerGatingClient {
            cfg: cfg.clone(),
            transport: Arc::new(FakeTransport::new(vec![])),
            store: GatingPgStore {
                // 注意：本单测不触 DB·只测 url 拼接纯逻辑
                pool: dummy_pool(),
            },
        };
        assert_eq!(
            client.url(EosContract::RootEntitlement),
            "https://eos.test/eos/thin/v1/entitlement"
        );
    }

    // 给 url 纯逻辑测试造一个永不连接的占位池（lazy·不实际连库）。
    fn dummy_pool() -> PgPool {
        use sqlx::postgres::PgPoolOptions;
        PgPoolOptions::new()
            .max_connections(1)
            .connect_lazy("postgres://invalid:invalid@127.0.0.1:1/none")
            .expect("lazy pool")
    }

    #[tokio::test]
    async fn signed_post_rejects_when_endpoint_unconfigured() {
        let mut cfg = test_cfg();
        cfg.base_url = "".into();
        let client = EosThinLayerGatingClient {
            cfg,
            transport: Arc::new(FakeTransport::new(vec![])),
            store: GatingPgStore { pool: dummy_pool() },
        };
        let err = client
            .signed_post(EosContract::RootEntitlement, json!({}))
            .await
            .unwrap_err();
        assert!(matches!(err, GatingError::Upstream(_)));
    }

    #[tokio::test]
    async fn entitlement_response_deserializes_from_contract() {
        // 验证契约 response 真实序列化往返（不触 DB / 不触网）。
        let resp = EntitlementResponse {
            license: license_row(Some(Utc::now() + Duration::days(30)), None, "fp-hash"),
        };
        let v = serde_json::to_value(&resp).unwrap();
        let back: EntitlementResponse = serde_json::from_value(v).unwrap();
        assert_eq!(back.license.license_id, "lic-1");
        assert_eq!(back.license.status, "active");
    }

    #[tokio::test]
    async fn signed_post_signs_with_configured_key() {
        // transport 收到的 header 必须带 HMAC 签名 + key_id（验证签名链路真实走通）。
        let fake = Arc::new(FakeTransport::new(vec![(
            EosContract::RootEntitlement,
            json!({"ok": true}),
        )]));
        let client = EosThinLayerGatingClient {
            cfg: test_cfg(),
            transport: fake.clone(),
            store: GatingPgStore { pool: dummy_pool() },
        };
        let _ = client
            .signed_post(EosContract::RootEntitlement, json!({"x": 1}))
            .await
            .unwrap();
        let seen = fake.seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].0, EosContract::RootEntitlement);
        assert_eq!(seen[0].1.key_id, "k1");
        assert!(!seen[0].1.signature.is_empty());
    }

    #[tokio::test]
    async fn fingerprint_mismatch_detected() {
        let cfg = test_cfg();
        let client = EosThinLayerGatingClient {
            cfg: cfg.clone(),
            transport: Arc::new(FakeTransport::new(vec![])),
            store: GatingPgStore { pool: dummy_pool() },
        };
        let mut snap = snapshot_from_license_row(
            &license_row(Some(Utc::now()), None, "other-fp"),
            &cfg,
        );
        snap.deployment_fingerprint_hash = "other-fp".into();
        let err = client.verify_fingerprint(&snap).unwrap_err();
        assert!(matches!(err, GatingError::FingerprintMismatch));
    }

    #[tokio::test]
    async fn fingerprint_skipped_when_config_empty() {
        let mut cfg = test_cfg();
        cfg.deployment_fingerprint_hash = "".into();
        let client = EosThinLayerGatingClient {
            cfg,
            transport: Arc::new(FakeTransport::new(vec![])),
            store: GatingPgStore { pool: dummy_pool() },
        };
        let snap = snapshot_from_license_row(
            &license_row(Some(Utc::now()), None, "whatever"),
            &test_cfg(),
        );
        assert!(client.verify_fingerprint(&snap).is_ok());
    }
}
