//! ECC（电商平台）能力声明 — **市场描述 + 策略层，不执行真实 I/O**。
//!
//! # 架构说明
//!
//! 本模块（`agent-capability::ecc`）是 ECC agent-first 电商交易能力的**能力市场展示与
//! 策略声明层**，契约权威 = `产品线/ECC电商平台/代码/文档/ECC_能力接口契约.md`
//! （2.0.0 · 2026-06-08 基线）。它绝对不能执行任何真实的 ECC API 调用或持久化操作。
//!
//! **执行由 ECC 产品负责**：`产品线/ECC电商平台/代码/apps/app-api`（canonical schema
//! 物理源 = ECC `GET /api-doc/openapi.json` 实时生成；本声明只给关键字段）。
//!
//! 所有工具 handler 均返回 `Err("DELEGATED_TO_ECC_API: <METHOD> <path>")` —— 这是结构性
//! 委托信号，不是错误。调用方收到后必须将请求转发到 ECC 对应 HTTP 绑定。
//!
//! # 四象限（契约 §1）
//!
//! - **工具 tool**：22 个（§2 的 21 个 + `ecc.stripe_webhook.ingest` 入站 webhook 工具）
//! - **资源 resource**：19 个（§3）。契约里资源 `ecc.delegation.grant` 与同名工具撞 id，
//!   registry 唯一性约束下资源侧登记为 `ecc.delegation.grant.list`（语义不变：授权集合读面）。
//! - **能力 capability**：0 个 —— `kernel-policy/src/capability.rs` 当前无任何 `ecc.*`
//!   capability_id（契约 §5/§9.1 待与产品工程师对齐补词表）。**不私造**，待登记后回填。
//! - **事件 event**：5 个 EventType（§4）。事件码全部取自
//!   `kernel-event-catalog::EventType::code()`，编译期保证与目录一致，禁裸字符串。
//!
//! share 活索引按 pull 模型经 [`EccCapabilityProvider`]（`capability-registry::CapabilityProvider`）
//! 载入本模块声明（AX 对接要求①）。

use std::sync::Arc;

use capability_registry::{
    Binding, CapabilityKind, CapabilityProvider, CapabilityRecord,
};
use kernel_event_catalog::EventType;

use crate::{
    ParameterDefinition, ParameterType, Permission, PermissionType, ToolDefinition, ToolRegistry,
};

/// 委托信号前缀：handler 返回 `Err` 以此打头 = 「策略声明通过，去 ECC API 真执行」。
pub const ECC_DELEGATION_PREFIX: &str = "DELEGATED_TO_ECC_API";

/// share 市场内 ECC 的 provider 标识（CapabilityRecord.id 必须以 `ecc.` 打头）。
pub const ECC_PROVIDER_ID: &str = "ecc";

// ── 工具声明（单一事实源：同时生成 ToolRegistry 条目与 share CapabilityRecord）──

/// 一条工具声明。`policy` 全部 None：`ecc.*` capability_id 词表待 kernel-policy 登记
/// （契约 §5/§9.1），登记后回填。`webhook` = 入站 webhook 工具（额外挂 Webhook 绑定）。
struct ToolSpec {
    id: &'static str,
    name: &'static str,
    summary: &'static str,
    method: &'static str,
    path: &'static str,
    permission: (PermissionType, &'static str),
    params: Vec<ParameterDefinition>,
    webhook: bool,
}

fn param(name: &str, ty: ParameterType, required: bool, description: &str) -> ParameterDefinition {
    ParameterDefinition {
        name: name.to_string(),
        parameter_type: ty,
        required,
        description: description.to_string(),
        default_value: None,
    }
}

fn tool(
    id: &'static str,
    name: &'static str,
    summary: &'static str,
    method: &'static str,
    path: &'static str,
    permission: (PermissionType, &'static str),
    params: Vec<ParameterDefinition>,
) -> ToolSpec {
    ToolSpec {
        id,
        name,
        summary,
        method,
        path,
        permission,
        params,
        webhook: false,
    }
}

/// 契约 §2 全量工具（21 个 + stripe webhook 入站 = 22）。路径锚 = `apps/app-api/src/main.rs`。
fn tool_specs() -> Vec<ToolSpec> {
    vec![
        // §2.1 购物车域
        tool(
            "ecc.cart.add",
            "添加购物车条目",
            "添加购物车条目（契约 §2.1）",
            "POST",
            "/api/v1/cart/items",
            (PermissionType::Write, "ecc.cart"),
            vec![
                param("subject", ParameterType::Object, true, "SubjectContext 调用主体上下文"),
                param("sku_id", ParameterType::String, true, "商品 SKU ID"),
                param("quantity", ParameterType::Number, true, "数量"),
                param("source_scene", ParameterType::String, false, "来源场景（可选）"),
            ],
        ),
        tool(
            "ecc.cart.preview",
            "生成结算预览",
            "生成结算预览并签发 settlement_token；下单前必经此步（契约 §2.1 铁律）",
            "POST",
            "/api/v1/cart/settlement-preview",
            (PermissionType::Execute, "ecc.cart"),
            vec![
                param("subject", ParameterType::Object, true, "SubjectContext 调用主体上下文"),
                param("item_selections", ParameterType::Array, true, "选中的购物车条目"),
                param("coupon_ids", ParameterType::Array, false, "优惠券 ID 列表（可选）"),
                param("address_id", ParameterType::String, false, "收货地址 ID（可选）"),
            ],
        ),
        // §2.2 订单域
        tool(
            "ecc.order.create",
            "创建订单",
            "凭 settlement_token 创建订单（契约 §2.2）",
            "POST",
            "/api/v1/orders",
            (PermissionType::Write, "ecc.order"),
            vec![
                param("subject", ParameterType::Object, true, "SubjectContext 调用主体上下文"),
                param("settlement_token", ParameterType::String, true, "结算预览签发的 token"),
                param("address_id", ParameterType::String, false, "收货地址 ID（可选）"),
                param("payment_method", ParameterType::String, true, "支付方式"),
                param("coupon_ids", ParameterType::Array, false, "优惠券 ID 列表（可选）"),
            ],
        ),
        tool(
            "ecc.merchant_settlement.generate",
            "生成商户结算",
            "按订单生成商户结算条目（契约 §2.2）",
            "POST",
            "/api/v1/orders/{order_id}/merchant-settlements",
            (PermissionType::Write, "ecc.merchant_settlement"),
            vec![
                param("subject", ParameterType::Object, true, "SubjectContext 调用主体上下文"),
                param("order_id", ParameterType::String, true, "订单 ID"),
            ],
        ),
        tool(
            "ecc.merchant_settlement.update_status",
            "更新商户结算状态",
            "更新商户结算条目状态（契约 §2.2）",
            "POST",
            "/api/v1/merchant-settlements/{entry_id}/status",
            (PermissionType::Write, "ecc.merchant_settlement"),
            vec![
                param("entry_id", ParameterType::String, true, "结算条目 ID"),
                param("status", ParameterType::String, true, "目标状态"),
            ],
        ),
        // §2.3 支付域
        tool(
            "ecc.payment.create",
            "发起支付",
            "发起支付，支持 wechat|alipay|stripe|paypal|apple_pay|google_pay|balance（契约 §2.3）",
            "POST",
            "/api/v1/payments",
            (PermissionType::Write, "ecc.payment"),
            vec![
                param("subject", ParameterType::Object, true, "SubjectContext 调用主体上下文"),
                param("order_id", ParameterType::String, true, "订单 ID"),
                param("pay_method", ParameterType::String, true, "支付方式"),
                param("amount", ParameterType::Number, true, "金额"),
                param("currency", ParameterType::String, true, "币种"),
                param("price_id", ParameterType::String, false, "价格 ID（可选）"),
            ],
        ),
        tool(
            "ecc.payment.refund",
            "发起退款",
            "发起退款（幂等键必填，契约 §2.3）",
            "POST",
            "/api/v1/payments/refunds",
            (PermissionType::Write, "ecc.payment"),
            vec![
                param("subject", ParameterType::Object, true, "SubjectContext 调用主体上下文"),
                param("order_id", ParameterType::String, true, "订单 ID"),
                param("amount", ParameterType::Number, true, "退款金额"),
                param("idempotency_key", ParameterType::String, true, "幂等键"),
            ],
        ),
        tool(
            "ecc.payment.callback",
            "支付渠道通用回调",
            "支付渠道通用回调（内部/非 Stripe；x-api-key 认证，契约 §2.3）",
            "POST",
            "/api/v1/payments/callback",
            (PermissionType::Execute, "ecc.payment"),
            vec![
                param("payment_id", ParameterType::String, true, "支付 ID"),
                param("order_id", ParameterType::String, true, "订单 ID"),
                param("channel", ParameterType::String, true, "支付渠道"),
                param("pay_status", ParameterType::String, true, "支付状态"),
                param("paid_amount", ParameterType::Number, true, "实付金额"),
                param("signature", ParameterType::String, true, "渠道签名"),
            ],
        ),
        ToolSpec {
            id: "ecc.stripe_webhook.ingest",
            name: "Stripe Webhook 入站",
            summary: "Stripe 入站事件验签后转化为内部事实写 outbox（契约 §2.3，公开路径走 stripe-signature 验签）",
            method: "POST",
            path: "/api/v1/payments/stripe/webhook",
            permission: (PermissionType::Execute, "ecc.payment"),
            params: vec![
                param("payload", ParameterType::Object, true, "Stripe 原始事件载荷"),
                param("stripe_signature", ParameterType::String, true, "stripe-signature 请求头"),
            ],
            webhook: true,
        },
        // §2.4 履约与物流域
        tool(
            "ecc.fulfillment.allocate",
            "分配履约单",
            "分配履约单（契约 §2.4）",
            "POST",
            "/api/v1/fulfillments/allocate",
            (PermissionType::Write, "ecc.fulfillment"),
            vec![
                param("subject", ParameterType::Object, true, "SubjectContext 调用主体上下文"),
                param("order_id", ParameterType::String, true, "订单 ID"),
                param("warehouse_id", ParameterType::String, false, "仓库 ID（可选）"),
                param("delivery_promise", ParameterType::String, false, "交付承诺（可选）"),
            ],
        ),
        tool(
            "ecc.shipment.create",
            "创建发货单",
            "创建发货单（契约 §2.4）",
            "POST",
            "/api/v1/shipments",
            (PermissionType::Write, "ecc.shipment"),
            vec![
                param("subject", ParameterType::Object, true, "SubjectContext 调用主体上下文"),
                param("fulfillment_id", ParameterType::String, true, "履约单 ID"),
                param("carrier", ParameterType::String, true, "承运商"),
                param("tracking_number", ParameterType::String, true, "运单号"),
            ],
        ),
        tool(
            "ecc.shipment.deliver",
            "确认交付",
            "确认发货单交付（契约 §2.4）",
            "POST",
            "/api/v1/shipments/{shipment_id}/delivery",
            (PermissionType::Write, "ecc.shipment"),
            vec![
                param("subject", ParameterType::Object, true, "SubjectContext 调用主体上下文"),
                param("shipment_id", ParameterType::String, true, "发货单 ID"),
            ],
        ),
        tool(
            "ecc.return.create",
            "创建退货单",
            "创建退货单（契约 §2.4）",
            "POST",
            "/api/v1/return-shipments",
            (PermissionType::Write, "ecc.return"),
            vec![
                param("subject", ParameterType::Object, true, "SubjectContext 调用主体上下文"),
                param("order_id", ParameterType::String, true, "订单 ID"),
            ],
        ),
        tool(
            "ecc.return.receive",
            "确认收到退货",
            "确认收到退货（契约 §2.4）",
            "POST",
            "/api/v1/return-shipments/{return_shipment_id}/received",
            (PermissionType::Write, "ecc.return"),
            vec![param(
                "return_shipment_id",
                ParameterType::String,
                true,
                "退货单 ID",
            )],
        ),
        // §2.5 委托授权与接管域
        tool(
            "ecc.delegation.grant",
            "创建委托授权",
            "人类授权 agent 代操作；服务端强校验 grantor 与已验真调用方一致（契约 §2.5 物权硬防）",
            "POST",
            "/api/v1/delegation-grants",
            (PermissionType::Write, "ecc.delegation"),
            vec![
                param("grantor_principal_id", ParameterType::String, true, "授权人 principal"),
                param("agent_principal_id", ParameterType::String, true, "受托 agent principal"),
                param("scope", ParameterType::Array, true, "授权 scope 列表"),
                param("budget_limit", ParameterType::Number, false, "预算上限（可选）"),
                param("expired_at", ParameterType::String, true, "过期时间"),
            ],
        ),
        tool(
            "ecc.takeover.create",
            "申请接管会话",
            "申请接管会话（subject 须含有效 grant_id，契约 §2.5）",
            "POST",
            "/api/v1/takeover-sessions",
            (PermissionType::Write, "ecc.takeover"),
            vec![
                param("subject", ParameterType::Object, true, "SubjectContext（含有效 grant_id）"),
                param("resource_id", ParameterType::String, true, "接管目标资源 ID"),
            ],
        ),
        // §2.6 售后与风控域
        tool(
            "ecc.after_sale.create",
            "创建售后单",
            "创建售后单（契约 §2.6）",
            "POST",
            "/api/v1/after-sales",
            (PermissionType::Write, "ecc.after_sale"),
            vec![
                param("subject", ParameterType::Object, true, "SubjectContext 调用主体上下文"),
                param("order_id", ParameterType::String, true, "订单 ID"),
            ],
        ),
        tool(
            "ecc.after_sale.resolve",
            "解决售后单",
            "解决售后单（契约 §2.6）",
            "POST",
            "/api/v1/after-sales/{case_id}/resolve",
            (PermissionType::Write, "ecc.after_sale"),
            vec![
                param("subject", ParameterType::Object, true, "SubjectContext 调用主体上下文"),
                param("case_id", ParameterType::String, true, "售后单 ID"),
            ],
        ),
        tool(
            "ecc.risk.create",
            "创建风控案件",
            "创建风控案件（契约 §2.6）",
            "POST",
            "/api/v1/risk-cases",
            (PermissionType::Write, "ecc.risk"),
            vec![
                param("subject", ParameterType::Object, true, "SubjectContext 调用主体上下文"),
                param("order_id", ParameterType::String, false, "关联订单 ID（可选）"),
            ],
        ),
        tool(
            "ecc.risk.review",
            "复核风控案件",
            "复核风控案件（契约 §2.6）",
            "POST",
            "/api/v1/risk-cases/{risk_case_id}/review",
            (PermissionType::Write, "ecc.risk"),
            vec![
                param("subject", ParameterType::Object, true, "SubjectContext 调用主体上下文"),
                param("risk_case_id", ParameterType::String, true, "风控案件 ID"),
            ],
        ),
        // §2.7 商品目录域
        tool(
            "ecc.catalog.create_spu",
            "创建商品 SPU",
            "创建商品 SPU（契约 §2.7）",
            "POST",
            "/api/v1/catalog/spu",
            (PermissionType::Write, "ecc.catalog"),
            vec![
                param("subject", ParameterType::Object, true, "SubjectContext 调用主体上下文"),
                param("merchant_id", ParameterType::String, true, "商户 ID"),
                param("category_id", ParameterType::String, true, "类目 ID"),
                param("title", ParameterType::String, true, "商品标题"),
                param("status", ParameterType::String, true, "上架状态"),
            ],
        ),
        // §2.8 运维工具
        tool(
            "ecc.outbox.requeue",
            "重新入队 outbox 死信",
            "重新入队 outbox 死信（运维工具，面向角色待定，契约 §2.8/§9.7）",
            "POST",
            "/api/v1/outbox/requeue",
            (PermissionType::Execute, "ecc.outbox"),
            vec![param(
                "entry_ids",
                ParameterType::Array,
                false,
                "待重投的死信条目 ID 列表（可选）",
            )],
        ),
    ]
}

// ── 资源声明（契约 §3）─────────────────────────────────────────────────────────

/// 一条资源声明（读绑定）。`extra_http` = 第二个 HTTP 绑定（如 WS 推流 / CSV 导出 / POST 查询面）。
struct ResourceSpec {
    id: &'static str,
    summary: &'static str,
    method: &'static str,
    path: &'static str,
    extra_http: Option<(&'static str, &'static str)>,
}

const fn res(
    id: &'static str,
    summary: &'static str,
    path: &'static str,
) -> ResourceSpec {
    ResourceSpec {
        id,
        summary,
        method: "GET",
        path,
        extra_http: None,
    }
}

/// 契约 §3 全量 19 个资源。
fn resource_specs() -> Vec<ResourceSpec> {
    vec![
        res("ecc.cart", "购物车条目（按 x-principal-id 过滤）", "/api/v1/cart/items"),
        res("ecc.order", "订单集合（按 executor_principal_id 过滤，当前 limit=20 无游标）", "/api/v1/orders"),
        res(
            "ecc.order.trade_aggregate",
            "完整订单+支付+履约+售后+风控聚合",
            "/api/v1/orders/{order_id}/trade-aggregate",
        ),
        res(
            "ecc.order.merchant_settlements",
            "订单商户结算列表",
            "/api/v1/orders/{order_id}/merchant-settlements",
        ),
        res("ecc.payment", "支付集合（按 principal_id 过滤）", "/api/v1/payments"),
        res("ecc.product_entitlement", "商品权益集合（按 x-principal-id 过滤）", "/api/v1/product-entitlements"),
        res("ecc.fulfillment", "履约单集合（按 principal 过滤）", "/api/v1/fulfillments"),
        res("ecc.shipment", "发货单集合（按 principal 过滤）", "/api/v1/shipments"),
        res("ecc.return", "退货单集合（按 principal 过滤）", "/api/v1/return-shipments"),
        res("ecc.catalog.spu", "商品 SPU 集合（按 last_operator_principal_id 过滤）", "/api/v1/catalog/spu"),
        ResourceSpec {
            id: "ecc.search",
            summary: "商品搜索建议与查询",
            method: "GET",
            path: "/api/v1/search/suggest",
            extra_http: Some(("POST", "/api/v1/search/query")),
        },
        // 契约 §3 中资源与 §2.5 工具同名 `ecc.delegation.grant`；registry id 唯一性约束下
        // 资源侧登记为 `.list` 后缀（语义不变 = 委托授权集合读面），见模块文档。
        res("ecc.delegation.grant.list", "委托授权集合（按 principal 过滤）", "/api/v1/delegation-grants"),
        res("ecc.takeover.session", "接管会话集合（按 principal 过滤）", "/api/v1/takeover-sessions"),
        res("ecc.after_sale", "售后单集合（按 principal 过滤）", "/api/v1/after-sales"),
        res("ecc.risk_case", "风控案件集合（按 principal 过滤）", "/api/v1/risk-cases"),
        ResourceSpec {
            id: "ecc.audit_log",
            summary: "审计日志集合 + CSV 导出",
            method: "GET",
            path: "/api/v1/audit-logs",
            extra_http: Some(("GET", "/api/v1/audit-logs/export.csv")),
        },
        ResourceSpec {
            id: "ecc.inbox",
            summary: "ECC 业务收件箱（风控/履约通知；非 Forge 协作 inbox）+ WebSocket 推流",
            method: "GET",
            path: "/api/v1/inbox",
            extra_http: Some(("GET", "/api/v1/ws/inbox")),
        },
        res("ecc.outbox.dead_letters", "outbox 死信集合（当前返回空列表占位）", "/api/v1/outbox/dead-letters"),
        ResourceSpec {
            id: "ecc.contract",
            summary: "ECC 产品元信息包 + OTA 端点 + agent 必填字段声明",
            method: "GET",
            path: "/api/v1/api-product-package",
            extra_http: Some(("GET", "/api/v1/ota/updates")),
        },
    ]
}

// ── 能力（policy capability）声明（契约 §5）───────────────────────────────────

/// `kernel-policy/src/capability.rs` 当前没有任何 `ecc.*` capability_id（已逐行核实，
/// 契约 §5/§9.1 也确认词表待与产品工程师对齐）。**不私造**：本象限暂为空，
/// kernel-policy 登记后在此回填并同步给各 ToolSpec 的 policy 字段。
fn policy_capability_specs() -> Vec<&'static str> {
    Vec::new()
}

// ── 事件声明（契约 §4）────────────────────────────────────────────────────────

/// 一条事件事实声明。事件码取 `EventType::code()`，编译期与 kernel-event-catalog 一致。
struct EventSpec {
    event_type: EventType,
    summary: &'static str,
}

/// 契约 §4 全量 5 个 ECC 相关事实事件（全部已在 kernel-event-catalog 登记）。
/// 注意：`EcommOrderCreated` / `EcommOrderPaid` / `EcommInboxCreated` 当前实现仍走
/// InMemoryOutboxStore 裸字符串未上主干（契约 §4 缺口），声明的是契约目标形态。
fn event_specs() -> Vec<EventSpec> {
    vec![
        EventSpec { event_type: EventType::EcommOrderCreated, summary: "订单创建成功" },
        EventSpec { event_type: EventType::EcommOrderPaid, summary: "支付完成订单流转至 paid" },
        EventSpec { event_type: EventType::EcommInboxCreated, summary: "ECC 内部消息写入" },
        EventSpec { event_type: EventType::PaymentReceived, summary: "支付到账（Stripe webhook / 通用回调）" },
        EventSpec { event_type: EventType::SubscriptionRenewed, summary: "订阅续期（Stripe invoice.paid 等）" },
    ]
}

// ── 公共入口 ─────────────────────────────────────────────────────────────────

pub struct EccCapabilities;

impl EccCapabilities {
    /// 将全部 22 个 ECC 工具注册进 `registry`（沿用 agentx 委托模式）。
    pub fn register(registry: &mut ToolRegistry) {
        for spec in tool_specs() {
            let signal = format!("{}: {} {}", ECC_DELEGATION_PREFIX, spec.method, spec.path);
            registry.register_tool(
                ToolDefinition {
                    tool_id: spec.id.to_string(),
                    name: spec.name.to_string(),
                    description: spec.summary.to_string(),
                    parameters: spec.params,
                    permissions: vec![Permission {
                        permission_type: spec.permission.0,
                        resource: spec.permission.1.to_string(),
                    }],
                },
                Arc::new(move |_args| Err(signal.clone())),
            );
        }
    }

    /// 工具象限：全部 tool_id。
    pub fn tool_ids() -> Vec<&'static str> {
        tool_specs().iter().map(|spec| spec.id).collect()
    }

    /// 资源象限：全部 resource_id。
    pub fn resource_ids() -> Vec<&'static str> {
        resource_specs().iter().map(|spec| spec.id).collect()
    }

    /// 能力象限：kernel-policy `ecc.*` 词表（当前为空，待登记后回填）。
    pub fn policy_capability_ids() -> Vec<&'static str> {
        policy_capability_specs()
    }

    /// 事件象限：canonical 事件码（来自 kernel-event-catalog，禁裸字符串）。
    pub fn event_codes() -> Vec<&'static str> {
        event_specs().iter().map(|spec| spec.event_type.code()).collect()
    }
}

// ── share registry pull 模型（CapabilityProvider）─────────────────────────────

/// share 活索引 pull 载入用 provider：四象限全量声明为 `CapabilityRecord`。
pub struct EccCapabilityProvider;

impl CapabilityProvider for EccCapabilityProvider {
    fn provider_id(&self) -> &str {
        ECC_PROVIDER_ID
    }

    fn declare(&self) -> Vec<CapabilityRecord> {
        let mut records = Vec::new();

        for spec in tool_specs() {
            let mut record = CapabilityRecord::new(
                spec.id,
                CapabilityKind::Tool,
                ECC_PROVIDER_ID,
                spec.summary,
            )
            .with_binding(Binding::Http {
                method: spec.method.to_string(),
                path: spec.path.to_string(),
            })
            .with_binding(Binding::Mcp { name: spec.id.to_string() })
            .with_delegation(ECC_PROVIDER_ID, format!("{} {}", spec.method, spec.path));
            if spec.webhook {
                // 入站 webhook 工具：额外声明 Webhook 绑定（Stripe → ECC 入站口）。
                record = record.with_binding(Binding::Webhook {
                    path: spec.path.to_string(),
                });
            }
            record.input_schema = Some(input_schema_from_params(&spec.params));
            records.push(record);
        }

        for spec in resource_specs() {
            let mut record = CapabilityRecord::new(
                spec.id,
                CapabilityKind::Resource,
                ECC_PROVIDER_ID,
                spec.summary,
            )
            .with_binding(Binding::Http {
                method: spec.method.to_string(),
                path: spec.path.to_string(),
            })
            .with_binding(Binding::Mcp { name: spec.id.to_string() })
            .with_delegation(ECC_PROVIDER_ID, format!("{} {}", spec.method, spec.path));
            if let Some((method, path)) = spec.extra_http {
                record = record.with_binding(Binding::Http {
                    method: method.to_string(),
                    path: path.to_string(),
                });
            }
            records.push(record);
        }

        // capability 象限当前为空（kernel-policy 无 ecc.* 词表，见 policy_capability_specs）。

        for spec in event_specs() {
            let code = spec.event_type.code();
            // registry 前缀防冒名规则要求 record.id 以 `ecc.` 打头；canonical 事件码
            // 原样嵌在 id 尾段与 summary 中，总线 topic 取 EventType::canonical_topic()。
            records.push(
                CapabilityRecord::new(
                    format!("ecc.event.{code}"),
                    CapabilityKind::Event,
                    ECC_PROVIDER_ID,
                    format!("{}（事件码 {code}）", spec.summary),
                )
                .with_binding(Binding::Bus {
                    topic: spec.event_type.canonical_topic().to_string(),
                }),
            );
        }

        records
    }
}

/// 把市场参数声明转成最小 JSON Schema（canonical schema 物理源仍是 ECC OpenAPI 自描述）。
fn input_schema_from_params(params: &[ParameterDefinition]) -> serde_json::Value {
    let mut properties = serde_json::Map::new();
    let mut required = Vec::new();
    for p in params {
        let ty = match p.parameter_type {
            ParameterType::String => "string",
            ParameterType::Number => "number",
            ParameterType::Boolean => "boolean",
            ParameterType::Object => "object",
            ParameterType::Array => "array",
        };
        properties.insert(
            p.name.clone(),
            serde_json::json!({"type": ty, "description": p.description}),
        );
        if p.required {
            required.push(serde_json::Value::String(p.name.clone()));
        }
    }
    serde_json::json!({"type": "object", "properties": properties, "required": required})
}

#[cfg(test)]
mod tests {
    use super::*;
    use capability_registry::CapabilityRegistry;

    #[test]
    fn ecc_capabilities_register_all_twenty_two_tools() {
        let mut registry = ToolRegistry::new();
        EccCapabilities::register(&mut registry);
        let ids = EccCapabilities::tool_ids();
        assert_eq!(ids.len(), 22, "契约 §2 = 21 工具 + stripe webhook 入站");
        for id in ids {
            assert!(registry.has_tool(id), "missing tool: {id}");
        }
    }

    #[test]
    fn ecc_handlers_return_delegated_signal() {
        let mut registry = ToolRegistry::new();
        EccCapabilities::register(&mut registry);
        for id in EccCapabilities::tool_ids() {
            let tool = registry.get_tool(id).expect("tool must be registered");
            let err = (tool.handler)(serde_json::json!({}))
                .expect_err("ecc handler must return Err delegation signal");
            assert!(
                err.starts_with(ECC_DELEGATION_PREFIX),
                "unexpected signal for {id}: {err}"
            );
        }
    }

    #[test]
    fn ecc_quadrant_counts_match_contract() {
        assert_eq!(EccCapabilities::tool_ids().len(), 22);
        assert_eq!(EccCapabilities::resource_ids().len(), 19, "契约 §3 = 19 个资源");
        assert_eq!(
            EccCapabilities::policy_capability_ids().len(),
            0,
            "kernel-policy 无 ecc.* 词表（契约 §9.1），登记后此断言同步更新"
        );
        assert_eq!(EccCapabilities::event_codes().len(), 5, "契约 §4 = 5 个事实事件");
    }

    #[test]
    fn ecc_ids_all_carry_provider_prefix() {
        for id in EccCapabilities::tool_ids() {
            assert!(id.starts_with("ecc."), "tool id 前缀错: {id}");
        }
        for id in EccCapabilities::resource_ids() {
            assert!(id.starts_with("ecc."), "resource id 前缀错: {id}");
        }
    }

    #[test]
    fn ecc_event_codes_all_exist_in_kernel_event_catalog() {
        let catalog: std::collections::BTreeSet<_> =
            EventType::all().iter().map(|ev| ev.code()).collect();
        for code in EccCapabilities::event_codes() {
            assert!(catalog.contains(code), "事件码不在 catalog: {code}");
        }
    }

    #[test]
    fn ecc_tool_definitions_have_required_fields() {
        let mut registry = ToolRegistry::new();
        EccCapabilities::register(&mut registry);
        for definition in registry.list_tools_metadata() {
            assert!(!definition.name.is_empty(), "{} 缺 name", definition.tool_id);
            assert!(!definition.description.is_empty(), "{} 缺 description", definition.tool_id);
            assert!(!definition.permissions.is_empty(), "{} 缺 permission", definition.tool_id);
        }
    }

    #[test]
    fn ecc_provider_loads_full_four_quadrants_into_registry() {
        let mut registry = CapabilityRegistry::new();
        let count = registry
            .load_provider(&EccCapabilityProvider)
            .expect("ecc provider 声明必须能整体入册（id 唯一 + 前缀合规）");
        assert_eq!(count, 22 + 19 + 0 + 5);
        assert_eq!(registry.by_kind(CapabilityKind::Tool).count(), 22);
        assert_eq!(registry.by_kind(CapabilityKind::Resource).count(), 19);
        assert_eq!(registry.by_kind(CapabilityKind::Capability).count(), 0);
        assert_eq!(registry.by_kind(CapabilityKind::Event).count(), 5);
        // 工具记录必填：委托指针 + 至少一个绑定 + 入参 schema。
        for record in registry.by_kind(CapabilityKind::Tool) {
            assert!(record.delegation.is_some(), "{} 缺 delegation", record.id);
            assert!(!record.bindings.is_empty(), "{} 缺 binding", record.id);
            assert!(record.input_schema.is_some(), "{} 缺 input_schema", record.id);
            assert!(!record.summary.is_empty(), "{} 缺 summary", record.id);
        }
        // 事件记录必带总线绑定；webhook 工具必带 Webhook 绑定。
        for record in registry.by_kind(CapabilityKind::Event) {
            assert!(
                record.bindings.iter().any(|b| matches!(b, Binding::Bus { .. })),
                "{} 缺 Bus binding",
                record.id
            );
        }
        let stripe = registry.get("ecc.stripe_webhook.ingest").expect("stripe webhook 工具必须入册");
        assert!(
            stripe.bindings.iter().any(|b| matches!(b, Binding::Webhook { .. })),
            "stripe webhook 工具缺 Webhook binding"
        );
    }
}
