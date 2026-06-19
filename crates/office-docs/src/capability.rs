//! office-docs 办公能力注册（agent 自知文档知识库能力）。
//!
//! 范式对齐其余 office-* 模块：向 [`office_suite_core::OfficeCapabilityRegistry`] 注册文档 /
//! 知识库能力描述符，agent 启动即可枚举自知"我能建文档 / 改版本 / 建知识库条目 / 检索"。

/// 本模块稳定能力 id（snake_case·写审计 / 注册 key 用·改名会断链）。
pub mod capability_ids {
    /// 新建文档（含空间归属）。
    pub const CREATE_DOCUMENT: &str = "office.docs.document.create";
    /// 更新文档内容 / 新增版本。
    pub const UPDATE_DOCUMENT: &str = "office.docs.document.update";
    /// 管理文档访问控制（ACL）。
    pub const MANAGE_ACL: &str = "office.docs.document.acl";
    /// 创建 / 维护知识库文章。
    pub const WRITE_ARTICLE: &str = "office.docs.knowledge.write";
    /// 检索文档 / 知识库（只读）。
    pub const SEARCH: &str = "office.docs.search";
}

/// 向注册表登记文档知识库能力（agent 自知用）。
pub fn register_docs_capabilities(
    registry: &mut office_suite_core::OfficeCapabilityRegistry,
) -> Result<(), office_suite_core::OfficeCapabilityError> {
    use office_suite_core::{OfficeCapability, OfficeCapabilityCategory};
    let cat = OfficeCapabilityCategory::Docs;
    registry.register(OfficeCapability::new(
        capability_ids::CREATE_DOCUMENT,
        cat,
        "新建文档：在指定空间创建文档",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::UPDATE_DOCUMENT,
        cat,
        "改文档：更新内容并生成新版本",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::MANAGE_ACL,
        cat,
        "文档权限：管理文档 / 空间访问控制",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::WRITE_ARTICLE,
        cat,
        "知识库：创建 / 维护知识库文章与分类",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::SEARCH,
        cat,
        "检索：搜索文档与知识库条目",
    ))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registers_docs_capabilities() {
        let mut reg = office_suite_core::OfficeCapabilityRegistry::new();
        register_docs_capabilities(&mut reg).unwrap();
        assert_eq!(
            reg.by_category(office_suite_core::OfficeCapabilityCategory::Docs)
                .len(),
            5
        );
        assert!(reg.get(capability_ids::SEARCH).is_some());
    }
}
