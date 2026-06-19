//! 单租户上下文（`InstanceContext`）。
//!
//! AgentOS X 是单机单租户本地部署：EOS 腾讯版每表带的 `organization_id` 在这里退化为
//! **实例级常量**——整个 OS 镜像就是一个组织实例，组织号在激活时确定一次、之后全局复用，
//! 不再做跨租户 WHERE 过滤、不做 Root↔Customer 同步、不做跨租户 RBAC scope。
//!
//! 各办公业务模块从 `InstanceContext` 取 `organization_id` 作为常量写入自己的表，
//! 而不是每个请求带租户参数。

use thiserror::Error;

/// 实例上下文构造错误。
#[derive(Debug, Error)]
pub enum InstanceContextError {
    #[error("organization_id must not be empty")]
    EmptyOrganizationId,
    #[error("instance_id must not be empty")]
    EmptyInstanceId,
}

/// 单租户实例上下文。
///
/// 整个 AgentOS X 镜像在激活后持有一份不可变 `InstanceContext`，作为所有办公模块的
/// 租户常量来源。`organization_id` 由 gating 激活（批次1）写入；本批次提供构造 + 取值骨架。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstanceContext {
    /// 组织号（实例级常量·激活时确定·替代 EOS 多租户 organization_id 过滤）。
    organization_id: String,
    /// 本机实例标识（部署指纹 / 安装实例 id），用于审计与 license 绑定。
    instance_id: String,
    /// 实例显示名（可选·用于办公 UI 顶栏展示）。
    display_name: Option<String>,
}

impl InstanceContext {
    /// 构造实例上下文。`organization_id` 与 `instance_id` 都不可为空。
    pub fn new(
        organization_id: impl Into<String>,
        instance_id: impl Into<String>,
    ) -> Result<Self, InstanceContextError> {
        let organization_id = organization_id.into();
        let instance_id = instance_id.into();
        if organization_id.trim().is_empty() {
            return Err(InstanceContextError::EmptyOrganizationId);
        }
        if instance_id.trim().is_empty() {
            return Err(InstanceContextError::EmptyInstanceId);
        }
        Ok(Self {
            organization_id,
            instance_id,
            display_name: None,
        })
    }

    /// 设置实例显示名（链式）。
    pub fn with_display_name(mut self, display_name: impl Into<String>) -> Self {
        self.display_name = Some(display_name.into());
        self
    }

    /// 组织号（实例级常量）。
    pub fn organization_id(&self) -> &str {
        &self.organization_id
    }

    /// 本机实例标识。
    pub fn instance_id(&self) -> &str {
        &self.instance_id
    }

    /// 实例显示名（未设置时回落到 organization_id）。
    pub fn display_name(&self) -> &str {
        self.display_name
            .as_deref()
            .unwrap_or(&self.organization_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_rejects_empty_organization_id() {
        let err = InstanceContext::new("", "inst-1").unwrap_err();
        assert!(matches!(err, InstanceContextError::EmptyOrganizationId));
    }

    #[test]
    fn new_rejects_empty_instance_id() {
        let err = InstanceContext::new("org-1", "   ").unwrap_err();
        assert!(matches!(err, InstanceContextError::EmptyInstanceId));
    }

    #[test]
    fn organization_id_is_instance_level_constant() {
        let ctx = InstanceContext::new("org-acme", "inst-7").unwrap();
        assert_eq!(ctx.organization_id(), "org-acme");
        assert_eq!(ctx.instance_id(), "inst-7");
        // 未设显示名 → 回落到 organization_id
        assert_eq!(ctx.display_name(), "org-acme");
    }

    #[test]
    fn with_display_name_overrides_fallback() {
        let ctx = InstanceContext::new("org-acme", "inst-7")
            .unwrap()
            .with_display_name("Acme 公司");
        assert_eq!(ctx.display_name(), "Acme 公司");
        // organization_id 仍是常量不变
        assert_eq!(ctx.organization_id(), "org-acme");
    }
}
