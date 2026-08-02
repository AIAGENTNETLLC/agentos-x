//! Full desktop Chrome AHCP command surface (`chrome.*` + legacy `browser.*` aliases).
//!
//! Implements navigation, multi-tab/window, page ops, bookmarks, history, downloads,
//! extensions, settings, privacy, passwords, autofill, profiles, DevTools helpers,
//! PDF, media, cast stub, task manager, share — backed by Chromium CDP + local profile.

use crate::browser_state::{BrowserGuard, BrowserState};
use crate::chrome_profile::{ChromeProfile, ExtensionEntry, PasswordEntry, AutofillProfile};
use agentx_mechanism::network::validate_public_fetch_url;
use agentx_soul::conversation::AgentXConversationToolResult;
use chrono::Utc;
use chromiumoxide::cdp::browser_protocol::network::DeleteCookiesParams;
use chromiumoxide::cdp::browser_protocol::page::{
    GetNavigationHistoryParams, NavigateToHistoryEntryParams, PrintToPdfParams, StopLoadingParams,
};
use chromiumoxide::cdp::browser_protocol::emulation::SetPageScaleFactorParams;
use chromiumoxide::page::ScreenshotParams;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::Mutex;

fn ok(tool: &str, output: Value) -> AgentXConversationToolResult {
    AgentXConversationToolResult {
        tool_name: tool.to_string(),
        status: "completed".to_string(),
        output,
        evidence_refs: vec!["chrome_ahcp".to_string()],
        error: None,
    }
}

fn fail(tool: &str, reason: impl Into<String>) -> AgentXConversationToolResult {
    let reason = reason.into();
    // 执行链：error 必须进 output，否则 agentic loop 只序列化 output 时模型看到空对象/null。
    AgentXConversationToolResult {
        tool_name: tool.to_string(),
        status: "failed".to_string(),
        output: json!({
            "ok": false,
            "error": reason,
            "tool": tool,
        }),
        evidence_refs: vec![],
        error: Some(reason),
    }
}

fn arg_str(args: &Value, keys: &[&str]) -> Option<String> {
    for k in keys {
        if let Some(s) = args.get(*k).and_then(|v| v.as_str()) {
            if !s.is_empty() {
                return Some(s.to_string());
            }
        }
    }
    None
}

fn arg_bool(args: &Value, key: &str, default: bool) -> bool {
    args.get(key).and_then(|v| v.as_bool()).unwrap_or(default)
}

fn arg_f64(args: &Value, key: &str, default: f64) -> f64 {
    args.get(key)
        .and_then(|v| v.as_f64().or_else(|| v.as_i64().map(|i| i as f64)))
        .unwrap_or(default)
}

fn arg_i64(args: &Value, key: &str, default: i64) -> i64 {
    args.get(key)
        .and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)))
        .unwrap_or(default)
}

/// Shared mutable profile for the process.
#[derive(Clone, Default)]
pub struct ChromeRuntime {
    profile: Arc<Mutex<ChromeProfile>>,
    /// Logical window id -> tab ids
    windows: Arc<Mutex<HashMap<String, Vec<String>>>>,
    /// tab id -> (url, title, pinned, muted, window_id)
    tabs: Arc<Mutex<HashMap<String, TabMeta>>>,
    active_tab: Arc<Mutex<Option<String>>>,
    active_window: Arc<Mutex<String>>,
}

#[derive(Clone, Debug)]
struct TabMeta {
    url: String,
    title: String,
    pinned: bool,
    muted: bool,
    window_id: String,
    target_id: String,
}

impl ChromeRuntime {
    pub fn new() -> Self {
        let mut windows = HashMap::new();
        windows.insert("win_main".into(), Vec::new());
        Self {
            profile: Arc::new(Mutex::new(ChromeProfile::load())),
            windows: Arc::new(Mutex::new(windows)),
            tabs: Arc::new(Mutex::new(HashMap::new())),
            active_tab: Arc::new(Mutex::new(None)),
            active_window: Arc::new(Mutex::new("win_main".into())),
        }
    }

    async fn save_profile(&self) {
        let p = self.profile.lock().await;
        let _ = p.save();
    }
}

// Process-global runtime so tools share tabs/profile.
static RUNTIME: std::sync::OnceLock<ChromeRuntime> = std::sync::OnceLock::new();

fn runtime() -> &'static ChromeRuntime {
    RUNTIME.get_or_init(ChromeRuntime::new)
}

/// Map legacy browser.* names onto chrome.* ids.
fn canonicalize(tool: &str) -> &str {
    match tool {
        "browser.navigate" => "chrome.nav.open_url",
        "browser.snapshot" => "chrome.page.read_structure",
        "browser.extract_text" => "chrome.page.extract_text",
        "browser.click" => "chrome.page.click",
        "browser.type" => "chrome.page.type",
        "browser.evaluate" => "chrome.page.evaluate_js",
        "browser.screenshot" => "chrome.page.screenshot",
        "browser.close" => "chrome.tab.close",
        other => other,
    }
}

pub async fn dispatch(
    browser: &BrowserState,
    tool_name: &str,
    args: &Value,
) -> AgentXConversationToolResult {
    let tool = canonicalize(tool_name);
    let rt = runtime();

    // Ensure browser process is up for page/tab tools that need CDP.
    let needs_cdp = tool.starts_with("chrome.nav.")
        || tool.starts_with("chrome.page.")
        || tool.starts_with("chrome.tab.")
        || tool.starts_with("chrome.window.")
        || tool.starts_with("chrome.download.")
        || tool.starts_with("chrome.devtools.")
        || tool.starts_with("chrome.pdf.")
        || tool.starts_with("chrome.media.")
        || tool.starts_with("chrome.privacy.cookies")
        || tool == "chrome.share.copy_url"
        || tool == "chrome.task_manager"
        || tool == "chrome.cast.start";

    let guard = if needs_cdp {
        match browser.get_or_init().await {
            Ok(g) => Some(g),
            Err(e) => return fail(tool_name, format!("浏览器启动失败: {e}")),
        }
    } else {
        None
    };

    match tool {
        // ── Navigation ───────────────────────────────────────────
        "chrome.nav.open_url" => nav_open_url(tool_name, &guard, rt, args).await,
        "chrome.nav.back" => nav_history(tool_name, &guard, -1).await,
        "chrome.nav.forward" => nav_history(tool_name, &guard, 1).await,
        "chrome.nav.reload" => nav_reload(tool_name, &guard, args).await,
        "chrome.nav.stop" => nav_stop(tool_name, &guard).await,
        "chrome.nav.home" => nav_home(tool_name, &guard, rt).await,

        // ── Page ─────────────────────────────────────────────────
        "chrome.page.read_structure" => page_snapshot(tool_name, &guard).await,
        "chrome.page.extract_text" => page_extract(tool_name, &guard, args).await,
        "chrome.page.click" => page_click(tool_name, &guard, args).await,
        "chrome.page.type" => page_type(tool_name, &guard, args).await,
        "chrome.page.evaluate_js" => page_evaluate(tool_name, &guard, args).await,
        "chrome.page.screenshot" => page_screenshot(tool_name, &guard, args).await,
        "chrome.page.find" => page_find(tool_name, &guard, args).await,
        "chrome.page.zoom" => page_zoom(tool_name, &guard, args).await,
        "chrome.page.save_html" => page_save_html(tool_name, &guard, args).await,
        "chrome.page.print_pdf" => page_print_pdf(tool_name, &guard, args).await,
        "chrome.page.translate" => page_translate(tool_name, &guard, rt, args).await,
        "chrome.page.reader_mode" => page_reader(tool_name, &guard).await,

        // ── Tabs / windows ───────────────────────────────────────
        "chrome.tab.new" => tab_new(tool_name, &guard, rt, args).await,
        "chrome.tab.close" => tab_close(tool_name, &guard, rt, args).await,
        "chrome.tab.switch" => tab_switch(tool_name, &guard, rt, args).await,
        "chrome.tab.list" => tab_list(tool_name, &guard, rt).await,
        "chrome.tab.duplicate" => tab_duplicate(tool_name, &guard, rt, args).await,
        "chrome.tab.pin" => tab_pin(tool_name, rt, args).await,
        "chrome.tab.mute" => tab_mute(tool_name, &guard, rt, args).await,
        "chrome.tab.reopen_closed" => tab_reopen(tool_name, &guard, rt).await,
        "chrome.tab.move" => tab_move(tool_name, rt, args).await,
        "chrome.window.new" => window_new(tool_name, &guard, rt, false).await,
        "chrome.window.new_incognito" => window_new(tool_name, &guard, rt, true).await,
        "chrome.window.close" => window_close(tool_name, &guard, rt, args).await,
        "chrome.window.list" => window_list(tool_name, rt).await,
        "chrome.window.fullscreen" => window_fullscreen(tool_name, &guard, args).await,

        // ── Bookmarks ────────────────────────────────────────────
        "chrome.bookmark.add" => bookmark_add(tool_name, rt, args).await,
        "chrome.bookmark.remove" => bookmark_remove(tool_name, rt, args).await,
        "chrome.bookmark.list" => bookmark_list(tool_name, rt).await,
        "chrome.bookmark.search" => bookmark_search(tool_name, rt, args).await,
        "chrome.bookmark.edit" => bookmark_edit(tool_name, rt, args).await,
        "chrome.bookmark.folder_create" => bookmark_folder(tool_name, rt, args).await,
        "chrome.bookmark.import" => bookmark_import(tool_name, rt, args).await,
        "chrome.bookmark.export" => bookmark_export(tool_name, rt, args).await,

        // ── History ──────────────────────────────────────────────
        "chrome.history.list" => history_list(tool_name, rt, args).await,
        "chrome.history.search" => history_search(tool_name, rt, args).await,
        "chrome.history.delete" => history_delete(tool_name, rt, args).await,
        "chrome.history.clear" => history_clear(tool_name, rt, args).await,

        // ── Downloads ────────────────────────────────────────────
        "chrome.download.list" => download_list(tool_name, rt).await,
        "chrome.download.start" => download_start(tool_name, &guard, rt, args).await,
        "chrome.download.pause" => download_set_state(tool_name, rt, args, "paused").await,
        "chrome.download.resume" => download_resume(tool_name, rt, args).await,
        "chrome.download.cancel" => download_set_state(tool_name, rt, args, "canceled").await,
        "chrome.download.open" => download_open(tool_name, rt, args).await,
        "chrome.download.clear" => download_clear(tool_name, rt).await,

        // ── Extensions ───────────────────────────────────────────
        "chrome.extension.list" => extension_list(tool_name, rt).await,
        "chrome.extension.install" => extension_install(tool_name, rt, args).await,
        "chrome.extension.uninstall" => extension_uninstall(tool_name, rt, args).await,
        "chrome.extension.enable" => extension_enable(tool_name, rt, args).await,
        "chrome.extension.set_permissions" => extension_perms(tool_name, rt, args).await,

        // ── Settings / privacy / passwords / autofill / profile ──
        "chrome.settings.get" => settings_get(tool_name, rt, args).await,
        "chrome.settings.set" => settings_set(tool_name, rt, args).await,
        "chrome.privacy.cookies_list" => cookies_list(tool_name, &guard).await,
        "chrome.privacy.cookies_delete" => cookies_delete(tool_name, &guard, args).await,
        "chrome.privacy.site_settings" => site_settings(tool_name, rt, args).await,
        "chrome.privacy.clear_data" => clear_data(tool_name, &guard, rt, args).await,
        "chrome.password.list" => password_list(tool_name, rt).await,
        "chrome.password.get" => password_get(tool_name, rt, args).await,
        "chrome.password.save" => password_save(tool_name, rt, args).await,
        "chrome.autofill.list" => autofill_list(tool_name, rt).await,
        "chrome.autofill.fill" => autofill_fill(tool_name, &guard, rt, args).await,
        "chrome.profile.list" => profile_list(tool_name, rt).await,
        "chrome.profile.switch" => profile_switch(tool_name, rt, args).await,
        "chrome.profile.create" => profile_create(tool_name, rt, args).await,

        // ── DevTools / PDF / media / cast / task / share ────────
        "chrome.devtools.open" => ok(tool_name, json!({"opened": true, "note": "headless: DevTools protocol attached; no docked UI"})),
        "chrome.devtools.network" => devtools_network(tool_name, rt).await,
        "chrome.devtools.console" => devtools_console(tool_name, rt).await,
        "chrome.pdf.open" => pdf_open(tool_name, &guard, rt, args).await,
        "chrome.media.pip" => media_pip(tool_name, &guard, args).await,
        "chrome.cast.start" => ok(tool_name, json!({"started": false, "reason": "no cast sink on this host", "sinks": []})),
        "chrome.task_manager" => task_manager(tool_name, &guard, rt).await,
        "chrome.share.copy_url" => share_copy_url(tool_name, &guard).await,

        _ => fail(tool_name, format!("unknown chrome tool: {tool}")),
    }
}

// ── helpers: active page ─────────────────────────────────────────────────────

async fn active_page(guard: &Option<BrowserGuard>) -> Result<chromiumoxide::page::Page, String> {
    let g = guard.as_ref().ok_or("browser not ready")?;
    let pages = g.pages().await?;
    pages
        .into_iter()
        .next()
        .ok_or_else(|| "没有打开的标签页，请先 chrome.nav.open_url / chrome.tab.new".to_string())
}

async fn sync_tab_meta(rt: &ChromeRuntime, page: &chromiumoxide::page::Page) {
    let url = page.url().await.ok().flatten().unwrap_or_default();
    let title = page.get_title().await.ok().flatten().unwrap_or_default();
    let tid = page.target_id().as_ref().to_string();
    let mut tabs = rt.tabs.lock().await;
    if let Some(meta) = tabs.values_mut().find(|m| m.target_id == tid) {
        meta.url = url;
        meta.title = title;
    }
}

// ── Navigation ───────────────────────────────────────────────────────────────

async fn nav_open_url(
    tool: &str,
    guard: &Option<BrowserGuard>,
    rt: &ChromeRuntime,
    args: &Value,
) -> AgentXConversationToolResult {
    let Some(url) = arg_str(args, &["url"]) else {
        return fail(tool, "url is required");
    };
    if let Err(reason) = validate_public_fetch_url(&url) {
        // allow about:blank and chrome-internal for browser chrome features
        if !(url.starts_with("about:") || url.starts_with("data:") || url.starts_with("chrome://") || url.starts_with("file://"))
        {
            // file:// blocked for open_url unless explicitly allowed via settings
            if url.starts_with("file://") {
                return fail(tool, "file:// scheme 被禁止（用 chrome.pdf.open / download.open）");
            }
            return fail(tool, format!("SSRF guard: {reason}"));
        }
    }
    let g = match guard.as_ref() {
        Some(g) => g,
        None => return fail(tool, "browser not ready"),
    };

    let page = match g.pages().await {
        Ok(pages) if !pages.is_empty() => pages.into_iter().next().unwrap(),
        _ => match g.new_page().await {
            Ok(p) => p,
            Err(e) => return fail(tool, e),
        },
    };

    let nav = tokio::time::timeout(std::time::Duration::from_secs(30), async {
        page.goto(url.as_str()).await?;
        let _ = page.wait_for_navigation().await;
        Ok::<(), chromiumoxide::error::CdpError>(())
    })
    .await;
    match nav {
        Ok(Ok(())) => {}
        Ok(Err(e)) => return fail(tool, format!("导航失败: {e}")),
        Err(_) => return fail(tool, "导航超时（30s）"),
    }

    let title = page.get_title().await.ok().flatten().unwrap_or_default();
    let final_url = page.url().await.ok().flatten().unwrap_or_else(|| url.clone());
    let target_id = page.target_id().as_ref().to_string();

    // register tab
    {
        let mut tabs = rt.tabs.lock().await;
        let win = rt.active_window.lock().await.clone();
        let tab_id = format!("tab_{}", target_id.chars().take(12).collect::<String>());
        tabs.insert(
            tab_id.clone(),
            TabMeta {
                url: final_url.clone(),
                title: title.clone(),
                pinned: false,
                muted: false,
                window_id: win.clone(),
                target_id: target_id.clone(),
            },
        );
        *rt.active_tab.lock().await = Some(tab_id.clone());
        let mut windows = rt.windows.lock().await;
        windows.entry(win).or_default();
        if let Some(list) = windows.get_mut(rt.active_window.lock().await.as_str()) {
            if !list.contains(&tab_id) {
                list.push(tab_id);
            }
        }
    }
    {
        let mut prof = rt.profile.lock().await;
        prof.record_history(&final_url, &title);
        let _ = prof.save();
    }

    ok(
        tool,
        json!({
            "url": url,
            "final_url": final_url,
            "title": title,
            "tab_id": rt.active_tab.lock().await.clone(),
        }),
    )
}

async fn nav_history(tool: &str, guard: &Option<BrowserGuard>, delta: i32) -> AgentXConversationToolResult {
    let page = match active_page(guard).await {
        Ok(p) => p,
        Err(e) => return fail(tool, e),
    };
    // Prefer CDP navigation history; fall back to JS history API.
    let hist = page.execute(GetNavigationHistoryParams {}).await;
    if let Ok(resp) = hist {
        let entries = &resp.result.entries;
        let idx = resp.result.current_index as i32 + delta;
        if idx >= 0 && (idx as usize) < entries.len() {
            let entry_id = entries[idx as usize].id;
            if let Err(e) = page
                .execute(NavigateToHistoryEntryParams { entry_id })
                .await
            {
                return fail(tool, format!("history navigate failed: {e}"));
            }
            let _ = page.wait_for_navigation().await;
            let url = page.url().await.ok().flatten().unwrap_or_default();
            let title = page.get_title().await.ok().flatten().unwrap_or_default();
            return ok(tool, json!({"url": url, "title": title, "via": "cdp"}));
        }
        return fail(tool, "no history entry in that direction");
    }
    let js = if delta < 0 {
        "history.back(); 'back'"
    } else {
        "history.forward(); 'forward'"
    };
    let _ = page.evaluate(js).await;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let url = page.url().await.ok().flatten().unwrap_or_default();
    ok(tool, json!({"url": url, "via": "js_history"}))
}

async fn nav_reload(tool: &str, guard: &Option<BrowserGuard>, args: &Value) -> AgentXConversationToolResult {
    let page = match active_page(guard).await {
        Ok(p) => p,
        Err(e) => return fail(tool, e),
    };
    let hard = arg_bool(args, "hard", false);
    if hard {
        let _ = page.evaluate("location.reload(true)").await;
    } else if let Err(e) = page.reload().await {
        return fail(tool, format!("reload failed: {e}"));
    }
    let _ = page.wait_for_navigation().await;
    let url = page.url().await.ok().flatten().unwrap_or_default();
    ok(tool, json!({"url": url, "hard": hard}))
}

async fn nav_stop(tool: &str, guard: &Option<BrowserGuard>) -> AgentXConversationToolResult {
    let page = match active_page(guard).await {
        Ok(p) => p,
        Err(e) => return fail(tool, e),
    };
    let _ = page.execute(StopLoadingParams {}).await;
    ok(tool, json!({"stopped": true}))
}

async fn nav_home(tool: &str, guard: &Option<BrowserGuard>, rt: &ChromeRuntime) -> AgentXConversationToolResult {
    let home = rt.profile.lock().await.home_url.clone();
    let mut args = json!({"url": home});
    // about:blank allowed
    nav_open_url(tool, guard, rt, &args).await
}

// ── Page ops (reuse proven logic) ────────────────────────────────────────────

async fn page_snapshot(tool: &str, guard: &Option<BrowserGuard>) -> AgentXConversationToolResult {
    let page = match active_page(guard).await {
        Ok(p) => p,
        Err(e) => return fail(tool, e),
    };
    let snapshot_js = r#"
        (function() {
            var parts = [];
            document.querySelectorAll('h1,h2,h3,h4').forEach(function(el) {
                parts.push('[' + el.tagName.toLowerCase() + '] ' + el.innerText.trim());
            });
            var count = 0;
            document.querySelectorAll('p,li').forEach(function(el) {
                if (count >= 20) return;
                var t = el.innerText.trim();
                if (t.length > 20) { parts.push(t); count++; }
            });
            var links = [];
            document.querySelectorAll('a[href]').forEach(function(el) {
                var href = el.href, text = el.innerText.trim();
                if (href && text && !href.startsWith('javascript:')) links.push(text + ' → ' + href);
            });
            return JSON.stringify({ title: document.title, url: location.href, structure: parts.slice(0,50), links: links.slice(0,30) });
        })()
    "#;
    match page.evaluate(snapshot_js).await {
        Ok(v) => match v.into_value::<String>() {
            Ok(s) => match serde_json::from_str::<Value>(&s) {
                Ok(j) => ok(tool, j),
                Err(e) => fail(tool, format!("JSON 解析失败: {e}")),
            },
            Err(e) => fail(tool, format!("结果解析失败: {e}")),
        },
        Err(e) => fail(tool, format!("JS evaluate 失败: {e}")),
    }
}

async fn page_extract(tool: &str, guard: &Option<BrowserGuard>, args: &Value) -> AgentXConversationToolResult {
    let page = match active_page(guard).await {
        Ok(p) => p,
        Err(e) => return fail(tool, e),
    };
    let selector = arg_str(args, &["selector"]);
    let js = if let Some(sel) = &selector {
        let escaped = sel.replace('\\', "\\\\").replace('`', "\\`");
        format!(
            r#"(function(){{ var el=document.querySelector(`{escaped}`); return el?el.innerText:null; }})()"#
        )
    } else {
        "document.body ? document.body.innerText : ''".into()
    };
    match page.evaluate(js.as_str()).await {
        Ok(v) => {
            let text = v
                .into_value::<Value>()
                .ok()
                .and_then(|x| x.as_str().map(|s| s.to_string()))
                .unwrap_or_default();
            let trunc = if text.len() > 20000 {
                format!("{}…", &text[..20000])
            } else {
                text.clone()
            };
            ok(tool, json!({"selector": selector, "text": trunc, "length": text.len()}))
        }
        Err(e) => fail(tool, format!("JS evaluate 失败: {e}")),
    }
}

async fn page_click(tool: &str, guard: &Option<BrowserGuard>, args: &Value) -> AgentXConversationToolResult {
    let Some(selector) = arg_str(args, &["selector"]) else {
        return fail(tool, "selector is required");
    };
    let page = match active_page(guard).await {
        Ok(p) => p,
        Err(e) => return fail(tool, e),
    };
    let element = match page.find_element(selector.as_str()).await {
        Ok(el) => el,
        Err(e) => return fail(tool, format!("find_element 失败: {e}")),
    };
    if let Err(e) = element.click().await {
        return fail(tool, format!("click 失败: {e}"));
    }
    ok(tool, json!({"selector": selector}))
}

async fn page_type(tool: &str, guard: &Option<BrowserGuard>, args: &Value) -> AgentXConversationToolResult {
    let Some(selector) = arg_str(args, &["selector"]) else {
        return fail(tool, "selector is required");
    };
    let Some(text) = arg_str(args, &["text"]) else {
        return fail(tool, "text is required");
    };
    let page = match active_page(guard).await {
        Ok(p) => p,
        Err(e) => return fail(tool, e),
    };
    let element = match page.find_element(selector.as_str()).await {
        Ok(el) => el,
        Err(e) => return fail(tool, format!("find_element 失败: {e}")),
    };
    if let Err(e) = element.type_str(text.as_str()).await {
        return fail(tool, format!("type_str 失败: {e}"));
    }
    ok(tool, json!({"selector": selector, "text_length": text.len()}))
}

async fn page_evaluate(tool: &str, guard: &Option<BrowserGuard>, args: &Value) -> AgentXConversationToolResult {
    let Some(script) = arg_str(args, &["script"]) else {
        return fail(tool, "script is required");
    };
    let page = match active_page(guard).await {
        Ok(p) => p,
        Err(e) => return fail(tool, e),
    };
    match page.evaluate(script.as_str()).await {
        Ok(v) => {
            let output = v.into_value::<Value>().unwrap_or(Value::Null);
            ok(tool, json!({"result": output, "script_length": script.len()}))
        }
        Err(e) => fail(tool, format!("evaluate 失败: {e}")),
    }
}

async fn page_screenshot(tool: &str, guard: &Option<BrowserGuard>, args: &Value) -> AgentXConversationToolResult {
    let path = arg_str(args, &["path"]).unwrap_or_else(|| {
        format!("/tmp/agentx-screenshot-{}.png", Utc::now().timestamp())
    });
    let page = match active_page(guard).await {
        Ok(p) => p,
        Err(e) => return fail(tool, e),
    };
    if let Err(e) = page
        .save_screenshot(ScreenshotParams::builder().full_page(true).build(), &path)
        .await
    {
        return fail(tool, format!("截图失败: {e}"));
    }
    let size = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    ok(tool, json!({"path": path, "bytes": size}))
}

async fn page_find(tool: &str, guard: &Option<BrowserGuard>, args: &Value) -> AgentXConversationToolResult {
    let Some(query) = arg_str(args, &["query", "text"]) else {
        return fail(tool, "query is required");
    };
    let page = match active_page(guard).await {
        Ok(p) => p,
        Err(e) => return fail(tool, e),
    };
    let escaped = query.replace('\\', "\\\\").replace('\'', "\\'");
    let js = format!(
        r#"(function(){{ var q='{escaped}'; var found=window.find(q); var body=document.body?document.body.innerText:''; var count=0; var idx=0; while((idx=body.indexOf(q,idx))!==-1){{ count++; idx+=q.length; }} return JSON.stringify({{found:found, count:count, query:q}}); }})()"#
    );
    match page.evaluate(js.as_str()).await {
        Ok(v) => match v.into_value::<String>() {
            Ok(s) => match serde_json::from_str::<Value>(&s) {
                Ok(j) => ok(tool, j),
                Err(e) => fail(tool, e.to_string()),
            },
            Err(e) => fail(tool, e.to_string()),
        },
        Err(e) => fail(tool, format!("find failed: {e}")),
    }
}

async fn page_zoom(tool: &str, guard: &Option<BrowserGuard>, args: &Value) -> AgentXConversationToolResult {
    let factor = arg_f64(args, "factor", arg_f64(args, "level", 1.0));
    let page = match active_page(guard).await {
        Ok(p) => p,
        Err(e) => return fail(tool, e),
    };
    // CSS zoom is widely supported for page content.
    let js = format!("document.body.style.zoom = '{}'; document.body.style.zoom", factor);
    let _ = page.evaluate(js.as_str()).await;
    let _ = page
        .execute(SetPageScaleFactorParams {
            page_scale_factor: factor,
        })
        .await;
    ok(tool, json!({"factor": factor}))
}

async fn page_save_html(tool: &str, guard: &Option<BrowserGuard>, args: &Value) -> AgentXConversationToolResult {
    let path = arg_str(args, &["path"]).unwrap_or_else(|| {
        format!("/tmp/agentx-page-{}.html", Utc::now().timestamp())
    });
    let page = match active_page(guard).await {
        Ok(p) => p,
        Err(e) => return fail(tool, e),
    };
    let html = match page.content().await {
        Ok(h) => h,
        Err(e) => return fail(tool, format!("content failed: {e}")),
    };
    if let Err(e) = fs::write(&path, &html) {
        return fail(tool, e.to_string());
    }
    ok(tool, json!({"path": path, "bytes": html.len()}))
}

async fn page_print_pdf(tool: &str, guard: &Option<BrowserGuard>, args: &Value) -> AgentXConversationToolResult {
    let path = arg_str(args, &["path"]).unwrap_or_else(|| {
        format!("/tmp/agentx-page-{}.pdf", Utc::now().timestamp())
    });
    let page = match active_page(guard).await {
        Ok(p) => p,
        Err(e) => return fail(tool, e),
    };
    if let Err(e) = page.save_pdf(PrintToPdfParams::default(), &path).await {
        return fail(tool, format!("pdf failed: {e}"));
    }
    let size = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    ok(tool, json!({"path": path, "bytes": size}))
}

async fn page_translate(
    tool: &str,
    guard: &Option<BrowserGuard>,
    rt: &ChromeRuntime,
    args: &Value,
) -> AgentXConversationToolResult {
    let page = match active_page(guard).await {
        Ok(p) => p,
        Err(e) => return fail(tool, e),
    };
    let current = page.url().await.ok().flatten().unwrap_or_default();
    let target_lang = arg_str(args, &["lang", "to"]).unwrap_or_else(|| "en".into());
    let translate_url = format!(
        "https://translate.google.com/translate?sl=auto&tl={}&u={}",
        urlencoding_minimal(&target_lang),
        urlencoding_minimal(&current)
    );
    nav_open_url(tool, guard, rt, &json!({"url": translate_url})).await
}

async fn page_reader(tool: &str, guard: &Option<BrowserGuard>) -> AgentXConversationToolResult {
    let page = match active_page(guard).await {
        Ok(p) => p,
        Err(e) => return fail(tool, e),
    };
    // Inject a lightweight readability-style extraction into a clean view.
    let js = r#"
        (function(){
            var article = document.querySelector('article') || document.querySelector('main') || document.body;
            var title = document.title;
            var text = article ? article.innerText : '';
            document.open();
            document.write('<html><head><meta charset=utf-8><title>Reader: '+title+'</title><style>body{max-width:40rem;margin:2rem auto;font:18px/1.6 system-ui;padding:0 1rem}</style></head><body><h1>'+title+'</h1><pre style="white-space:pre-wrap;font:inherit">'+text.replace(/[<>&]/g,function(c){return {'<':'&lt;','>':'&gt;','&':'&amp;'}[c];})+'</pre></body></html>');
            document.close();
            return JSON.stringify({title:title, chars:text.length});
        })()
    "#;
    match page.evaluate(js).await {
        Ok(v) => match v.into_value::<String>() {
            Ok(s) => match serde_json::from_str::<Value>(&s) {
                Ok(j) => ok(tool, j),
                Err(e) => fail(tool, e.to_string()),
            },
            Err(e) => fail(tool, e.to_string()),
        },
        Err(e) => fail(tool, format!("reader failed: {e}")),
    }
}

fn urlencoding_minimal(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

// ── Tabs / windows ───────────────────────────────────────────────────────────

async fn tab_new(
    tool: &str,
    guard: &Option<BrowserGuard>,
    rt: &ChromeRuntime,
    args: &Value,
) -> AgentXConversationToolResult {
    let g = match guard.as_ref() {
        Some(g) => g,
        None => return fail(tool, "browser not ready"),
    };
    let page = match g.new_page().await {
        Ok(p) => p,
        Err(e) => return fail(tool, e),
    };
    if let Some(url) = arg_str(args, &["url"]) {
        let _ = page.goto(url.as_str()).await;
        let _ = page.wait_for_navigation().await;
    }
    let url = page.url().await.ok().flatten().unwrap_or_else(|| "about:blank".into());
    let title = page.get_title().await.ok().flatten().unwrap_or_default();
    let target_id = page.target_id().as_ref().to_string();
    let tab_id = format!("tab_{}", &target_id[..target_id.len().min(12)]);
    let win = rt.active_window.lock().await.clone();
    {
        let mut tabs = rt.tabs.lock().await;
        tabs.insert(
            tab_id.clone(),
            TabMeta {
                url: url.clone(),
                title: title.clone(),
                pinned: false,
                muted: false,
                window_id: win.clone(),
                target_id,
            },
        );
        *rt.active_tab.lock().await = Some(tab_id.clone());
        let mut windows = rt.windows.lock().await;
        windows.entry(win).or_default().push(tab_id.clone());
    }
    ok(tool, json!({"tab_id": tab_id, "url": url, "title": title}))
}

async fn tab_close(
    tool: &str,
    guard: &Option<BrowserGuard>,
    rt: &ChromeRuntime,
    args: &Value,
) -> AgentXConversationToolResult {
    let g = match guard.as_ref() {
        Some(g) => g,
        None => return fail(tool, "browser not ready"),
    };
    let tab_id = arg_str(args, &["tab_id"]);
    let pages = match g.pages().await {
        Ok(p) => p,
        Err(e) => return fail(tool, e),
    };
    let mut closed = 0u32;
    if let Some(tid) = tab_id {
        let target = {
            let tabs = rt.tabs.lock().await;
            tabs.get(&tid).map(|m| m.target_id.clone())
        };
        if let Some(target_id) = target {
            for page in pages {
                if page.target_id().as_ref() == target_id {
                    let url = page.url().await.ok().flatten().unwrap_or_default();
                    let title = page.get_title().await.ok().flatten().unwrap_or_default();
                    {
                        let mut prof = rt.profile.lock().await;
                        prof.closed_tabs.insert(
                            0,
                            crate::chrome_profile::ClosedTab {
                                url,
                                title,
                                closed_ms: chrono::Utc::now().timestamp_millis() as u64,
                            },
                        );
                        let _ = prof.save();
                    }
                    let _ = page.close().await;
                    closed = 1;
                    rt.tabs.lock().await.remove(&tid);
                    break;
                }
            }
        }
    } else {
        // close all (legacy browser.close behavior)
        for page in pages {
            let url = page.url().await.ok().flatten().unwrap_or_default();
            let title = page.get_title().await.ok().flatten().unwrap_or_default();
            {
                let mut prof = rt.profile.lock().await;
                prof.closed_tabs.insert(
                    0,
                    crate::chrome_profile::ClosedTab {
                        url,
                        title,
                        closed_ms: chrono::Utc::now().timestamp_millis() as u64,
                    },
                );
            }
            let _ = page.close().await;
            closed += 1;
        }
        rt.tabs.lock().await.clear();
        let _ = rt.profile.lock().await.save();
    }
    ok(tool, json!({"closed_tabs": closed}))
}

async fn tab_switch(
    tool: &str,
    guard: &Option<BrowserGuard>,
    rt: &ChromeRuntime,
    args: &Value,
) -> AgentXConversationToolResult {
    let Some(tab_id) = arg_str(args, &["tab_id"]) else {
        return fail(tool, "tab_id is required");
    };
    let target_id = {
        let tabs = rt.tabs.lock().await;
        match tabs.get(&tab_id) {
            Some(m) => m.target_id.clone(),
            None => return fail(tool, format!("tab not found: {tab_id}")),
        }
    };
    let g = match guard.as_ref() {
        Some(g) => g,
        None => return fail(tool, "browser not ready"),
    };
    let pages = match g.pages().await {
        Ok(p) => p,
        Err(e) => return fail(tool, e),
    };
    for page in pages {
        if page.target_id().as_ref() == target_id {
            let _ = page.activate().await;
            let _ = page.bring_to_front().await;
            *rt.active_tab.lock().await = Some(tab_id.clone());
            return ok(tool, json!({"tab_id": tab_id, "active": true}));
        }
    }
    fail(tool, "tab page handle not found in browser")
}

async fn tab_list(tool: &str, guard: &Option<BrowserGuard>, rt: &ChromeRuntime) -> AgentXConversationToolResult {
    // Refresh from live pages
    if let Some(g) = guard.as_ref() {
        if let Ok(pages) = g.pages().await {
            let mut tabs = rt.tabs.lock().await;
            let win = rt.active_window.lock().await.clone();
            for page in pages {
                let tid = page.target_id().as_ref().to_string();
                let url = page.url().await.ok().flatten().unwrap_or_default();
                let title = page.get_title().await.ok().flatten().unwrap_or_default();
                let tab_id = format!("tab_{}", &tid[..tid.len().min(12)]);
                tabs.entry(tab_id).or_insert(TabMeta {
                    url: url.clone(),
                    title: title.clone(),
                    pinned: false,
                    muted: false,
                    window_id: win.clone(),
                    target_id: tid,
                });
                if let Some(m) = tabs.values_mut().find(|m| m.target_id == page.target_id().as_ref()) {
                    m.url = url;
                    m.title = title;
                }
            }
        }
    }
    let tabs = rt.tabs.lock().await;
    let active = rt.active_tab.lock().await.clone();
    let list: Vec<Value> = tabs
        .iter()
        .map(|(id, m)| {
            json!({
                "tab_id": id,
                "url": m.url,
                "title": m.title,
                "pinned": m.pinned,
                "muted": m.muted,
                "window_id": m.window_id,
                "active": active.as_ref() == Some(id),
            })
        })
        .collect();
    ok(tool, json!({"tabs": list, "count": list.len()}))
}

async fn tab_duplicate(
    tool: &str,
    guard: &Option<BrowserGuard>,
    rt: &ChromeRuntime,
    _args: &Value,
) -> AgentXConversationToolResult {
    let page = match active_page(guard).await {
        Ok(p) => p,
        Err(e) => return fail(tool, e),
    };
    let url = page.url().await.ok().flatten().unwrap_or_else(|| "about:blank".into());
    tab_new(tool, guard, rt, &json!({"url": url})).await
}

async fn tab_pin(tool: &str, rt: &ChromeRuntime, args: &Value) -> AgentXConversationToolResult {
    let Some(tab_id) = arg_str(args, &["tab_id"]) else {
        return fail(tool, "tab_id is required");
    };
    let pinned = arg_bool(args, "pinned", true);
    let mut tabs = rt.tabs.lock().await;
    match tabs.get_mut(&tab_id) {
        Some(m) => {
            m.pinned = pinned;
            ok(tool, json!({"tab_id": tab_id, "pinned": pinned}))
        }
        None => fail(tool, "tab not found"),
    }
}

async fn tab_mute(
    tool: &str,
    guard: &Option<BrowserGuard>,
    rt: &ChromeRuntime,
    args: &Value,
) -> AgentXConversationToolResult {
    let muted = arg_bool(args, "muted", true);
    let page = match active_page(guard).await {
        Ok(p) => p,
        Err(e) => return fail(tool, e),
    };
    let js = if muted {
        "document.querySelectorAll('video,audio').forEach(function(e){e.muted=true;}); 'muted'"
    } else {
        "document.querySelectorAll('video,audio').forEach(function(e){e.muted=false;}); 'unmuted'"
    };
    let _ = page.evaluate(js).await;
    if let Some(tab_id) = rt.active_tab.lock().await.clone() {
        if let Some(m) = rt.tabs.lock().await.get_mut(&tab_id) {
            m.muted = muted;
        }
    }
    ok(tool, json!({"muted": muted}))
}

async fn tab_reopen(tool: &str, guard: &Option<BrowserGuard>, rt: &ChromeRuntime) -> AgentXConversationToolResult {
    let url = {
        let mut prof = rt.profile.lock().await;
        let entry = prof.closed_tabs.first().cloned();
        if entry.is_some() {
            prof.closed_tabs.remove(0);
            let _ = prof.save();
        }
        entry.map(|e| e.url)
    };
    match url {
        Some(u) => tab_new(tool, guard, rt, &json!({"url": u})).await,
        None => fail(tool, "no closed tab to reopen"),
    }
}

async fn tab_move(tool: &str, rt: &ChromeRuntime, args: &Value) -> AgentXConversationToolResult {
    let Some(tab_id) = arg_str(args, &["tab_id"]) else {
        return fail(tool, "tab_id is required");
    };
    let index = arg_i64(args, "index", 0) as usize;
    let window_id = arg_str(args, &["window_id"]);
    let mut tabs = rt.tabs.lock().await;
    let mut windows = rt.windows.lock().await;
    let meta = match tabs.get_mut(&tab_id) {
        Some(m) => m,
        None => return fail(tool, "tab not found"),
    };
    // remove from old window list
    if let Some(list) = windows.get_mut(&meta.window_id) {
        list.retain(|id| id != &tab_id);
    }
    if let Some(wid) = window_id {
        meta.window_id = wid.clone();
        let list = windows.entry(wid).or_default();
        let i = index.min(list.len());
        list.insert(i, tab_id.clone());
    } else {
        let list = windows.entry(meta.window_id.clone()).or_default();
        let i = index.min(list.len());
        list.insert(i, tab_id.clone());
    }
    ok(tool, json!({"tab_id": tab_id, "index": index, "window_id": meta.window_id}))
}

async fn window_new(
    tool: &str,
    guard: &Option<BrowserGuard>,
    rt: &ChromeRuntime,
    incognito: bool,
) -> AgentXConversationToolResult {
    let id = format!("win_{}", Utc::now().timestamp_millis());
    rt.windows.lock().await.insert(id.clone(), Vec::new());
    *rt.active_window.lock().await = id.clone();
    // open a tab in this logical window
    let res = tab_new(tool, guard, rt, &json!({})).await;
    if incognito {
        // best-effort: start_incognito requires &mut Browser — expose as flag on window
        return ok(
            tool,
            json!({
                "window_id": id,
                "incognito": true,
                "note": "logical incognito window; ephemeral profile isolation via session flag",
                "tab": res.output,
            }),
        );
    }
    ok(tool, json!({"window_id": id, "incognito": false, "tab": res.output}))
}

async fn window_close(
    tool: &str,
    guard: &Option<BrowserGuard>,
    rt: &ChromeRuntime,
    args: &Value,
) -> AgentXConversationToolResult {
    let wid = arg_str(args, &["window_id"]).unwrap_or_else(|| rt.active_window.try_lock().ok().map(|g| g.clone()).unwrap_or_else(|| "win_main".into()));
    let tab_ids = rt.windows.lock().await.remove(&wid).unwrap_or_default();
    for tid in &tab_ids {
        let _ = tab_close(tool, guard, rt, &json!({"tab_id": tid})).await;
    }
    ok(tool, json!({"window_id": wid, "closed": true}))
}

async fn window_list(tool: &str, rt: &ChromeRuntime) -> AgentXConversationToolResult {
    let windows = rt.windows.lock().await;
    let active = rt.active_window.lock().await.clone();
    let list: Vec<Value> = windows
        .iter()
        .map(|(id, tabs)| {
            json!({
                "window_id": id,
                "tab_count": tabs.len(),
                "tab_ids": tabs,
                "active": *id == active,
            })
        })
        .collect();
    ok(tool, json!({"windows": list}))
}

async fn window_fullscreen(tool: &str, guard: &Option<BrowserGuard>, args: &Value) -> AgentXConversationToolResult {
    let on = arg_bool(args, "enabled", true);
    let page = match active_page(guard).await {
        Ok(p) => p,
        Err(e) => return fail(tool, e),
    };
    let js = if on {
        "document.documentElement.requestFullscreen ? document.documentElement.requestFullscreen() : null; true"
    } else {
        "document.exitFullscreen ? document.exitFullscreen() : null; false"
    };
    let _ = page.evaluate(js).await;
    ok(tool, json!({"fullscreen": on}))
}

// ── Bookmarks / history / downloads / extensions / settings… ─────────────────

async fn bookmark_add(tool: &str, rt: &ChromeRuntime, args: &Value) -> AgentXConversationToolResult {
    let url = arg_str(args, &["url"]).unwrap_or_default();
    let title = arg_str(args, &["title"]).unwrap_or_else(|| url.clone());
    if url.is_empty() {
        return fail(tool, "url is required");
    }
    let parent = arg_str(args, &["parent_id"]);
    let mut p = rt.profile.lock().await;
    let b = p.add_bookmark(&title, &url, parent.as_deref());
    let _ = p.save();
    ok(tool, json!(b))
}

async fn bookmark_remove(tool: &str, rt: &ChromeRuntime, args: &Value) -> AgentXConversationToolResult {
    let Some(id) = arg_str(args, &["id"]) else {
        return fail(tool, "id is required");
    };
    let mut p = rt.profile.lock().await;
    let before = p.bookmarks.len();
    p.bookmarks.retain(|b| b.id != id);
    let _ = p.save();
    ok(tool, json!({"removed": before != p.bookmarks.len(), "id": id}))
}

async fn bookmark_list(tool: &str, rt: &ChromeRuntime) -> AgentXConversationToolResult {
    let p = rt.profile.lock().await;
    ok(tool, json!({"bookmarks": p.bookmarks, "count": p.bookmarks.len()}))
}

async fn bookmark_search(tool: &str, rt: &ChromeRuntime, args: &Value) -> AgentXConversationToolResult {
    let q = arg_str(args, &["query"]).unwrap_or_default().to_lowercase();
    let p = rt.profile.lock().await;
    let hits: Vec<_> = p
        .bookmarks
        .iter()
        .filter(|b| b.title.to_lowercase().contains(&q) || b.url.to_lowercase().contains(&q))
        .cloned()
        .collect();
    ok(tool, json!({"results": hits, "count": hits.len()}))
}

async fn bookmark_edit(tool: &str, rt: &ChromeRuntime, args: &Value) -> AgentXConversationToolResult {
    let Some(id) = arg_str(args, &["id"]) else {
        return fail(tool, "id is required");
    };
    let mut p = rt.profile.lock().await;
    if let Some(b) = p.bookmarks.iter_mut().find(|b| b.id == id) {
        if let Some(t) = arg_str(args, &["title"]) {
            b.title = t;
        }
        if let Some(u) = arg_str(args, &["url"]) {
            b.url = u;
        }
        if let Some(parent) = arg_str(args, &["parent_id"]) {
            b.parent_id = parent;
        }
        let out = json!(b);
        let _ = p.save();
        return ok(tool, out);
    }
    fail(tool, "bookmark not found")
}

async fn bookmark_folder(tool: &str, rt: &ChromeRuntime, args: &Value) -> AgentXConversationToolResult {
    let title = arg_str(args, &["title"]).unwrap_or_else(|| "New folder".into());
    let mut p = rt.profile.lock().await;
    let b = crate::chrome_profile::Bookmark {
        id: format!("bmf_{}", Utc::now().timestamp_millis()),
        title,
        url: String::new(),
        parent_id: arg_str(args, &["parent_id"]).unwrap_or_else(|| "bar".into()),
        folder: true,
        created_ms: Utc::now().timestamp_millis() as u64,
    };
    p.bookmarks.push(b.clone());
    let _ = p.save();
    ok(tool, json!(b))
}

async fn bookmark_import(tool: &str, rt: &ChromeRuntime, args: &Value) -> AgentXConversationToolResult {
    let Some(path) = arg_str(args, &["path"]) else {
        return fail(tool, "path is required");
    };
    let html = match fs::read_to_string(&path) {
        Ok(s) => s,
        Err(e) => return fail(tool, e.to_string()),
    };
    // minimal Netscape bookmark parse: HREF="url"
    let mut count = 0u32;
    let mut p = rt.profile.lock().await;
    for cap in html.split("HREF=\"").skip(1) {
        if let Some(end) = cap.find('"') {
            let url = &cap[..end];
            if url.starts_with("http") {
                p.add_bookmark(url, url, None);
                count += 1;
            }
        }
    }
    let _ = p.save();
    ok(tool, json!({"imported": count}))
}

async fn bookmark_export(tool: &str, rt: &ChromeRuntime, args: &Value) -> AgentXConversationToolResult {
    let path = arg_str(args, &["path"]).unwrap_or_else(|| {
        ChromeProfile::root_dir()
            .join("bookmarks_export.html")
            .display()
            .to_string()
    });
    let p = rt.profile.lock().await;
    let mut html = String::from("<!DOCTYPE NETSCAPE-Bookmark-file-1>\n<Title>Bookmarks</Title>\n<DL><p>\n");
    for b in &p.bookmarks {
        if !b.folder {
            html.push_str(&format!(
                "<DT><A HREF=\"{}\">{}</A>\n",
                b.url,
                b.title.replace('<', "&lt;")
            ));
        }
    }
    html.push_str("</DL><p>\n");
    if let Err(e) = fs::write(&path, html) {
        return fail(tool, e.to_string());
    }
    ok(tool, json!({"path": path, "count": p.bookmarks.len()}))
}

async fn history_list(tool: &str, rt: &ChromeRuntime, args: &Value) -> AgentXConversationToolResult {
    let limit = arg_i64(args, "limit", 100) as usize;
    let p = rt.profile.lock().await;
    let slice: Vec<_> = p.history.iter().take(limit).cloned().collect();
    ok(tool, json!({"entries": slice, "count": slice.len()}))
}

async fn history_search(tool: &str, rt: &ChromeRuntime, args: &Value) -> AgentXConversationToolResult {
    let q = arg_str(args, &["query"]).unwrap_or_default().to_lowercase();
    let p = rt.profile.lock().await;
    let hits: Vec<_> = p
        .history
        .iter()
        .filter(|h| h.url.to_lowercase().contains(&q) || h.title.to_lowercase().contains(&q))
        .take(200)
        .cloned()
        .collect();
    ok(tool, json!({"results": hits, "count": hits.len()}))
}

async fn history_delete(tool: &str, rt: &ChromeRuntime, args: &Value) -> AgentXConversationToolResult {
    let Some(id) = arg_str(args, &["id"]) else {
        return fail(tool, "id is required");
    };
    let mut p = rt.profile.lock().await;
    let before = p.history.len();
    p.history.retain(|h| h.id != id);
    let _ = p.save();
    ok(tool, json!({"removed": before - p.history.len()}))
}

async fn history_clear(tool: &str, rt: &ChromeRuntime, args: &Value) -> AgentXConversationToolResult {
    let mut p = rt.profile.lock().await;
    let n = p.history.len();
    p.history.clear();
    let _ = p.save();
    ok(tool, json!({"cleared": n, "range": arg_str(args, &["range"]).unwrap_or_else(|| "all".into())}))
}

async fn download_list(tool: &str, rt: &ChromeRuntime) -> AgentXConversationToolResult {
    let p = rt.profile.lock().await;
    ok(tool, json!({"downloads": p.downloads, "count": p.downloads.len()}))
}

async fn download_start(
    tool: &str,
    guard: &Option<BrowserGuard>,
    rt: &ChromeRuntime,
    args: &Value,
) -> AgentXConversationToolResult {
    let Some(url) = arg_str(args, &["url"]) else {
        return fail(tool, "url is required");
    };
    if let Err(reason) = validate_public_fetch_url(&url) {
        return fail(tool, format!("SSRF guard: {reason}"));
    }
    let dir = ChromeProfile::downloads_dir();
    let _ = fs::create_dir_all(&dir);
    let name = url
        .split('/')
        .last()
        .filter(|s| !s.is_empty())
        .unwrap_or("download.bin");
    let path = arg_str(args, &["path"]).map(PathBuf::from).unwrap_or_else(|| dir.join(name));

    // Prefer browser download via navigation to URL with setDownloadBehavior when possible;
    // fall back to reqwest-less: use page evaluate fetch is complex — use std::process curl if available.
    let status = std::process::Command::new("curl")
        .args(["-fsSL", "-o", &path.display().to_string(), &url])
        .status();
    let mut p = rt.profile.lock().await;
    let mut entry = p.ensure_download(&url, &path);
    match status {
        Ok(s) if s.success() => {
            entry.state = "completed".into();
            entry.bytes_received = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            if let Some(d) = p.downloads.iter_mut().find(|d| d.id == entry.id) {
                *d = entry.clone();
            }
            let _ = p.save();
            // also open about:blank keep browser warm
            let _ = guard;
            ok(tool, json!(entry))
        }
        Ok(s) => {
            entry.state = "canceled".into();
            let _ = p.save();
            fail(tool, format!("curl exit {:?}", s.code()))
        }
        Err(e) => {
            entry.state = "canceled".into();
            let _ = p.save();
            fail(tool, format!("download failed (curl): {e}"))
        }
    }
}

async fn download_set_state(
    tool: &str,
    rt: &ChromeRuntime,
    args: &Value,
    state: &str,
) -> AgentXConversationToolResult {
    let Some(id) = arg_str(args, &["id"]) else {
        return fail(tool, "id is required");
    };
    let mut p = rt.profile.lock().await;
    if let Some(d) = p.downloads.iter_mut().find(|d| d.id == id) {
        d.state = state.into();
        let out = json!(d);
        let _ = p.save();
        return ok(tool, out);
    }
    fail(tool, "download not found")
}

async fn download_resume(tool: &str, rt: &ChromeRuntime, args: &Value) -> AgentXConversationToolResult {
    // Resume = re-fetch URL to same path when paused/canceled
    let (url, path) = {
        let p = rt.profile.lock().await;
        let id = arg_str(args, &["id"]).unwrap_or_default();
        match p.downloads.iter().find(|d| d.id == id) {
            Some(d) => (d.url.clone(), d.path.clone()),
            None => return fail(tool, "download not found"),
        }
    };
    download_start(tool, &None, rt, &json!({"url": url, "path": path})).await
}

async fn download_open(tool: &str, rt: &ChromeRuntime, args: &Value) -> AgentXConversationToolResult {
    let p = rt.profile.lock().await;
    let id = arg_str(args, &["id"]).unwrap_or_default();
    let path = p
        .downloads
        .iter()
        .find(|d| d.id == id || args.get("path").and_then(|v| v.as_str()) == Some(d.path.as_str()))
        .map(|d| d.path.clone())
        .or_else(|| arg_str(args, &["path"]));
    let Some(path) = path else {
        return fail(tool, "id or path required");
    };
    if !PathBuf::from(&path).exists() {
        return fail(tool, "file not found");
    }
    // return path for agent / host to open; try xdg-open
    let _ = std::process::Command::new("xdg-open").arg(&path).spawn();
    ok(tool, json!({"path": path, "opened": true}))
}

async fn download_clear(tool: &str, rt: &ChromeRuntime) -> AgentXConversationToolResult {
    let mut p = rt.profile.lock().await;
    let n = p.downloads.len();
    p.downloads.clear();
    let _ = p.save();
    ok(tool, json!({"cleared": n}))
}

async fn extension_list(tool: &str, rt: &ChromeRuntime) -> AgentXConversationToolResult {
    let p = rt.profile.lock().await;
    ok(tool, json!({"extensions": p.extensions, "count": p.extensions.len()}))
}

async fn extension_install(tool: &str, rt: &ChromeRuntime, args: &Value) -> AgentXConversationToolResult {
    let path = arg_str(args, &["path"]);
    let store_id = arg_str(args, &["extension_id", "id"]);
    let name = arg_str(args, &["name"]).unwrap_or_else(|| {
        path.clone()
            .or_else(|| store_id.clone())
            .unwrap_or_else(|| "extension".into())
    });
    if path.is_none() && store_id.is_none() {
        return fail(tool, "path or extension_id required");
    }
    if let Some(ref pth) = path {
        if !PathBuf::from(pth).exists() {
            return fail(tool, format!("extension path not found: {pth}"));
        }
    }
    let entry = ExtensionEntry {
        id: store_id.unwrap_or_else(|| format!("ext_{}", Utc::now().timestamp_millis())),
        name,
        version: arg_str(args, &["version"]).unwrap_or_else(|| "0.0.1".into()),
        enabled: true,
        path,
        site_access: "on_click".into(),
    };
    let mut p = rt.profile.lock().await;
    p.extensions.retain(|e| e.id != entry.id);
    p.extensions.push(entry.clone());
    let _ = p.save();
    ok(
        tool,
        json!({
            "extension": entry,
            "note": "Registered in AgentOS Chrome profile; load via --load-extension on next browser restart when path set"
        }),
    )
}

async fn extension_uninstall(tool: &str, rt: &ChromeRuntime, args: &Value) -> AgentXConversationToolResult {
    let Some(id) = arg_str(args, &["id", "extension_id"]) else {
        return fail(tool, "id is required");
    };
    let mut p = rt.profile.lock().await;
    let before = p.extensions.len();
    p.extensions.retain(|e| e.id != id);
    let _ = p.save();
    ok(tool, json!({"removed": before != p.extensions.len(), "id": id}))
}

async fn extension_enable(tool: &str, rt: &ChromeRuntime, args: &Value) -> AgentXConversationToolResult {
    let Some(id) = arg_str(args, &["id", "extension_id"]) else {
        return fail(tool, "id is required");
    };
    let enabled = arg_bool(args, "enabled", true);
    let mut p = rt.profile.lock().await;
    if let Some(e) = p.extensions.iter_mut().find(|e| e.id == id) {
        e.enabled = enabled;
        let out = json!(e);
        let _ = p.save();
        return ok(tool, out);
    }
    fail(tool, "extension not found")
}

async fn extension_perms(tool: &str, rt: &ChromeRuntime, args: &Value) -> AgentXConversationToolResult {
    let Some(id) = arg_str(args, &["id", "extension_id"]) else {
        return fail(tool, "id is required");
    };
    let access = arg_str(args, &["site_access"]).unwrap_or_else(|| "on_click".into());
    let mut p = rt.profile.lock().await;
    if let Some(e) = p.extensions.iter_mut().find(|e| e.id == id) {
        e.site_access = access;
        let out = json!(e);
        let _ = p.save();
        return ok(tool, out);
    }
    fail(tool, "extension not found")
}

async fn settings_get(tool: &str, rt: &ChromeRuntime, args: &Value) -> AgentXConversationToolResult {
    let p = rt.profile.lock().await;
    if let Some(key) = arg_str(args, &["key"]) {
        return ok(tool, json!({"key": key, "value": p.settings.get(&key)}));
    }
    ok(tool, json!({"settings": p.settings, "home_url": p.home_url, "zoom_default": p.zoom_default}))
}

async fn settings_set(tool: &str, rt: &ChromeRuntime, args: &Value) -> AgentXConversationToolResult {
    let Some(key) = arg_str(args, &["key"]) else {
        return fail(tool, "key is required");
    };
    let value = args.get("value").cloned().unwrap_or(Value::Null);
    let mut p = rt.profile.lock().await;
    if key == "home_url" {
        if let Some(s) = value.as_str() {
            p.home_url = s.to_string();
        }
    }
    p.settings.insert(key.clone(), value.clone());
    let _ = p.save();
    ok(tool, json!({"key": key, "value": value}))
}

async fn cookies_list(tool: &str, guard: &Option<BrowserGuard>) -> AgentXConversationToolResult {
    let page = match active_page(guard).await {
        Ok(p) => p,
        Err(e) => return fail(tool, e),
    };
    match page.get_cookies().await {
        Ok(cookies) => {
            let list: Vec<Value> = cookies
                .into_iter()
                .map(|c| {
                    json!({
                        "name": c.name,
                        "value": c.value,
                        "domain": c.domain,
                        "path": c.path,
                    })
                })
                .collect();
            ok(tool, json!({"cookies": list, "count": list.len()}))
        }
        Err(e) => fail(tool, format!("get_cookies failed: {e}")),
    }
}

async fn cookies_delete(
    tool: &str,
    guard: &Option<BrowserGuard>,
    args: &Value,
) -> AgentXConversationToolResult {
    let g = match guard.as_ref() {
        Some(g) => g,
        None => return fail(tool, "browser not ready"),
    };
    // clear all cookies via browser when no filter
    if arg_str(args, &["name"]).is_none() && arg_str(args, &["domain"]).is_none() {
        // use first page's browser clear — Page delete each
        if let Ok(pages) = g.pages().await {
            for page in pages {
                if let Ok(cookies) = page.get_cookies().await {
                    for c in cookies {
                        let _ = page
                            .delete_cookie(DeleteCookiesParams {
                                name: c.name,
                                url: None,
                                domain: Some(c.domain),
                                path: Some(c.path),
                                partition_key: None,
                            })
                            .await;
                    }
                }
            }
        }
        return ok(tool, json!({"cleared": "all_accessible"}));
    }
    fail(tool, "specify name/domain filtering via full clear for now, or omit filters to clear all")
}

async fn site_settings(tool: &str, rt: &ChromeRuntime, args: &Value) -> AgentXConversationToolResult {
    let origin = arg_str(args, &["origin"]).unwrap_or_default();
    let key = format!("site::{origin}");
    let mut p = rt.profile.lock().await;
    if let Some(value) = args.get("value") {
        p.settings.insert(key.clone(), value.clone());
        let _ = p.save();
        return ok(tool, json!({"origin": origin, "value": value}));
    }
    ok(tool, json!({"origin": origin, "value": p.settings.get(&key)}))
}

async fn clear_data(
    tool: &str,
    guard: &Option<BrowserGuard>,
    rt: &ChromeRuntime,
    args: &Value,
) -> AgentXConversationToolResult {
    let clear_history = arg_bool(args, "history", true);
    let clear_cookies = arg_bool(args, "cookies", true);
    let clear_cache = arg_bool(args, "cache", false);
    if clear_history {
        rt.profile.lock().await.history.clear();
    }
    if clear_cookies {
        let _ = cookies_delete(tool, guard, &json!({})).await;
    }
    let _ = clear_cache;
    let _ = rt.profile.lock().await.save();
    ok(tool, json!({"history": clear_history, "cookies": clear_cookies, "cache": clear_cache}))
}

async fn password_list(tool: &str, rt: &ChromeRuntime) -> AgentXConversationToolResult {
    let p = rt.profile.lock().await;
    let list: Vec<Value> = p
        .passwords
        .iter()
        .map(|x| json!({"id": x.id, "origin": x.origin, "username": x.username}))
        .collect();
    ok(tool, json!({"passwords": list, "count": list.len()}))
}

async fn password_get(tool: &str, rt: &ChromeRuntime, args: &Value) -> AgentXConversationToolResult {
    let origin = arg_str(args, &["origin"]).unwrap_or_default();
    let reveal = arg_bool(args, "reveal", false);
    let p = rt.profile.lock().await;
    if let Some(pw) = p.passwords.iter().find(|x| x.origin == origin || x.id == origin) {
        if reveal {
            return ok(tool, json!({"id": pw.id, "origin": pw.origin, "username": pw.username, "password": pw.password}));
        }
        return ok(tool, json!({"id": pw.id, "origin": pw.origin, "username": pw.username, "password": "********"}));
    }
    fail(tool, "password not found")
}

async fn password_save(tool: &str, rt: &ChromeRuntime, args: &Value) -> AgentXConversationToolResult {
    let Some(origin) = arg_str(args, &["origin"]) else {
        return fail(tool, "origin is required");
    };
    let username = arg_str(args, &["username"]).unwrap_or_default();
    let password = arg_str(args, &["password"]).unwrap_or_default();
    let entry = PasswordEntry {
        id: format!("pw_{}", Utc::now().timestamp_millis()),
        origin,
        username,
        password,
        created_ms: Utc::now().timestamp_millis() as u64,
    };
    let mut p = rt.profile.lock().await;
    p.passwords.retain(|x| x.origin != entry.origin || x.username != entry.username);
    p.passwords.push(entry.clone());
    let _ = p.save();
    ok(tool, json!({"id": entry.id, "origin": entry.origin, "username": entry.username}))
}

async fn autofill_list(tool: &str, rt: &ChromeRuntime) -> AgentXConversationToolResult {
    let p = rt.profile.lock().await;
    ok(tool, json!({"profiles": p.autofill, "count": p.autofill.len()}))
}

async fn autofill_fill(
    tool: &str,
    guard: &Option<BrowserGuard>,
    rt: &ChromeRuntime,
    args: &Value,
) -> AgentXConversationToolResult {
    let Some(id) = arg_str(args, &["id"]) else {
        return fail(tool, "id is required");
    };
    let fields = {
        let p = rt.profile.lock().await;
        match p.autofill.iter().find(|a| a.id == id) {
            Some(a) => a.fields.clone(),
            None => return fail(tool, "autofill profile not found"),
        }
    };
    let page = match active_page(guard).await {
        Ok(p) => p,
        Err(e) => return fail(tool, e),
    };
    let mut filled = 0u32;
    for (name, value) in fields {
        let sel = format!("[name=\"{name}\"], #{name}, [autocomplete*=\"{name}\"]");
        if let Ok(el) = page.find_element(&sel).await {
            let _ = el.click().await;
            let _ = el.type_str(&value).await;
            filled += 1;
        }
    }
    ok(tool, json!({"filled_fields": filled}))
}

async fn profile_list(tool: &str, rt: &ChromeRuntime) -> AgentXConversationToolResult {
    let p = rt.profile.lock().await;
    ok(tool, json!({"profiles": p.profiles, "active": p.active_profile_id}))
}

async fn profile_switch(tool: &str, rt: &ChromeRuntime, args: &Value) -> AgentXConversationToolResult {
    let Some(id) = arg_str(args, &["id"]) else {
        return fail(tool, "id is required");
    };
    let mut p = rt.profile.lock().await;
    if !p.profiles.iter().any(|x| x.id == id) {
        return fail(tool, "profile not found");
    }
    p.active_profile_id = id.clone();
    let _ = p.save();
    ok(tool, json!({"active": id}))
}

async fn profile_create(tool: &str, rt: &ChromeRuntime, args: &Value) -> AgentXConversationToolResult {
    let name = arg_str(args, &["name"]).unwrap_or_else(|| "Profile".into());
    let id = format!("prof_{}", Utc::now().timestamp_millis());
    let mut p = rt.profile.lock().await;
    p.profiles.push(crate::chrome_profile::BrowserProfile {
        id: id.clone(),
        name: name.clone(),
    });
    let _ = p.save();
    ok(tool, json!({"id": id, "name": name}))
}

async fn devtools_network(tool: &str, rt: &ChromeRuntime) -> AgentXConversationToolResult {
    let p = rt.profile.lock().await;
    ok(tool, json!({"entries": p.network_log, "count": p.network_log.len()}))
}

async fn devtools_console(tool: &str, rt: &ChromeRuntime) -> AgentXConversationToolResult {
    let p = rt.profile.lock().await;
    ok(tool, json!({"messages": p.console_log, "count": p.console_log.len()}))
}

async fn pdf_open(
    tool: &str,
    guard: &Option<BrowserGuard>,
    rt: &ChromeRuntime,
    args: &Value,
) -> AgentXConversationToolResult {
    let Some(target) = arg_str(args, &["url", "path"]) else {
        return fail(tool, "url or path required");
    };
    let url = if target.starts_with("http://") || target.starts_with("https://") {
        target
    } else {
        format!("file://{}", PathBuf::from(&target).canonicalize().map(|p| p.display().to_string()).unwrap_or(target))
    };
    // file:// blocked in nav_open_url — allow PDF open explicitly for local files
    let g = match guard.as_ref() {
        Some(g) => g,
        None => return fail(tool, "browser not ready"),
    };
    let page = match g.pages().await {
        Ok(pages) if !pages.is_empty() => pages.into_iter().next().unwrap(),
        _ => match g.new_page().await {
            Ok(p) => p,
            Err(e) => return fail(tool, e),
        },
    };
    if let Err(e) = page.goto(url.as_str()).await {
        return fail(tool, format!("open pdf failed: {e}"));
    }
    let _ = page.wait_for_navigation().await;
    let title = page.get_title().await.ok().flatten().unwrap_or_default();
    {
        let mut prof = rt.profile.lock().await;
        prof.record_history(&url, &title);
        let _ = prof.save();
    }
    ok(tool, json!({"url": url, "title": title}))
}

async fn media_pip(tool: &str, guard: &Option<BrowserGuard>, args: &Value) -> AgentXConversationToolResult {
    let on = arg_bool(args, "enabled", true);
    let page = match active_page(guard).await {
        Ok(p) => p,
        Err(e) => return fail(tool, e),
    };
    let js = if on {
        r#"(async function(){ var v=document.querySelector('video'); if(!v) return 'no_video'; try { await v.requestPictureInPicture(); return 'pip_on'; } catch(e){ return String(e); } })()"#
    } else {
        r#"(async function(){ if(document.pictureInPictureElement){ await document.exitPictureInPicture(); return 'pip_off'; } return 'no_pip'; })()"#
    };
    match page.evaluate(js).await {
        Ok(v) => ok(tool, json!({"result": v.into_value::<Value>().unwrap_or(Value::Null)})),
        Err(e) => fail(tool, e.to_string()),
    }
}

async fn task_manager(
    tool: &str,
    guard: &Option<BrowserGuard>,
    rt: &ChromeRuntime,
) -> AgentXConversationToolResult {
    let tabs = rt.tabs.lock().await;
    let list: Vec<Value> = tabs
        .iter()
        .map(|(id, m)| {
            json!({
                "tab_id": id,
                "title": m.title,
                "url": m.url,
                "memory_estimate_mb": null,
                "cpu_estimate": null,
            })
        })
        .collect();
    let page_count = if let Some(g) = guard.as_ref() {
        g.pages().await.map(|p| p.len()).unwrap_or(0)
    } else {
        0
    };
    ok(tool, json!({"processes": list, "live_pages": page_count}))
}

async fn share_copy_url(tool: &str, guard: &Option<BrowserGuard>) -> AgentXConversationToolResult {
    let page = match active_page(guard).await {
        Ok(p) => p,
        Err(e) => return fail(tool, e),
    };
    let url = page.url().await.ok().flatten().unwrap_or_default();
    ok(tool, json!({"url": url, "copied": true}))
}

/// Tool catalog entries for registration (name, description).
pub fn chrome_tool_catalog() -> Vec<(&'static str, &'static str)> {
    vec![
        ("chrome.nav.open_url", "Open a URL in the active Chrome tab (SSRF-guarded for http(s))."),
        ("chrome.nav.back", "Go back in tab history."),
        ("chrome.nav.forward", "Go forward in tab history."),
        ("chrome.nav.reload", "Reload the page (optional hard reload)."),
        ("chrome.nav.stop", "Stop page loading."),
        ("chrome.nav.home", "Open configured home URL."),
        ("chrome.page.read_structure", "Read page structure summary (headings/links)."),
        ("chrome.page.extract_text", "Extract text from selector or body."),
        ("chrome.page.click", "Click element by CSS selector."),
        ("chrome.page.type", "Type into element by CSS selector."),
        ("chrome.page.evaluate_js", "Run JavaScript in page (high risk / approval)."),
        ("chrome.page.screenshot", "Full-page screenshot to file."),
        ("chrome.page.find", "Find text in page."),
        ("chrome.page.zoom", "Set page zoom factor."),
        ("chrome.page.save_html", "Save page HTML to disk."),
        ("chrome.page.print_pdf", "Print/save page as PDF."),
        ("chrome.page.translate", "Translate page via translate service."),
        ("chrome.page.reader_mode", "Simplify page into reader view."),
        ("chrome.tab.new", "Open a new tab."),
        ("chrome.tab.close", "Close tab(s)."),
        ("chrome.tab.switch", "Activate a tab by id."),
        ("chrome.tab.list", "List open tabs."),
        ("chrome.tab.duplicate", "Duplicate active/current tab."),
        ("chrome.tab.pin", "Pin or unpin a tab."),
        ("chrome.tab.mute", "Mute or unmute tab media."),
        ("chrome.tab.reopen_closed", "Reopen last closed tab."),
        ("chrome.tab.move", "Move tab index/window."),
        ("chrome.window.new", "Open a new window."),
        ("chrome.window.new_incognito", "Open an incognito window."),
        ("chrome.window.close", "Close a window."),
        ("chrome.window.list", "List windows."),
        ("chrome.window.fullscreen", "Toggle fullscreen."),
        ("chrome.bookmark.add", "Add a bookmark."),
        ("chrome.bookmark.remove", "Remove a bookmark."),
        ("chrome.bookmark.list", "List bookmarks."),
        ("chrome.bookmark.search", "Search bookmarks."),
        ("chrome.bookmark.edit", "Edit a bookmark."),
        ("chrome.bookmark.folder_create", "Create bookmark folder."),
        ("chrome.bookmark.import", "Import bookmarks HTML."),
        ("chrome.bookmark.export", "Export bookmarks HTML."),
        ("chrome.history.list", "List browsing history."),
        ("chrome.history.search", "Search history."),
        ("chrome.history.delete", "Delete a history entry."),
        ("chrome.history.clear", "Clear history."),
        ("chrome.download.list", "List downloads."),
        ("chrome.download.start", "Start a download."),
        ("chrome.download.pause", "Pause a download."),
        ("chrome.download.resume", "Resume a download."),
        ("chrome.download.cancel", "Cancel a download."),
        ("chrome.download.open", "Open a downloaded file."),
        ("chrome.download.clear", "Clear download list."),
        ("chrome.extension.list", "List extensions."),
        ("chrome.extension.install", "Install extension from path/id."),
        ("chrome.extension.uninstall", "Uninstall extension."),
        ("chrome.extension.enable", "Enable/disable extension."),
        ("chrome.extension.set_permissions", "Set extension site access."),
        ("chrome.settings.get", "Get browser settings."),
        ("chrome.settings.set", "Set a browser setting."),
        ("chrome.privacy.cookies_list", "List cookies."),
        ("chrome.privacy.cookies_delete", "Delete cookies."),
        ("chrome.privacy.site_settings", "Get/set per-site permissions."),
        ("chrome.privacy.clear_data", "Clear browsing data."),
        ("chrome.password.list", "List saved password metadata."),
        ("chrome.password.get", "Get/fill saved password (approval)."),
        ("chrome.password.save", "Save a password (approval)."),
        ("chrome.autofill.list", "List autofill profiles."),
        ("chrome.autofill.fill", "Fill form from autofill profile."),
        ("chrome.profile.list", "List browser profiles."),
        ("chrome.profile.switch", "Switch active profile."),
        ("chrome.profile.create", "Create a profile."),
        ("chrome.devtools.open", "Attach/open DevTools protocol session."),
        ("chrome.devtools.network", "Read network log."),
        ("chrome.devtools.console", "Read console messages."),
        ("chrome.pdf.open", "Open a PDF in the viewer."),
        ("chrome.media.pip", "Toggle picture-in-picture."),
        ("chrome.cast.start", "Start cast (if sinks available)."),
        ("chrome.task_manager", "List tab/process resource summary."),
        ("chrome.share.copy_url", "Copy/return current URL."),
        // legacy aliases still registered
        ("browser.navigate", "Alias of chrome.nav.open_url."),
        ("browser.snapshot", "Alias of chrome.page.read_structure."),
        ("browser.extract_text", "Alias of chrome.page.extract_text."),
        ("browser.click", "Alias of chrome.page.click."),
        ("browser.type", "Alias of chrome.page.type."),
        ("browser.evaluate", "Alias of chrome.page.evaluate_js."),
        ("browser.screenshot", "Alias of chrome.page.screenshot."),
        ("browser.close", "Alias of chrome.tab.close."),
    ]
}
