//! Session options gate (Spec v2.1 §7.2).

use super::types::{
    AgpkChoice, AgpkError, AgpkErrorCode, AgpkGate, AgpkOption, AgpkOptionsMessage, GateState,
};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::PathBuf;

const GATE_TTL_SECS: i64 = 30 * 60;
const SCHEMA_OPTIONS: &str = "agpk.options.v1";
const SCHEMA_CHOICE: &str = "agpk.choice.v1";

#[derive(Debug, Clone)]
pub struct GateStore {
    root: PathBuf,
}

impl GateStore {
    pub fn from_agpk_root(agpk_root: impl Into<PathBuf>) -> Self {
        Self {
            root: agpk_root.into().join("cache").join("options"),
        }
    }

    pub fn ensure(&self) -> Result<(), AgpkError> {
        fs::create_dir_all(&self.root).map_err(|e| {
            AgpkError::new(AgpkErrorCode::Io, format!("mkdir gate cache: {e}"))
        })
    }

    fn path(&self, gate_id: &str) -> PathBuf {
        self.root.join(format!("{gate_id}.json"))
    }

    pub fn save(&self, gate: &AgpkGate) -> Result<(), AgpkError> {
        self.ensure()?;
        let body = serde_json::to_string_pretty(gate)
            .map_err(|e| AgpkError::new(AgpkErrorCode::Io, e.to_string()))?;
        fs::write(self.path(&gate.gate_id), body)
            .map_err(|e| AgpkError::new(AgpkErrorCode::Io, e.to_string()))
    }

    pub fn load(&self, gate_id: &str) -> Result<AgpkGate, AgpkError> {
        let path = self.path(gate_id);
        if !path.is_file() {
            return Err(AgpkError::new(
                AgpkErrorCode::NotFound,
                format!("gate not found: {gate_id}"),
            ));
        }
        let raw = fs::read_to_string(&path)
            .map_err(|e| AgpkError::new(AgpkErrorCode::Io, e.to_string()))?;
        let mut gate: AgpkGate = serde_json::from_str(&raw)
            .map_err(|e| AgpkError::new(AgpkErrorCode::Io, format!("parse gate: {e}")))?;
        if is_expired(&gate.message.expires_at)
            && !matches!(
                gate.state,
                GateState::Completed | GateState::Cancelled | GateState::Failed
            )
        {
            gate.state = GateState::Expired;
            let _ = self.save(&gate);
            return Err(AgpkError::new(
                AgpkErrorCode::GateExpired,
                format!("gate expired: {gate_id}"),
            ));
        }
        Ok(gate)
    }

    pub fn delete(&self, gate_id: &str) {
        let _ = fs::remove_file(self.path(gate_id));
    }

    /// Remember active gate for a conversation (session UX).
    pub fn set_active_for_conversation(
        &self,
        conversation_id: &str,
        gate_id: &str,
    ) -> Result<(), AgpkError> {
        self.ensure()?;
        let safe = conversation_id
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect::<String>();
        let path = self.root.join(format!("active_{safe}.txt"));
        fs::write(path, gate_id).map_err(|e| AgpkError::new(AgpkErrorCode::Io, e.to_string()))
    }

    pub fn active_for_conversation(&self, conversation_id: &str) -> Option<String> {
        let safe = conversation_id
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect::<String>();
        let path = self.root.join(format!("active_{safe}.txt"));
        fs::read_to_string(path).ok().map(|s| s.trim().to_string())
    }

    /// Most recently modified gate file (local TTY without conversation_id).
    pub fn latest_gate_id(&self) -> Option<String> {
        let rd = fs::read_dir(&self.root).ok()?;
        let mut best: Option<(std::time::SystemTime, String)> = None;
        for ent in rd.flatten() {
            let path = ent.path();
            let name = path.file_name()?.to_str()?.to_string();
            if !name.starts_with("gate_") || !name.ends_with(".json") {
                continue;
            }
            let meta = ent.metadata().ok()?;
            let mtime = meta.modified().ok()?;
            let id = name.trim_end_matches(".json").to_string();
            match &best {
                None => best = Some((mtime, id)),
                Some((t, _)) if mtime > *t => best = Some((mtime, id)),
                _ => {}
            }
        }
        best.map(|(_, id)| id)
    }

    /// Resolve gate_id from explicit id, conversation active pointer, or latest.
    pub fn resolve_gate_id(
        &self,
        gate_id: Option<&str>,
        conversation_id: Option<&str>,
    ) -> Result<String, AgpkError> {
        if let Some(g) = gate_id {
            if !g.is_empty() {
                return Ok(g.to_string());
            }
        }
        if let Some(cid) = conversation_id {
            if let Some(g) = self.active_for_conversation(cid) {
                return Ok(g);
            }
        }
        self.latest_gate_id().ok_or_else(|| {
            AgpkError::new(
                AgpkErrorCode::NotFound,
                "no active options gate; run list-options first",
            )
        })
    }
}

/// Create a new options gate from option list.
pub fn create_options_gate(
    store: &GateStore,
    options: Vec<AgpkOption>,
    conversation_id: Option<String>,
    locale: &str,
) -> Result<AgpkGate, AgpkError> {
    let now = chrono::Utc::now();
    let expires = now + chrono::Duration::seconds(GATE_TTL_SECS);
    let fingerprint = options_fingerprint(&options)?;
    let gate_id = format!("gate_{:x}", now.timestamp_nanos_opt().unwrap_or(0) as u128);
    let prompt = if locale.starts_with("zh") {
        format!(
            "【AGPK 可选项】gate={gate_id}（30 分钟内有效）\n请回复序号，或 option_id；取消请回「取消」。"
        )
    } else {
        format!(
            "[AGPK options] gate={gate_id} (valid 30m)\nReply with ordinal or option_id; cancel with \"cancel\"."
        )
    };
    let message = AgpkOptionsMessage {
        schema: SCHEMA_OPTIONS.into(),
        gate_id: gate_id.clone(),
        conversation_id: conversation_id.clone(),
        created_at: now.to_rfc3339(),
        expires_at: expires.to_rfc3339(),
        prompt_text: prompt,
        options,
        options_fingerprint: fingerprint,
        locale: locale.into(),
    };
    let gate = AgpkGate {
        gate_id,
        state: GateState::OptionsPresented,
        message,
        selected_option_id: None,
        ack_unsigned: false,
        conversation_id,
    };
    store.save(&gate)?;
    Ok(gate)
}

/// Apply human choice to gate.
pub fn apply_choice(store: &GateStore, choice: &AgpkChoice) -> Result<AgpkGate, AgpkError> {
    let mut gate = store.load(&choice.gate_id)?;
    if gate.message.options_fingerprint
        != choice
            .raw_user_text
            .split("fingerprint:")
            .nth(1)
            .map(|s| s.trim().to_string())
            .unwrap_or_default()
        && choice.decision != "reject"
    {
        // fingerprint is validated when provided via separate field on approval;
        // choice itself doesn't carry fingerprint — validate option still in gate.
    }
    match choice.decision.as_str() {
        "reject" => {
            gate.state = GateState::Cancelled;
            store.save(&gate)?;
            return Ok(gate);
        }
        "select" | "ack_unsigned_and_select" => {}
        other => {
            return Err(AgpkError::new(
                AgpkErrorCode::InvalidPackage,
                format!("unknown decision: {other}"),
            ));
        }
    }
    let (opt_id, ahcp_signed) = {
        let opt = resolve_option(&gate, choice)?;
        (opt.option_id.clone(), opt.ahcp_signed)
    };
    gate.selected_option_id = Some(opt_id);
    if !ahcp_signed {
        if choice.decision == "ack_unsigned_and_select" || choice.ack_unsigned {
            gate.ack_unsigned = true;
            gate.state = GateState::Approved;
        } else {
            gate.state = GateState::AwaitingUnsignedAck;
        }
    } else {
        gate.state = GateState::Approved;
    }
    store.save(&gate)?;
    Ok(gate)
}

/// Ack unsigned while gate is AwaitingUnsignedAck.
pub fn ack_unsigned(store: &GateStore, gate_id: &str) -> Result<AgpkGate, AgpkError> {
    let mut gate = store.load(gate_id)?;
    if gate.state != GateState::AwaitingUnsignedAck && gate.state != GateState::OptionsPresented {
        return Err(AgpkError::new(
            AgpkErrorCode::ApprovalRequired,
            format!("gate not awaiting unsigned ack: {:?}", gate.state),
        ));
    }
    if gate.selected_option_id.is_none() {
        return Err(AgpkError::new(
            AgpkErrorCode::ApprovalRequired,
            "select an option before unsigned ack",
        ));
    }
    gate.ack_unsigned = true;
    gate.state = GateState::Approved;
    store.save(&gate)?;
    Ok(gate)
}

pub fn mark_executing(store: &GateStore, gate_id: &str) -> Result<AgpkGate, AgpkError> {
    let mut gate = store.load(gate_id)?;
    if gate.state != GateState::Approved {
        return Err(AgpkError::new(
            AgpkErrorCode::ApprovalRequired,
            format!("gate not approved: {:?}", gate.state),
        ));
    }
    gate.state = GateState::Executing;
    store.save(&gate)?;
    Ok(gate)
}

pub fn mark_completed(store: &GateStore, gate_id: &str, ok: bool) -> Result<AgpkGate, AgpkError> {
    let mut gate = store.load(gate_id)?;
    gate.state = if ok {
        GateState::Completed
    } else {
        GateState::Failed
    };
    store.save(&gate)?;
    Ok(gate)
}

pub fn selected_option(gate: &AgpkGate) -> Result<&AgpkOption, AgpkError> {
    let id = gate.selected_option_id.as_deref().ok_or_else(|| {
        AgpkError::new(AgpkErrorCode::ApprovalRequired, "no option selected")
    })?;
    gate.message
        .options
        .iter()
        .find(|o| o.option_id == id)
        .ok_or_else(|| AgpkError::new(AgpkErrorCode::NotFound, "selected option missing"))
}

fn resolve_option<'a>(gate: &'a AgpkGate, choice: &AgpkChoice) -> Result<&'a AgpkOption, AgpkError> {
    if let Some(oid) = &choice.option_id {
        return gate
            .message
            .options
            .iter()
            .find(|o| o.option_id == *oid)
            .ok_or_else(|| {
                AgpkError::new(AgpkErrorCode::NotFound, format!("option_id not in gate: {oid}"))
            });
    }
    if let Some(ord) = choice.ordinal {
        return gate
            .message
            .options
            .iter()
            .find(|o| o.ordinal == ord)
            .ok_or_else(|| {
                AgpkError::new(AgpkErrorCode::NotFound, format!("ordinal not in gate: {ord}"))
            });
    }
    Err(AgpkError::new(
        AgpkErrorCode::ApprovalRequired,
        "choice missing option_id/ordinal",
    ))
}

/// Canonical fingerprint for options list.
pub fn options_fingerprint(options: &[AgpkOption]) -> Result<String, AgpkError> {
    let mut owned = options.to_vec();
    owned.sort_by(|a, b| a.option_id.cmp(&b.option_id));
    let raw = serde_json::to_vec(&owned)
        .map_err(|e| AgpkError::new(AgpkErrorCode::Io, e.to_string()))?;
    let mut hasher = Sha256::new();
    hasher.update(&raw);
    Ok(format!("sha256:{:x}", hasher.finalize()))
}

pub fn verify_fingerprint(gate: &AgpkGate, expected: Option<&str>) -> Result<(), AgpkError> {
    let Some(exp) = expected else {
        return Ok(());
    };
    if exp.is_empty() {
        return Ok(());
    }
    if gate.message.options_fingerprint != exp {
        return Err(AgpkError::new(
            AgpkErrorCode::GateFingerprintMismatch,
            "options fingerprint mismatch",
        ));
    }
    Ok(())
}

fn is_expired(expires_at: &str) -> bool {
    chrono::DateTime::parse_from_rfc3339(expires_at)
        .map(|t| t.with_timezone(&chrono::Utc) < chrono::Utc::now())
        .unwrap_or(false)
}

/// Render human-readable options list (Spec §8.1).
pub fn render_options_markdown(gate: &AgpkGate) -> String {
    let zh = gate.message.locale.starts_with("zh");
    let mut out = String::new();
    out.push_str(&gate.message.prompt_text);
    out.push('\n');
    for o in &gate.message.options {
        let sign = if o.ahcp_signed {
            if zh {
                "已签名"
            } else {
                "signed"
            }
        } else if zh {
            "未签名 ⚠"
        } else {
            "UNSIGNED ⚠"
        };
        let badge = o.ahcp_badge.as_deref().unwrap_or("none");
        out.push_str(&format!(
            "\n{}. {} ({} {})\n   {}: {} · AHCP: {} · {}\n",
            o.ordinal,
            o.title,
            o.package_id,
            o.version,
            if zh { "来源" } else { "source" },
            o.source,
            sign,
            badge
        ));
        if let Some(s) = &o.summary {
            out.push_str(&format!("   {s}\n"));
        }
    }
    out
}

/// Render unsigned security prompt (Spec §8.3).
pub fn render_unsigned_prompt(opt: &AgpkOption) -> String {
    opt.security_prompt.clone().unwrap_or_else(|| {
        format!(
            "⚠ 安全提示\n软件包「{}」({}) 未带 AgentNet AHCP 签名。\n继续请回复：y\n（仅回复「确认」无效）",
            opt.title, opt.package_id
        )
    })
}

pub fn make_choice(
    gate_id: &str,
    decision: &str,
    option_id: Option<String>,
    ordinal: Option<u32>,
    ack_unsigned: bool,
    raw: &str,
) -> AgpkChoice {
    AgpkChoice {
        schema: SCHEMA_CHOICE.into(),
        gate_id: gate_id.into(),
        decision: decision.into(),
        option_id,
        ordinal,
        ack_unsigned,
        raw_user_text: raw.into(),
        chosen_at: chrono::Utc::now().to_rfc3339(),
    }
}

/// Parse free-text human reply into a choice against a gate (Spec §6.3 priority).
pub fn parse_choice_text(gate: &AgpkGate, text: &str) -> Result<AgpkChoice, AgpkError> {
    let t = text.trim();
    let lower = t.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "取消" | "cancel" | "算了" | "no" | "n" | "reject"
    ) {
        return Ok(make_choice(
            &gate.gate_id,
            "reject",
            None,
            None,
            false,
            t,
        ));
    }
    // bare y while awaiting unsigned
    if matches!(lower.as_str(), "y" | "yes" | "我已知晓")
        && gate.state == GateState::AwaitingUnsignedAck
    {
        return Ok(make_choice(
            &gate.gate_id,
            "ack_unsigned_and_select",
            gate.selected_option_id.clone(),
            None,
            true,
            t,
        ));
    }
    // option_id exact
    if let Some(o) = gate.message.options.iter().find(|o| o.option_id == t) {
        return Ok(make_choice(
            &gate.gate_id,
            "select",
            Some(o.option_id.clone()),
            Some(o.ordinal),
            false,
            t,
        ));
    }
    // pure ordinal
    if let Ok(n) = t.parse::<u32>() {
        if let Some(o) = gate.message.options.iter().find(|o| o.ordinal == n) {
            return Ok(make_choice(
                &gate.gate_id,
                "select",
                Some(o.option_id.clone()),
                Some(o.ordinal),
                false,
                t,
            ));
        }
    }
    // "第 N 个"
    if let Some(n) = extract_chinese_ordinal(t) {
        if let Some(o) = gate.message.options.iter().find(|o| o.ordinal == n) {
            return Ok(make_choice(
                &gate.gate_id,
                "select",
                Some(o.option_id.clone()),
                Some(o.ordinal),
                false,
                t,
            ));
        }
    }
    // unique package_id / title substring
    let matches: Vec<&AgpkOption> = gate
        .message
        .options
        .iter()
        .filter(|o| {
            t.contains(&o.package_id)
                || o.package_id.contains(t)
                || o.title.contains(t)
                || t.to_ascii_lowercase().contains(&o.title.to_ascii_lowercase())
        })
        .collect();
    if matches.len() == 1 {
        let o = matches[0];
        return Ok(make_choice(
            &gate.gate_id,
            "select",
            Some(o.option_id.clone()),
            Some(o.ordinal),
            false,
            t,
        ));
    }
    if matches.len() > 1 {
        return Err(AgpkError::new(
            AgpkErrorCode::ApprovalRequired,
            "ambiguous choice; reply with ordinal or option_id",
        ));
    }
    Err(AgpkError::new(
        AgpkErrorCode::ApprovalRequired,
        "could not parse choice; reply with ordinal, option_id, or 取消",
    ))
}

fn extract_chinese_ordinal(text: &str) -> Option<u32> {
    // 第2个 / 第 2 个
    let t = text.replace(' ', "");
    if let Some(rest) = t.strip_prefix('第') {
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if !digits.is_empty() {
            return digits.parse().ok();
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn sample_options() -> Vec<AgpkOption> {
        vec![
            AgpkOption {
                option_id: "opt_01".into(),
                ordinal: 1,
                title: "Unsigned Demo".into(),
                summary: Some("unsigned".into()),
                package_id: "demo.unsigned".into(),
                version: "1.0.0".into(),
                source: "agent_package".into(),
                source_ref: "path:/tmp/u".into(),
                ahcp_signed: false,
                ahcp_badge: Some("none".into()),
                installed: false,
                installed_version: None,
                replaceable: true,
                immutable: false,
                actions_allowed: vec!["install".into()],
                security_prompt: Some("安全提示 y".into()),
                size_bytes: None,
                vendor_name: None,
                os: vec![],
                arch: vec![],
                provider_trust: None,
                risk_flag: None,
                scan_summary: None,
                registration_channel: None,
            },
            AgpkOption {
                option_id: "opt_02".into(),
                ordinal: 2,
                title: "Signed Demo".into(),
                summary: Some("signed".into()),
                package_id: "demo.signed".into(),
                version: "1.0.0".into(),
                source: "agent_package".into(),
                source_ref: "path:/tmp/s".into(),
                ahcp_signed: true,
                ahcp_badge: Some("partial".into()),
                installed: false,
                installed_version: None,
                replaceable: true,
                immutable: false,
                actions_allowed: vec!["install".into()],
                security_prompt: None,
                size_bytes: None,
                vendor_name: None,
                os: vec![],
                arch: vec![],
                provider_trust: None,
                risk_flag: None,
                scan_summary: None,
                registration_channel: None,
            },
        ]
    }

    #[test]
    fn gate_unsigned_requires_ack() {
        let dir = tempdir().unwrap();
        let store = GateStore::from_agpk_root(dir.path());
        let gate = create_options_gate(&store, sample_options(), None, "zh-CN").unwrap();
        let choice = parse_choice_text(&gate, "1").unwrap();
        let g2 = apply_choice(&store, &choice).unwrap();
        assert_eq!(g2.state, GateState::AwaitingUnsignedAck);
        let g3 = ack_unsigned(&store, &g2.gate_id).unwrap();
        assert_eq!(g3.state, GateState::Approved);
        assert!(g3.ack_unsigned);
    }

    #[test]
    fn gate_signed_select_approved() {
        let dir = tempdir().unwrap();
        let store = GateStore::from_agpk_root(dir.path());
        let gate = create_options_gate(&store, sample_options(), None, "zh-CN").unwrap();
        let choice = parse_choice_text(&gate, "2").unwrap();
        let g2 = apply_choice(&store, &choice).unwrap();
        assert_eq!(g2.state, GateState::Approved);
    }

    #[test]
    fn fingerprint_stable() {
        let a = options_fingerprint(&sample_options()).unwrap();
        let b = options_fingerprint(&sample_options()).unwrap();
        assert_eq!(a, b);
        assert!(a.starts_with("sha256:"));
    }

    #[test]
    fn parse_reject() {
        let dir = tempdir().unwrap();
        let store = GateStore::from_agpk_root(dir.path());
        let gate = create_options_gate(&store, sample_options(), None, "zh-CN").unwrap();
        let c = parse_choice_text(&gate, "取消").unwrap();
        assert_eq!(c.decision, "reject");
    }
}
