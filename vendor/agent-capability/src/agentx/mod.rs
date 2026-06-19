//! AgentX 配套服务能力声明 — **市场描述 + 策略层，不执行真实 I/O**。
//!
//! # 架构说明
//!
//! 本模块（`agent-capability::agentx`）是 AgentX 配套服务能力的**能力市场展示与策略声明层**。
//! 它绝对不能执行任何真实的 agentx-api 调用或持久化操作。
//!
//! **执行由 agentx-api 产品负责**：
//! - 注册/心跳/run: `产品线/AGENT X/代码/apps/agentx-api`
//!
//! 所有 7 个工具的 handler 均返回 `Err("DELEGATED_TO_AGENTX_API: ...")` —— 这是结构性委托信号，
//! 不是错误。调用方收到后必须将请求转发到 agentx-api 对应端点。
//!
//! # 七个能力
//!
//! | 工具 ID                           | 所需能力                            |
//! |-----------------------------------|-------------------------------------|
//! | `agentx.runtime.register`         | `agentx.fleet.deployment.install`   |
//! | `agentx.runtime.heartbeat`        | `agentx.runtime.diagnose`           |
//! | `agentx.agent.create`             | `agentx.fleet.deployment.install`   |
//! | `agentx.agent.bind`               | `agentx.fleet.deployment.install`   |
//! | `agentx.agent.test_run`           | `agentx.conversation.run`           |
//! | `agentx.run.create`               | `agentx.conversation.run`           |
//! | `agentx.runtime.evidence.record`  | `agentx.runtime.config_update`      |

pub mod agent_bind;
pub mod agent_create;
pub mod agent_test_run;
pub mod run_create;
pub mod runtime_evidence_record;
pub mod runtime_heartbeat;
pub mod runtime_register;

use std::sync::Arc;

use crate::{ParameterDefinition, ParameterType, Permission, PermissionType, ToolDefinition, ToolRegistry};

pub struct AgentxCapabilities;

impl AgentxCapabilities {
    /// 将全部 7 个 AgentX 能力注册进 `registry`。
    pub fn register(registry: &mut ToolRegistry) {
        register_runtime_register(registry);
        register_runtime_heartbeat(registry);
        register_agent_create(registry);
        register_agent_bind(registry);
        register_agent_test_run(registry);
        register_run_create(registry);
        register_runtime_evidence_record(registry);
    }

    pub fn capability_ids() -> [&'static str; 7] {
        [
            "agentx.runtime.register",
            "agentx.runtime.heartbeat",
            "agentx.agent.create",
            "agentx.agent.bind",
            "agentx.agent.test_run",
            "agentx.run.create",
            "agentx.runtime.evidence.record",
        ]
    }
}

// ── 注册辅助函数 ──────────────────────────────────────────────────────────────

fn register_runtime_register(registry: &mut ToolRegistry) {
    registry.register_tool(
        ToolDefinition {
            tool_id: "agentx.runtime.register".to_string(),
            name: "注册 AgentX 运行时".to_string(),
            description: "将部署在客户设备上的 AgentX 运行时注册到配套服务后端。需要 agentx.fleet.deployment.install 能力。".to_string(),
            parameters: vec![
                param("organization_id", ParameterType::String, true, "组织 ID"),
                param("runtime_id", ParameterType::String, true, "运行时唯一标识"),
                param("agent_package_version", ParameterType::String, true, "agent 包版本号"),
                param("platform", ParameterType::String, true, "运行平台（如 linux-x86_64）"),
                param("host_metadata", ParameterType::Object, false, "宿主机元数据（可选）"),
            ],
            permissions: vec![Permission {
                permission_type: PermissionType::Write,
                resource: "agentx.runtime".to_string(),
            }],
        },
        Arc::new(|_args| {
            Err("DELEGATED_TO_AGENTX_API: POST /api/v1/agentx/runtimes".to_string())
        }),
    );
}

fn register_runtime_heartbeat(registry: &mut ToolRegistry) {
    registry.register_tool(
        ToolDefinition {
            tool_id: "agentx.runtime.heartbeat".to_string(),
            name: "运行时心跳上报".to_string(),
            description: "向配套服务后端上报运行时存活状态与指标。需要 agentx.runtime.diagnose 能力。".to_string(),
            parameters: vec![
                param("organization_id", ParameterType::String, true, "组织 ID"),
                param("runtime_id", ParameterType::String, true, "运行时唯一标识"),
                param("runtime_version", ParameterType::String, true, "当前 agent 包版本"),
                param("status", ParameterType::String, false, "运行状态（默认 active）"),
                param("metrics", ParameterType::Object, false, "运行指标（可选）"),
            ],
            permissions: vec![Permission {
                permission_type: PermissionType::Write,
                resource: "agentx.runtime.heartbeat".to_string(),
            }],
        },
        Arc::new(|_args| {
            Err("DELEGATED_TO_AGENTX_API: POST /api/v1/agentx/runtimes/{runtime_id}/heartbeat".to_string())
        }),
    );
}

fn register_agent_create(registry: &mut ToolRegistry) {
    registry.register_tool(
        ToolDefinition {
            tool_id: "agentx.agent.create".to_string(),
            name: "创建 AgentX agent".to_string(),
            description: "在组织内基于模板创建 AgentX agent 实例。需要 agentx.fleet.deployment.install 能力。".to_string(),
            parameters: vec![
                param("organization_id", ParameterType::String, true, "组织 ID"),
                param("template_id", ParameterType::String, true, "agent 模板 ID"),
                param("agent_name", ParameterType::String, false, "agent 名称（可选）"),
                param("config_overrides", ParameterType::Object, false, "配置覆盖项（可选）"),
            ],
            permissions: vec![Permission {
                permission_type: PermissionType::Write,
                resource: "agentx.agent".to_string(),
            }],
        },
        Arc::new(|_args| {
            Err("DELEGATED_TO_AGENTX_API: POST /api/v1/agentx/agents".to_string())
        }),
    );
}

fn register_agent_bind(registry: &mut ToolRegistry) {
    registry.register_tool(
        ToolDefinition {
            tool_id: "agentx.agent.bind".to_string(),
            name: "绑定 agent 到运行时".to_string(),
            description: "将 agent 实例绑定到指定运行时节点。需要 agentx.fleet.deployment.install 能力。".to_string(),
            parameters: vec![
                param("organization_id", ParameterType::String, true, "组织 ID"),
                param("agent_id", ParameterType::String, true, "agent 实例 ID"),
                param("runtime_id", ParameterType::String, true, "目标运行时 ID"),
            ],
            permissions: vec![Permission {
                permission_type: PermissionType::Write,
                resource: "agentx.agent.bind".to_string(),
            }],
        },
        Arc::new(|_args| {
            Err("DELEGATED_TO_AGENTX_API: POST /api/v1/agentx/agents/{agent_id}/bind".to_string())
        }),
    );
}

fn register_agent_test_run(registry: &mut ToolRegistry) {
    registry.register_tool(
        ToolDefinition {
            tool_id: "agentx.agent.test_run".to_string(),
            name: "agent 测试运行".to_string(),
            description: "在沙箱环境对 agent 执行测试运行以验证配置。需要 agentx.conversation.run 能力。".to_string(),
            parameters: vec![
                param("organization_id", ParameterType::String, true, "组织 ID"),
                param("agent_id", ParameterType::String, true, "agent 实例 ID"),
                param("test_goal", ParameterType::String, false, "测试目标描述（可选）"),
                param("test_context", ParameterType::Object, false, "测试上下文（可选）"),
            ],
            permissions: vec![Permission {
                permission_type: PermissionType::Execute,
                resource: "agentx.agent.test_run".to_string(),
            }],
        },
        Arc::new(|_args| {
            Err("DELEGATED_TO_AGENTX_API: POST /api/v1/agentx/agents/{agent_id}/test-run".to_string())
        }),
    );
}

fn register_run_create(registry: &mut ToolRegistry) {
    registry.register_tool(
        ToolDefinition {
            tool_id: "agentx.run.create".to_string(),
            name: "创建执行任务".to_string(),
            description: "向 agent 提交执行目标，创建 run 记录并异步执行。需要 agentx.conversation.run 能力。".to_string(),
            parameters: vec![
                param("organization_id", ParameterType::String, true, "组织 ID"),
                param("agent_id", ParameterType::String, true, "目标 agent ID"),
                param("goal", ParameterType::String, true, "执行目标描述"),
                param("context", ParameterType::Object, false, "执行上下文（可选）"),
                param("priority", ParameterType::Number, false, "优先级 1-10（可选）"),
            ],
            permissions: vec![Permission {
                permission_type: PermissionType::Execute,
                resource: "agentx.run".to_string(),
            }],
        },
        Arc::new(|_args| {
            Err("DELEGATED_TO_AGENTX_API: POST /api/v1/agentx/runs".to_string())
        }),
    );
}

fn register_runtime_evidence_record(registry: &mut ToolRegistry) {
    registry.register_tool(
        ToolDefinition {
            tool_id: "agentx.runtime.evidence.record".to_string(),
            name: "记录运行时证据".to_string(),
            description: "将运行时执行证据（如 OTA 结果、自驱回执）上报到配套服务。需要 agentx.runtime.config_update 能力。".to_string(),
            parameters: vec![
                param("organization_id", ParameterType::String, true, "组织 ID"),
                param("runtime_id", ParameterType::String, true, "运行时 ID"),
                param("evidence_type", ParameterType::String, true, "证据类型（如 ota_applied / self_drive_receipt）"),
                param("evidence_payload", ParameterType::Object, false, "证据载荷（可选）"),
                param("run_id", ParameterType::String, false, "关联 run ID（可选）"),
            ],
            permissions: vec![Permission {
                permission_type: PermissionType::Write,
                resource: "agentx.runtime.evidence".to_string(),
            }],
        },
        Arc::new(|_args| {
            Err("DELEGATED_TO_AGENTX_API: POST /api/v1/agentx/runtimes/{runtime_id}/evidence".to_string())
        }),
    );
}

// ── 辅助函数 ──────────────────────────────────────────────────────────────────

fn param(name: &str, ty: ParameterType, required: bool, description: &str) -> ParameterDefinition {
    ParameterDefinition {
        name: name.to_string(),
        parameter_type: ty,
        required,
        description: description.to_string(),
        default_value: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agentx_capabilities_register_all_seven() {
        let mut registry = ToolRegistry::new();
        AgentxCapabilities::register(&mut registry);
        for id in AgentxCapabilities::capability_ids() {
            assert!(registry.has_tool(id), "missing capability: {id}");
        }
    }

    #[test]
    fn agentx_handlers_return_delegated_signal() {
        let mut registry = ToolRegistry::new();
        AgentxCapabilities::register(&mut registry);
        let tool = registry.get_tool("agentx.run.create").expect("run.create must be registered");
        let result = (tool.handler)(serde_json::json!({}));
        let err = result.expect_err("agentx handler must return Err delegation signal");
        assert!(err.starts_with("DELEGATED_TO_AGENTX_API"), "unexpected signal: {err}");
    }

    #[test]
    fn evaluate_policy_rejects_empty_principal() {
        let policy = runtime_register::evaluate_policy("", "org-1");
        assert_eq!(
            policy,
            runtime_register::RuntimeRegisterPolicy::Denied {
                reason: "agent_principal_id is required".to_string()
            }
        );
    }

    #[test]
    fn evaluate_policy_rejects_empty_goal() {
        let policy = run_create::evaluate_policy("agent:abc", "org-1", "");
        assert_eq!(
            policy,
            run_create::RunCreatePolicy::Denied {
                reason: "goal must not be empty".to_string()
            }
        );
    }
}
