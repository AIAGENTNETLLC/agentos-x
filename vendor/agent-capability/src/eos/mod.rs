//! EOS（企业OS）能力声明 — **市场描述 + 策略层，不执行真实 I/O**。
//!
//! # 架构说明
//!
//! 本模块（`agent-capability::eos`）是 EOS 能力的**能力市场展示与策略声明层**，
//! 契约权威 = `产品线/企业OS/代码/文档/EOS_能力接口契约.md`（2.0.0 · 2026-06-08 基线）。
//! 它绝对不能执行任何真实的 control-plane API 调用或持久化操作。
//!
//! **执行由 EOS 产品负责**：
//! - Customer EOS：`产品线/企业OS/代码/services/control-plane`（`control-plane-api`）
//! - Root EOS：`产品线/企业OS/代码/apps/root-control-plane-api`
//!
//! 所有工具 handler 均返回 `Err("DELEGATED_TO_EOS_API: <METHOD> <path>")` —— 这是结构性
//! 委托信号，不是错误。调用方收到后必须将请求转发到 EOS 对应 HTTP 绑定。
//!
//! # 四象限（契约 §1）
//!
//! - **工具 tool**：17 个（§2，含 Root EOS 三件）
//! - **资源 resource**：31 个（§3，Customer 25 + Root 6）
//! - **能力 capability**：4 个 `eos.*` capability_id（§5，词表权威 =
//!   `地基/代码/kernel-policy/src/capability.rs:95-98`）
//! - **事件 event**：13 个 EventType（§4）。事件码全部取自
//!   `kernel-event-catalog::EventType::code()`，编译期保证与目录一致，禁裸字符串。
//!
//! share 活索引按 pull 模型经 [`EosCapabilityProvider`]（`capability-registry::CapabilityProvider`）
//! 载入本模块声明（AX 对接要求①）。

use std::sync::Arc;

use capability_registry::{
    Binding, CapabilityKind, CapabilityProvider, CapabilityRecord,
};
use kernel_event_catalog::EventType;

use crate::{
    ParameterDefinition, ParameterType, Permission, PermissionType, ToolDefinition, ToolRegistry,
};

/// 委托信号前缀：handler 返回 `Err` 以此打头 = 「策略声明通过，去 EOS API 真执行」。
pub const EOS_DELEGATION_PREFIX: &str = "DELEGATED_TO_EOS_API";

/// share 市场内 EOS 的 provider 标识（CapabilityRecord.id 必须以 `eos.` 打头）。
pub const EOS_PROVIDER_ID: &str = "eos";

// ── 工具声明（单一事实源：同时生成 ToolRegistry 条目与 share CapabilityRecord）──

/// 一条工具声明。`policy` = kernel-policy capability_id；契约未落词表的写 None
/// （树根裁决/服务间 HMAC 这类无具体 capability_id 的也写 None）。
struct ToolSpec {
    id: &'static str,
    name: &'static str,
    summary: &'static str,
    policy: Option<&'static str>,
    method: &'static str,
    path: &'static str,
    permission: (PermissionType, &'static str),
    params: Vec<ParameterDefinition>,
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

/// 契约 §2 全量 17 个工具。路径锚 = control-plane `src/routes/*.rs` 与
/// root-control-plane-api `src/routes.rs`（grant/handoff 全路径已对照 `org.rs` 核实）。
fn tool_specs() -> Vec<ToolSpec> {
    vec![
        ToolSpec {
            id: "eos.org.create",
            name: "创建组织",
            summary: "创建组织（契约 §2.1）",
            policy: Some("eos.license.issue"),
            method: "POST",
            path: "/api/v1/organizations",
            permission: (PermissionType::Write, "eos.org"),
            params: vec![
                param("name", ParameterType::String, true, "组织名称"),
                param("description", ParameterType::String, false, "组织描述（可选）"),
                param("metadata", ParameterType::Object, false, "组织元数据（可选）"),
            ],
        },
        ToolSpec {
            id: "eos.org.member.add",
            name: "添加组织成员",
            summary: "添加组织成员，同事务写 outbox 发布 OrgMemberAdded（契约 §2.2）",
            policy: Some("im.organization.member.add"),
            method: "POST",
            path: "/api/v1/organizations/{organization_id}/members",
            permission: (PermissionType::Write, "eos.org.member"),
            params: vec![
                param("organization_id", ParameterType::String, true, "组织 ID"),
                param("principal_id", ParameterType::String, true, "成员 principal（human:<uuid>）"),
                param("role", ParameterType::String, true, "角色：member|admin|viewer|agent"),
                param("email", ParameterType::String, false, "成员邮箱（可选）"),
            ],
        },
        ToolSpec {
            id: "eos.credential.provision",
            name: "签发 AgentX 凭据",
            summary: "签发 AgentX 凭据；secret 仅签发时一次性返回明文（契约 §2.3）",
            policy: Some("eos.license.issue"),
            method: "POST",
            path: "/api/v1/organizations/{organization_id}/agent-credentials",
            permission: (PermissionType::Write, "eos.credential"),
            params: vec![
                param("organization_id", ParameterType::String, true, "组织 ID"),
                param("agent_id", ParameterType::String, true, "agent principal（agent:<uuid>）"),
                param("label", ParameterType::String, true, "凭据标签"),
            ],
        },
        ToolSpec {
            id: "eos.credential.rotate",
            name: "轮换 AgentX 凭据",
            summary: "轮换 AgentX 凭据，返回新一次性明文（契约 §2.4）",
            policy: Some("eos.license.issue"),
            method: "POST",
            path: "/api/v1/organizations/{organization_id}/agent-credentials/{credential_id}/rotate",
            permission: (PermissionType::Write, "eos.credential"),
            params: vec![
                param("organization_id", ParameterType::String, true, "组织 ID"),
                param("credential_id", ParameterType::String, true, "凭据 ID"),
            ],
        },
        ToolSpec {
            id: "eos.credential.revoke",
            name: "吊销 AgentX 凭据",
            summary: "吊销 AgentX 凭据（契约 §2.5）",
            policy: Some("eos.license.revoke"),
            method: "POST",
            path: "/api/v1/organizations/{organization_id}/agent-credentials/{credential_id}/revoke",
            permission: (PermissionType::Write, "eos.credential"),
            params: vec![
                param("organization_id", ParameterType::String, true, "组织 ID"),
                param("credential_id", ParameterType::String, true, "凭据 ID"),
                param("reason", ParameterType::String, false, "吊销原因（可选）"),
            ],
        },
        ToolSpec {
            id: "eos.controlled_secret.create",
            name: "创建受控 Secret",
            summary: "创建受控 Secret，value 一次性提交不可回读（契约 §2.6）",
            policy: Some("eos.license.issue"),
            method: "POST",
            path: "/api/v1/organizations/{organization_id}/controlled-secrets",
            permission: (PermissionType::Write, "eos.controlled_secret"),
            params: vec![
                param("organization_id", ParameterType::String, true, "组织 ID"),
                param("label", ParameterType::String, true, "Secret 标签"),
                param("value_once", ParameterType::String, true, "Secret 明文（一次性提交）"),
            ],
        },
        ToolSpec {
            id: "eos.controlled_secret.rotate",
            name: "轮换受控 Secret",
            summary: "轮换受控 Secret（契约 §2.6）",
            policy: Some("eos.license.issue"),
            method: "POST",
            path: "/api/v1/organizations/{organization_id}/controlled-secrets/{secret_id}/rotate",
            permission: (PermissionType::Write, "eos.controlled_secret"),
            params: vec![
                param("organization_id", ParameterType::String, true, "组织 ID"),
                param("secret_id", ParameterType::String, true, "Secret ID"),
            ],
        },
        ToolSpec {
            id: "eos.controlled_secret.revoke",
            name: "吊销受控 Secret",
            summary: "吊销受控 Secret（契约 §2.6）",
            policy: Some("eos.license.revoke"),
            method: "POST",
            path: "/api/v1/organizations/{organization_id}/controlled-secrets/{secret_id}/revoke",
            permission: (PermissionType::Write, "eos.controlled_secret"),
            params: vec![
                param("organization_id", ParameterType::String, true, "组织 ID"),
                param("secret_id", ParameterType::String, true, "Secret ID"),
            ],
        },
        ToolSpec {
            id: "eos.controlled_secret.grant_agentx",
            name: "受控 Secret 授权 AgentX",
            // 契约 §9.4：grant/handoff 对应 capability_id 待入 kernel-policy 词表，暂 None。
            summary: "将受控 Secret 授权给 AgentX 使用（契约 §2.6 变体）",
            policy: None,
            method: "POST",
            path: "/api/v1/organizations/{organization_id}/controlled-secrets/{secret_id}/grants/agentx",
            permission: (PermissionType::Write, "eos.controlled_secret"),
            params: vec![
                param("organization_id", ParameterType::String, true, "组织 ID"),
                param("secret_id", ParameterType::String, true, "Secret ID"),
            ],
        },
        ToolSpec {
            id: "eos.controlled_secret.handoff_agentx",
            name: "受控 Secret 交接 AgentX",
            // 契约 §9.4：同上，capability_id 待入词表。
            summary: "将受控 Secret 交接给 AgentX（契约 §2.6 变体）",
            policy: None,
            method: "POST",
            path: "/api/v1/organizations/{organization_id}/controlled-secrets/{secret_id}/handoff/agentx",
            permission: (PermissionType::Write, "eos.controlled_secret"),
            params: vec![
                param("organization_id", ParameterType::String, true, "组织 ID"),
                param("secret_id", ParameterType::String, true, "Secret ID"),
            ],
        },
        ToolSpec {
            id: "eos.fleet.command.create",
            name: "下发 Fleet 命令",
            summary: "下发 Fleet 命令，可发布 CommandDispatched 事实（契约 §2.7）",
            policy: Some("eos.deployment.authorize"),
            method: "POST",
            path: "/api/v1/fleet/commands",
            permission: (PermissionType::Execute, "eos.fleet.command"),
            params: vec![
                param("fleet_id", ParameterType::String, false, "目标 fleet ID（可选）"),
                param("target_agent_ids", ParameterType::Array, false, "目标 agent ID 列表（可选）"),
                param("command_type", ParameterType::String, true, "命令类型"),
                param("payload", ParameterType::Object, true, "命令载荷"),
                param("idempotency_key", ParameterType::String, false, "幂等键（可选）"),
            ],
        },
        ToolSpec {
            id: "eos.approval.action.submit",
            name: "提交审批动作",
            // 契约 §2.8：由树根授权（写操作），无具体 capability_id。
            summary: "提交审批动作 approve|reject|transfer（契约 §2.8）",
            policy: None,
            method: "POST",
            path: "/api/v1/approvals/{approval_id}/actions",
            permission: (PermissionType::Write, "eos.approval"),
            params: vec![
                param("approval_id", ParameterType::String, true, "审批 ID"),
                param("decision", ParameterType::String, true, "决定：approve|reject|transfer"),
                param("comment", ParameterType::String, false, "评论（可选）"),
                param("actor_principal_id", ParameterType::String, true, "操作者 principal"),
            ],
        },
        ToolSpec {
            id: "eos.authorize",
            name: "向树根请求 capability 裁决",
            // 契约 §2.9：所有 principal 可调；裁决唯一来源 = 树根 RootAuthorizer，503 fail-closed。
            summary: "向树根请求 capability 裁决，EOS 不本地做 RBAC（契约 §2.9）",
            policy: None,
            method: "POST",
            path: "/api/v1/principals/{principal_id}/authorize",
            permission: (PermissionType::Execute, "eos.authorize"),
            params: vec![
                param("principal_id", ParameterType::String, true, "请求裁决的 principal"),
                param("capability_id", ParameterType::String, true, "待裁决的 capability_id"),
                param("target_resource", ParameterType::String, true, "目标资源（org:<uuid>/agent:<uuid> 等）"),
                param("scope", ParameterType::Array, true, "请求 scope 列表"),
                param("context", ParameterType::Object, false, "裁决上下文（可选）"),
            ],
        },
        ToolSpec {
            id: "eos.agent_principal.decommission",
            name: "下线 Agent Principal",
            // 契约 §2.10：Admin+，无具体 capability_id。
            summary: "下线 Agent Principal（WP6，契约 §2.10）",
            policy: None,
            method: "POST",
            path: "/api/v1/agent-principals/{principal_id}/decommission",
            permission: (PermissionType::Write, "eos.agent_principal"),
            params: vec![param(
                "agent_principal_id",
                ParameterType::String,
                true,
                "待下线的 agent principal",
            )],
        },
        ToolSpec {
            id: "eos.root.activation.issue",
            name: "Root：签发客户激活令牌",
            // 调用面 = Root EOS 服务间 HMAC；§5 词表对应 eos.activation.token.issue。
            summary: "Root EOS 签发客户激活令牌，发布 EntitlementActivated（契约 §2.11）",
            policy: Some("eos.activation.token.issue"),
            method: "POST",
            path: "/api/v1/root-commercial/customer-activation-tokens",
            permission: (PermissionType::Write, "eos.root.activation"),
            params: vec![
                param("target_id", ParameterType::String, true, "激活目标 ID"),
                param("scope", ParameterType::Array, true, "授权 scope 列表"),
                param("ttl_seconds", ParameterType::Number, true, "令牌有效期（秒）"),
                param("organization_id", ParameterType::String, true, "组织 ID"),
                param("recorded_by", ParameterType::String, true, "签发记录人"),
            ],
        },
        ToolSpec {
            id: "eos.root.deployment.authorize",
            name: "Root：签发部署授权",
            summary: "Root EOS 签发部署授权，发布 DeploymentAuthorized（契约 §2.12）",
            policy: Some("eos.deployment.authorize"),
            method: "POST",
            path: "/api/v1/root-commercial/deployment-authorizations",
            permission: (PermissionType::Write, "eos.root.deployment"),
            params: vec![
                param("organization_id", ParameterType::String, true, "组织 ID"),
                param("deployment_target_id", ParameterType::String, true, "部署目标 ID"),
                param("scope", ParameterType::Array, true, "授权 scope 列表"),
                param("ttl_seconds", ParameterType::Number, false, "有效期（秒，可选）"),
            ],
        },
        ToolSpec {
            id: "eos.root.instance.activate",
            name: "Root：激活客户实例",
            // 契约 §2.13：Root EOS 服务间 HMAC，无 capability_id。
            summary: "Root EOS 激活客户实例，发布 CustomerInstanceActivated（契约 §2.13）",
            policy: None,
            method: "POST",
            path: "/api/v1/root-commercial/activation-sessions/activate",
            permission: (PermissionType::Write, "eos.root.instance"),
            params: vec![
                param("organization_id", ParameterType::String, true, "组织 ID"),
                param("deployment_id", ParameterType::String, true, "部署 ID"),
                param("activation_token", ParameterType::String, true, "激活令牌"),
                param("health", ParameterType::Object, true, "实例健康信息"),
                param("version", ParameterType::String, true, "实例版本"),
                param("recorded_by", ParameterType::String, true, "激活记录人"),
            ],
        },
    ]
}

// ── 资源声明（契约 §3）─────────────────────────────────────────────────────────

/// 一条资源声明（读绑定）。`extra_http` = 第二个 HTTP 绑定（如 WS / 导出面）。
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

/// 契约 §3 全量 31 个资源（Customer EOS 25 + Root EOS 6）。
fn resource_specs() -> Vec<ResourceSpec> {
    vec![
        // Customer EOS 资源
        res("eos.org", "组织集合与详情（list / get status / policy）", "/api/v1/organizations"),
        res("eos.org.certification", "组织认证状态", "/api/v1/organizations/{organization_id}/certification"),
        res("eos.org.policy", "组织策略详情", "/api/v1/organizations/{organization_id}/policy"),
        ResourceSpec {
            id: "eos.org.member",
            summary: "组织成员列表/导出",
            method: "GET",
            path: "/api/v1/organizations/{organization_id}/members",
            extra_http: Some(("GET", "/api/v1/organizations/{organization_id}/members/export")),
        },
        res("eos.fleet", "Fleet 列表与详情", "/api/v1/fleets"),
        res("eos.fleet.agent", "Fleet 内 agent 列表", "/api/v1/fleets/{fleet_id}/agents"),
        res("eos.credential", "凭据列表（无明文 secret）", "/api/v1/organizations/{organization_id}/agent-credentials"),
        res(
            "eos.controlled_secret.usage_ledger",
            "受控 Secret 使用账本",
            "/api/v1/organizations/{organization_id}/controlled-secrets/{secret_id}/usage-ledger",
        ),
        res("eos.runtime.agent", "Runtime agent 列表/详情/自身", "/api/v1/runtime/agents"),
        res("eos.deployment", "部署实例列表/详情/rehearsal", "/api/v1/deployments/instances"),
        res("eos.fleet.command", "Fleet 命令列表", "/api/v1/fleet/commands"),
        res("eos.fleet.command.receipt", "Fleet 命令回执", "/api/v1/fleet/commands/{command_id}/receipts"),
        res(
            "eos.runtime.agent.command",
            "Agent 可执行命令列表（agent 轮询用）",
            "/api/v1/runtime/agents/{agent_id}/commands",
        ),
        res("eos.approval", "审批记录/步骤/时间线/证据", "/api/v1/approvals"),
        res("eos.approval_template", "审批模板目录", "/api/v1/approval-templates"),
        res("eos.audit.log", "审计日志/统计/合规导出", "/api/v1/audit/logs"),
        res("eos.compliance.report", "合规报告", "/api/v1/compliance/report"),
        res("eos.risk_alert", "风险告警列表", "/api/v1/risk-alerts"),
        res("eos.app_permission", "应用权限矩阵/目录", "/api/v1/app-permissions"),
        res("eos.permission_denial", "权限拒绝记录流", "/api/v1/permission-denials"),
        res(
            "eos.principal.roles_capabilities",
            "Principal 角色与 capability",
            "/api/v1/principals/{principal_id}/roles/capabilities",
        ),
        res("eos.ota_update", "OTA 更新信息", "/api/v1/ota/updates"),
        res("eos.runtime_console", "Runtime 控制台摘要", "/api/v1/runtime-console"),
        res("eos.events.realtime", "实时事件推送（WebSocket 流）", "/ws/events"),
        res("eos.openapi", "OpenAPI 自描述（公开）", "/api-doc/openapi.json"),
        // Root EOS 资源（仅内部服务）
        res("eos.root.commercial.facts", "商业事实快照（account 维度）", "/api/v1/root-commercial/facts"),
        res("eos.root.commercial.read_model", "商业读模型（account 维度）", "/api/v1/root-commercial/read-model"),
        res(
            "eos.root.commercial.download_authorization",
            "下载授权决策（IM 下载 preflight）",
            "/api/v1/root-commercial/download-authorization",
        ),
        res("eos.root.commercial.audit_evidence", "根商业审计证据", "/api/v1/root-commercial/audit-evidence"),
        res(
            "eos.root.relay.command",
            "Relay 命令（客户实例拉取）",
            "/api/v1/root-relay/customer-instances/{instance_id}/commands",
        ),
        res("eos.root.jwks", "AGIN 公钥 JWKS（公开）", "/.well-known/agent-id-jwks.json"),
    ]
}

// ── 能力（policy capability）声明（契约 §5）───────────────────────────────────

/// 词表权威 = `地基/代码/kernel-policy/src/capability.rs:95-98`，4 条 `eos.*`。
/// 风险级随声明带出（仅展示；裁决在树根）。
struct PolicyCapabilitySpec {
    id: &'static str,
    summary: &'static str,
}

fn policy_capability_specs() -> Vec<PolicyCapabilitySpec> {
    vec![
        PolicyCapabilitySpec {
            id: "eos.license.issue",
            summary: "签发/激活许可、凭据、组织创建（Critical，Admin+）",
        },
        PolicyCapabilitySpec {
            id: "eos.license.revoke",
            summary: "吊销许可、凭据（Critical，Admin+）",
        },
        PolicyCapabilitySpec {
            id: "eos.deployment.authorize",
            summary: "签发部署授权、下发 Fleet 命令（High，Agent/Member+）",
        },
        PolicyCapabilitySpec {
            id: "eos.activation.token.issue",
            summary: "签发客户激活令牌（High，Agent/Member+）",
        },
    ]
}

// ── 事件声明（契约 §4）────────────────────────────────────────────────────────

/// 一条事件事实声明。事件码取 `EventType::code()`，编译期与 kernel-event-catalog 一致。
struct EventSpec {
    event_type: EventType,
    summary: &'static str,
}

/// 契约 §4 全量 13 个 EOS 相关事实事件（全部已在 kernel-event-catalog 登记）。
fn event_specs() -> Vec<EventSpec> {
    vec![
        EventSpec { event_type: EventType::EntitlementActivated, summary: "客户权益激活（Root 签发后）" },
        EventSpec { event_type: EventType::EntitlementRevoked, summary: "客户权益吊销" },
        EventSpec { event_type: EventType::DeploymentAuthorized, summary: "部署授权签发" },
        EventSpec { event_type: EventType::CustomerInstanceActivated, summary: "客户实例激活" },
        EventSpec { event_type: EventType::CustomerInstanceHeartbeat, summary: "客户实例心跳（定期）" },
        EventSpec { event_type: EventType::DeploymentPlanCreated, summary: "部署计划创建" },
        EventSpec { event_type: EventType::DeploymentNodePhaseChanged, summary: "部署节点阶段变更" },
        EventSpec { event_type: EventType::DeploymentRollbackCompleted, summary: "部署回滚完成" },
        EventSpec { event_type: EventType::FleetNodeHealthReported, summary: "Fleet 节点健康上报" },
        EventSpec { event_type: EventType::CommandDispatched, summary: "Fleet 命令下发（AtMostOnce）" },
        EventSpec { event_type: EventType::AuditEvidenceCreated, summary: "审计证据写入" },
        EventSpec { event_type: EventType::OrgMemberAdded, summary: "组织成员加入" },
        EventSpec { event_type: EventType::OrgMemberRemoved, summary: "组织成员移除" },
    ]
}

// ── 公共入口 ─────────────────────────────────────────────────────────────────

pub struct EosCapabilities;

impl EosCapabilities {
    /// 将全部 17 个 EOS 工具注册进 `registry`（沿用 agentx 委托模式）。
    pub fn register(registry: &mut ToolRegistry) {
        for spec in tool_specs() {
            let signal = format!("{}: {} {}", EOS_DELEGATION_PREFIX, spec.method, spec.path);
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

    /// 能力象限：kernel-policy `eos.*` capability_id 词表。
    pub fn policy_capability_ids() -> Vec<&'static str> {
        policy_capability_specs().iter().map(|spec| spec.id).collect()
    }

    /// 事件象限：canonical 事件码（来自 kernel-event-catalog，禁裸字符串）。
    pub fn event_codes() -> Vec<&'static str> {
        event_specs().iter().map(|spec| spec.event_type.code()).collect()
    }
}

// ── share registry pull 模型（CapabilityProvider）─────────────────────────────

/// share 活索引 pull 载入用 provider：四象限全量声明为 `CapabilityRecord`。
pub struct EosCapabilityProvider;

impl CapabilityProvider for EosCapabilityProvider {
    fn provider_id(&self) -> &str {
        EOS_PROVIDER_ID
    }

    fn declare(&self) -> Vec<CapabilityRecord> {
        let mut records = Vec::new();

        for spec in tool_specs() {
            let mut record = CapabilityRecord::new(
                spec.id,
                CapabilityKind::Tool,
                EOS_PROVIDER_ID,
                spec.summary,
            )
            .with_binding(Binding::Http {
                method: spec.method.to_string(),
                path: spec.path.to_string(),
            })
            .with_binding(Binding::Mcp { name: spec.id.to_string() })
            .with_delegation(EOS_PROVIDER_ID, format!("{} {}", spec.method, spec.path));
            if let Some(policy) = spec.policy {
                record = record.with_policy(policy);
            }
            record.input_schema = Some(input_schema_from_params(&spec.params));
            records.push(record);
        }

        for spec in resource_specs() {
            let mut record = CapabilityRecord::new(
                spec.id,
                CapabilityKind::Resource,
                EOS_PROVIDER_ID,
                spec.summary,
            )
            .with_binding(Binding::Http {
                method: spec.method.to_string(),
                path: spec.path.to_string(),
            })
            .with_binding(Binding::Mcp { name: spec.id.to_string() })
            .with_delegation(EOS_PROVIDER_ID, format!("{} {}", spec.method, spec.path));
            if let Some((method, path)) = spec.extra_http {
                record = record.with_binding(Binding::Http {
                    method: method.to_string(),
                    path: path.to_string(),
                });
            }
            records.push(record);
        }

        for spec in policy_capability_specs() {
            records.push(CapabilityRecord::new(
                spec.id,
                CapabilityKind::Capability,
                EOS_PROVIDER_ID,
                spec.summary,
            ));
        }

        for spec in event_specs() {
            let code = spec.event_type.code();
            // registry 前缀防冒名规则要求 record.id 以 `eos.` 打头；canonical 事件码
            // 原样嵌在 id 尾段与 summary 中，总线 topic 取 EventType::canonical_topic()。
            records.push(
                CapabilityRecord::new(
                    format!("eos.event.{code}"),
                    CapabilityKind::Event,
                    EOS_PROVIDER_ID,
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

/// 把市场参数声明转成最小 JSON Schema（canonical schema 物理源仍是产品 OpenAPI 自描述）。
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
    fn eos_capabilities_register_all_seventeen_tools() {
        let mut registry = ToolRegistry::new();
        EosCapabilities::register(&mut registry);
        let ids = EosCapabilities::tool_ids();
        assert_eq!(ids.len(), 17, "契约 §2 = 17 个工具");
        for id in ids {
            assert!(registry.has_tool(id), "missing tool: {id}");
        }
    }

    #[test]
    fn eos_handlers_return_delegated_signal() {
        let mut registry = ToolRegistry::new();
        EosCapabilities::register(&mut registry);
        for id in EosCapabilities::tool_ids() {
            let tool = registry.get_tool(id).expect("tool must be registered");
            let err = (tool.handler)(serde_json::json!({}))
                .expect_err("eos handler must return Err delegation signal");
            assert!(
                err.starts_with(EOS_DELEGATION_PREFIX),
                "unexpected signal for {id}: {err}"
            );
        }
    }

    #[test]
    fn eos_quadrant_counts_match_contract() {
        assert_eq!(EosCapabilities::tool_ids().len(), 17);
        assert_eq!(EosCapabilities::resource_ids().len(), 31, "契约 §3 = 25 Customer + 6 Root");
        assert_eq!(EosCapabilities::policy_capability_ids().len(), 4, "kernel-policy eos.* 词表 = 4");
        assert_eq!(EosCapabilities::event_codes().len(), 13, "契约 §4 = 13 个事实事件");
    }

    #[test]
    fn eos_ids_all_carry_provider_prefix() {
        for id in EosCapabilities::tool_ids() {
            assert!(id.starts_with("eos."), "tool id 前缀错: {id}");
        }
        for id in EosCapabilities::resource_ids() {
            assert!(id.starts_with("eos."), "resource id 前缀错: {id}");
        }
        for id in EosCapabilities::policy_capability_ids() {
            assert!(id.starts_with("eos."), "capability id 前缀错: {id}");
        }
    }

    #[test]
    fn eos_event_codes_all_exist_in_kernel_event_catalog() {
        let catalog: std::collections::BTreeSet<_> =
            EventType::all().iter().map(|ev| ev.code()).collect();
        for code in EosCapabilities::event_codes() {
            assert!(catalog.contains(code), "事件码不在 catalog: {code}");
        }
    }

    #[test]
    fn eos_tool_definitions_have_required_fields() {
        let mut registry = ToolRegistry::new();
        EosCapabilities::register(&mut registry);
        for definition in registry.list_tools_metadata() {
            assert!(!definition.name.is_empty(), "{} 缺 name", definition.tool_id);
            assert!(!definition.description.is_empty(), "{} 缺 description", definition.tool_id);
            assert!(!definition.permissions.is_empty(), "{} 缺 permission", definition.tool_id);
        }
    }

    #[test]
    fn eos_provider_loads_full_four_quadrants_into_registry() {
        let mut registry = CapabilityRegistry::new();
        let count = registry
            .load_provider(&EosCapabilityProvider)
            .expect("eos provider 声明必须能整体入册（id 唯一 + 前缀合规）");
        assert_eq!(count, 17 + 31 + 4 + 13);
        assert_eq!(registry.by_kind(CapabilityKind::Tool).count(), 17);
        assert_eq!(registry.by_kind(CapabilityKind::Resource).count(), 31);
        assert_eq!(registry.by_kind(CapabilityKind::Capability).count(), 4);
        assert_eq!(registry.by_kind(CapabilityKind::Event).count(), 13);
        // 工具记录必填：委托指针 + 至少一个绑定 + 入参 schema。
        for record in registry.by_kind(CapabilityKind::Tool) {
            assert!(record.delegation.is_some(), "{} 缺 delegation", record.id);
            assert!(!record.bindings.is_empty(), "{} 缺 binding", record.id);
            assert!(record.input_schema.is_some(), "{} 缺 input_schema", record.id);
            assert!(!record.summary.is_empty(), "{} 缺 summary", record.id);
        }
        // 事件记录必带总线绑定。
        for record in registry.by_kind(CapabilityKind::Event) {
            assert!(
                record.bindings.iter().any(|b| matches!(b, Binding::Bus { .. })),
                "{} 缺 Bus binding",
                record.id
            );
        }
    }
}
