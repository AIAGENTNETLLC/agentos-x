//! AgentX 运行时策略模块。
//!
//! 集中表达"为什么拒绝 / 为什么需要审批 / 为什么需要 grant"等结构化语义，
//! 对齐 IM 设计宪法（`wiki/AGENTNET_IM_DESIGN_CONSTITUTION_2026_05_21.md`）的卡片视觉分桶要求：
//! - `RejectReason::RoleMismatch` / `AuthorityMissing` → IM 用 `blocked` tone (#DC2626) 渲染
//! - `ApprovalRequestPayload`（B2 添加）→ IM 用 `risk` tone (#EA580C) 渲染
//! - `CapabilityGrantRequest`（B2 添加）→ IM 用 grant 卡片渲染

pub mod approval;
pub mod capability_grant;
pub mod reject_reason;

pub use approval::ApprovalRequestPayload;
pub use capability_grant::CapabilityGrantRequest;
pub use reject_reason::RejectReason;
