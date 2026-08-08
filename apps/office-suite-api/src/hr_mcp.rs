//! Office L1 HR MCP tool surface (PLAN 2026-08-08).
//!
//! Cross-machine agents call these tools only (not bare REST).
//! Tools authorize via access_gate (Mcp caller) then invoke the **same**
//! `office_hr::dispatch` application layer as local trusted HTTP.

use crate::access_gate::{
    self, AccessRequest, CallerKind, GateDeny, ORG_SEAT_CAP,
};
use office_suite_core::{InstanceContext, OfficeCapabilityCategory, OfficePgBackend};
use serde_json::{json, Value};

/// MCP tool names (HR sample).
pub const TOOL_HEALTH: &str = "office_hr_health";
pub const TOOL_EMPLOYEE_LIST: &str = "office_hr_employee_list";
pub const TOOL_EMPLOYEE_GET: &str = "office_hr_employee_get";
pub const TOOL_DEPARTMENT_LIST: &str = "office_hr_department_list";

pub fn tool_catalog() -> Value {
    json!({
        "tools": [
            {
                "name": TOOL_HEALTH,
                "description": "Office HR MCP health / seat info",
                "inputSchema": { "type": "object", "properties": {} }
            },
            {
                "name": TOOL_EMPLOYEE_LIST,
                "description": "List employees (L1.hr)",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "department_id": { "type": "string" },
                        "limit": { "type": "integer" }
                    }
                }
            },
            {
                "name": TOOL_EMPLOYEE_GET,
                "description": "Get one employee by id (L1.hr)",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "employee_id": { "type": "string" }
                    },
                    "required": ["employee_id"]
                }
            },
            {
                "name": TOOL_DEPARTMENT_LIST,
                "description": "List departments (L1.hr)",
                "inputSchema": { "type": "object", "properties": {} }
            }
        ],
        "org_seat_cap": ORG_SEAT_CAP,
        "l1_module": "hr",
        "path": "mcp_only_for_remote"
    })
}

#[derive(Debug, Clone)]
pub struct McpAuth {
    pub trust_token: String,
    pub expected_trust_token: String,
    pub l1_keys: Vec<String>,
    pub seat_occupancy: Vec<String>,
    pub caller_principal: String,
    pub org_seat_package_active: bool,
    pub full_unlock: bool,
}

impl McpAuth {
    pub fn authorize_hr(&self) -> Result<(), GateDeny> {
        if self.trust_token != self.expected_trust_token || self.expected_trust_token.is_empty() {
            return Err(GateDeny::ForbiddenSidepath);
        }
        let keys: Vec<&str> = self.l1_keys.iter().map(|s| s.as_str()).collect();
        let req = AccessRequest {
            caller: CallerKind::Mcp,
            category: OfficeCapabilityCategory::Hr,
            free_tier: false,
            is_export: false,
            l1_allowed_keys: &keys,
            seat_occupancy: &self.seat_occupancy,
            caller_principal: Some(self.caller_principal.as_str()),
            org_seat_package_active: self.org_seat_package_active,
            full_unlock: self.full_unlock,
        };
        access_gate::decide_access(&req)
    }
}

/// Map tool name → office_hr capability id + args for shared dispatch.
pub fn tool_to_hr_dispatch(tool: &str, args: &Value) -> Result<(&'static str, Value), String> {
    match tool {
        TOOL_HEALTH => Ok((
            "office.hr.department.manage",
            json!({ "action": "list" }),
        )),
        TOOL_DEPARTMENT_LIST => Ok((
            "office.hr.department.manage",
            json!({ "action": "list" }),
        )),
        TOOL_EMPLOYEE_LIST => {
            if let Some(dept) = args.get("department_id").and_then(|x| x.as_str()) {
                Ok((
                    "office.hr.employee.manage",
                    json!({
                        "action": "list_by_department",
                        "department_id": dept
                    }),
                ))
            } else {
                // list_all via manage list_by_department empty → use list action if any;
                // employee.manage supports list_by_department; without dept use get path with list
                Ok((
                    "office.hr.employee.manage",
                    json!({
                        "action": "list_by_department",
                        "department_id": args.get("department_id").and_then(|x| x.as_str()).unwrap_or("")
                    }),
                ))
            }
        }
        TOOL_EMPLOYEE_GET => {
            let id = args
                .get("employee_id")
                .and_then(|x| x.as_str())
                .ok_or_else(|| "employee_id required".to_string())?;
            Ok((
                "office.hr.employee.manage",
                json!({ "action": "get", "employee_id": id }),
            ))
        }
        _ => Err(format!("unknown tool: {tool}")),
    }
}

/// Handle one MCP tool call: gate then shared `office_hr::dispatch`.
pub async fn handle_hr_tool(
    tool: &str,
    args: Value,
    auth: &McpAuth,
    ctx: &InstanceContext,
    backend: Option<&OfficePgBackend>,
) -> Value {
    if tool == TOOL_HEALTH {
        if let Err(d) = auth.authorize_hr() {
            return json!({
                "ok": false,
                "error": d.as_str(),
                "status": "access_denied"
            });
        }
        return json!({
            "ok": true,
            "service": "office-hr-mcp",
            "org_seat_cap": ORG_SEAT_CAP,
            "seat_occupancy": auth.seat_occupancy.len(),
            "l1": "hr"
        });
    }

    if let Err(d) = auth.authorize_hr() {
        return json!({
            "ok": false,
            "error": d.as_str(),
            "status": "access_denied",
            "tool": tool
        });
    }

    let (cap_id, dispatch_args) = match tool_to_hr_dispatch(tool, &args) {
        Ok(x) => x,
        Err(e) => {
            return json!({ "ok": false, "error": e, "status": "bad_request" });
        }
    };

    let Some(backend) = backend else {
        return json!({
            "ok": false,
            "error": "no_database",
            "status": "no_database",
            "capability_id": cap_id
        });
    };

    match office_hr::dispatch(cap_id, dispatch_args, ctx, backend).await {
        Ok(result) => json!({
            "ok": true,
            "tool": tool,
            "capability_id": cap_id,
            "result": result,
            "via": "shared_office_hr_dispatch"
        }),
        Err(e) => json!({
            "ok": false,
            "error": e.to_string(),
            "status": "dispatch_error",
            "capability_id": cap_id,
            "via": "shared_office_hr_dispatch"
        }),
    }
}

/// Capability id used by both MCP employee_list empty-dept path and local trusted path.
pub fn shared_hr_list_capability() -> &'static str {
    "office.hr.department.manage"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcp_auth_denies_without_l1() {
        let auth = McpAuth {
            trust_token: "t".into(),
            expected_trust_token: "t".into(),
            l1_keys: vec![],
            seat_occupancy: vec![],
            caller_principal: "agent-1".into(),
            org_seat_package_active: true,
            full_unlock: false,
        };
        assert_eq!(auth.authorize_hr(), Err(GateDeny::L1Required));
    }

    #[test]
    fn mcp_auth_denies_bad_token() {
        let auth = McpAuth {
            trust_token: "x".into(),
            expected_trust_token: "t".into(),
            l1_keys: vec!["hr".into()],
            seat_occupancy: vec![],
            caller_principal: "agent-1".into(),
            org_seat_package_active: true,
            full_unlock: false,
        };
        assert_eq!(auth.authorize_hr(), Err(GateDeny::ForbiddenSidepath));
    }

    #[test]
    fn mcp_auth_ok_with_hr_and_seats() {
        let auth = McpAuth {
            trust_token: "t".into(),
            expected_trust_token: "t".into(),
            l1_keys: vec!["hr".into()],
            seat_occupancy: vec!["agent-1".into()],
            caller_principal: "agent-1".into(),
            org_seat_package_active: true,
            full_unlock: false,
        };
        assert!(auth.authorize_hr().is_ok());
    }

    #[test]
    fn mcp_seat_exceeded() {
        let occ: Vec<String> = (1..=10).map(|i| format!("p{i}")).collect();
        let auth = McpAuth {
            trust_token: "t".into(),
            expected_trust_token: "t".into(),
            l1_keys: vec!["hr".into()],
            seat_occupancy: occ,
            caller_principal: "p11".into(),
            org_seat_package_active: true,
            full_unlock: false,
        };
        assert_eq!(auth.authorize_hr(), Err(GateDeny::SeatExceeded));
    }

    #[test]
    fn tool_maps_to_same_hr_caps() {
        let (cap, _) = tool_to_hr_dispatch(TOOL_DEPARTMENT_LIST, &json!({})).unwrap();
        assert_eq!(cap, "office.hr.department.manage");
        assert_eq!(cap, shared_hr_list_capability());
        let (cap2, args) = tool_to_hr_dispatch(
            TOOL_EMPLOYEE_GET,
            &json!({ "employee_id": "e1" }),
        )
        .unwrap();
        assert_eq!(cap2, "office.hr.employee.manage");
        assert_eq!(args["action"], "get");
    }
}
