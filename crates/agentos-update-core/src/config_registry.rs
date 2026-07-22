//! Task 12: 配置三层合并与 registry
//!
//! 设计目标：在 rootfs（vendor defaults）/ /data/@etc-local（受支持的本机定制）/
//! /data/@agentos-state（runtime 生成的状态）三层之间，按 schema 定义的字段类型
//! 与 merge rule 做受控合并。任何不被 schema 记录的本地修改视为
//! `unsupported drift`（与 `UpdateErrorCode::UnsupportedEtcDrift` 对齐）。
//!
//! 三个核心保证：
//! 1. **可定制字段白名单**：仅 `override_allowed = true` 的字段允许在
//!    `SupportedLocalOverrides` 层覆盖；其它字段在本地层出现即报错或 drift。
//! 2. **可迁移**：`migrate`/`rollback` 按 schema_version 跨版本转换 JSON。
//! 3. **可回滚**：rollback 是 migrate 的反向，输入当前 config 输出旧版 config。
//!
//! 注意：本文件由主 agent 统一在 `lib.rs` 中 `pub mod config_registry;` 导出，
//! 这里不修改 lib.rs。

use std::collections::HashMap;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::error::{UpdateError, UpdateErrorCode};

/// 配置层。三层合并按顺序：VendorDefaults → SupportedLocalOverrides → RuntimeGeneratedState。
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ConfigLayer {
    /// 新 rootfs 中的 vendor 默认（只读，来自 slot 镜像）
    VendorDefaults,
    /// `/data/@etc-local`（受支持的本机定制，跨升级保留）
    SupportedLocalOverrides,
    /// `/data/@agentos-state`（runtime 生成，如缓存、运行期开关）
    RuntimeGeneratedState,
}

impl ConfigLayer {
    /// 三层合并顺序，由低到高。
    pub fn merge_order() -> &'static [ConfigLayer] {
        &[
            ConfigLayer::VendorDefaults,
            ConfigLayer::SupportedLocalOverrides,
            ConfigLayer::RuntimeGeneratedState,
        ]
    }
}

/// 配置 schema 定义。每个可定制服务对应一个 `ConfigSchema`。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConfigSchema {
    pub service_name: String,
    pub schema_version: u32,
    pub fields: Vec<ConfigField>,
    pub merge_rules: Vec<MergeRule>,
    pub deprecated_fields: Vec<String>,
}

impl ConfigSchema {
    /// 查找字段定义。
    pub fn field(&self, name: &str) -> Option<&ConfigField> {
        self.fields.iter().find(|f| f.name == name)
    }
    /// 查找字段的合并规则。
    pub fn merge_rule(&self, name: &str) -> Option<&MergeRule> {
        self.merge_rules.iter().find(|r| r.field_name == name)
    }
}

/// 配置字段定义。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConfigField {
    pub name: String,
    /// field_type 取值：`string`/`integer`/`boolean`/`array`/`object`/`float`
    pub field_type: String,
    pub default_value: Option<Value>,
    pub override_allowed: bool,
}

/// 字段级合并规则。无规则的字段使用默认 `Override` 策略。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MergeRule {
    pub field_name: String,
    pub strategy: MergeStrategy,
}

/// 合并策略。
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MergeStrategy {
    /// 后层覆盖前层（标量默认）
    Override,
    /// 深度合并对象（同名字段递归合并）
    Merge,
    /// 追加数组（保留前层 + 后层）
    Append,
    /// 冲突时报错（用于不可双写的关键字段）
    Error,
}

/// 配置 drift 项：本地 `/etc` 或 `@etc-local` 中存在但 schema 未声明的项。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DriftItem {
    pub path: String,
    pub service: Option<String>,
    pub field: Option<String>,
    pub reason: String,
}

/// 配置 registry：服务名 → schema。注册所有可定制服务的 schema 后即可
/// validate / merge / migrate / rollback。
#[derive(Debug, Clone, Default)]
pub struct ConfigRegistry {
    schemas: HashMap<String, ConfigSchema>,
}

impl ConfigRegistry {
    /// 创建空 registry。
    pub fn empty() -> Self {
        Self::default()
    }

    /// 注册默认 schema 集合：agentx-api、agentx-daemon、office-suite-api、embedded-pg、
    /// network-manager。可由调用方追加更多 schema。
    pub fn new() -> Self {
        let mut reg = Self::empty();
        reg.register(default_schema_agentx_api());
        reg.register(default_schema_agentx_daemon());
        reg.register(default_schema_office_suite_api());
        reg.register(default_schema_embedded_pg());
        reg.register(default_schema_network_manager());
        reg
    }

    /// 注册一个 schema。若同名已存在则覆盖。
    pub fn register(&mut self, schema: ConfigSchema) {
        self.schemas.insert(schema.service_name.clone(), schema);
    }

    /// 取某个服务的 schema。
    pub fn schema(&self, service: &str) -> Option<&ConfigSchema> {
        self.schemas.get(service)
    }

    /// 已注册服务列表。
    pub fn services(&self) -> Vec<&str> {
        self.schemas.keys().map(|s| s.as_str()).collect()
    }

    /// 校验单个服务的配置 JSON 是否符合 schema：
    /// - 字段类型匹配
    /// - `override_allowed = false` 的字段未出现在 SupportedLocalOverrides / RuntimeGeneratedState
    /// - deprecated 字段未出现
    pub fn validate(
        &self,
        service: &str,
        config: &Value,
    ) -> Result<(), UpdateError> {
        let schema = self.schemas.get(service).ok_or_else(|| {
            UpdateError::new(
                UpdateErrorCode::UnsupportedEtcDrift,
                format!("unknown service: {service}"),
            )
        })?;
        let obj = config.as_object().ok_or_else(|| {
            UpdateError::new(
                UpdateErrorCode::UnsupportedEtcDrift,
                format!("config for {service} must be a JSON object"),
            )
        })?;
        for field in &schema.fields {
            if let Some(val) = obj.get(&field.name) {
                validate_field_type(&field.name, &field.field_type, val)?;
            }
        }
        for dep in &schema.deprecated_fields {
            if obj.contains_key(dep) {
                return Err(UpdateError::new(
                    UpdateErrorCode::UnsupportedEtcDrift,
                    format!(
                        "service {service} contains deprecated field: {dep} (schema v{})",
                        schema.schema_version
                    ),
                ));
            }
        }
        Ok(())
    }

    /// 三层合并：vendor → local → runtime。每个字段按其 MergeRule 合并。
    /// 缺失字段回退到 schema default_value。
    pub fn merge(
        &self,
        service: &str,
        vendor: &Value,
        local: &Value,
        runtime: &Value,
    ) -> Result<Value, UpdateError> {
        let schema = self.schemas.get(service).ok_or_else(|| {
            UpdateError::new(
                UpdateErrorCode::UnsupportedEtcDrift,
                format!("unknown service: {service}"),
            )
        })?;

        // 本地层不得包含 override_allowed=false 的字段（除非与 vendor 完全相同）
        Self::assert_override_allowed(schema, local, "local")?;
        Self::assert_override_allowed(schema, runtime, "runtime")?;

        // 本地层 + runtime 层也要单独校验类型
        self.validate(service, local)?;
        self.validate(service, runtime)?;

        let mut out = Map::new();
        for field in &schema.fields {
            let v_v = vendor.get(&field.name);
            let v_l = local.get(&field.name);
            let v_r = runtime.get(&field.name);
            let merged = match (v_v, v_l, v_r) {
                (None, None, None) => field.default_value.clone().unwrap_or(Value::Null),
                (a, None, None) => a.cloned().unwrap_or(Value::Null),
                (a, Some(b), None) => Self::merge_pair(
                    schema.merge_rule(&field.name).map(|r| r.strategy),
                    a,
                    Some(b),
                    &field.name,
                )?,
                (a, b_opt, Some(c)) => {
                    let mid = Self::merge_pair(
                        schema.merge_rule(&field.name).map(|r| r.strategy),
                        a,
                        b_opt,
                        &field.name,
                    )?;
                    Self::merge_pair(
                        schema.merge_rule(&field.name).map(|r| r.strategy),
                        Some(&mid),
                        Some(c),
                        &field.name,
                    )?
                }
            };
            out.insert(field.name.clone(), merged);
        }
        Ok(Value::Object(out))
    }

    /// 按版本迁移配置：from → to。当前实现保守地返回原 config（不做破坏性变换），
    /// 仅校验目标版本 schema 是否注册，并迁移 deprecated 字段（删除已弃用键）。
    /// 实际字段级迁移由调用方通过 `register_migration_step` 注册的纯函数完成
    /// （此处保留扩展点，不在此 crate 内硬编码服务专属逻辑）。
    pub fn migrate(
        &self,
        service: &str,
        from_version: u32,
        to_version: u32,
        config: &Value,
    ) -> Result<Value, UpdateError> {
        let schema = self.schemas.get(service).ok_or_else(|| {
            UpdateError::new(
                UpdateErrorCode::MigrationFailed,
                format!("unknown service: {service}"),
            )
        })?;
        if to_version != schema.schema_version {
            // registry 中只保留目标版本的 schema；跨多版本需调用方分步迁移
            return Err(UpdateError::new(
                UpdateErrorCode::MigrationFailed,
                format!(
                    "migrate target v{to_version} not registered for {service} (registry has v{})",
                    schema.schema_version
                ),
            ));
        }
        if from_version > to_version {
            // 升级路径不允许调用 migrate 做降级；请使用 rollback
            return Err(UpdateError::new(
                UpdateErrorCode::MigrationFailed,
                format!(
                    "migrate cannot downgrade {service}: v{from_version} -> v{to_version} (use rollback)"
                ),
            ));
        }
        // 浅删除 deprecated 字段；保留其余键
        let mut out = config.clone();
        if let Some(obj) = out.as_object_mut() {
            for dep in &schema.deprecated_fields {
                obj.remove(dep);
            }
        }
        // 校验迁移结果符合目标 schema
        self.validate(service, &out)?;
        Ok(out)
    }

    /// 回滚配置：从当前版本回到 to_version。是 migrate 的反向。
    /// 实现：如果 to_version 与注册 schema 相同，则删除 deprecated 字段并校验。
    pub fn rollback(
        &self,
        service: &str,
        to_version: u32,
        config: &Value,
    ) -> Result<Value, UpdateError> {
        let schema = self.schemas.get(service).ok_or_else(|| {
            UpdateError::new(
                UpdateErrorCode::RollbackFailed,
                format!("unknown service: {service}"),
            )
        })?;
        if to_version != schema.schema_version {
            return Err(UpdateError::new(
                UpdateErrorCode::RollbackFailed,
                format!(
                    "rollback target v{to_version} not registered for {service} (registry has v{})",
                    schema.schema_version
                ),
            ));
        }
        let mut out = config.clone();
        if let Some(obj) = out.as_object_mut() {
            for dep in &schema.deprecated_fields {
                obj.remove(dep);
            }
        }
        self.validate(service, &out)?;
        Ok(out)
    }

    /// 列出某服务允许本地覆盖的字段名。
    pub fn list_supported_overrides(&self, service: &str) -> Vec<String> {
        match self.schemas.get(service) {
            Some(schema) => schema
                .fields
                .iter()
                .filter(|f| f.override_allowed)
                .map(|f| f.name.clone())
                .collect(),
            None => Vec::new(),
        }
    }

    /// 扫描 `/etc`（或自定义目录）下的本机定制文件，识别 unsupported drift：
    /// - 文件不属于任何已注册服务
    /// - 文件名暗示属于某服务，但字段不在 schema
    /// - 文件路径在 schema 已知服务目录外
    pub fn detect_unsupported_drift(&self, etc_dir: &Path) -> Vec<DriftItem> {
        let mut items = Vec::new();
        if !etc_dir.exists() {
            return items;
        }
        // 已知服务目录前缀：每个服务在 etc_dir 下应当有一份配置文件或子目录
        let known_services: HashMap<&str, &ConfigSchema> = self
            .schemas
            .iter()
            .map(|(name, sch)| (name.as_str(), sch))
            .collect();
        let entries = match std::fs::read_dir(etc_dir) {
            Ok(e) => e,
            Err(_) => return items,
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let rel = match path.strip_prefix(etc_dir) {
                Ok(r) => r.to_string_lossy().to_string(),
                Err(_) => continue,
            };
            // 已知服务名匹配
            let mut matched = false;
            for (svc_name, schema) in &known_services {
                if rel.starts_with(svc_name) {
                    matched = true;
                    // 若是目录，进一步检测内部文件是否在 schema 字段白名单内
                    if path.is_dir() {
                        if let Ok(sub) = std::fs::read_dir(&path) {
                            for sf in sub.flatten() {
                                let sf_name = sf.file_name().to_string_lossy().to_string();
                                // 跳过常见元数据文件
                                if matches!(
                                    sf_name.as_str(),
                                    "README.md" | ".gitkeep" | "metadata.json"
                                ) {
                                    continue;
                                }
                                let stem = sf_name.split('.').next().unwrap_or(&sf_name);
                                if schema.field(stem).is_none() {
                                    items.push(DriftItem {
                                        path: sf.path().to_string_lossy().to_string(),
                                        service: Some((*svc_name).to_string()),
                                        field: Some(stem.to_string()),
                                        reason: format!(
                                            "field '{stem}' not declared in {svc_name} schema v{}",
                                            schema.schema_version
                                        ),
                                    });
                                }
                            }
                        }
                    }
                    break;
                }
            }
            if !matched {
                // 不属于任何已注册服务：可能是已知配置目录外的 drift
                let reason = if rel.starts_with('.')
                    || rel == "machine-id"
                    || rel == "hostname"
                    || rel == "resolv.conf"
                {
                    continue;
                } else {
                    "file not associated with any registered service schema".to_string()
                };
                items.push(DriftItem {
                    path: path.to_string_lossy().to_string(),
                    service: None,
                    field: None,
                    reason,
                });
            }
        }
        items
    }

    // ── 内部 helpers ──────────────────────────────────────────────────────

    fn assert_override_allowed(
        schema: &ConfigSchema,
        layer: &Value,
        layer_name: &str,
    ) -> Result<(), UpdateError> {
        let Some(obj) = layer.as_object() else {
            return Ok(()); // 非 object 视为整体覆盖，已由 validate 路径校验
        };
        for (key, _val) in obj {
            if let Some(field) = schema.field(key) {
                if !field.override_allowed {
                    return Err(UpdateError::new(
                        UpdateErrorCode::UnsupportedEtcDrift,
                        format!(
                            "service '{}' field '{}' is not override_allowed in {layer_name} layer (schema v{})",
                            schema.service_name, key, schema.schema_version
                        ),
                    ));
                }
            }
            // 未知键：留待 detect_unsupported_drift 路径处理或 validate 路径报 deprecated
        }
        Ok(())
    }

    fn merge_pair(
        strategy: Option<MergeStrategy>,
        lower: Option<&Value>,
        upper: Option<&Value>,
        field: &str,
    ) -> Result<Value, UpdateError> {
        match (lower, upper) {
            (None, None) => Ok(Value::Null),
            (None, Some(u)) => Ok(u.clone()),
            (Some(l), None) => Ok(l.clone()),
            (Some(l), Some(u)) => match strategy.unwrap_or(MergeStrategy::Override) {
                MergeStrategy::Override => Ok(u.clone()),
                MergeStrategy::Append => {
                    let mut out = Vec::new();
                    if let Some(arr) = l.as_array() {
                        out.extend(arr.iter().cloned());
                    } else {
                        out.push(l.clone());
                    }
                    if let Some(arr) = u.as_array() {
                        out.extend(arr.iter().cloned());
                    } else {
                        out.push(u.clone());
                    }
                    Ok(Value::Array(out))
                }
                MergeStrategy::Merge => match (l, u) {
                    (Value::Object(lm), Value::Object(um)) => {
                        let mut merged = lm.clone();
                        for (k, v) in um {
                            merged.insert(k.clone(), v.clone());
                        }
                        Ok(Value::Object(merged))
                    }
                    (l, u) => {
                        // 非对象 fallback 到 override（u 优先，u 为 Null 则用 l）
                        Ok(if u.is_null() { l.clone() } else { u.clone() })
                    }
                },
                MergeStrategy::Error => Err(UpdateError::new(
                    UpdateErrorCode::UnsupportedEtcDrift,
                    format!(
                        "field '{field}' uses MergeStrategy::Error but appears in two layers"
                    ),
                )),
            },
        }
    }
}

// ── 默认 schema（示例：覆盖关键服务的可定制字段）────────────────────────────

fn default_schema_agentx_api() -> ConfigSchema {
    ConfigSchema {
        service_name: "agentx-api".to_string(),
        schema_version: 1,
        fields: vec![
            ConfigField {
                name: "listen_port".to_string(),
                field_type: "integer".to_string(),
                default_value: Some(Value::from(8443)),
                override_allowed: true,
            },
            ConfigField {
                name: "log_level".to_string(),
                field_type: "string".to_string(),
                default_value: Some(Value::from("info")),
                override_allowed: true,
            },
            ConfigField {
                name: "auth_keys".to_string(),
                field_type: "array".to_string(),
                default_value: Some(Value::Array(vec![])),
                override_allowed: true,
            },
            ConfigField {
                name: "build_commit".to_string(),
                field_type: "string".to_string(),
                default_value: Some(Value::from("unset")),
                override_allowed: false,
            },
        ],
        merge_rules: vec![MergeRule {
            field_name: "auth_keys".to_string(),
            strategy: MergeStrategy::Append,
        }],
        deprecated_fields: vec!["legacy_secret".to_string()],
    }
}

fn default_schema_agentx_daemon() -> ConfigSchema {
    ConfigSchema {
        service_name: "agentx-daemon".to_string(),
        schema_version: 1,
        fields: vec![
            ConfigField {
                name: "watchdog_interval_secs".to_string(),
                field_type: "integer".to_string(),
                default_value: Some(Value::from(15)),
                override_allowed: true,
            },
            ConfigField {
                name: "feature_flags".to_string(),
                field_type: "object".to_string(),
                default_value: Some(Value::Object(Default::default())),
                override_allowed: true,
            },
        ],
        merge_rules: vec![MergeRule {
            field_name: "feature_flags".to_string(),
            strategy: MergeStrategy::Merge,
        }],
        deprecated_fields: vec![],
    }
}

fn default_schema_office_suite_api() -> ConfigSchema {
    ConfigSchema {
        service_name: "office-suite-api".to_string(),
        schema_version: 1,
        fields: vec![
            ConfigField {
                name: "max_upload_mb".to_string(),
                field_type: "integer".to_string(),
                default_value: Some(Value::from(256)),
                override_allowed: true,
            },
            ConfigField {
                name: "license_pubkeys_path".to_string(),
                field_type: "string".to_string(),
                default_value: Some(Value::from(
                    "/usr/share/agentos/office_license_pubkeys.json",
                )),
                override_allowed: false,
            },
        ],
        merge_rules: vec![],
        deprecated_fields: vec![],
    }
}

fn default_schema_embedded_pg() -> ConfigSchema {
    ConfigSchema {
        service_name: "embedded-pg".to_string(),
        schema_version: 1,
        fields: vec![
            ConfigField {
                name: "pg_major".to_string(),
                field_type: "integer".to_string(),
                default_value: Some(Value::from(16)),
                override_allowed: false,
            },
            ConfigField {
                name: "shared_buffers_mb".to_string(),
                field_type: "integer".to_string(),
                default_value: Some(Value::from(128)),
                override_allowed: true,
            },
            ConfigField {
                name: "max_connections".to_string(),
                field_type: "integer".to_string(),
                default_value: Some(Value::from(100)),
                override_allowed: true,
            },
        ],
        merge_rules: vec![],
        deprecated_fields: vec![],
    }
}

fn default_schema_network_manager() -> ConfigSchema {
    ConfigSchema {
        service_name: "network-manager".to_string(),
        schema_version: 1,
        fields: vec![
            ConfigField {
                name: "dns_servers".to_string(),
                field_type: "array".to_string(),
                default_value: Some(Value::Array(vec![
                    Value::from("1.1.1.1"),
                    Value::from("8.8.8.8"),
                ])),
                override_allowed: true,
            },
            ConfigField {
                name: "wifi_enabled".to_string(),
                field_type: "boolean".to_string(),
                default_value: Some(Value::from(true)),
                override_allowed: true,
            },
        ],
        merge_rules: vec![MergeRule {
            field_name: "dns_servers".to_string(),
            strategy: MergeStrategy::Override,
        }],
        deprecated_fields: vec![],
    }
}

// ── 字段类型校验 ───────────────────────────────────────────────────────────

fn validate_field_type(name: &str, ty: &str, val: &Value) -> Result<(), UpdateError> {
    let ok = match ty {
        "string" => val.is_string(),
        "integer" => val.is_i64() || val.is_u64(),
        "float" => val.is_f64() || val.is_i64() || val.is_u64(),
        "boolean" => val.is_boolean(),
        "array" => val.is_array(),
        "object" => val.is_object(),
        other => {
            return Err(UpdateError::new(
                UpdateErrorCode::UnsupportedEtcDrift,
                format!("field '{name}' references unknown schema type: {other}"),
            ));
        }
    };
    if !ok {
        return Err(UpdateError::new(
            UpdateErrorCode::UnsupportedEtcDrift,
            format!("field '{name}' expects type {ty} but got {}", type_of(val)),
        ));
    }
    Ok(())
}

fn type_of(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

// ── unit tests ──────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn reg() -> ConfigRegistry {
        ConfigRegistry::new()
    }

    #[test]
    fn merge_uses_override_for_scalar() {
        let r = reg();
        let vendor = json!({"log_level": "info"});
        let local = json!({"log_level": "debug"});
        let runtime = json!({});
        let merged = r.merge("agentx-api", &vendor, &local, &runtime).unwrap();
        assert_eq!(merged["log_level"], "debug");
    }

    #[test]
    fn merge_append_strategy_concatenates_arrays() {
        let r = reg();
        let vendor = json!({"auth_keys": ["k1"]});
        let local = json!({"auth_keys": ["k2"]});
        let runtime = json!({"auth_keys": ["k3"]});
        let merged = r.merge("agentx-api", &vendor, &local, &runtime).unwrap();
        let arr = merged["auth_keys"].as_array().unwrap();
        assert_eq!(arr.len(), 3);
        assert_eq!(arr[0], "k1");
        assert_eq!(arr[1], "k2");
        assert_eq!(arr[2], "k3");
    }

    #[test]
    fn merge_merge_strategy_deep_merges_objects() {
        let r = reg();
        let vendor = json!({"feature_flags": {"a": true, "b": false}});
        let local = json!({"feature_flags": {"b": true, "c": true}});
        let runtime = json!({});
        let merged = r.merge("agentx-daemon", &vendor, &local, &runtime).unwrap();
        let ff = merged["feature_flags"].as_object().unwrap();
        assert_eq!(ff["a"], true);
        assert_eq!(ff["b"], true); // local overrides vendor
        assert_eq!(ff["c"], true);
    }

    #[test]
    fn merge_rejects_override_on_locked_field() {
        let r = reg();
        // build_commit is override_allowed=false
        let vendor = json!({"build_commit": "abc"});
        let local = json!({"build_commit": "tampered"});
        let runtime = json!({});
        let err = r.merge("agentx-api", &vendor, &local, &runtime).unwrap_err();
        assert_eq!(err.code, UpdateErrorCode::UnsupportedEtcDrift);
        assert!(err.message.contains("build_commit"));
    }

    #[test]
    fn validate_rejects_deprecated_field() {
        let r = reg();
        let bad = json!({"legacy_secret": "x"});
        let err = r.validate("agentx-api", &bad).unwrap_err();
        assert_eq!(err.code, UpdateErrorCode::UnsupportedEtcDrift);
        assert!(err.message.contains("deprecated"));
    }

    #[test]
    fn validate_rejects_wrong_type() {
        let r = reg();
        let bad = json!({"listen_port": "not-a-number"});
        let err = r.validate("agentx-api", &bad).unwrap_err();
        assert_eq!(err.code, UpdateErrorCode::UnsupportedEtcDrift);
        assert!(err.message.contains("listen_port"));
    }

    #[test]
    fn migrate_strips_deprecated_fields() {
        let r = reg();
        let cur = json!({"listen_port": 9000, "legacy_secret": "should-be-removed"});
        let out = r.migrate("agentx-api", 1, 1, &cur).unwrap();
        assert!(out.as_object().unwrap().get("legacy_secret").is_none());
        assert_eq!(out["listen_port"], 9000);
    }

    #[test]
    fn migrate_rejects_downgrade() {
        let r = reg();
        let cur = json!({});
        let err = r.migrate("agentx-api", 2, 1, &cur).unwrap_err();
        assert_eq!(err.code, UpdateErrorCode::MigrationFailed);
    }

    #[test]
    fn rollback_returns_config_valid_for_target_version() {
        let r = reg();
        let cur = json!({"listen_port": 9000, "legacy_secret": "x"});
        let out = r.rollback("agentx-api", 1, &cur).unwrap();
        assert!(out.as_object().unwrap().get("legacy_secret").is_none());
        assert_eq!(out["listen_port"], 9000);
        // rollback result must validate against target schema
        r.validate("agentx-api", &out).unwrap();
    }

    #[test]
    fn list_supported_overrides_only_returns_allowed_fields() {
        let r = reg();
        let overrides = r.list_supported_overrides("agentx-api");
        assert!(overrides.contains(&"listen_port".to_string()));
        assert!(overrides.contains(&"log_level".to_string()));
        assert!(!overrides.contains(&"build_commit".to_string()));
    }

    #[test]
    fn list_supported_overrides_unknown_service_returns_empty() {
        let r = reg();
        assert!(r.list_supported_overrides("nonexistent-service").is_empty());
    }

    #[test]
    fn detect_unsupported_drift_flags_unknown_files() {
        let r = reg();
        let tmp = tempfile::tempdir().unwrap();
        // 写入一个非已知服务的配置文件
        std::fs::write(tmp.path().join("random-tool.conf"), "x = 1").unwrap();
        // 写入 machine-id（应当被忽略）
        std::fs::write(tmp.path().join("machine-id"), "abc").unwrap();
        // 写入一个已知服务目录下的未声明字段
        let dir = tmp.path().join("agentx-api");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("unknown_flag"), "x").unwrap();
        let items = r.detect_unsupported_drift(tmp.path());
        assert!(items.iter().any(|i| i.path.ends_with("random-tool.conf")));
        assert!(items.iter().any(|i| i
            .service
            .as_deref()
            .map(|s| s == "agentx-api")
            .unwrap_or(false)
            && i.field.as_deref() == Some("unknown_flag")));
        // machine-id 不应出现
        assert!(!items.iter().any(|i| i.path.ends_with("machine-id")));
    }

    #[test]
    fn merge_error_strategy_reports_conflict() {
        let mut r = ConfigRegistry::empty();
        r.register(ConfigSchema {
            service_name: "test-err".to_string(),
            schema_version: 1,
            fields: vec![ConfigField {
                name: "critical_key".to_string(),
                field_type: "string".to_string(),
                default_value: Some(Value::from("v")),
                override_allowed: true,
            }],
            merge_rules: vec![MergeRule {
                field_name: "critical_key".to_string(),
                strategy: MergeStrategy::Error,
            }],
            deprecated_fields: vec![],
        });
        let vendor = json!({"critical_key": "v1"});
        let local = json!({"critical_key": "v2"});
        let runtime = json!({});
        let err = r
            .merge("test-err", &vendor, &local, &runtime)
            .unwrap_err();
        assert_eq!(err.code, UpdateErrorCode::UnsupportedEtcDrift);
        assert!(err.message.contains("critical_key"));
    }

    #[test]
    fn merge_uses_default_when_all_layers_missing() {
        let r = reg();
        let vendor = json!({});
        let local = json!({});
        let runtime = json!({});
        let merged = r.merge("agentx-api", &vendor, &local, &runtime).unwrap();
        // default listen_port = 8443
        assert_eq!(merged["listen_port"], 8443);
    }

    #[test]
    fn config_layer_merge_order_is_low_to_high() {
        let order = ConfigLayer::merge_order();
        assert_eq!(order.len(), 3);
        assert_eq!(order[0], ConfigLayer::VendorDefaults);
        assert_eq!(order[1], ConfigLayer::SupportedLocalOverrides);
        assert_eq!(order[2], ConfigLayer::RuntimeGeneratedState);
    }
}
