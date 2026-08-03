//! P1 主链：人登录 · agent 注册 · Office 锁态 — 单一查询面（语义一致）。
//!
//! 口径（kent 产品真源）：
//! - Guest：IM/Office 不可见；系统/网络可用；agent 可 unsigned_local 常驻
//! - Main：IM 可用；Office 可见且按 `office_unlocked` 锁/开；agent 应尽量 platform 注册
//! - `consistent`：上述可见性矩阵无自相矛盾

use crate::human_session::{
    load_session_with_im_fallback as load_session, HumanSession, ProductVisibility,
    SessionPublicView, SessionRole,
};
use crate::registration::RegistrationFlow;
use serde::Serialize;
use std::path::Path;

/// Agent 侧注册态（本机可观察事实，不猜远端）。
#[derive(Debug, Clone, Serialize)]
pub struct AgentRegisterStatus {
    /// 系统凭据 `/etc/agentnet/agentx.credentials` 或 AGENTX_HOME 等价物存在
    pub registered: bool,
    /// signed_agin | system_credentials | unsigned_local | none
    pub mode: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agin: Option<String>,
    /// 本机 AGIN card 是否存在（vault/sidecar）
    pub has_local_identity: bool,
}

/// Office 锁态（与 visibility 同源，禁止第二套口径）。
#[derive(Debug, Clone, Serialize)]
pub struct OfficeLockStatus {
    pub visible: bool,
    pub usable: bool,
    pub unlocked: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lock_reason: Option<String>,
}

/// 人+agent+office 主链快照。
#[derive(Debug, Clone, Serialize)]
pub struct MainChainStatus {
    pub human: SessionPublicView,
    pub agent: AgentRegisterStatus,
    pub office: OfficeLockStatus,
    pub visibility: ProductVisibility,
    /// 语义自洽：true=无矛盾；false=例如 Guest 却 office_unlocked
    pub consistent: bool,
    /// 人类可读：若 !consistent 给出原因
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inconsistency: Option<String>,
}

fn agent_status(home: &Path) -> AgentRegisterStatus {
    if let Some(creds) = RegistrationFlow::load_system_credentials() {
        return AgentRegisterStatus {
            registered: true,
            mode: "system_credentials".into(),
            agin: Some(creds.agin),
            has_local_identity: true,
        };
    }
    // 常见：AGENTX_HOME/credentials 或 identity card
    let card_paths = [
        home.join("identity").join("agent_id_card.json"),
        home.join("agent_id").join("card.json"),
        home.join("credentials").join("runtime_credential.json"),
    ];
    let has_local = card_paths.iter().any(|p| p.is_file());
    let agin = std::fs::read_to_string(home.join("identity").join("identity.json"))
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| {
            v.get("agin")
                .and_then(|x| x.as_str())
                .map(|s| s.to_string())
        });
    if has_local || agin.is_some() {
        return AgentRegisterStatus {
            registered: agin.is_some() || home.join("credentials").join("runtime_credential.json").is_file(),
            mode: if agin.is_some() {
                "signed_or_local_identity".into()
            } else {
                "unsigned_local".into()
            },
            agin,
            has_local_identity: has_local,
        };
    }
    AgentRegisterStatus {
        registered: false,
        mode: "none".into(),
        agin: None,
        has_local_identity: false,
    }
}

fn check_consistent(session: &HumanSession, office: &OfficeLockStatus) -> (bool, Option<String>) {
    let v = session.visibility();
    match session.role {
        SessionRole::Guest => {
            if session.office_unlocked {
                return (
                    false,
                    Some("guest_must_not_have_office_unlocked".into()),
                );
            }
            if v.im_visible || v.office_visible || office.usable {
                return (
                    false,
                    Some("guest_must_hide_im_and_office".into()),
                );
            }
            (true, None)
        }
        SessionRole::Main => {
            if !v.im_visible || !v.im_usable {
                return (false, Some("main_must_have_im_usable".into()));
            }
            if !v.office_visible {
                return (false, Some("main_must_see_office".into()));
            }
            if session.office_unlocked != office.unlocked {
                return (false, Some("office_unlocked_mismatch".into()));
            }
            if office.unlocked != office.usable {
                return (false, Some("office_usable_must_match_unlocked".into()));
            }
            if !office.unlocked && office.lock_reason.is_none() {
                return (false, Some("locked_office_needs_lock_reason".into()));
            }
            if office.unlocked && office.lock_reason.is_some() {
                return (false, Some("unlocked_office_must_clear_lock_reason".into()));
            }
            (true, None)
        }
    }
}

/// 读本机主链状态（同步、无网络）。
pub fn main_chain_status(home: &Path) -> Result<MainChainStatus, crate::human_session::HumanSessionError> {
    let session = load_session(home)?;
    let vis = session.visibility();
    let office = OfficeLockStatus {
        visible: vis.office_visible,
        usable: vis.office_usable,
        unlocked: session.office_unlocked,
        lock_reason: vis.office_lock_reason.clone(),
    };
    let (consistent, inconsistency) = check_consistent(&session, &office);
    Ok(MainChainStatus {
        human: SessionPublicView::from(&session),
        agent: agent_status(home),
        office,
        visibility: vis,
        consistent,
        inconsistency,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::human_session::{save_session, HumanSession};
    use tempfile::tempdir;

    #[test]
    fn guest_chain_consistent() {
        let dir = tempdir().unwrap();
        let s = HumanSession::guest();
        save_session(dir.path(), &s).unwrap();
        let st = main_chain_status(dir.path()).unwrap();
        assert!(st.consistent);
        assert!(!st.office.visible);
        assert!(!st.office.usable);
    }

    #[test]
    fn main_locked_office_consistent() {
        let dir = tempdir().unwrap();
        let mut s = HumanSession::guest();
        s.role = SessionRole::Main;
        s.email = Some("a@b.c".into());
        s.principal_id = Some("human:1".into());
        s.office_unlocked = false;
        save_session(dir.path(), &s).unwrap();
        let st = main_chain_status(dir.path()).unwrap();
        assert!(st.consistent, "{:?}", st.inconsistency);
        assert!(st.office.visible);
        assert!(!st.office.usable);
        assert_eq!(
            st.office.lock_reason.as_deref(),
            Some("office_locked_purchase_required")
        );
    }

    #[test]
    fn guest_with_office_unlocked_inconsistent() {
        let dir = tempdir().unwrap();
        let mut s = HumanSession::guest();
        s.office_unlocked = true; // invalid
        save_session(dir.path(), &s).unwrap();
        let st = main_chain_status(dir.path()).unwrap();
        assert!(!st.consistent);
    }
}
