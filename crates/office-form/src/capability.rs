//! 表单 / 低代码能力注册（让 agent 开机即自知"我能建表单 / 管字段库 / 收提交 / 发填写链接 /
//! 建低代码数据模型 / 配自动化规则"）。
//!
//! 复用 office-suite-core 的 [`office_suite_core::OfficeCapabilityRegistry`]。
//! 分类用既有 [`office_suite_core::OfficeCapabilityCategory::Form`]。

/// 表单 / 低代码能力 id。
pub mod capability_ids {
    /// 管理表单模板（建 / 改 / 列）。
    pub const MANAGE_TEMPLATE: &str = "office.form.manage_template";
    /// 管理字段库（upsert / 列）。
    pub const MANAGE_FIELD_LIBRARY: &str = "office.form.manage_field_library";
    /// 提交表单（含服务端字段校验）。
    pub const SUBMIT: &str = "office.form.submit";
    /// 管理填写链接（建 / 停用 / 经链接匿名收集）。
    pub const MANAGE_FILL_LINK: &str = "office.form.manage_fill_link";
    /// 管理低代码数据模型（建 / 列）。
    pub const MANAGE_DATA_MODEL: &str = "office.form.manage_data_model";
    /// 写低代码数据记录（含按模型字段校验）。
    pub const WRITE_RECORD: &str = "office.form.write_record";
    /// 管理自动化规则（建 / 启停）。
    pub const MANAGE_AUTOMATION: &str = "office.form.manage_automation";
    /// 派发事件触发自动化（命中规则入队 run·动作执行由编排层接·桩）。
    pub const DISPATCH_AUTOMATION: &str = "office.form.dispatch_automation";
}

/// 把表单 / 低代码能力注册进办公能力目录。
pub fn register_form_capabilities(
    registry: &mut office_suite_core::OfficeCapabilityRegistry,
) -> Result<(), office_suite_core::OfficeCapabilityError> {
    use office_suite_core::{OfficeCapability, OfficeCapabilityCategory};
    let cat = OfficeCapabilityCategory::Form;
    registry.register(OfficeCapability::new(
        capability_ids::MANAGE_TEMPLATE,
        cat,
        "表单模板管理：创建 / 修改 / 列出表单模板（字段定义 + 校验规则）",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::MANAGE_FIELD_LIBRARY,
        cat,
        "字段库管理：登记可复用字段定义",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::SUBMIT,
        cat,
        "提交表单：按模板字段做服务端校验后落库",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::MANAGE_FILL_LINK,
        cat,
        "填写链接管理：生成 / 停用可分享的表单填写链接",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::MANAGE_DATA_MODEL,
        cat,
        "低代码数据模型管理：定义数据驱动的业务对象（字段 + 视图）",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::WRITE_RECORD,
        cat,
        "低代码数据记录：按模型字段校验后写入业务数据记录",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::MANAGE_AUTOMATION,
        cat,
        "自动化规则管理：配置触发→动作规则并启停",
    ))?;
    registry.register(OfficeCapability::new(
        capability_ids::DISPATCH_AUTOMATION,
        cat,
        "自动化派发：事件命中规则后入队运行（动作执行由编排层落地）",
    ))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn register_form_capabilities_into_registry() {
        let mut reg = office_suite_core::OfficeCapabilityRegistry::new();
        register_form_capabilities(&mut reg).unwrap();
        assert_eq!(reg.len(), 8);
        assert_eq!(
            reg.by_category(office_suite_core::OfficeCapabilityCategory::Form)
                .len(),
            8
        );
        assert!(reg.get(capability_ids::SUBMIT).is_some());
    }
}
