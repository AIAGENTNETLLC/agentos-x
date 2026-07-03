//! A-19 内容自动各归各位 · 各去向 sink 实现（office-suite-api 总装层）。
//!
//! 设计要点：
//! - [`ContentSink`] trait 定义在 [`office_suite_core::content_router`]；
//! - 具体 sink 只能放在 office-suite-api 实现，因为它同时依赖 office-docs /
//!   office-ledger / office-fapiao 等多个 crate（core 不能反向依赖）；
//! - 对未接线的外部系统（MAIL / Forge / Forgejo）返回明确占位回执，不静默丢内容；
//! - 未知内容落 docs 的「未归类」空间，保证内容不丢失。

use async_trait::async_trait;
use chrono::NaiveDate;
use office_docs::{DocType, DocumentStore, SpaceType};
use office_ledger::{ContractDirection, ContractStore, FapiaoStore, InvoiceKind, NewContract, NewInvoice, NewInvoiceLine};
use office_suite_core::content_router::{
    ClassifiedContent, ContentRoute, ContentRouteError, ContentSink, IngestReceipt,
};
use office_suite_core::{InstanceContext, OfficePgBackend};
use rust_decimal::Decimal;

/// 构建并注册全部内容收口 sink。
///
/// 调用方持有 backend / ctx 到进程退出；sink 内部按需 clone（OfficePgBackend/InstanceContext 均 Clone）。
pub fn build_content_router(
    backend: OfficePgBackend,
    ctx: InstanceContext,
) -> office_suite_core::content_router::ContentRouter {
    let mut router = office_suite_core::content_router::ContentRouter::new();

    let docs = OfficeDocsSink {
        backend: backend.clone(),
        ctx: ctx.clone(),
    };
    let ledger = OfficeLedgerSink {
        backend: backend.clone(),
        ctx: ctx.clone(),
    };
    let fapiao = OfficeFapiaoSink {
        backend: backend.clone(),
        ctx: ctx.clone(),
    };
    let unsorted = UnsortedSink {
        backend: backend.clone(),
        ctx: ctx.clone(),
    };

    // 必须成功的注册；任一失败说明代码/常量有 bug，直接 panic 让启动失败（fail-fast）。
    router
        .register_sink(Box::new(docs))
        .expect("register office_docs sink");
    router
        .register_sink(Box::new(ledger))
        .expect("register office_ledger sink");
    router
        .register_sink(Box::new(fapiao))
        .expect("register office_fapiao sink");
    router
        .register_sink(Box::new(ExternalPlaceholderSink {
            route: ContentRoute::Mail,
            name: "MAIL",
        }))
        .expect("register mail sink");
    router
        .register_sink(Box::new(ExternalPlaceholderSink {
            route: ContentRoute::Forge,
            name: "Forge",
        }))
        .expect("register forge sink");
    router
        .register_sink(Box::new(ExternalPlaceholderSink {
            route: ContentRoute::Forgejo,
            name: "Forgejo",
        }))
        .expect("register forgejo sink");
    router
        .register_sink(Box::new(unsorted))
        .expect("register unsorted sink");

    router
}

// ── helpers ──────────────────────────────────────────────────────────────────

fn require_body(content: &ClassifiedContent) -> Result<&serde_json::Value, ContentRouteError> {
    content
        .input
        .body
        .as_ref()
        .ok_or_else(|| ContentRouteError::IngestFailed {
            route: content.classification.route.as_str(),
            reason: "body 为空，无法自动归档".to_string(),
        })
}

fn get_str<'v>(body: &'v serde_json::Value, key: &str) -> Option<&'v str> {
    body.get(key).and_then(|v| v.as_str())
}

fn require_str<'v>(
    body: &'v serde_json::Value,
    key: &str,
    route: ContentRoute,
) -> Result<&'v str, ContentRouteError> {
    get_str(body, key).ok_or_else(|| ContentRouteError::IngestFailed {
        route: route.as_str(),
        reason: format!("缺少必填字段 `{key}`"),
    })
}

fn parse_decimal(
    body: &serde_json::Value,
    key: &str,
    route: ContentRoute,
) -> Result<Decimal, ContentRouteError> {
    let s = require_str(body, key, route)?;
    s.parse::<Decimal>().map_err(|e| ContentRouteError::IngestFailed {
        route: route.as_str(),
        reason: format!("`{key}` 不是合法数值: {e}"),
    })
}

fn parse_optional_date(
    body: &serde_json::Value,
    key: &str,
    route: ContentRoute,
) -> Result<Option<NaiveDate>, ContentRouteError> {
    match get_str(body, key) {
        None => Ok(None),
        Some(s) if s.trim().is_empty() => Ok(None),
        Some(s) => NaiveDate::parse_from_str(s, "%Y-%m-%d")
            .map(Some)
            .map_err(|e| ContentRouteError::IngestFailed {
                route: route.as_str(),
                reason: format!("`{key}` 日期格式非法（期望 YYYY-MM-DD）: {e}"),
            }),
    }
}

fn slugify(title: &str) -> String {
    let base: String = title
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let base = base.trim_matches('-');
    if base.is_empty() {
        "untitled".to_string()
    } else {
        base.to_string()
    }
}

// ── OfficeDocs sink ──────────────────────────────────────────────────────────

struct OfficeDocsSink {
    backend: OfficePgBackend,
    ctx: InstanceContext,
}

#[async_trait]
impl ContentSink for OfficeDocsSink {
    fn route(&self) -> ContentRoute {
        ContentRoute::OfficeDocs
    }

    async fn ingest(&self, content: &ClassifiedContent) -> Result<IngestReceipt, ContentRouteError> {
        let body = require_body(content)?;
        let title = require_str(body, "title", self.route())?;
        let author = get_str(body, "author_principal").unwrap_or("system");
        let space_id = match get_str(body, "space_id") {
            Some(id) => id.to_string(),
            None => {
                // 没有显式 space_id → 自动落到「Auto-Filed」空间（不存在则创建）。
                let store = DocumentStore::new(self.backend.pool().clone(), &self.ctx);
                match store.get_space_by_name("Auto-Filed").await {
                    Ok(sp) => sp.space_id,
                    Err(_) => store
                        .create_space("Auto-Filed", SpaceType::Team, author)
                        .await
                        .map_err(|e| ContentRouteError::IngestFailed {
                            route: self.route().as_str(),
                            reason: format!("创建 Auto-Filed 空间失败: {e}"),
                        })?
                        .space_id,
                }
            }
        };

        let store = DocumentStore::new(self.backend.pool().clone(), &self.ctx);
        let doc = store
            .create_document(office_docs::NewDocument {
                space_id,
                title: title.to_string(),
                slug: slugify(title),
                doc_type: DocType::Doc,
                author_principal: author.to_string(),
            })
            .await
            .map_err(|e| ContentRouteError::IngestFailed {
                route: self.route().as_str(),
                reason: format!("创建文档失败: {e}"),
            })?;

        let version_content = body.get("content").cloned().unwrap_or_else(|| serde_json::json!({}));
        let version = store
            .save_version(
                &doc.document_id,
                version_content,
                Some("自动归档"),
                author,
            )
            .await
            .map_err(|e| ContentRouteError::IngestFailed {
                route: self.route().as_str(),
                reason: format!("保存文档版本失败: {e}"),
            })?;

        Ok(IngestReceipt {
            route: self.route(),
            stored_id: doc.document_id,
            note: Some(format!(
                "文档已创建: {} (version {})",
                version.document_id, version.version_no
            )),
        })
    }
}

// ── OfficeLedger sink（合同 / 票据）────────────────────────────────────────────

struct OfficeLedgerSink {
    backend: OfficePgBackend,
    ctx: InstanceContext,
}

#[async_trait]
impl ContentSink for OfficeLedgerSink {
    fn route(&self) -> ContentRoute {
        ContentRoute::OfficeLedger
    }

    async fn ingest(&self, content: &ClassifiedContent) -> Result<IngestReceipt, ContentRouteError> {
        let body = require_body(content)?;
        let store = ContractStore::new(self.backend.pool().clone(), &self.ctx);

        let title = require_str(body, "title", self.route())?;
        let counterparty = require_str(body, "counterparty_name", self.route())?;
        let amount = parse_decimal(body, "amount", self.route())?;
        let currency = get_str(body, "currency").unwrap_or("CNY");
        let direction = match get_str(body, "direction").unwrap_or("other") {
            "sales" => ContractDirection::Sales,
            "purchase" => ContractDirection::Purchase,
            _ => ContractDirection::Other,
        };

        let contract = store
            .create_contract(NewContract {
                contract_no: get_str(body, "contract_no").map(str::to_string),
                title: title.to_string(),
                direction,
                counterparty_name: counterparty.to_string(),
                counterparty_tax_no: get_str(body, "counterparty_tax_no").map(str::to_string),
                amount,
                currency: currency.to_string(),
                effective_date: parse_optional_date(body, "effective_date", self.route())?,
                expiry_date: parse_optional_date(body, "expiry_date", self.route())?,
                remark: get_str(body, "remark").map(str::to_string),
            })
            .await
            .map_err(|e| ContentRouteError::IngestFailed {
                route: self.route().as_str(),
                reason: format!("登记合同失败: {e}"),
            })?;

        Ok(IngestReceipt {
            route: self.route(),
            stored_id: contract.contract_id,
            note: Some(format!(
                "合同已登记: {} ({}",
                contract.title,
                contract.direction.as_str()
            )),
        })
    }
}

// ── OfficeFapiao sink（发票草稿）───────────────────────────────────────────────

struct OfficeFapiaoSink {
    backend: OfficePgBackend,
    ctx: InstanceContext,
}

#[async_trait]
impl ContentSink for OfficeFapiaoSink {
    fn route(&self) -> ContentRoute {
        ContentRoute::OfficeFapiao
    }

    async fn ingest(&self, content: &ClassifiedContent) -> Result<IngestReceipt, ContentRouteError> {
        let body = require_body(content)?;
        let store = FapiaoStore::new(self.backend.pool().clone(), &self.ctx);

        let buyer_name = require_str(body, "buyer_name", self.route())?;
        let seller_name = require_str(body, "seller_name", self.route())?;
        let amount_without_tax = parse_decimal(body, "amount_without_tax", self.route())?;
        let tax_amount = parse_decimal(body, "tax_amount", self.route())?;
        let total_amount = parse_decimal(body, "total_amount", self.route())?;
        let currency = get_str(body, "currency").unwrap_or("CNY");
        let kind = match get_str(body, "invoice_kind").unwrap_or("electronic") {
            "special" => InvoiceKind::Special,
            "normal" => InvoiceKind::Normal,
            _ => InvoiceKind::Electronic,
        };

        // 单条默认明细（item_name 来自 body 或 title）。
        let item_name = get_str(body, "item_name")
            .or_else(|| get_str(body, "title"))
            .unwrap_or("自动归档项目")
            .to_string();
        let line = NewInvoiceLine {
            line_no: 1,
            item_name,
            tax_category_code: get_str(body, "tax_category_code").map(str::to_string),
            quantity: Decimal::new(1, 0),
            unit_price: amount_without_tax,
            amount_without_tax,
            tax_rate: if amount_without_tax.is_zero() {
                Decimal::new(0, 4)
            } else {
                (tax_amount / amount_without_tax)
                    .round_dp(4)
            },
            tax_amount,
        };

        let invoice = store
            .create_invoice(
                NewInvoice {
                    invoice_kind: kind,
                    buyer_name: buyer_name.to_string(),
                    buyer_tax_no: get_str(body, "buyer_tax_no").map(str::to_string),
                    seller_name: seller_name.to_string(),
                    seller_tax_no: get_str(body, "seller_tax_no").map(str::to_string),
                    amount_without_tax,
                    tax_amount,
                    total_amount,
                    currency: currency.to_string(),
                    remark: get_str(body, "remark").map(str::to_string),
                },
                vec![line],
            )
            .await
            .map_err(|e| ContentRouteError::IngestFailed {
                route: self.route().as_str(),
                reason: format!("创建发票草稿失败: {e}"),
            })?;

        Ok(IngestReceipt {
            route: self.route(),
            stored_id: invoice.invoice_id.clone(),
            note: Some(format!("发票草稿已创建: {} ({})", invoice.invoice_id, kind.as_str())),
        })
    }
}

// ── 外部系统占位 sink（MAIL / Forge / Forgejo）──────────────────────────────────

struct ExternalPlaceholderSink {
    route: ContentRoute,
    name: &'static str,
}

#[async_trait]
impl ContentSink for ExternalPlaceholderSink {
    fn route(&self) -> ContentRoute {
        self.route
    }

    async fn ingest(&self, _content: &ClassifiedContent) -> Result<IngestReceipt, ContentRouteError> {
        Err(ContentRouteError::IngestFailed {
            route: self.route.as_str(),
            reason: format!("{} 系统尚未接线，内容未落库（请人工处理或改走对应业务接口）", self.name),
        })
    }
}

// ── Unsorted 兜底 sink（未知内容进 docs 未归类空间）──────────────────────────────

struct UnsortedSink {
    backend: OfficePgBackend,
    ctx: InstanceContext,
}

#[async_trait]
impl ContentSink for UnsortedSink {
    fn route(&self) -> ContentRoute {
        ContentRoute::Unsorted
    }

    async fn ingest(&self, content: &ClassifiedContent) -> Result<IngestReceipt, ContentRouteError> {
        let body = content.input.body.as_ref();
        let title = body
            .and_then(|b| get_str(b, "title"))
            .unwrap_or("未归类内容");
        let author = body
            .and_then(|b| get_str(b, "author_principal"))
            .unwrap_or("system");

        let store = DocumentStore::new(self.backend.pool().clone(), &self.ctx);
        let space_id = match store.get_space_by_name("Unsorted").await {
            Ok(sp) => sp.space_id,
            Err(_) => store
                .create_space("Unsorted", SpaceType::Team, author)
                .await
                .map_err(|e| ContentRouteError::IngestFailed {
                    route: self.route().as_str(),
                    reason: format!("创建 Unsorted 空间失败: {e}"),
                })?
                .space_id,
        };

        let doc = store
            .create_document(office_docs::NewDocument {
                space_id,
                title: title.to_string(),
                slug: slugify(title),
                doc_type: DocType::Doc,
                author_principal: author.to_string(),
            })
            .await
            .map_err(|e| ContentRouteError::IngestFailed {
                route: self.route().as_str(),
                reason: format!("创建未归类文档失败: {e}"),
            })?;

        let version_content = body
            .and_then(|b| b.get("content"))
            .cloned()
            .unwrap_or_else(|| serde_json::json!({}));
        let version = store
            .save_version(&doc.document_id, version_content, Some("未归类自动归档"), author)
            .await
            .map_err(|e| ContentRouteError::IngestFailed {
                route: self.route().as_str(),
                reason: format!("保存未归类版本失败: {e}"),
            })?;

        Ok(IngestReceipt {
            route: self.route(),
            stored_id: doc.document_id,
            note: Some(format!(
                "内容暂存未归类区: {} (version {})",
                version.document_id, version.version_no
            )),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use office_suite_core::content_router::{ClassifyInput, ContentKind};

    fn make_backend() -> OfficePgBackend {
        let pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(1)
            .connect_lazy("postgres://unused:unused@127.0.0.1:1/unused")
            .expect("lazy pool");
        OfficePgBackend::from_pool(pool)
    }

    fn make_ctx() -> InstanceContext {
        InstanceContext::new("org-test", "inst-1").unwrap()
    }

    #[tokio::test]
    async fn build_router_registers_all_routes() {
        let router = build_content_router(make_backend(), make_ctx());
        assert!(router.has_sink(ContentRoute::OfficeDocs));
        assert!(router.has_sink(ContentRoute::OfficeLedger));
        assert!(router.has_sink(ContentRoute::OfficeFapiao));
        assert!(router.has_sink(ContentRoute::Mail));
        assert!(router.has_sink(ContentRoute::Forge));
        assert!(router.has_sink(ContentRoute::Forgejo));
        assert!(router.has_sink(ContentRoute::Unsorted));
        assert_eq!(router.sink_count(), 7);
    }

    #[tokio::test]
    async fn classify_only_does_not_need_backend() {
        let router = build_content_router(make_backend(), make_ctx());
        let classification = router.route(&ClassifyInput::with_hint("合同"));
        assert_eq!(classification.kind, ContentKind::Contract);
        assert_eq!(classification.route, ContentRoute::OfficeLedger);
    }
}
