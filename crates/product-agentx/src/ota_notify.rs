//! 系统通知总线（云端→本机 · Windows/macOS Action Center 同级模型）
//!
//! **系统层**拥有：发现、入队、去重、状态机、动作契约。  
//! **UI 层**只做：展示 toast / 通知中心、绑定 actions（不扩大能力）。
//!
//! 发现主路径（v1）：本机 poll 签名 CDN `latest.json`（与 OTA 同源）。  
//! 真 push 入队接口已预留：`ingest_push`（须未来云端签名/本机 HMAC；v1 仅 loopback/agent 注入）。

use crate::ota_product::{self, OtaCheckResult};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

/// 相对 AGENTX_HOME 的 inbox 路径。
pub const INBOX_REL: &str = "notify/inbox.json";
/// 默认保留条数上限（macOS/Windows 通知中心也有软上限）。
pub const DEFAULT_MAX_ITEMS: usize = 100;
/// 默认过期：14 天未处理则归档可被 prune。
pub const DEFAULT_TTL_DAYS: i64 = 14;

/// 通知类别（扩展点；v1 主打 system_update）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotifyCategory {
    SystemUpdate,
    Security,
    Agent,
    System,
    Info,
}

/// 严重级别（对标 Win toast / macOS urgency）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotifySeverity {
    Passive,
    Normal,
    Important,
    Critical,
}

/// 生命周期状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotifyState {
    Unread,
    Read,
    Dismissed,
    Later,
    Acted,
}

/// 通知动作（UI 绑定；执行仍走系统 API/CLI）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotifyAction {
    /// 稳定 id：`open_settings` · `apply_ota` · `apply_base` · `dismiss` · `later`
    pub id: String,
    pub label: String,
    /// `api` | `cli` | `deeplink` | `noop`
    pub kind: String,
    /// 例：`POST /api/v1/ax/ota/apply` 或 `agentx upgrade …`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    /// JSON body 模板（API）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<serde_json::Value>,
    /// 是否主按钮（UI 高亮）
    #[serde(default)]
    pub primary: bool,
}

fn default_created_at() -> DateTime<Utc> {
    Utc::now()
}

/// 单条系统通知。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SystemNotification {
    #[serde(default)]
    pub id: String,
    /// 幂等键：同类同版本只保留一条活跃（unread/read/later）
    #[serde(default)]
    pub dedupe_key: String,
    #[serde(default = "default_category_info")]
    pub category: NotifyCategory,
    #[serde(default = "default_severity_normal")]
    pub severity: NotifySeverity,
    #[serde(default = "default_state_unread")]
    pub state: NotifyState,
    pub title: String,
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title_en: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body_en: Option<String>,
    #[serde(default = "default_created_at")]
    pub created_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<DateTime<Utc>>,
    /// 来源：`cdn_poll` | `push` | `local` | `manual`
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub actions: Vec<NotifyAction>,
    /// 业务载荷（版本/product/channel/notes…）
    #[serde(default)]
    pub payload: serde_json::Value,
}

fn default_category_info() -> NotifyCategory {
    NotifyCategory::Info
}
fn default_severity_normal() -> NotifySeverity {
    NotifySeverity::Normal
}
fn default_state_unread() -> NotifyState {
    NotifyState::Unread
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotifyInbox {
    pub schema_version: String,
    pub updated_at: DateTime<Utc>,
    pub items: Vec<SystemNotification>,
}

impl Default for NotifyInbox {
    fn default() -> Self {
        Self {
            schema_version: "agentnet.system_notify.v1".into(),
            updated_at: Utc::now(),
            items: Vec::new(),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum NotifyError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("parse: {0}")]
    Parse(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("ota: {0}")]
    Ota(String),
}

#[derive(Debug, Clone, Serialize)]
pub struct PollResult {
    pub ok: bool,
    pub runtime_enqueued: bool,
    pub base_enqueued: bool,
    pub unread_count: usize,
    pub message: String,
    pub runtime_check: Option<OtaCheckResult>,
    pub base_check: Option<OtaCheckResult>,
}

#[derive(Debug, Clone, Serialize)]
pub struct UnreadSummary {
    pub unread_count: usize,
    pub important_unread: usize,
    pub has_system_update: bool,
    pub latest_id: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct ListFilter {
    pub unread_only: bool,
    pub category: Option<NotifyCategory>,
    pub include_dismissed: bool,
    pub limit: Option<usize>,
}

fn inbox_path(home: &Path) -> PathBuf {
    home.join(INBOX_REL)
}

fn lock_path(home: &Path) -> PathBuf {
    home.join("notify").join(".inbox.lock")
}

/// 简易文件锁（flock 风格 stub：创建 exclusive lock 文件）。
fn with_inbox_lock<T, F>(home: &Path, f: F) -> Result<T, NotifyError>
where
    F: FnOnce() -> Result<T, NotifyError>,
{
    let dir = home.join("notify");
    fs::create_dir_all(&dir)?;
    let lp = lock_path(home);
    let mut attempts = 0;
    loop {
        match OpenOptions::new().write(true).create_new(true).open(&lp) {
            Ok(mut file) => {
                let _ = writeln!(file, "{}", std::process::id());
                let out = f();
                let _ = fs::remove_file(&lp);
                return out;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                attempts += 1;
                if attempts > 50 {
                    // stale lock 兜底
                    let _ = fs::remove_file(&lp);
                    continue;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            Err(e) => return Err(NotifyError::Io(e)),
        }
    }
}

pub fn load_inbox(home: &Path) -> Result<NotifyInbox, NotifyError> {
    let path = inbox_path(home);
    if !path.is_file() {
        return Ok(NotifyInbox::default());
    }
    let mut raw = String::new();
    File::open(&path)?.read_to_string(&mut raw)?;
    if raw.trim().is_empty() {
        return Ok(NotifyInbox::default());
    }
    serde_json::from_str(&raw).map_err(|e| NotifyError::Parse(e.to_string()))
}

pub fn save_inbox(home: &Path, inbox: &mut NotifyInbox) -> Result<(), NotifyError> {
    let path = inbox_path(home);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    inbox.updated_at = Utc::now();
    // prune soft cap
    if inbox.items.len() > DEFAULT_MAX_ITEMS {
        // 优先丢 dismissed / acted，再丢最旧
        inbox.items.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        let mut kept = Vec::with_capacity(DEFAULT_MAX_ITEMS);
        for it in inbox.items.drain(..) {
            if kept.len() >= DEFAULT_MAX_ITEMS {
                break;
            }
            kept.push(it);
        }
        inbox.items = kept;
    }
    let tmp = path.with_extension("json.tmp");
    let body = serde_json::to_string_pretty(inbox)
        .map_err(|e| NotifyError::Parse(e.to_string()))?;
    fs::write(&tmp, body)?;
    fs::rename(&tmp, &path)?;
    Ok(())
}

fn active_states() -> [NotifyState; 3] {
    [NotifyState::Unread, NotifyState::Read, NotifyState::Later]
}

fn is_active(state: NotifyState) -> bool {
    active_states().contains(&state)
}

fn new_id(prefix: &str) -> String {
    format!(
        "{prefix}_{}",
        uuid::Uuid::new_v4().simple()
    )
}

fn default_actions_runtime(version: &str) -> Vec<NotifyAction> {
    vec![
        NotifyAction {
            id: "apply_ota".into(),
            label: "立即升级".into(),
            kind: "api".into(),
            target: Some("POST /api/v1/ax/ota/apply".into()),
            body: Some(serde_json::json!({"confirm": true})),
            primary: true,
        },
        NotifyAction {
            id: "open_settings".into(),
            label: "打开系统更新".into(),
            kind: "deeplink".into(),
            target: Some("agentos://settings/system-update".into()),
            body: None,
            primary: false,
        },
        NotifyAction {
            id: "later".into(),
            label: "稍后".into(),
            kind: "api".into(),
            target: Some("POST /api/v1/ax/notify/{id}/ack".into()),
            body: Some(serde_json::json!({"action":"later"})),
            primary: false,
        },
        NotifyAction {
            id: "dismiss".into(),
            label: "忽略".into(),
            kind: "api".into(),
            target: Some("POST /api/v1/ax/notify/{id}/ack".into()),
            body: Some(serde_json::json!({"action":"dismiss"})),
            primary: false,
        },
    ]
    .into_iter()
    .map(|mut a| {
        // version 写入 body 供 UI 展示（apply 仍走最新 latest）
        if a.id == "apply_ota" {
            if let Some(ref mut b) = a.body {
                if let Some(obj) = b.as_object_mut() {
                    obj.insert(
                        "hint_version".into(),
                        serde_json::Value::String(version.to_string()),
                    );
                }
            }
        }
        a
    })
    .collect()
}

fn default_actions_base(version: &str) -> Vec<NotifyAction> {
    vec![
        NotifyAction {
            id: "apply_base".into(),
            label: "安装底座安全更新".into(),
            kind: "api".into(),
            target: Some("POST /api/v1/ax/ota/base/apply".into()),
            body: Some(serde_json::json!({
                "confirm": true,
                "hint_version": version
            })),
            primary: true,
        },
        NotifyAction {
            id: "open_settings".into(),
            label: "打开系统更新".into(),
            kind: "deeplink".into(),
            target: Some("agentos://settings/system-update".into()),
            body: None,
            primary: false,
        },
        NotifyAction {
            id: "later".into(),
            label: "稍后".into(),
            kind: "api".into(),
            target: Some("POST /api/v1/ax/notify/{id}/ack".into()),
            body: Some(serde_json::json!({"action":"later"})),
            primary: false,
        },
        NotifyAction {
            id: "dismiss".into(),
            label: "忽略".into(),
            kind: "api".into(),
            target: Some("POST /api/v1/ax/notify/{id}/ack".into()),
            body: Some(serde_json::json!({"action":"dismiss"})),
            primary: false,
        },
    ]
}

/// 若同 dedupe_key 已有活跃项则刷新 body；否则入队新通知。返回是否新入队。
pub fn enqueue(home: &Path, mut n: SystemNotification) -> Result<bool, NotifyError> {
    with_inbox_lock(home, || {
        let mut inbox = load_inbox(home)?;
        if let Some(existing) = inbox
            .items
            .iter_mut()
            .find(|x| x.dedupe_key == n.dedupe_key && is_active(x.state))
        {
            // 刷新内容，保持 id 稳定便于 UI 订阅
            existing.title = n.title;
            existing.body = n.body;
            existing.title_en = n.title_en.take();
            existing.body_en = n.body_en.take();
            existing.severity = n.severity;
            existing.payload = n.payload;
            existing.actions = n.actions;
            existing.updated_at = Some(Utc::now());
            if existing.state == NotifyState::Later {
                // 云端再次确认仍有更新 → 重新提起
                existing.state = NotifyState::Unread;
            }
            save_inbox(home, &mut inbox)?;
            return Ok(false);
        }
        if n.id.is_empty() {
            n.id = new_id("n");
        }
        if n.expires_at.is_none() {
            n.expires_at = Some(Utc::now() + Duration::days(DEFAULT_TTL_DAYS));
        }
        inbox.items.insert(0, n);
        save_inbox(home, &mut inbox)?;
        Ok(true)
    })
}

/// 云端 push / agent 注入入口（v1：本机信任；后续加签名）。
pub fn ingest_push(home: &Path, mut n: SystemNotification) -> Result<SystemNotification, NotifyError> {
    if n.source.is_empty() {
        n.source = "push".into();
    }
    if n.id.is_empty() {
        n.id = new_id("n");
    }
    if n.dedupe_key.is_empty() {
        n.dedupe_key = format!("{}:{}", n.id, n.created_at.timestamp());
    }
    let id = n.id.clone();
    enqueue(home, n)?;
    let inbox = load_inbox(home)?;
    inbox
        .items
        .into_iter()
        .find(|x| x.id == id)
        .ok_or_else(|| NotifyError::NotFound(id))
}

fn build_runtime_notification(check: &OtaCheckResult) -> Option<SystemNotification> {
    if !check.update_available {
        return None;
    }
    let latest = check.latest.as_ref()?;
    let ver = &latest.version;
    let notes = latest.notes.clone().unwrap_or_default();
    let body = if notes.is_empty() {
        format!(
            "有可用系统更新 {}（本机 {}）。打开设置 → 系统更新，或点「立即升级」。",
            ver, check.current_version
        )
    } else {
        format!(
            "有可用系统更新 {}（本机 {}）。\n{}",
            ver, check.current_version, notes
        )
    };
    Some(SystemNotification {
        id: new_id("n"),
        dedupe_key: format!("system_update:agentx-runtime:{}", ver),
        category: NotifyCategory::SystemUpdate,
        severity: NotifySeverity::Important,
        state: NotifyState::Unread,
        title: "系统更新可用".into(),
        body,
        title_en: Some("System update available".into()),
        body_en: Some(format!(
            "Update {} is available (device {}). Open Settings → System Update.",
            ver, check.current_version
        )),
        created_at: Utc::now(),
        updated_at: None,
        expires_at: Some(Utc::now() + Duration::days(DEFAULT_TTL_DAYS)),
        source: "cdn_poll".into(),
        actions: default_actions_runtime(ver),
        payload: serde_json::json!({
            "product": latest.product,
            "channel": latest.channel,
            "from_version": check.current_version,
            "to_version": ver,
            "build": latest.build,
            "download_url": latest.download_url,
            "notes": latest.notes,
            "latest_index_url": check.latest_index_url,
        }),
    })
}

fn build_base_notification(check: &OtaCheckResult) -> Option<SystemNotification> {
    if !check.update_available {
        return None;
    }
    let latest = check.latest.as_ref()?;
    let ver = &latest.version;
    Some(SystemNotification {
        id: new_id("n"),
        dedupe_key: format!("system_update:agentos-base:{}", ver),
        category: NotifyCategory::Security,
        severity: NotifySeverity::Important,
        state: NotifyState::Unread,
        title: "底座安全更新可用".into(),
        body: format!(
            "有可用底座安全包 {}（本机 {}）。安装后可能需要重启。",
            ver, check.current_version
        ),
        title_en: Some("Base security update available".into()),
        body_en: Some(format!(
            "Base security package {} available (device {}). Restart may be required.",
            ver, check.current_version
        )),
        created_at: Utc::now(),
        updated_at: None,
        expires_at: Some(Utc::now() + Duration::days(DEFAULT_TTL_DAYS)),
        source: "cdn_poll".into(),
        actions: default_actions_base(ver),
        payload: serde_json::json!({
            "product": latest.product,
            "channel": latest.channel,
            "from_version": check.current_version,
            "to_version": ver,
            "build": latest.build,
            "kind": "base-security",
        }),
    })
}

/// 探测 CDN → 入队（runtime + base）。幂等。
pub fn poll_cloud_and_enqueue(home: &Path) -> Result<PollResult, NotifyError> {
    let runtime_check = ota_product::check_for_update(home)
        .map_err(|e| NotifyError::Ota(e.to_string()))?;
    let base_check = ota_product::check_for_base_update(home)
        .map_err(|e| NotifyError::Ota(e.to_string()))?;

    let mut runtime_enqueued = false;
    let mut base_enqueued = false;

    if let Some(n) = build_runtime_notification(&runtime_check) {
        runtime_enqueued = enqueue(home, n)?;
    }
    if let Some(n) = build_base_notification(&base_check) {
        base_enqueued = enqueue(home, n)?;
    }

    // 若本机已升到某版本：将对应 dedupe 活跃项标 acted
    reconcile_installed(home, &runtime_check.current_version, &base_check.current_version)?;

    let summary = unread_summary(home)?;
    let message = match (runtime_enqueued, base_enqueued) {
        (true, true) => "已入队 runtime + base 更新通知".into(),
        (true, false) => {
            if runtime_check.update_available {
                "已入队/刷新 runtime 更新通知".into()
            } else {
                "无 runtime 更新；base 无新入队".into()
            }
        }
        (false, true) => "已入队/刷新 base 更新通知".into(),
        (false, false) => {
            if runtime_check.update_available || base_check.update_available {
                "更新仍在，通知已存在（幂等未重复）".into()
            } else {
                "无可用更新".into()
            }
        }
    };

    Ok(PollResult {
        ok: true,
        runtime_enqueued,
        base_enqueued,
        unread_count: summary.unread_count,
        message,
        runtime_check: Some(runtime_check),
        base_check: Some(base_check),
    })
}

/// 本机版本追上后，把对应系统更新通知标为 acted。
fn reconcile_installed(
    home: &Path,
    runtime_ver: &str,
    base_ver: &str,
) -> Result<(), NotifyError> {
    with_inbox_lock(home, || {
        let mut inbox = load_inbox(home)?;
        let mut changed = false;
        for it in inbox.items.iter_mut() {
            if !is_active(it.state) {
                continue;
            }
            if it.category == NotifyCategory::SystemUpdate {
                if let Some(to) = it.payload.get("to_version").and_then(|v| v.as_str()) {
                    // 简单 semver 字符串相等或本机版本 == 通知目标
                    if to == runtime_ver {
                        it.state = NotifyState::Acted;
                        it.updated_at = Some(Utc::now());
                        changed = true;
                    }
                }
            }
            if it.category == NotifyCategory::Security {
                if let Some(to) = it.payload.get("to_version").and_then(|v| v.as_str()) {
                    if to == base_ver {
                        it.state = NotifyState::Acted;
                        it.updated_at = Some(Utc::now());
                        changed = true;
                    }
                }
            }
        }
        if changed {
            save_inbox(home, &mut inbox)?;
        }
        Ok(())
    })
}

pub fn list_notifications(home: &Path, filter: &ListFilter) -> Result<Vec<SystemNotification>, NotifyError> {
    let inbox = load_inbox(home)?;
    let mut items: Vec<_> = inbox
        .items
        .into_iter()
        .filter(|n| {
            if filter.unread_only && n.state != NotifyState::Unread {
                return false;
            }
            if !filter.include_dismissed
                && matches!(n.state, NotifyState::Dismissed | NotifyState::Acted)
            {
                return false;
            }
            if let Some(cat) = filter.category {
                if n.category != cat {
                    return false;
                }
            }
            true
        })
        .collect();
    items.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    if let Some(lim) = filter.limit {
        items.truncate(lim);
    }
    Ok(items)
}

pub fn unread_summary(home: &Path) -> Result<UnreadSummary, NotifyError> {
    let inbox = load_inbox(home)?;
    let unread: Vec<_> = inbox
        .items
        .iter()
        .filter(|n| n.state == NotifyState::Unread)
        .collect();
    let important_unread = unread
        .iter()
        .filter(|n| {
            matches!(
                n.severity,
                NotifySeverity::Important | NotifySeverity::Critical
            )
        })
        .count();
    let has_system_update = unread.iter().any(|n| {
        matches!(
            n.category,
            NotifyCategory::SystemUpdate | NotifyCategory::Security
        )
    });
    let latest_id = unread.first().map(|n| n.id.clone());
    Ok(UnreadSummary {
        unread_count: unread.len(),
        important_unread,
        has_system_update,
        latest_id,
    })
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct AckRequest {
    /// `read` | `dismiss` | `later` | `acted`
    pub action: String,
}

pub fn ack_notification(home: &Path, id: &str, action: &str) -> Result<SystemNotification, NotifyError> {
    let state = match action {
        "read" => NotifyState::Read,
        "dismiss" | "dismissed" => NotifyState::Dismissed,
        "later" => NotifyState::Later,
        "acted" | "act" => NotifyState::Acted,
        other => {
            return Err(NotifyError::Parse(format!(
                "unknown ack action '{other}' (use read|dismiss|later|acted)"
            )));
        }
    };
    with_inbox_lock(home, || {
        let mut inbox = load_inbox(home)?;
        let item = inbox
            .items
            .iter_mut()
            .find(|n| n.id == id)
            .ok_or_else(|| NotifyError::NotFound(id.to_string()))?;
        item.state = state;
        item.updated_at = Some(Utc::now());
        let out = item.clone();
        save_inbox(home, &mut inbox)?;
        Ok(out)
    })
}

pub fn get_notification(home: &Path, id: &str) -> Result<SystemNotification, NotifyError> {
    load_inbox(home)?
        .items
        .into_iter()
        .find(|n| n.id == id)
        .ok_or_else(|| NotifyError::NotFound(id.to_string()))
}

/// 清理过期 / acted 过久项。
pub fn prune_expired(home: &Path) -> Result<usize, NotifyError> {
    with_inbox_lock(home, || {
        let mut inbox = load_inbox(home)?;
        let now = Utc::now();
        let before = inbox.items.len();
        inbox.items.retain(|n| {
            if let Some(exp) = n.expires_at {
                if exp < now && !is_active(n.state) {
                    return false;
                }
            }
            true
        });
        let removed = before.saturating_sub(inbox.items.len());
        if removed > 0 {
            save_inbox(home, &mut inbox)?;
        }
        Ok(removed)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::SystemTime;

    fn tmp_home() -> PathBuf {
        let mut p = std::env::temp_dir();
        p.push(format!(
            "agentx-notify-test-{}",
            SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&p).unwrap();
        p
    }

    fn sample(dedupe: &str) -> SystemNotification {
        SystemNotification {
            id: new_id("n"),
            dedupe_key: dedupe.into(),
            category: NotifyCategory::SystemUpdate,
            severity: NotifySeverity::Important,
            state: NotifyState::Unread,
            title: "系统更新可用".into(),
            body: "v2".into(),
            title_en: None,
            body_en: None,
            created_at: Utc::now(),
            updated_at: None,
            expires_at: None,
            source: "local".into(),
            actions: default_actions_runtime("2.0.0"),
            payload: serde_json::json!({"to_version":"2.0.0","product":"agentx-runtime"}),
        }
    }

    #[test]
    fn enqueue_dedupes_active() {
        let home = tmp_home();
        assert!(enqueue(&home, sample("system_update:agentx-runtime:2.0.0")).unwrap());
        assert!(!enqueue(&home, sample("system_update:agentx-runtime:2.0.0")).unwrap());
        let list = list_notifications(&home, &ListFilter::default()).unwrap();
        assert_eq!(list.len(), 1);
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn ack_state_machine() {
        let home = tmp_home();
        let n = sample("k1");
        let id = n.id.clone();
        enqueue(&home, n).unwrap();
        let got = ack_notification(&home, &id, "later").unwrap();
        assert_eq!(got.state, NotifyState::Later);
        let got = ack_notification(&home, &id, "dismiss").unwrap();
        assert_eq!(got.state, NotifyState::Dismissed);
        let list = list_notifications(
            &home,
            &ListFilter {
                include_dismissed: false,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(list.is_empty());
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn unread_summary_counts() {
        let home = tmp_home();
        enqueue(&home, sample("a")).unwrap();
        enqueue(&home, sample("b")).unwrap();
        let s = unread_summary(&home).unwrap();
        assert_eq!(s.unread_count, 2);
        assert!(s.has_system_update);
        let _ = fs::remove_dir_all(&home);
    }
}
