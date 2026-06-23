//! office-asset — AgentOS X 办公套件 · 统一资产库（asset_library）。
//!
//! 照 office-recruiting / office-hr 范式建的资产能力域（单租户·组织号取自
//! [`office_suite_core::InstanceContext`] 实例级常量·删跨租户 WHERE 外壳）：
//!
//! - [`asset`]：资产（状态机 active→retired·类型 file/device/license/credential_ref/other）
//!   + 资产域统一错误 [`AssetError`] + schema 常量 + CRUD + 检索（ILIKE name/tag）+ 分配。
//! - [`capability`]：资产能力注册（agent 自知）。
//!
//! # schema 策略
//! 独立 `asset_library` schema（同内置 PG 进程·与 hr/recruiting/customerservice/office/… 隔离）。
//! store 首启幂等 `ensure_schema`（与 `migrations/0001_asset_library_schema.sql` 一致）。
//!
//! # 落点判断（诚实标）
//! 统一资产库落**新 crate `office-asset`**（独立 asset_library schema），**不扩 office-docs**：
//! office-docs 是文档/知识库域（doc 生命周期）；资产库登记设备/许可证/凭证引用是**独立资产域**，
//! 需独立 capability 前缀 `office.asset.*` + 独立分类（`OfficeCapabilityCategory::Asset`）。
//! `ref_uri` 软指向被登记资源（含 office-docs doc_ref），不持有其生命周期。
//!
//! # 诚实标
//! - 状态机 / 枚举 roundtrip 纯逻辑单测本机 cargo test 即跑；DB 集成测试需 PG（真链验证待宇 Linux）。
//! - sqlx 用运行时查询（非 query! 宏）·离线 cargo check 可过。

pub mod asset;
pub mod capability;

pub use asset::{Asset, AssetError, AssetStatus, AssetStore, AssetType, ASSET_LIBRARY_SCHEMA};
pub use capability::{capability_ids, register_asset_capabilities};

// ── capability dispatch ───────────────────────────────────────────────────────

/// 资产 capability 路由入口。
///
/// args 结构（各 cap 分开）：
/// - `office.asset.register`（写）：`{"name":str, "asset_type"?:"file"|"device"|"license"|"credential_ref"|"other", "ref_uri"?:str, "owner_principal_id"?:str, "tags"?:[str], "metadata"?:obj}`
/// - `office.asset.update`（写）：`{"asset_id":str, "name"?:str, "ref_uri"?:str, "tags"?:[str], "metadata"?:obj}`
/// - `office.asset.query`（读）：`{"action":"get", "asset_id":str}` 或 `{"keyword"?:str, "limit"?:i64}`
/// - `office.asset.list`（读）：`{"asset_type"?:str, "status"?:"active"|"retired", "limit"?:i64}`
/// - `office.asset.retire`（写）：`{"asset_id":str}`
/// - `office.asset.assign`（写）：`{"asset_id":str, "owner_principal_id":str}`
pub async fn dispatch(
    cap_id: &str,
    args: serde_json::Value,
    ctx: &office_suite_core::InstanceContext,
    backend: &office_suite_core::OfficePgBackend,
) -> Result<serde_json::Value, office_suite_core::OfficeDispatchError> {
    use asset::{AssetStatus, AssetStore, AssetType};
    use capability::capability_ids as ids;
    use office_suite_core::OfficeDispatchError;

    let pool = backend.pool().clone();
    let store = AssetStore::new(pool, ctx);

    match cap_id {
        // ── 登记资产 ──────────────────────────────────────────────────────────
        ids::ASSET_REGISTER => {
            let name = args["name"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("name required".into()))?;
            let asset_type = AssetType::parse(args["asset_type"].as_str().unwrap_or("other"))
                .map_err(|e| OfficeDispatchError::Validation(e.to_string()))?;
            let ref_uri = args["ref_uri"].as_str();
            let owner = args["owner_principal_id"].as_str();
            let tags: Vec<String> = parse_tags(&args["tags"]);
            let metadata = args.get("metadata").filter(|v| !v.is_null());
            let asset = store
                .register(name, asset_type, ref_uri, owner, &tags, metadata)
                .await
                .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
            Ok(serde_json::to_value(asset)?)
        }

        // ── 更新资产 ──────────────────────────────────────────────────────────
        ids::ASSET_UPDATE => {
            let asset_id = args["asset_id"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("asset_id required".into()))?;
            let name = args["name"].as_str();
            let ref_uri = args["ref_uri"].as_str();
            let tags: Option<Vec<String>> = args
                .get("tags")
                .filter(|v| v.is_array())
                .map(|v| parse_tags(v));
            let metadata = args.get("metadata").filter(|v| !v.is_null());
            let asset = store
                .update(asset_id, name, ref_uri, tags.as_deref(), metadata)
                .await
                .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
            Ok(serde_json::to_value(asset)?)
        }

        // ── 检索资产（读） ────────────────────────────────────────────────────
        ids::ASSET_QUERY => {
            let action = args["action"].as_str().unwrap_or("query");
            match action {
                "get" => {
                    let asset_id = args["asset_id"].as_str().ok_or_else(|| {
                        OfficeDispatchError::Validation("asset_id required".into())
                    })?;
                    let asset = store
                        .get_asset(asset_id)
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(asset)?)
                }
                _ => {
                    let keyword = args["keyword"].as_str();
                    let limit = args["limit"].as_i64().unwrap_or(100);
                    let list = store
                        .query(keyword, limit)
                        .await
                        .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
                    Ok(serde_json::to_value(list)?)
                }
            }
        }

        // ── 列出资产（读） ────────────────────────────────────────────────────
        ids::ASSET_LIST => {
            let asset_type = args["asset_type"]
                .as_str()
                .map(AssetType::parse)
                .transpose()
                .map_err(|e| OfficeDispatchError::Validation(e.to_string()))?;
            let status = args["status"]
                .as_str()
                .map(AssetStatus::parse)
                .transpose()
                .map_err(|e| OfficeDispatchError::Validation(e.to_string()))?;
            let limit = args["limit"].as_i64().unwrap_or(100);
            let list = store
                .list(asset_type, status, limit)
                .await
                .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
            Ok(serde_json::to_value(list)?)
        }

        // ── 退役资产 ──────────────────────────────────────────────────────────
        ids::ASSET_RETIRE => {
            let asset_id = args["asset_id"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("asset_id required".into()))?;
            let asset = store
                .retire(asset_id)
                .await
                .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
            Ok(serde_json::to_value(asset)?)
        }

        // ── 分配资产 ──────────────────────────────────────────────────────────
        ids::ASSET_ASSIGN => {
            let asset_id = args["asset_id"]
                .as_str()
                .ok_or_else(|| OfficeDispatchError::Validation("asset_id required".into()))?;
            let owner = args["owner_principal_id"].as_str().ok_or_else(|| {
                OfficeDispatchError::Validation("owner_principal_id required".into())
            })?;
            let asset = store
                .assign(asset_id, owner)
                .await
                .map_err(|e| OfficeDispatchError::Store(e.to_string()))?;
            Ok(serde_json::to_value(asset)?)
        }

        _ => Err(office_suite_core::OfficeDispatchError::UnknownCapability(
            cap_id.to_string(),
        )),
    }
}

/// 从 args 的 tags 字段解析字符串数组。
fn parse_tags(v: &serde_json::Value) -> Vec<String> {
    v.as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(ToOwned::to_owned))
                .collect()
        })
        .unwrap_or_default()
}
