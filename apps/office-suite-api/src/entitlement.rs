//! Office L0/L1 commercial entitlement (product-correct matrix).
//! Shared by HTTP dispatch gate and customer surface / e2e harness.

use office_suite_core::{OfficeCapability, OfficeCapabilityCategory};

/// L1 能力分类（买 L0 不开）。
pub fn is_l1_category(cat: OfficeCapabilityCategory) -> bool {
    use OfficeCapabilityCategory as C;
    matches!(
        cat,
        C::Hr | C::Recruiting | C::CustomerService | C::Asset | C::Project | C::Governance
    )
}

/// Pure product matrix (no I/O) — used by e2e asserts.
///
/// Rules (PLAN 2026-08-08):
/// - full_unlock → all allow
/// - free_tier / export → always allow
/// - **L0 is free**: non-L1 business does **not** require paid L0 / `l0_active`
/// - L1 category needs l1_allow for that category key (`office_l1_required`)
/// - Path/seat gates live in [`crate::access_gate`] (caller + seats)
pub fn evaluate_entitlement(
    category: OfficeCapabilityCategory,
    free_tier: bool,
    is_export: bool,
    _l0_active: bool,
    l1_allowed_keys: &[&str],
    full_unlock: bool,
) -> Result<(), &'static str> {
    if full_unlock {
        return Ok(());
    }
    if free_tier || is_export {
        return Ok(());
    }
    // L0 free: no paid-L0 requirement for base categories.
    if is_l1_category(category) {
        let key = category.as_str();
        if !l1_allowed_keys.iter().any(|k| *k == key) && !l1_allowed_keys.contains(&"*") {
            return Err("office_l1_required");
        }
    }
    Ok(())
}

pub fn agentx_home() -> std::path::PathBuf {
    std::env::var("AGENTX_HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| {
            std::env::var("HOME")
                .map(|h| std::path::PathBuf::from(h).join(".agentx"))
                .unwrap_or_else(|_| std::path::PathBuf::from("/opt/agentx"))
        })
}

pub fn session_office_unlocked() -> bool {
    let path = agentx_home().join("human_session.json");
    let Ok(text) = std::fs::read_to_string(path) else {
        return false;
    };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else {
        return false;
    };
    v.get("office_unlocked")
        .and_then(|x| x.as_bool())
        .unwrap_or(false)
        || v.get("office_l0")
            .and_then(|x| x.as_bool())
            .unwrap_or(false)
}

pub fn session_has_l1(cat: OfficeCapabilityCategory) -> bool {
    let path = agentx_home().join("human_session.json");
    let Ok(text) = std::fs::read_to_string(&path) else {
        // env OFFICE_L1=hr,project without session
        if let Ok(list) = std::env::var("OFFICE_L1") {
            return list.split(',').any(|s| s.trim() == cat.as_str() || s.trim() == "*");
        }
        return false;
    };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else {
        return false;
    };
    if v.get("office_l1").and_then(|x| x.as_bool()).unwrap_or(false) {
        return true;
    }
    if let Some(arr) = v.get("office_l1").and_then(|x| x.as_array()) {
        let key = cat.as_str();
        if arr.iter().any(|x| x.as_str() == Some(key) || x.as_str() == Some("*")) {
            return true;
        }
    }
    if let Ok(list) = std::env::var("OFFICE_L1") {
        return list.split(',').any(|s| s.trim() == cat.as_str() || s.trim() == "*");
    }
    false
}

pub fn full_unlock_env() -> bool {
    std::env::var("OFFICE_L0_FULL_UNLOCK").ok().as_deref() == Some("1")
}

/// Session-driven allow for a capability (entitlement only — path/seats in access_gate).
///
/// L0 free (2026-08-08): base categories allowed without `office_unlocked` paid flag.
/// L1 still requires `office_l1` / `OFFICE_L1`.
pub fn session_allows_capability(
    cap: &OfficeCapability,
    _gating_active: bool,
) -> Result<(), &'static str> {
    if full_unlock_env() {
        return Ok(());
    }
    if cap.free_tier || cap.id.starts_with("office.export.") {
        return Ok(());
    }
    // L0 free — no office_l0_required.
    if is_l1_category(cap.category) && !session_has_l1(cap.category) {
        return Err("office_l1_required");
    }
    Ok(())
}

/// Customer surface module rows.
pub fn surface_modules(_gating_active: bool) -> serde_json::Value {
    // L0 free for product surface (locked only for display of paid L1).
    let full = full_unlock_env();
    let l0_state = if full {
        "unlocked_dev_full"
    } else {
        "unlocked_free"
    };

    let l1_mods = [
        ("hr", "HR 人力资源", OfficeCapabilityCategory::Hr),
        ("project", "项目 / 绩效", OfficeCapabilityCategory::Project),
        ("asset", "资产", OfficeCapabilityCategory::Asset),
        ("recruiting", "招聘", OfficeCapabilityCategory::Recruiting),
        ("customerservice", "客服工单", OfficeCapabilityCategory::CustomerService),
        ("governance", "治理 / 合规", OfficeCapabilityCategory::Governance),
    ];

    let l1: Vec<serde_json::Value> = l1_mods
        .iter()
        .map(|(key, name, cat)| {
            let state = if full {
                "unlocked_dev_full"
            } else if session_has_l1(*cat) {
                "unlocked"
            } else {
                "locked_need_l1"
            };
            serde_json::json!({ "key": key, "name": name, "tier": "L1", "state": state })
        })
        .collect();

    let l0_mods = [
        ("approval", "审批 / 工作流"),
        ("org", "组织与权限"),
        ("docs", "文档与记录"),
        ("form", "表单"),
        ("calendar", "日历 / 日程"),
        ("mail", "办公邮件档案"),
        ("finance", "财务账本"),
        ("fapiao", "发票"),
        ("tax", "纳税申报表输出"),
        ("bi", "经营看板"),
    ];
    let l0_list: Vec<serde_json::Value> = l0_mods
        .iter()
        .map(|(k, n)| {
            serde_json::json!({ "key": k, "name": n, "tier": "L0", "state": l0_state })
        })
        .collect();

    serde_json::json!({
        "product": "AgentOS Office",
        "office_unlocked": true,
        "l0_free": true,
        // Keep literal (not crate::access_gate) so path-included e2e bins compile.
        "org_seat_cap": 10,
        "full_unlock_env": full,
        "l0_modules": l0_list,
        "l1_modules": l1,
        "pricing_hint": "L0 免费；L1 付费 + 组织席位包(10)；跨机 L1 仅 MCP；禁 SSH 旁路直打 REST",
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use OfficeCapabilityCategory as C;

    #[test]
    fn matrix_l0_free_allows_without_paid_flag() {
        // L0 free: l0_active=false still allows Finance base
        assert!(evaluate_entitlement(C::Finance, false, false, false, &[], false).is_ok());
    }

    #[test]
    fn matrix_l0_only_allows_l0_denies_l1() {
        assert!(evaluate_entitlement(C::Finance, false, false, true, &[], false).is_ok());
        assert_eq!(
            evaluate_entitlement(C::Hr, false, false, true, &[], false),
            Err("office_l1_required")
        );
    }

    #[test]
    fn matrix_selective_l1() {
        assert!(evaluate_entitlement(C::Hr, false, false, true, &["hr"], false).is_ok());
        assert_eq!(
            evaluate_entitlement(C::Project, false, false, true, &["hr"], false),
            Err("office_l1_required")
        );
    }

    #[test]
    fn matrix_full_unlock() {
        assert!(evaluate_entitlement(C::Hr, false, false, false, &[], true).is_ok());
    }

    #[test]
    fn export_always_ok() {
        assert!(evaluate_entitlement(C::Finance, false, true, false, &[], false).is_ok());
        assert!(evaluate_entitlement(C::Finance, true, false, false, &[], false).is_ok());
    }
}
