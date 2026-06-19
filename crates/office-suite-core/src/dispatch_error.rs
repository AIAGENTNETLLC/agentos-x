//! 统一 dispatch 错误类型（三组子 agent 共享·锁死定义·勿改）。
//!
//! 所有 office crate 的 `dispatch` 函数返回此类型，由 office-suite-api 统一映射到 HTTP 状态码：
//! - `UnknownCapability` → 404
//! - `Args`             → 400
//! - `Validation`       → 422
//! - `RequiresHumanApproval` → 202（附上下文 JSON）
//! - `Engine`           → 422
//! - `Store`            → 500

/// 统一 dispatch 错误（所有 office crate dispatch fn 共用）。
#[derive(Debug, thiserror::Error)]
pub enum OfficeDispatchError {
    /// 未知 capability id。
    #[error("unknown capability: {0}")]
    UnknownCapability(String),
    /// 入参反序列化失败。
    #[error("args: {0}")]
    Args(#[from] serde_json::Error),
    /// 存储层错误（DB 故障等）。
    #[error("store: {0}")]
    Store(String),
    /// 引擎校验错误（状态机非法跳变等）。
    #[error("engine: {0}")]
    Engine(String),
    /// 需要人工审批（capability 标了 approval_required·args 中缺少 human_approved=true）。
    /// 附带上下文 JSON 供调用方展示确认表单。
    #[error("requires human approval")]
    RequiresHumanApproval(serde_json::Value),
    /// 业务校验失败（空字符串/非法值等）。
    #[error("validation: {0}")]
    Validation(String),
}
