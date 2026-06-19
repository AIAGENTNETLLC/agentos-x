//! AgentX 远程鉴权（B3，对齐 `shared/contracts/principal-authorize-v1.md` v1.1）。
//!
//! 子模块分工：
//! - `capability_vocab`：spec §2 v1.1 词表常量 + platform.rs task_type → capability_id 映射
//! - `target_resource`（B3.2）：spec §3 三形态 builder（org+fleet / org-only / host:）
//! - `remote`（B3.3）：`RemoteAuthz` trait + LRU cache
//! - `grace`（B3.4）：fail-closed + `AGENTX_AUTHZ_GRACE_SECONDS` 503 grace
//! - `error`（B3.5）：HTTP 错误码分级 enum + caller 行为表
//!
//! 接入点（B3 后期）：`platform.rs::ControlledCommandPolicy::classify_for_runtime` 之后、
//! 实际 dispatch 之前调 `RemoteAuthz::check(principal, capability_id, target_resource)`。

pub mod capability_alias;
pub mod capability_vocab;
pub mod error;
pub mod grace;
pub mod remote;
pub mod target_resource;
