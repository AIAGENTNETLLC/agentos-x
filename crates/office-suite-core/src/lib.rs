//! office-suite-core — AgentOS X 办公套件核心库（批次0 骨架）。
//!
//! 按《AgentOS X 办公套件合并施工方案》批次0，本 crate 提供办公套件各业务模块
//! （审批/HR/日历/文档/项目/表单/财税/记账/Forge…）共享的底座骨架：
//!
//! - [`context`]：单租户上下文（`InstanceContext`·`organization_id` 退化为实例级常量）。
//! - [`pg`]：内置 PG 连接骨架（复用 product-agentx `pg_embedded` 范式，连同一内置 PG
//!   的 `office` schema；本批次只做连接 + schema 确保骨架，不实现业务表）。
//! - [`capability`]：办公能力注册骨架（让 agent 自知拥有哪些办公能力）。
//! - [`evidence`]：办公审计 evidence 骨架（SHA256 校验链，对齐 product-agentx evidence 范式）。
//! - [`gating`]：gating client trait（许可证式·激活/校/续期/grace 四态机·trait + 占位实现）。
//! - [`gating_client`]：批次1 真实 gating 客户端（调腾讯 EOS 薄层四契约 + 本地 PG license 持久化·
//!   端点可配置·真联调后置需 backend 协调）。
//!
//! # 边界
//! 本批次**只建骨架不实现业务**：空实现 / 桩函数可以，但必须 cargo check 过、最小单测过。
//! 具体审批状态机、HR 部门闭包、会议室冲突、财税开票等业务模块是后续批次的事。

pub mod capability;
pub mod content_router;
pub mod context;
pub mod dispatch_error;
pub mod embedded_pg;
pub mod encrypted_vault;
pub mod evidence;
pub mod gating;
pub mod gating_client;
pub mod license;
pub mod local_trust;
pub mod pg;

pub use capability::{
    OfficeCapability, OfficeCapabilityCategory, OfficeCapabilityError, OfficeCapabilityRegistry,
};
pub use content_router::{
    classify, register_content_router_capabilities, route_for, ClassifiedContent, ClassifyBasis,
    ClassifyInput, Classification, ContentKind, ContentRoute, ContentRouteError, ContentRouter,
    ContentSink, IngestReceipt,
};
pub use context::{InstanceContext, InstanceContextError};
pub use evidence::{OfficeEvidence, OfficeEvidenceType};
pub use gating::{
    activate_from_offline_license, snapshot_from_verified_license, GatingClient, GatingError,
    LicenseSnapshot, LicenseState, PlaceholderGatingClient, OFFLINE_LICENSE_GRACE_DAYS,
};
pub use gating_client::{
    sign_request, snapshot_from_license_row, AuthVerifyResponse, EntitlementResponse, EosContract,
    EosThinLayerConfig, EosThinLayerGatingClient, EosThinLayerTransport, GatingPgStore,
    LicenseRefreshWire, ReqwestTransport, SignedRequestHeaders, GATING_SCHEMA,
};
pub use dispatch_error::OfficeDispatchError;
pub use license::{
    compute_machine_anchor, decode_license, derive_office_data_key,
    derive_office_data_key_machine_anchor, encode_license, load_or_generate_office_key,
    load_or_generate_office_key_at, verify_license, LicenseError, MonotonicTimeAnchor,
    OfficeLicenseClaims, OfficePublicKeySet, OFFICE_KEY_PATH, VerifiedLicense,
};
pub use local_trust::{
    agentx_home as office_agentx_home, default_trust_token_path, ensure_local_trust_token_in_env,
    load_or_generate_local_trust_token, load_or_generate_local_trust_token_at,
    OFFICE_LOCAL_TRUST_ENV_PATH, OFFICE_LOCAL_TRUST_FILENAME, OFFICE_LOCAL_TRUST_PATH,
};
pub use pg::{OfficePgBackend, OfficePgError, OFFICE_SCHEMA};
pub use embedded_pg::{
    connect_embedded_pool, spawn_embedded_postgres, EmbeddedPgError, EmbeddedPgHandle,
};
pub use encrypted_vault::{data_key_to_passphrase, EncryptedVault, MountedVault};
