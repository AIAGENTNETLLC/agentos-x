//! 跨产品契约**只读镜像**。
//!
//! 本模块仅复刻外部产品（IM、EOS）已定义的 wire 类型，AgentX 用来：
//! 1. 反序列化对方返回的 JSON（如轮询 ApprovalGate 状态）
//! 2. 构造发送给对方的 payload（确保字段名/枚举值/serde tag 完全一致）
//!
//! **不在此模块中重定义内部业务类型**。如果发现 AgentX 需要扩展某个字段，
//! 应该在 AgentX 自己的类型上加，然后在序列化前转换成对方的契约形状。
//!
//! 镜像源（不要改这些）：
//! - `IM产品/services/im-service/src/domain.rs`（ExecutionReceipt / ApprovalGate / 状态枚举）

pub mod im_receipt;
