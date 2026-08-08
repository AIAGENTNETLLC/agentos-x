//! Office commercial + path access gate (PLAN 2026-08-08).
//!
//! Pure decisions shared by HTTP dispatch and MCP tools:
//! - untrusted / sidepath → deny
//! - L0 free for trusted local (no paid-L0 flag)
//! - L1 requires module entitlement + org seat pool (cap 10, human+agent)
//! - MCP is the external path for L1

use office_suite_core::OfficeCapabilityCategory;
use serde::Serialize;

/// Paid org seat package size (locked product decision).
pub const ORG_SEAT_CAP: u32 = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallerKind {
    /// SSH / bare curl / no trust token — must not hit business APIs.
    Untrusted,
    /// Local main agent (agentx) with trust token + session.
    LocalTrusted,
    /// Cross-machine agent via MCP server.
    Mcp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GateDeny {
    ForbiddenSidepath,
    L1Required,
    SeatExceeded,
    SessionDenied,
}

impl GateDeny {
    pub fn as_str(self) -> &'static str {
        match self {
            GateDeny::ForbiddenSidepath => "forbidden_sidepath",
            GateDeny::L1Required => "l1_required",
            GateDeny::SeatExceeded => "seat_exceeded",
            GateDeny::SessionDenied => "session_denied",
        }
    }

    pub fn http_status(self) -> u16 {
        match self {
            GateDeny::ForbiddenSidepath | GateDeny::SessionDenied => 403,
            GateDeny::L1Required | GateDeny::SeatExceeded => 402,
        }
    }
}

#[derive(Debug, Clone)]
pub struct AccessRequest<'a> {
    pub caller: CallerKind,
    pub category: OfficeCapabilityCategory,
    pub free_tier: bool,
    pub is_export: bool,
    /// L1 module keys granted (e.g. "hr", "*").
    pub l1_allowed_keys: &'a [&'a str],
    /// Occupancy principals already counting toward the 10 seats (human + agent).
    pub seat_occupancy: &'a [String],
    /// Principal id of this call (human or agent) — may join the seat pool for L1.
    pub caller_principal: Option<&'a str>,
    /// Org paid seat package present (paid 10-seat SKU active). If false, L1 denied even with keys.
    pub org_seat_package_active: bool,
    pub full_unlock: bool,
}

pub fn is_l1_category(cat: OfficeCapabilityCategory) -> bool {
    use OfficeCapabilityCategory as C;
    matches!(
        cat,
        C::Hr | C::Recruiting | C::CustomerService | C::Asset | C::Project | C::Governance
    )
}

fn l1_key_allowed(cat: OfficeCapabilityCategory, keys: &[&str]) -> bool {
    if keys.iter().any(|k| *k == "*") {
        return true;
    }
    let key = cat.as_str();
    keys.iter().any(|k| *k == key)
}

/// Would adding `caller_principal` exceed ORG_SEAT_CAP?
pub fn seat_would_exceed(occupancy: &[String], caller_principal: Option<&str>) -> bool {
    let mut set: std::collections::BTreeSet<&str> = occupancy.iter().map(|s| s.as_str()).collect();
    if let Some(p) = caller_principal {
        if !p.is_empty() {
            set.insert(p);
        }
    }
    set.len() as u32 > ORG_SEAT_CAP
}

/// Pure access decision (no I/O).
pub fn decide_access(req: &AccessRequest<'_>) -> Result<(), GateDeny> {
    if req.full_unlock {
        return Ok(());
    }

    // Path gate first: untrusted never reaches business.
    if matches!(req.caller, CallerKind::Untrusted) {
        return Err(GateDeny::ForbiddenSidepath);
    }

    // Exports / free_tier: allowed for trusted local + MCP when path ok.
    if req.free_tier || req.is_export {
        return Ok(());
    }

    // L0 (non-L1): free for LocalTrusted; MCP does not open free L0 remote by default.
    if !is_l1_category(req.category) {
        return match req.caller {
            CallerKind::LocalTrusted => Ok(()),
            CallerKind::Mcp => Err(GateDeny::ForbiddenSidepath), // L0 not remote MCP by default
            CallerKind::Untrusted => Err(GateDeny::ForbiddenSidepath),
        };
    }

    // L1: local trusted OR mcp only; need entitlement + seat package + seat cap.
    match req.caller {
        CallerKind::Untrusted => return Err(GateDeny::ForbiddenSidepath),
        CallerKind::LocalTrusted | CallerKind::Mcp => {}
    }

    if !req.org_seat_package_active {
        return Err(GateDeny::L1Required);
    }
    if !l1_key_allowed(req.category, req.l1_allowed_keys) {
        return Err(GateDeny::L1Required);
    }
    if seat_would_exceed(req.seat_occupancy, req.caller_principal) {
        return Err(GateDeny::SeatExceeded);
    }
    Ok(())
}

/// Parse caller from HTTP headers (trust token + caller kind).
pub fn caller_from_headers(
    caller_hdr: Option<&str>,
    trust_token_hdr: Option<&str>,
    expected_trust_token: Option<&str>,
) -> CallerKind {
    let kind = caller_hdr.unwrap_or("").trim().to_ascii_lowercase();
    if kind == "mcp" {
        // MCP must also present trust token matching OFFICE_MCP_TRUST_TOKEN or shared local token
        if token_ok(trust_token_hdr, expected_trust_token) {
            return CallerKind::Mcp;
        }
        return CallerKind::Untrusted;
    }
    if kind == "local_agent" || kind == "local_trusted" {
        if token_ok(trust_token_hdr, expected_trust_token) {
            return CallerKind::LocalTrusted;
        }
        return CallerKind::Untrusted;
    }
    CallerKind::Untrusted
}

fn token_ok(presented: Option<&str>, expected: Option<&str>) -> bool {
    match (presented, expected) {
        (Some(p), Some(e)) if !e.is_empty() && p == e => true,
        // Dev convenience: if no token configured, only explicit local_agent without token is still untrusted.
        _ => false,
    }
}

/// Prefer env; else load-or-generate per-machine token (not ISO-baked).
pub fn load_trust_token_from_env() -> Option<String> {
    if let Ok(t) = std::env::var("OFFICE_LOCAL_TRUST_TOKEN") {
        let t = t.trim().to_string();
        if !t.is_empty() {
            return Some(t);
        }
    }
    if let Ok(t) = std::env::var("OFFICE_MCP_TRUST_TOKEN") {
        let t = t.trim().to_string();
        if !t.is_empty() {
            return Some(t);
        }
    }
    // First boot / normal run: generate once under $AGENTX_HOME
    office_suite_core::load_or_generate_local_trust_token()
        .ok()
        .filter(|s| !s.is_empty())
}

/// Seat package active if session/org claims paid seats or env OFFICE_ORG_SEAT_PACKAGE=1.
pub fn org_seat_package_active_from_session(v: &serde_json::Value) -> bool {
    if std::env::var("OFFICE_ORG_SEAT_PACKAGE").ok().as_deref() == Some("1") {
        return true;
    }
    if v.get("org_seat_package_active")
        .and_then(|x| x.as_bool())
        .unwrap_or(false)
    {
        return true;
    }
    // Cap configured at 10 implies package purchased
    if let Some(cap) = v.get("org_seat_cap").and_then(|x| x.as_u64()) {
        if cap > 0 {
            return true;
        }
    }
    false
}

pub fn seat_occupancy_from_session(v: &serde_json::Value) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(arr) = v.get("org_seat_occupancy").and_then(|x| x.as_array()) {
        for x in arr {
            if let Some(s) = x.as_str() {
                out.push(s.to_string());
            }
        }
    }
    if let Some(arr) = v.get("seat_principals").and_then(|x| x.as_array()) {
        for x in arr {
            if let Some(s) = x.as_str() {
                if !out.iter().any(|e| e == s) {
                    out.push(s.to_string());
                }
            }
        }
    }
    out
}

pub fn l1_keys_from_session_value(v: &serde_json::Value) -> Vec<String> {
    if v.get("office_l1").and_then(|x| x.as_bool()).unwrap_or(false) {
        return vec!["*".to_string()];
    }
    let mut keys = Vec::new();
    if let Some(arr) = v.get("office_l1").and_then(|x| x.as_array()) {
        for x in arr {
            if let Some(s) = x.as_str() {
                keys.push(s.to_string());
            }
        }
    }
    if let Ok(list) = std::env::var("OFFICE_L1") {
        for s in list.split(',') {
            let t = s.trim();
            if !t.is_empty() && !keys.iter().any(|k| k == t) {
                keys.push(t.to_string());
            }
        }
    }
    keys
}

#[cfg(test)]
mod tests {
    use super::*;
    use OfficeCapabilityCategory as C;

    fn base_trusted_l0() -> AccessRequest<'static> {
        AccessRequest {
            caller: CallerKind::LocalTrusted,
            category: C::Finance,
            free_tier: false,
            is_export: false,
            l1_allowed_keys: &[],
            seat_occupancy: &[],
            caller_principal: Some("user-1"),
            org_seat_package_active: false,
            full_unlock: false,
        }
    }

    #[test]
    fn untrusted_denied_even_for_l0() {
        let mut r = base_trusted_l0();
        r.caller = CallerKind::Untrusted;
        assert_eq!(decide_access(&r), Err(GateDeny::ForbiddenSidepath));
    }

    #[test]
    fn trusted_l0_allowed_without_paid_l0() {
        let r = base_trusted_l0();
        assert!(decide_access(&r).is_ok());
    }

    #[test]
    fn l1_without_entitlement_denied() {
        let mut r = base_trusted_l0();
        r.category = C::Hr;
        r.org_seat_package_active = true;
        assert_eq!(decide_access(&r), Err(GateDeny::L1Required));
    }

    #[test]
    fn l1_with_hr_and_seats_ok() {
        let keys = ["hr"];
        let mut r = base_trusted_l0();
        r.category = C::Hr;
        r.l1_allowed_keys = &keys;
        r.org_seat_package_active = true;
        r.caller_principal = Some("user-1");
        assert!(decide_access(&r).is_ok());
    }

    #[test]
    fn seat_exceeded_at_eleventh() {
        let occupancy: Vec<String> = (1..=10).map(|i| format!("p{i}")).collect();
        assert!(seat_would_exceed(&occupancy, Some("p11")));
        assert!(!seat_would_exceed(&occupancy, Some("p1"))); // already counted
        let keys = ["hr"];
        let mut r = base_trusted_l0();
        r.category = C::Hr;
        r.l1_allowed_keys = &keys;
        r.org_seat_package_active = true;
        r.seat_occupancy = &occupancy;
        r.caller_principal = Some("p11");
        assert_eq!(decide_access(&r), Err(GateDeny::SeatExceeded));
    }

    #[test]
    fn mcp_l1_ok_l0_denied() {
        let keys = ["hr"];
        let mut r = base_trusted_l0();
        r.caller = CallerKind::Mcp;
        r.category = C::Hr;
        r.l1_allowed_keys = &keys;
        r.org_seat_package_active = true;
        assert!(decide_access(&r).is_ok());
        r.category = C::Finance;
        assert_eq!(decide_access(&r), Err(GateDeny::ForbiddenSidepath));
    }

    #[test]
    fn caller_headers_require_token() {
        assert_eq!(
            caller_from_headers(Some("local_agent"), Some("tok"), Some("tok")),
            CallerKind::LocalTrusted
        );
        assert_eq!(
            caller_from_headers(Some("local_agent"), Some("bad"), Some("tok")),
            CallerKind::Untrusted
        );
        assert_eq!(
            caller_from_headers(Some("local_agent"), None, Some("tok")),
            CallerKind::Untrusted
        );
        assert_eq!(
            caller_from_headers(Some("mcp"), Some("tok"), Some("tok")),
            CallerKind::Mcp
        );
    }
}
