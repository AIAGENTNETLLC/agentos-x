//! LLM multi-profile store + presets + oauth token materialize (CC Switch–style enable).
//!
//! SSOT: `llm_routing.json` (+ mirror default endpoint to `llm.json` for legacy readers).
//! Secrets: `api_key` in endpoint · oauth tokens in separate 0600 files.

use agentx_soul::model_access::client::{
    LlmAuthKind, LlmEndpoint, LlmError, LlmOauthConfig, LlmProtocol,
};
use agentx_soul::model_access::routing::{LlmRoutingConfig, ModelProfile, Scenario};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::config::{write_llm_json, LlmRoutingSidecarExt, LlmSidecarExt};

// ─── Public DTO (API / CLI) ─────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfileView {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub auth: String,
    pub protocol: String,
    pub base_url: String,
    pub model: String,
    pub has_api_key: bool,
    pub oauth_logged_in: bool,
    pub oauth_expires_at: Option<String>,
    /// oauth only: client_id+issuer ready for login (env or profile)
    #[serde(default)]
    pub oauth_provisioned: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PresetView {
    pub preset_id: String,
    pub name: String,
    pub auth: String,
    pub protocol: String,
    pub base_url: String,
    pub model: String,
    /// Suggested models for UI combo (first = default when model empty).
    #[serde(default)]
    pub model_choices: Vec<String>,
    pub notes: String,
}

fn choices(xs: &[&str]) -> Vec<String> {
    xs.iter().map(|s| (*s).to_string()).collect()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpsertProfileRequest {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub preset_id: Option<String>,
    #[serde(default)]
    pub protocol: Option<String>,
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub auth: Option<String>,
    /// Empty / omit → keep existing key when updating.
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub oauth: Option<LlmOauthConfig>,
    #[serde(default)]
    pub enable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LlmStatusView {
    pub configured: bool,
    pub enabled_profile_id: Option<String>,
    pub enabled_name: Option<String>,
    pub auth: String,
    pub protocol: String,
    pub base_url: String,
    pub model: String,
    pub has_credential: bool,
    pub profile_count: usize,
}

// ─── Presets ────────────────────────────────────────────────────────────────

/// Built-in presets (CC Switch–style). OAuth rows = market-supported login tracks, not one vendor monopoly.
///
/// | Vendor | API Key | OAuth / Login |
/// |--------|---------|----------------|
/// | OpenAI | Platform key | ChatGPT/Codex device-code (auth.openai.com) — Codex/OpenClaw 同款 |
/// | Anthropic | Console key | **不**用 Claude Pro 订阅 OAuth 进第三方（ToS 禁止）；企业可用 WIF Bearer（env 登记） |
/// | xAI | Console key | OAuth device/loopback（client_id env） |
/// | DeepSeek / Ollama | API key only | — |
pub fn builtin_presets() -> Vec<PresetView> {
    vec![
        PresetView {
            preset_id: "openai_api".into(),
            name: "OpenAI (API Key)".into(),
            auth: "api_key".into(),
            protocol: "openai_chat".into(),
            base_url: "https://api.openai.com/v1".into(),
            model: "gpt-4o".into(),
            model_choices: choices(&["gpt-4o", "gpt-4o-mini", "gpt-4.1", "o3-mini", "o4-mini"]),
            notes: "platform.openai.com API key".into(),
        },
        PresetView {
            preset_id: "openai_oauth".into(),
            name: "OpenAI (ChatGPT / Codex Login)".into(),
            auth: "oauth".into(),
            protocol: "openai_chat".into(),
            base_url: "https://api.openai.com/v1".into(),
            model: "gpt-4o".into(),
            model_choices: choices(&["gpt-4o", "gpt-4o-mini", "gpt-4.1", "o3-mini", "o4-mini"]),
            notes: "ChatGPT/Codex device login: browser + pairing code (CC Switch-compatible). No user env needed.".into(),
        },
        PresetView {
            preset_id: "anthropic_api".into(),
            name: "Anthropic (API Key)".into(),
            auth: "api_key".into(),
            protocol: "anthropic".into(),
            base_url: "https://api.anthropic.com".into(),
            model: "claude-sonnet-4-20250514".into(),
            model_choices: choices(&[
                "claude-sonnet-4-20250514",
                "claude-opus-4-20250514",
                "claude-3-5-haiku-latest",
            ]),
            notes: "console.anthropic.com key — recommended for third-party products".into(),
        },
        PresetView {
            preset_id: "anthropic_oauth".into(),
            name: "Anthropic (Enterprise OAuth / WIF)".into(),
            auth: "oauth".into(),
            protocol: "anthropic".into(),
            base_url: "https://api.anthropic.com".into(),
            model: "claude-sonnet-4-20250514".into(),
            model_choices: choices(&[
                "claude-sonnet-4-20250514",
                "claude-opus-4-20250514",
                "claude-3-5-haiku-latest",
            ]),
            notes: "Claude.ai OAuth (public CLI client): open browser authorize. Prefer anthropic_api for third-party x-api-key if needed.".into(),
        },
        PresetView {
            preset_id: "xai_api".into(),
            name: "xAI (API Key)".into(),
            auth: "api_key".into(),
            protocol: "openai_chat".into(),
            base_url: "https://api.x.ai/v1".into(),
            // Official catalog ids are lowercase (GET /v1/models); UI labels may show GROK-4.5.
            model: "grok-4.5".into(),
            model_choices: choices(&[
                "grok-4.5",
                "grok-4.3",
                "grok-4.20-0309-reasoning",
                "grok-4.20-0309-non-reasoning",
                "grok-4.20-multi-agent-0309",
                "grok-3",
                "grok-3-mini",
            ]),
            notes: "console API key · model ids are case-sensitive lowercase (grok-4.5 not GROK-4.5)".into(),
        },
        PresetView {
            preset_id: "xai_oauth".into(),
            name: "xAI (OAuth Login)".into(),
            auth: "oauth".into(),
            protocol: "openai_chat".into(),
            base_url: "https://api.x.ai/v1".into(),
            model: "grok-4.5".into(),
            model_choices: choices(&[
                "grok-4.5",
                "grok-4.3",
                "grok-4.20-0309-reasoning",
                "grok-4.20-0309-non-reasoning",
                "grok-4.20-multi-agent-0309",
                "grok-3",
                "grok-3-mini",
            ]),
            notes: "OAuth device login · model ids lowercase (grok-4.5). No user env needed.".into(),
        },
        PresetView {
            preset_id: "deepseek_api".into(),
            name: "DeepSeek".into(),
            auth: "api_key".into(),
            protocol: "openai_chat".into(),
            base_url: "https://api.deepseek.com/v1".into(),
            model: "deepseek-chat".into(),
            model_choices: choices(&["deepseek-chat", "deepseek-reasoner"]),
            notes: "OpenAI-compatible; no public OAuth for third-party agents (key only)".into(),
        },
        PresetView {
            preset_id: "ollama_local".into(),
            name: "Ollama (local)".into(),
            auth: "api_key".into(),
            protocol: "openai_chat".into(),
            base_url: "http://127.0.0.1:11434/v1".into(),
            model: "llama3".into(),
            model_choices: choices(&["llama3", "llama3.2", "qwen2.5", "mistral", "codellama"]),
            notes: "api_key can be placeholder ollama".into(),
        },
        PresetView {
            preset_id: "custom".into(),
            name: "Custom".into(),
            auth: "api_key".into(),
            protocol: "openai_chat".into(),
            base_url: String::new(),
            model: String::new(),
            model_choices: vec![],
            notes: "Any OpenAI-compatible or anthropic protocol + key or custom oauth block".into(),
        },
        PresetView {
            preset_id: "custom_oauth".into(),
            name: "Custom (OAuth)".into(),
            auth: "oauth".into(),
            protocol: "openai_chat".into(),
            base_url: String::new(),
            model: String::new(),
            model_choices: vec![],
            notes: "Bring issuer/client_id/scopes via profile.oauth; not locked to one vendor".into(),
        },
    ]
}

fn preset_by_id(id: &str) -> Option<PresetView> {
    builtin_presets().into_iter().find(|p| p.preset_id == id)
}

fn parse_protocol(s: &str) -> Result<LlmProtocol, String> {
    match s.trim() {
        "openai_chat" => Ok(LlmProtocol::OpenAiChat),
        "openai_responses" => Ok(LlmProtocol::OpenAiResponses),
        "anthropic" => Ok(LlmProtocol::Anthropic),
        other => Err(format!("unsupported_protocol: {other}")),
    }
}

fn parse_auth(s: &str) -> Result<LlmAuthKind, String> {
    match s.trim() {
        "" | "api_key" => Ok(LlmAuthKind::ApiKey),
        "oauth" => Ok(LlmAuthKind::Oauth),
        other => Err(format!("unsupported_auth: {other}")),
    }
}

// ─── OAuth token file ───────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct OauthTokenFile {
    #[serde(default)]
    pub issuer: String,
    #[serde(default)]
    pub client_id: String,
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: Option<String>,
    #[serde(default)]
    pub expires_at: Option<String>,
    #[serde(default)]
    pub token_type: String,
    #[serde(default)]
    pub updated_at: String,
}

pub fn oauth_token_path(storage: &Path, oauth: &LlmOauthConfig) -> PathBuf {
    let tf = oauth.token_file.trim();
    let p = Path::new(tf);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        storage.join(tf)
    }
}

pub fn load_oauth_token(storage: &Path, oauth: &LlmOauthConfig) -> Result<OauthTokenFile, LlmError> {
    let path = oauth_token_path(storage, oauth);
    let data = std::fs::read_to_string(&path).map_err(|_| LlmError::TokenMissing)?;
    let tok: OauthTokenFile = serde_json::from_str(&data).map_err(|_| LlmError::TokenMissing)?;
    if tok.access_token.trim().is_empty() {
        return Err(LlmError::TokenMissing);
    }
    Ok(tok)
}

pub fn save_oauth_token(storage: &Path, oauth: &LlmOauthConfig, tok: &OauthTokenFile) -> std::io::Result<()> {
    let path = oauth_token_path(storage, oauth);
    if let Some(parent) = path.parent() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(parent)?;
        }
        #[cfg(not(unix))]
        {
            std::fs::create_dir_all(parent)?;
        }
    }
    let json = serde_json::to_string_pretty(tok)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))?;
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&path)?;
        f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        f.write_all(json.as_bytes())?;
    }
    #[cfg(not(unix))]
    {
        std::fs::write(&path, json.as_bytes())?;
    }
    Ok(())
}

pub fn clear_oauth_token(storage: &Path, oauth: &LlmOauthConfig) -> std::io::Result<()> {
    let path = oauth_token_path(storage, oauth);
    if path.exists() {
        std::fs::remove_file(path)?;
    }
    Ok(())
}

pub fn oauth_logged_in(storage: &Path, endpoint: &LlmEndpoint) -> (bool, Option<String>) {
    if endpoint.auth != LlmAuthKind::Oauth {
        return (false, None);
    }
    let Some(o) = endpoint.oauth.as_ref() else {
        return (false, None);
    };
    match load_oauth_token(storage, o) {
        Ok(t) => (true, t.expires_at),
        Err(_) => (false, None),
    }
}

/// Materialize credential for every profile on the scenario chain (primary + fallbacks).
pub fn materialize_routing_for_scenario(
    storage: &Path,
    routing: &LlmRoutingConfig,
    scenario: Scenario,
) -> Result<LlmRoutingConfig, LlmError> {
    let mut out = routing.clone();
    let ids: Vec<String> = routing
        .profile_chain(scenario)
        .into_iter()
        .map(|p| p.id.clone())
        .collect();
    for id in ids {
        if let Some(p) = out.profiles.iter_mut().find(|p| p.id == id) {
            p.endpoint = materialize_endpoint_for_request(storage, &p.endpoint)?;
        }
    }
    Ok(out)
}

/// Normalize vendor model id before wire / persist.
///
/// xAI (`api.x.ai`) catalog ids are **lowercase** (`grok-4.5`). Marketing labels like
/// `GROK-4.5` / `Grok-4.5` must not be sent as-is — provider returns
/// `Model not found: GROK-4.5`.
pub fn normalize_provider_model(base_url: &str, model: &str) -> String {
    let m = model.trim();
    if m.is_empty() {
        return String::new();
    }
    let base = base_url.to_ascii_lowercase();
    if base.contains("api.x.ai") || base.contains("x.ai/") || base.ends_with("x.ai") {
        return m.to_ascii_lowercase();
    }
    m.to_string()
}

/// Fill `api_key` with bearer material for LlmClient (api_key or oauth access_token).
pub fn materialize_endpoint_for_request(
    storage: &Path,
    endpoint: &LlmEndpoint,
) -> Result<LlmEndpoint, LlmError> {
    match endpoint.auth {
        LlmAuthKind::ApiKey => {
            let mut e = endpoint.clone();
            e.model = normalize_provider_model(&e.base_url, &e.model);
            e.validate()?;
            Ok(e)
        }
        LlmAuthKind::Oauth => {
            // structural oauth validate without requiring token
            if endpoint.base_url.trim().is_empty() {
                return Err(LlmError::MissingBaseUrl);
            }
            if endpoint.model.trim().is_empty() {
                return Err(LlmError::MissingModel);
            }
            let o = endpoint.oauth.as_ref().ok_or(LlmError::MissingOauthConfig)?;
            if o.issuer.trim().is_empty() || o.client_id.trim().is_empty() {
                return Err(LlmError::MissingOauthConfig);
            }
            let mut tok = load_oauth_token(storage, o).map_err(|_| LlmError::LoginRequired)?;
            // expired? best-effort check (RFC3339) + **sync refresh** when refresh_token present.
            // 宇 2026-08-02：过期只回 LoginRequired → 自驱/Talk 全挂「llm oauth login required」。
            let expired = tok
                .expires_at
                .as_deref()
                .and_then(|exp| chrono::DateTime::parse_from_rfc3339(exp).ok())
                .map(|t| t < chrono::Utc::now())
                .unwrap_or(false);
            if expired {
                let rt = tok
                    .refresh_token
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or(LlmError::LoginRequired)?;
                tok = refresh_oauth_token_blocking(storage, o, rt)?;
            }
            let mut e = endpoint.clone();
            e.model = normalize_provider_model(&e.base_url, &e.model);
            e.api_key = tok.access_token;
            // Client validate expects api_key for ApiKey path — temporarily treat as api_key for HTTP
            e.auth = LlmAuthKind::ApiKey;
            e.validate()?;
            // restore auth label for logging? keep ApiKey for client validate path
            Ok(e)
        }
    }
}

/// OAuth2 refresh_token grant (blocking). Used by materialize when access_token expired.
fn refresh_oauth_token_blocking(
    storage: &Path,
    oauth: &LlmOauthConfig,
    refresh_token: &str,
) -> Result<OauthTokenFile, LlmError> {
    let token_url = resolve_token_endpoint(oauth).ok_or(LlmError::LoginRequired)?;
    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(|_| LlmError::LoginRequired)?;
    let resp = client
        .post(&token_url)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .header("Accept", "application/json")
        .form(&[
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token),
            ("client_id", oauth.client_id.as_str()),
        ])
        .send()
        .map_err(|_| LlmError::LoginRequired)?;
    if !resp.status().is_success() {
        return Err(LlmError::LoginRequired);
    }
    let v: serde_json::Value = resp.json().map_err(|_| LlmError::LoginRequired)?;
    let access = v
        .get("access_token")
        .and_then(|x| x.as_str())
        .filter(|s| !s.is_empty())
        .ok_or(LlmError::LoginRequired)?;
    let new_refresh = v
        .get("refresh_token")
        .and_then(|x| x.as_str())
        .map(|s| s.to_string())
        .or_else(|| Some(refresh_token.to_string()));
    let expires_at = v.get("expires_in").and_then(|x| x.as_u64()).map(|secs| {
        (chrono::Utc::now() + chrono::Duration::seconds(secs as i64)).to_rfc3339()
    });
    let tok = OauthTokenFile {
        issuer: oauth.issuer.clone(),
        client_id: oauth.client_id.clone(),
        access_token: access.to_string(),
        refresh_token: new_refresh,
        expires_at,
        token_type: v
            .get("token_type")
            .and_then(|x| x.as_str())
            .unwrap_or("Bearer")
            .to_string(),
        updated_at: chrono::Utc::now().to_rfc3339(),
    };
    let _ = save_oauth_token(storage, oauth, &tok);
    Ok(tok)
}

// ─── Load / save routing ────────────────────────────────────────────────────

pub fn load_routing(storage: &Path) -> LlmRoutingConfig {
    if let Some(r) = LlmRoutingConfig::load_from_sidecar(storage) {
        return r;
    }
    // empty shell
    LlmRoutingConfig {
        profiles: vec![],
        routes: BTreeMap::new(),
        fallbacks: BTreeMap::new(),
        default_profile_id: String::new(),
    }
}

fn mirror_default_to_llm_json(storage: &Path, routing: &LlmRoutingConfig) -> std::io::Result<()> {
    if let Some(p) = routing
        .profiles
        .iter()
        .find(|p| p.id == routing.default_profile_id)
    {
        write_llm_json(storage, &p.endpoint)?;
    }
    Ok(())
}

pub fn save_routing(storage: &Path, routing: &LlmRoutingConfig) -> Result<(), String> {
    routing.validate()?;
    routing
        .save_to_sidecar(storage)
        .map_err(|e| e.to_string())?;
    mirror_default_to_llm_json(storage, routing).map_err(|e| e.to_string())?;
    Ok(())
}

// ─── Profile ops ────────────────────────────────────────────────────────────

pub fn list_profiles(storage: &Path) -> Vec<ProfileView> {
    let routing = load_routing(storage);
    // migrate: if routing empty but llm.json exists
    let routing = if routing.profiles.is_empty() {
        if let Some(ep) = LlmEndpoint::load_from_sidecar(storage) {
            let r = LlmRoutingConfig {
                profiles: vec![ModelProfile {
                    id: "default".into(),
                    name: "Default".into(),
                    endpoint: ep,
                }],
                routes: BTreeMap::new(),
                fallbacks: BTreeMap::new(),
                default_profile_id: "default".into(),
            };
            let _ = save_routing(storage, &r);
            r
        } else {
            routing
        }
    } else {
        routing
    };

    routing
        .profiles
        .iter()
        .map(|p| {
            let (oauth_in, exp) = oauth_logged_in(storage, &p.endpoint);
            let has_cred = match p.endpoint.auth {
                LlmAuthKind::ApiKey => !p.endpoint.api_key.trim().is_empty(),
                LlmAuthKind::Oauth => oauth_in,
            };
            let _ = has_cred;
            let oauth_provisioned = match p.endpoint.auth {
                LlmAuthKind::Oauth => p
                    .endpoint
                    .oauth
                    .as_ref()
                    .map(oauth_profile_provisioned)
                    .unwrap_or(false),
                LlmAuthKind::ApiKey => false,
            };
            ProfileView {
                id: p.id.clone(),
                name: p.name.clone(),
                enabled: p.id == routing.default_profile_id,
                auth: p.endpoint.auth.label().to_string(),
                protocol: p.endpoint.protocol.label().to_string(),
                base_url: p.endpoint.base_url.clone(),
                model: p.endpoint.model.clone(),
                has_api_key: !p.endpoint.api_key.trim().is_empty(),
                oauth_logged_in: oauth_in,
                oauth_expires_at: exp,
                oauth_provisioned,
            }
        })
        .collect()
}

pub fn status(storage: &Path) -> LlmStatusView {
    let views = list_profiles(storage);
    let enabled = views.iter().find(|v| v.enabled);
    let has_credential = enabled
        .map(|v| {
            if v.auth == "oauth" {
                v.oauth_logged_in
            } else {
                v.has_api_key
            }
        })
        .unwrap_or(false);
    // configured = runtime-ready (endpoint + real credential). Profile-only
    // without key/oauth login must NOT look "configured" to UI / IM banners.
    let endpoint_ok = enabled
        .map(|v| !v.base_url.is_empty() && !v.model.is_empty())
        .unwrap_or(false);
    LlmStatusView {
        configured: endpoint_ok && has_credential,
        enabled_profile_id: enabled.map(|v| v.id.clone()),
        enabled_name: enabled.map(|v| v.name.clone()),
        auth: enabled.map(|v| v.auth.clone()).unwrap_or_else(|| "api_key".into()),
        protocol: enabled
            .map(|v| v.protocol.clone())
            .unwrap_or_else(|| "openai_chat".into()),
        base_url: enabled.map(|v| v.base_url.clone()).unwrap_or_default(),
        model: enabled.map(|v| v.model.clone()).unwrap_or_default(),
        has_credential,
        profile_count: views.len(),
    }
}

pub fn enable_profile(storage: &Path, id: &str) -> Result<LlmRoutingConfig, String> {
    let mut routing = load_routing(storage);
    if routing.profiles.is_empty() {
        let _ = list_profiles(storage);
        routing = load_routing(storage);
    }
    if !routing.profiles.iter().any(|p| p.id == id) {
        return Err(format!("profile_not_found: {id}"));
    }
    routing.default_profile_id = id.to_string();
    // point all scenarios at enabled profile (CC Switch single-active)
    for sc in [
        Scenario::Conversation,
        Scenario::Reasoning,
        Scenario::ToolPlanning,
        Scenario::Summarization,
    ] {
        routing.routes.insert(sc, id.to_string());
    }
    save_routing(storage, &routing)?;
    Ok(routing)
}

pub fn delete_profile(storage: &Path, id: &str) -> Result<(), String> {
    let mut routing = load_routing(storage);
    let before = routing.profiles.len();
    if !routing.profiles.iter().any(|p| p.id == id) {
        return Err(format!("profile_not_found: {id}"));
    }
    // Allow deleting the enabled profile: auto-switch to another, or clear when last.
    let was_default = routing.default_profile_id == id;
    routing.profiles.retain(|p| p.id != id);
    if routing.profiles.len() == before {
        return Err(format!("profile_not_found: {id}"));
    }
    routing.routes.retain(|_, v| v != id);
    for (_, fb) in routing.fallbacks.iter_mut() {
        fb.retain(|x| x != id);
    }
    if was_default || !routing.profiles.iter().any(|p| p.id == routing.default_profile_id) {
        if let Some(next) = routing.profiles.first() {
            let nid = next.id.clone();
            routing.default_profile_id = nid.clone();
            for sc in [
                Scenario::Conversation,
                Scenario::Reasoning,
                Scenario::ToolPlanning,
                Scenario::Summarization,
            ] {
                routing.routes.insert(sc, nid.clone());
            }
        } else {
            routing.default_profile_id.clear();
            routing.routes.clear();
        }
    }
    save_routing(storage, &routing)?;
    Ok(())
}

pub fn upsert_profile(storage: &Path, req: UpsertProfileRequest) -> Result<ProfileView, String> {
    if req.id.trim().is_empty() {
        return Err("id_required".into());
    }
    let mut routing = load_routing(storage);
    if routing.profiles.is_empty() {
        let _ = list_profiles(storage);
        routing = load_routing(storage);
    }

    let existing = routing.profiles.iter().find(|p| p.id == req.id).cloned();

    // Start from preset if provided
    let mut protocol = existing
        .as_ref()
        .map(|p| p.endpoint.protocol)
        .unwrap_or(LlmProtocol::OpenAiChat);
    let mut base_url = existing
        .as_ref()
        .map(|p| p.endpoint.base_url.clone())
        .unwrap_or_default();
    let mut model = existing
        .as_ref()
        .map(|p| p.endpoint.model.clone())
        .unwrap_or_default();
    let mut auth = existing
        .as_ref()
        .map(|p| p.endpoint.auth)
        .unwrap_or(LlmAuthKind::ApiKey);
    let mut api_key = existing
        .as_ref()
        .map(|p| p.endpoint.api_key.clone())
        .unwrap_or_default();
    let mut oauth = existing.as_ref().and_then(|p| p.endpoint.oauth.clone());

    if let Some(pid) = req.preset_id.as_deref() {
        if let Some(pre) = preset_by_id(pid) {
            protocol = parse_protocol(&pre.protocol)?;
            if !pre.base_url.is_empty() {
                base_url = pre.base_url;
            }
            if !pre.model.is_empty() {
                model = pre.model;
            }
            auth = parse_auth(&pre.auth)?;
            if auth == LlmAuthKind::Oauth {
                if let Some(o) = oauth_defaults_for_preset(pid, &req.id) {
                    oauth = Some(o);
                }
            }
        }
    }

    if let Some(p) = req.protocol.as_deref() {
        protocol = parse_protocol(p)?;
    }
    if let Some(u) = req.base_url.as_deref() {
        if !u.trim().is_empty() {
            base_url = u.trim().to_string();
        }
    }
    if let Some(m) = req.model.as_deref() {
        if !m.trim().is_empty() {
            model = m.trim().to_string();
        }
    }
    // Always normalize against final base_url (xAI ids are case-sensitive lowercase).
    model = normalize_provider_model(&base_url, &model);
    if let Some(a) = req.auth.as_deref() {
        auth = parse_auth(a)?;
    }
    if let Some(k) = req.api_key.as_deref() {
        if !k.is_empty() {
            api_key = k.to_string();
        }
    }
    if let Some(o) = req.oauth {
        oauth = Some(o);
    }

    // oauth placeholder key for ollama-style
    if auth == LlmAuthKind::ApiKey && api_key.is_empty() && base_url.contains("11434") {
        api_key = "ollama".into();
    }

    let endpoint = LlmEndpoint {
        protocol,
        base_url,
        api_key,
        model,
        auth,
        oauth,
        max_tokens: existing.as_ref().and_then(|p| p.endpoint.max_tokens),
        temperature: existing.as_ref().and_then(|p| p.endpoint.temperature),
        extra_headers: existing.as_ref().and_then(|p| p.endpoint.extra_headers.clone()),
    };

    // validate: oauth may lack client_id if not provisioned — still allow save structure
    match endpoint.auth {
        LlmAuthKind::ApiKey => endpoint.validate().map_err(|e| e.to_string())?,
        LlmAuthKind::Oauth => {
            if endpoint.base_url.trim().is_empty() || endpoint.model.trim().is_empty() {
                return Err("base_url_and_model_required".into());
            }
            if let Some(o) = &endpoint.oauth {
                if o.client_id.trim().is_empty() {
                    // allow save but mark — UI shows login disabled
                }
            } else {
                return Err("oauth_block_required".into());
            }
        }
    }

    let name = if req.name.trim().is_empty() {
        req.id.clone()
    } else {
        req.name.trim().to_string()
    };

    let profile = ModelProfile {
        id: req.id.clone(),
        name,
        endpoint,
    };

    if let Some(pos) = routing.profiles.iter().position(|p| p.id == req.id) {
        routing.profiles[pos] = profile;
    } else {
        routing.profiles.push(profile);
    }

    if routing.default_profile_id.is_empty() || req.enable || routing.profiles.len() == 1 {
        routing.default_profile_id = req.id.clone();
        for sc in [
            Scenario::Conversation,
            Scenario::Reasoning,
            Scenario::ToolPlanning,
            Scenario::Summarization,
        ] {
            routing.routes.insert(sc, req.id.clone());
        }
    }

    save_routing(storage, &routing)?;
    Ok(list_profiles(storage)
        .into_iter()
        .find(|p| p.id == req.id)
        .expect("just upserted"))
}

/// Save device-code tokens after UI/CLI completes login (caller obtained tokens).
pub fn complete_oauth_login(
    storage: &Path,
    profile_id: &str,
    access_token: &str,
    refresh_token: Option<&str>,
    expires_at: Option<&str>,
) -> Result<(), String> {
    let routing = load_routing(storage);
    let profile = routing
        .profiles
        .iter()
        .find(|p| p.id == profile_id)
        .ok_or_else(|| format!("profile_not_found: {profile_id}"))?;
    if profile.endpoint.auth != LlmAuthKind::Oauth {
        return Err("profile_not_oauth".into());
    }
    let oauth = profile
        .endpoint
        .oauth
        .as_ref()
        .ok_or("missing_oauth_config")?;
    if !oauth_profile_provisioned(oauth) {
        return Err("oauth_not_provisioned".into());
    }
    let tok = OauthTokenFile {
        issuer: oauth.issuer.clone(),
        client_id: oauth.client_id.clone(),
        access_token: access_token.to_string(),
        refresh_token: refresh_token.map(|s| s.to_string()),
        expires_at: expires_at.map(|s| s.to_string()),
        token_type: "Bearer".into(),
        updated_at: chrono::Utc::now().to_rfc3339(),
    };
    save_oauth_token(storage, oauth, &tok).map_err(|e| e.to_string())?;
    Ok(())
}

pub fn logout_oauth(storage: &Path, profile_id: &str) -> Result<(), String> {
    let routing = load_routing(storage);
    let profile = routing
        .profiles
        .iter()
        .find(|p| p.id == profile_id)
        .ok_or_else(|| format!("profile_not_found: {profile_id}"))?;
    let oauth = profile
        .endpoint
        .oauth
        .as_ref()
        .ok_or("missing_oauth_config")?;
    clear_oauth_token(storage, oauth).map_err(|e| e.to_string())?;
    Ok(())
}

// ── Built-in public OAuth client_ids (same pattern as CC Switch / Grok / Claude CLI) ──
// These are **public clients** shipped in first-party apps — users never configure them.
// Env overrides remain optional for enterprise custom IdPs only.

/// OpenAI Codex / ChatGPT device flow (CC Switch `CODEX_CLIENT_ID`, same as Codex CLI).
const BUILTIN_OPENAI_CODEX_CLIENT_ID: &str = "app_EMoamEEZ73f0CkXaXp7hrann";
const OPENAI_DEVICE_USERCODE_URL: &str =
    "https://auth.openai.com/api/accounts/deviceauth/usercode";
const OPENAI_DEVICE_POLL_URL: &str = "https://auth.openai.com/api/accounts/deviceauth/token";
const OPENAI_OAUTH_TOKEN_URL: &str = "https://auth.openai.com/oauth/token";
const OPENAI_DEVICE_VERIFY_URL: &str = "https://auth.openai.com/codex/device";
const OPENAI_DEVICE_REDIRECT_URI: &str = "https://auth.openai.com/deviceauth/callback";

/// xAI Grok Build default OAuth2 public client (from `xai-grok-shell` auth/config.rs Default).
const BUILTIN_XAI_GROK_CLIENT_ID: &str = "b1a00492-073a-47ea-816f-4c329264a828";

/// Claude Code public OAuth client (from Claude源码 constants/oauth.ts) — PKCE, not device.
const BUILTIN_ANTHROPIC_CLAUDE_CODE_CLIENT_ID: &str = "9d1c250a-e61b-44d9-88ed-5944d1962f5e";

fn env_or(name: &str, default: &str) -> String {
    std::env::var(name)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| default.to_string())
}

/// Preset OAuth templates with **baked-in public client_id** (user never sets env for Day-0).
pub fn oauth_defaults_for_preset(preset_id: &str, profile_id: &str) -> Option<LlmOauthConfig> {
    let token_file = format!("llm_oauth_tokens_{}.json", profile_id);
    match preset_id {
        // CC Switch codex_oauth_auth.rs — JSON usercode + special poll + code exchange
        "openai_oauth" => Some(LlmOauthConfig {
            issuer: env_or("AGENTX_OPENAI_OAUTH_ISSUER", "https://auth.openai.com"),
            client_id: env_or(
                "AGENTX_OPENAI_OAUTH_CLIENT_ID",
                BUILTIN_OPENAI_CODEX_CLIENT_ID,
            ),
            scopes: vec![
                "openid".into(),
                "profile".into(),
                "email".into(),
                "offline_access".into(),
            ],
            flow: "openai_codex_device".into(),
            token_file,
            device_authorization_endpoint: Some(OPENAI_DEVICE_USERCODE_URL.into()),
            token_endpoint: Some(OPENAI_DEVICE_POLL_URL.into()),
            authorization_endpoint: Some(OPENAI_DEVICE_VERIFY_URL.into()),
            audience: Some("openai_codex".into()),
        }),
        // Claude Code PKCE public client — browser authorize URL (loopback later optional)
        "anthropic_oauth" => Some(LlmOauthConfig {
            issuer: env_or(
                "AGENTX_ANTHROPIC_OAUTH_ISSUER",
                "https://platform.claude.com",
            ),
            client_id: env_or(
                "AGENTX_ANTHROPIC_OAUTH_CLIENT_ID",
                BUILTIN_ANTHROPIC_CLAUDE_CODE_CLIENT_ID,
            ),
            scopes: vec![
                "user:profile".into(),
                "user:inference".into(),
                "user:sessions:claude_code".into(),
            ],
            flow: "loopback_pkce".into(),
            token_file,
            authorization_endpoint: Some(
                "https://claude.com/cai/oauth/authorize".into(),
            ),
            token_endpoint: Some("https://platform.claude.com/v1/oauth/token".into()),
            audience: Some("anthropic_claude_code".into()),
            ..Default::default()
        }),
        // Grok Build default OAuth2 device grant (baked client_id)
        "xai_oauth" => {
            let issuer = env_or("AGENTX_XAI_OAUTH_ISSUER", "https://auth.x.ai");
            let base = issuer.trim_end_matches('/').to_string();
            Some(LlmOauthConfig {
                issuer: issuer.clone(),
                client_id: env_or("AGENTX_XAI_OAUTH_CLIENT_ID", BUILTIN_XAI_GROK_CLIENT_ID),
                scopes: vec![
                    "openid".into(),
                    "profile".into(),
                    "email".into(),
                    "offline_access".into(),
                    "grok-cli:access".into(),
                    "api:access".into(),
                    "conversations:read".into(),
                    "conversations:write".into(),
                ],
                flow: "device_code".into(),
                token_file,
                device_authorization_endpoint: Some(format!("{base}/oauth2/device/code")),
                token_endpoint: Some(format!("{base}/oauth2/token")),
                authorization_endpoint: Some("https://accounts.x.ai/oauth2/device".into()),
                audience: Some("xai_grok".into()),
            })
        }
        "custom_oauth" => Some(LlmOauthConfig {
            issuer: String::new(),
            client_id: String::new(),
            scopes: vec!["openid".into(), "offline_access".into()],
            flow: "device_code".into(),
            token_file,
            audience: Some("custom".into()),
            ..Default::default()
        }),
        _ => None,
    }
}

/// Ready for interactive login: issuer + client_id (always true for built-in presets).
pub fn oauth_profile_provisioned(oauth: &LlmOauthConfig) -> bool {
    !oauth.client_id.trim().is_empty() && !oauth.issuer.trim().is_empty()
}

/// Health-check a profile (or current default). Returns JSON-serializable map without secrets.
pub async fn test_profile(
    storage: &Path,
    profile_id: Option<&str>,
) -> Result<serde_json::Value, String> {
    use agentx_soul::model_access::client::LlmClient;
    let mut routing = load_routing(storage);
    if routing.profiles.is_empty() {
        let _ = list_profiles(storage);
        routing = load_routing(storage);
    }
    if let Some(pid) = profile_id {
        if !routing.profiles.iter().any(|p| p.id == pid) {
            return Err(format!("profile_not_found: {pid}"));
        }
        routing.default_profile_id = pid.to_string();
    }
    if routing.profiles.is_empty() {
        return Err("no_profiles".into());
    }
    let scenario = Scenario::Conversation;
    let routing = materialize_routing_for_scenario(storage, &routing, scenario)
        .map_err(|e| e.to_string())?;
    let network: std::sync::Arc<dyn agentx_mechanism::network::NetworkAccess> =
        std::sync::Arc::new(agentx_mechanism::reqwest_network::ReqwestNetwork::new());
    let client = LlmClient::for_scenario(&routing, scenario, network).map_err(|e| e.to_string())?;
    let h = client.health_check().await.map_err(|e| e.to_string())?;
    Ok(serde_json::json!({
        "ok": h.ok,
        "model": h.model,
        "base_url": h.base_url,
        "protocol": h.provider,
        "preview": h.response_preview,
    }))
}

/// Pending device-code session (CC Switch / Grok-style: start → open browser → poll).
#[derive(Debug, Clone, Serialize, Deserialize)]
struct OauthPendingDevice {
    profile_id: String,
    /// xai_grok | openai_codex | generic
    vendor: String,
    device_code: String,
    user_code: String,
    verification_uri: String,
    verification_uri_complete: Option<String>,
    client_id: String,
    token_endpoint: String,
    /// OpenAI oauth/token for code exchange after device poll
    #[serde(default)]
    oauth_token_url: Option<String>,
    interval: u64,
    expires_at_unix: i64,
}

fn pending_path(storage: &Path, profile_id: &str) -> PathBuf {
    storage.join(format!("llm_oauth_pending_{profile_id}.json"))
}

fn save_pending(storage: &Path, p: &OauthPendingDevice) -> Result<(), String> {
    let path = pending_path(storage, &p.profile_id);
    let body = serde_json::to_string_pretty(p).map_err(|e| e.to_string())?;
    std::fs::write(&path, body).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

fn load_pending(storage: &Path, profile_id: &str) -> Option<OauthPendingDevice> {
    let data = std::fs::read_to_string(pending_path(storage, profile_id)).ok()?;
    serde_json::from_str(&data).ok()
}

fn clear_pending(storage: &Path, profile_id: &str) {
    let _ = std::fs::remove_file(pending_path(storage, profile_id));
}

/// OAuth login start — CC Switch / Grok Build pattern:
/// 1) request device code
/// 2) return **login_url** (open in browser) + **user_code** (show/copy)
/// 3) UI opens browser; poll `/oauth/poll` until tokens ready
pub fn oauth_login_start(storage: &Path, profile_id: &str) -> Result<serde_json::Value, String> {
    let mut routing = load_routing(storage);
    let idx = routing
        .profiles
        .iter()
        .position(|p| p.id == profile_id)
        .ok_or_else(|| format!("profile_not_found: {profile_id}"))?;
    if routing.profiles[idx].endpoint.auth != LlmAuthKind::Oauth {
        return Err("profile_not_oauth".into());
    }
    if let Some(o) = routing.profiles[idx].endpoint.oauth.as_mut() {
        // Fill device/token endpoints from issuer when missing (Grok-style)
        ensure_device_endpoints(o);
        if o.client_id.trim().is_empty() {
            if let Some(fresh) = rebind_oauth_client_from_env(o) {
                *o = fresh;
            }
        }
        let _ = save_routing(storage, &routing);
    }
    let oauth = routing.profiles[idx]
        .endpoint
        .oauth
        .as_ref()
        .ok_or("missing_oauth_config")?
        .clone();
    if !oauth_profile_provisioned(&oauth) {
        return Err(
            "oauth_not_provisioned: custom OAuth needs issuer+client_id in profile".into(),
        );
    }

    // Anthropic Claude Code = PKCE browser (not device); return authorize URL for UI to open
    if oauth.flow == "loopback_pkce" || oauth.audience.as_deref() == Some("anthropic_claude_code") {
        let auth_url = oauth
            .authorization_endpoint
            .clone()
            .unwrap_or_else(|| "https://claude.com/cai/oauth/authorize".into());
        // Minimal authorize URL; full PKCE state/challenge can be expanded — still open browser
        let login_url = format!(
            "{auth_url}?client_id={}&response_type=code&scope={}",
            urlencoding_lite(&oauth.client_id),
            urlencoding_lite(&oauth.scopes.join(" "))
        );
        return Ok(serde_json::json!({
            "status": "pending_user",
            "flow": "loopback_pkce",
            "profile_id": profile_id,
            "open_browser": true,
            "login_url": login_url,
            "verification_uri": auth_url,
            "message": "已打开/请打开 Claude 授权页。完成授权后若自动回跳失败，请将授权码 POST 到 /oauth/complete（access_token 字段可放 authorization_code 暂存流程后续扩展）。",
            "note": "Claude Code uses PKCE; full loopback capture is Phase-next. Device vendors (xAI/OpenAI) use pairing code.",
        }));
    }

    let vendor = oauth
        .audience
        .clone()
        .unwrap_or_else(|| detect_vendor(&oauth));
    let device_ep = resolve_device_endpoint(&oauth)
        .ok_or_else(|| "no_device_authorization_endpoint".to_string())?;
    let token_ep = resolve_token_endpoint(&oauth)
        .ok_or_else(|| "no_token_endpoint".to_string())?;

    let dev = request_device_code_vendor(&vendor, &device_ep, &oauth)?;
    let user_code = dev
        .user_code
        .clone()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "device_code_response_missing_user_code".to_string())?;
    let device_code = dev
        .device_code
        .clone()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "device_code_response_missing_device_code".to_string())?;
    let verification_uri = dev
        .verification_uri
        .clone()
        .filter(|s| !s.is_empty())
        .or_else(|| oauth.authorization_endpoint.clone())
        .unwrap_or_else(|| oauth.issuer.clone());
    // Prefer complete URL with user_code (Grok: …/device?user_code=XXXX; OpenAI: codex/device)
    let login_url = dev
        .verification_uri_complete
        .clone()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            if verification_uri.contains("user_code=") {
                verification_uri.clone()
            } else if verification_uri.contains('?') {
                format!("{verification_uri}&user_code={user_code}")
            } else {
                format!("{verification_uri}?user_code={user_code}")
            }
        });
    let interval = dev.interval.unwrap_or(5).max(1);
    let expires_in = dev.expires_in.unwrap_or(900);
    let expires_at = chrono::Utc::now().timestamp() + expires_in as i64;
    save_pending(
        storage,
        &OauthPendingDevice {
            profile_id: profile_id.to_string(),
            vendor: vendor.clone(),
            device_code: device_code.clone(),
            user_code: user_code.clone(),
            verification_uri: verification_uri.clone(),
            verification_uri_complete: Some(login_url.clone()),
            client_id: oauth.client_id.clone(),
            token_endpoint: token_ep,
            oauth_token_url: if vendor == "openai_codex" {
                Some(OPENAI_OAUTH_TOKEN_URL.into())
            } else {
                None
            },
            interval,
            expires_at_unix: expires_at,
        },
    )?;

    Ok(serde_json::json!({
        "status": "pending_user",
        "flow": "device_code",
        "vendor": vendor,
        "profile_id": profile_id,
        "issuer": oauth.issuer,
        "open_browser": true,
        "login_url": login_url,
        "user_code": user_code,
        "device_code": device_code,
        "verification_uri": verification_uri,
        "expires_in": expires_in,
        "interval": interval,
        "poll_path": "/api/v1/ax/llm/oauth/poll",
        "message": format!(
            "1) 浏览器将打开登录页\n2) 网页登录账号后，在设备配对页输入或确认配对码：{user_code}\n3) 点击授权后客户端自动完成（poll）\n若浏览器未打开：{login_url}"
        ),
    }))
}

/// Poll after user approves in browser (CC Switch / Grok).
pub fn oauth_login_poll(storage: &Path, profile_id: &str) -> Result<serde_json::Value, String> {
    let pending = load_pending(storage, profile_id)
        .ok_or_else(|| "no_pending_device_login".to_string())?;
    if chrono::Utc::now().timestamp() > pending.expires_at_unix {
        clear_pending(storage, profile_id);
        return Err("device_code_expired".into());
    }
    let login_url = pending
        .verification_uri_complete
        .clone()
        .unwrap_or_else(|| pending.verification_uri.clone());

    if pending.vendor == "openai_codex" {
        return poll_openai_codex(storage, profile_id, &pending, &login_url);
    }

    // RFC 8628 (xAI Grok and generic)
    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .map_err(|e| e.to_string())?;
    let resp = client
        .post(&pending.token_endpoint)
        .header("Accept", "application/json")
        .header("x-grok-client-surface", "ui")
        .form(&[
            ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
            ("device_code", pending.device_code.as_str()),
            ("client_id", pending.client_id.as_str()),
        ])
        .send()
        .map_err(|e| format!("token_poll_http: {e}"))?;
    let status = resp.status();
    let body = resp.text().map_err(|e| e.to_string())?;
    let v: serde_json::Value = serde_json::from_str(&body).unwrap_or(serde_json::json!({}));
    if let Some(err) = v.get("error").and_then(|e| e.as_str()) {
        match err {
            "authorization_pending" | "slow_down" => {
                return Ok(serde_json::json!({
                    "status": "pending_user",
                    "error": err,
                    "profile_id": profile_id,
                    "user_code": pending.user_code,
                    "login_url": login_url,
                    "open_browser": false,
                    "interval": if err == "slow_down" { pending.interval + 5 } else { pending.interval },
                    "message": format!("等待浏览器授权… 配对码 {}", pending.user_code),
                }));
            }
            "expired_token" | "access_denied" => {
                clear_pending(storage, profile_id);
                return Err(err.into());
            }
            other => {
                return Err(format!(
                    "token_error={other} body={}",
                    body.chars().take(200).collect::<String>()
                ));
            }
        }
    }
    if !status.is_success() {
        return Err(format!(
            "token_status={status} body={}",
            body.chars().take(200).collect::<String>()
        ));
    }
    finish_token_json(storage, profile_id, &v)
}

fn poll_openai_codex(
    storage: &Path,
    profile_id: &str,
    pending: &OauthPendingDevice,
    login_url: &str,
) -> Result<serde_json::Value, String> {
    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .map_err(|e| e.to_string())?;
    // CC Switch: POST JSON device_auth_id + user_code → authorization_code + code_verifier
    let poll_response = client
        .post(&pending.token_endpoint)
        .header("Content-Type", "application/json")
        .header("User-Agent", "agentos-llm-config")
        .json(&serde_json::json!({
            "device_auth_id": pending.device_code,
            "user_code": pending.user_code,
        }))
        .send()
        .map_err(|e| format!("openai_poll_http: {e}"))?;
    let status = poll_response.status();
    let body = poll_response.text().map_err(|e| e.to_string())?;
    if status.as_u16() == 403 || status.as_u16() == 404 {
        return Ok(serde_json::json!({
            "status": "pending_user",
            "error": "authorization_pending",
            "profile_id": profile_id,
            "user_code": pending.user_code,
            "login_url": login_url,
            "interval": pending.interval,
            "message": format!("等待浏览器授权… 配对码 {}", pending.user_code),
        }));
    }
    if status.as_u16() == 410 {
        clear_pending(storage, profile_id);
        return Err("device_code_expired".into());
    }
    if !status.is_success() {
        return Err(format!(
            "openai_poll_status={status} body={}",
            body.chars().take(200).collect::<String>()
        ));
    }
    let v: serde_json::Value =
        serde_json::from_str(&body).map_err(|e| format!("openai_poll_json: {e}"))?;
    let code = v
        .get("authorization_code")
        .and_then(|x| x.as_str())
        .ok_or("openai_missing_authorization_code")?;
    let verifier = v
        .get("code_verifier")
        .and_then(|x| x.as_str())
        .ok_or("openai_missing_code_verifier")?;
    let token_url = pending
        .oauth_token_url
        .as_deref()
        .unwrap_or(OPENAI_OAUTH_TOKEN_URL);
    let tok_resp = client
        .post(token_url)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .header("User-Agent", "agentos-llm-config")
        .form(&[
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", OPENAI_DEVICE_REDIRECT_URI),
            ("client_id", pending.client_id.as_str()),
            ("code_verifier", verifier),
        ])
        .send()
        .map_err(|e| format!("openai_token_http: {e}"))?;
    let tstatus = tok_resp.status();
    let tbody = tok_resp.text().map_err(|e| e.to_string())?;
    if !tstatus.is_success() {
        return Err(format!(
            "openai_token_status={tstatus} body={}",
            tbody.chars().take(200).collect::<String>()
        ));
    }
    let tv: serde_json::Value =
        serde_json::from_str(&tbody).map_err(|e| format!("openai_token_json: {e}"))?;
    finish_token_json(storage, profile_id, &tv)
}

fn finish_token_json(
    storage: &Path,
    profile_id: &str,
    v: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    let access = v
        .get("access_token")
        .and_then(|x| x.as_str())
        .ok_or("token_response_missing_access_token")?;
    let refresh = v.get("refresh_token").and_then(|x| x.as_str());
    let expires_at = v.get("expires_in").and_then(|x| x.as_u64()).map(|secs| {
        (chrono::Utc::now() + chrono::Duration::seconds(secs as i64)).to_rfc3339()
    });
    complete_oauth_login(storage, profile_id, access, refresh, expires_at.as_deref())?;
    clear_pending(storage, profile_id);
    Ok(serde_json::json!({
        "status": "ok",
        "logged_in": true,
        "profile_id": profile_id,
        "message": "OAuth 授权完成，已写入本机 token",
    }))
}

struct DeviceCodeResponse {
    device_code: Option<String>,
    user_code: Option<String>,
    verification_uri: Option<String>,
    verification_uri_complete: Option<String>,
    expires_in: Option<u64>,
    interval: Option<u64>,
}

fn ensure_device_endpoints(o: &mut LlmOauthConfig) {
    let base = o.issuer.trim_end_matches('/');
    if o.device_authorization_endpoint.as_ref().map(|s| s.trim().is_empty()).unwrap_or(true)
        && !base.is_empty()
    {
        o.device_authorization_endpoint = Some(format!("{base}/oauth2/device/code"));
    }
    if o.token_endpoint.as_ref().map(|s| s.trim().is_empty()).unwrap_or(true) && !base.is_empty() {
        o.token_endpoint = Some(format!("{base}/oauth2/token"));
    }
}

fn resolve_device_endpoint(oauth: &LlmOauthConfig) -> Option<String> {
    oauth
        .device_authorization_endpoint
        .as_ref()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            let base = oauth.issuer.trim_end_matches('/');
            if base.is_empty() {
                None
            } else {
                Some(format!("{base}/oauth2/device/code"))
            }
        })
}

fn resolve_token_endpoint(oauth: &LlmOauthConfig) -> Option<String> {
    oauth
        .token_endpoint
        .as_ref()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            let base = oauth.issuer.trim_end_matches('/');
            if base.is_empty() {
                None
            } else {
                Some(format!("{base}/oauth2/token"))
            }
        })
}

fn detect_vendor(oauth: &LlmOauthConfig) -> String {
    if let Some(a) = oauth.audience.as_deref() {
        if !a.is_empty() {
            return a.to_string();
        }
    }
    let iss = oauth.issuer.to_lowercase();
    if iss.contains("openai") {
        "openai_codex".into()
    } else if iss.contains("x.ai") || iss.contains("xai") {
        "xai_grok".into()
    } else if iss.contains("anthropic") || iss.contains("claude") {
        "anthropic_claude_code".into()
    } else {
        "generic".into()
    }
}

fn urlencoding_lite(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b' ' => out.push_str("%20"),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Re-apply baked-in public client when profile was saved empty (legacy).
fn rebind_oauth_client_from_env(oauth: &LlmOauthConfig) -> Option<LlmOauthConfig> {
    let mut o = oauth.clone();
    ensure_device_endpoints(&mut o);
    let vendor = detect_vendor(&o);
    if o.client_id.trim().is_empty() {
        o.client_id = match vendor.as_str() {
            "openai_codex" => BUILTIN_OPENAI_CODEX_CLIENT_ID.into(),
            "xai_grok" => BUILTIN_XAI_GROK_CLIENT_ID.into(),
            "anthropic_claude_code" => BUILTIN_ANTHROPIC_CLAUDE_CODE_CLIENT_ID.into(),
            _ => std::env::var("AGENTX_LLM_OAUTH_CLIENT_ID").unwrap_or_default(),
        };
    }
    // Always stamp vendor audience for poll routing
    if o.audience.as_ref().map(|s| s.is_empty()).unwrap_or(true) {
        o.audience = Some(vendor);
    }
    if o.client_id.trim().is_empty() {
        return None;
    }
    Some(o)
}

fn request_device_code_vendor(
    vendor: &str,
    device_ep: &str,
    oauth: &LlmOauthConfig,
) -> Result<DeviceCodeResponse, String> {
    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .map_err(|e| e.to_string())?;

    if vendor == "openai_codex" {
        // CC Switch: POST JSON { client_id } → device_auth_id + user_code
        let resp = client
            .post(device_ep)
            .header("Content-Type", "application/json")
            .header("User-Agent", "agentos-llm-config")
            .json(&serde_json::json!({ "client_id": oauth.client_id }))
            .send()
            .map_err(|e| format!("openai_device_http: {e}"))?;
        let status = resp.status();
        let body = resp.text().map_err(|e| e.to_string())?;
        if !status.is_success() {
            return Err(format!(
                "openai_device_status={status} body={}",
                body.chars().take(300).collect::<String>()
            ));
        }
        let v: serde_json::Value =
            serde_json::from_str(&body).map_err(|e| format!("openai_device_json: {e}"))?;
        // OpenAI uses device_auth_id not device_code
        let device_code = v
            .get("device_auth_id")
            .or_else(|| v.get("device_code"))
            .and_then(|x| x.as_str())
            .map(|s| s.to_string());
        let user_code = v
            .get("user_code")
            .and_then(|x| x.as_str())
            .map(|s| s.to_string());
        let interval = parse_interval_json(v.get("interval"));
        return Ok(DeviceCodeResponse {
            device_code,
            user_code,
            verification_uri: Some(OPENAI_DEVICE_VERIFY_URL.into()),
            verification_uri_complete: None,
            expires_in: v.get("expires_in").and_then(|x| x.as_u64()).or(Some(900)),
            interval,
        });
    }

    // Grok / RFC 8628 form POST
    let scope = oauth.scopes.join(" ");
    let resp = client
        .post(device_ep)
        .header("Accept", "application/json")
        .header("x-grok-client-surface", "ui")
        .form(&[
            ("client_id", oauth.client_id.as_str()),
            ("scope", scope.as_str()),
            ("referrer", "agentos-llm-config"),
        ])
        .send()
        .map_err(|e| format!("device_code_http: {e}"))?;
    let status = resp.status();
    let body = resp.text().map_err(|e| e.to_string())?;
    if !status.is_success() {
        return Err(format!(
            "device_code_status={status} body={}",
            body.chars().take(300).collect::<String>()
        ));
    }
    let v: serde_json::Value = serde_json::from_str(&body).map_err(|e| {
        format!(
            "device_code_json: {e} body={}",
            body.chars().take(200).collect::<String>()
        )
    })?;
    Ok(DeviceCodeResponse {
        device_code: v
            .get("device_code")
            .and_then(|x| x.as_str())
            .map(|s| s.to_string()),
        user_code: v
            .get("user_code")
            .and_then(|x| x.as_str())
            .map(|s| s.to_string()),
        verification_uri: v
            .get("verification_uri")
            .or_else(|| v.get("verification_url"))
            .and_then(|x| x.as_str())
            .map(|s| s.to_string()),
        verification_uri_complete: v
            .get("verification_uri_complete")
            .and_then(|x| x.as_str())
            .map(|s| s.to_string()),
        expires_in: v
            .get("expires_in")
            .and_then(|x| x.as_u64().or_else(|| x.as_i64().map(|i| i as u64))),
        interval: parse_interval_json(v.get("interval")),
    })
}

fn parse_interval_json(v: Option<&serde_json::Value>) -> Option<u64> {
    v.and_then(|x| {
        x.as_u64()
            .or_else(|| x.as_i64().map(|i| i as u64))
            .or_else(|| x.as_str().and_then(|s| s.parse().ok()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn xai_model_id_normalized_to_lowercase() {
        assert_eq!(
            normalize_provider_model("https://api.x.ai/v1", "GROK-4.5"),
            "grok-4.5"
        );
        assert_eq!(
            normalize_provider_model("https://api.x.ai/v1", "Grok-4.5"),
            "grok-4.5"
        );
        assert_eq!(
            normalize_provider_model("https://api.x.ai/v1", "grok-4.5"),
            "grok-4.5"
        );
        // Non-xAI: leave case alone
        assert_eq!(
            normalize_provider_model("https://api.openai.com/v1", "GPT-4o"),
            "GPT-4o"
        );
    }

    #[test]
    fn upsert_xai_upper_model_persists_lowercase() {
        let dir = tempdir().unwrap();
        let storage = dir.path();
        let p = upsert_profile(
            storage,
            UpsertProfileRequest {
                id: "xai_oauth".into(),
                name: "xAI OAuth".into(),
                preset_id: Some("xai_oauth".into()),
                protocol: None,
                base_url: None,
                model: Some("GROK-4.5".into()),
                auth: None,
                api_key: None,
                oauth: None,
                enable: true,
            },
        )
        .expect("upsert");
        assert_eq!(p.model, "grok-4.5");
        let xai = builtin_presets()
            .into_iter()
            .find(|p| p.preset_id == "xai_oauth")
            .unwrap();
        assert_eq!(xai.model, "grok-4.5");
        assert!(xai.model_choices.iter().any(|m| m == "grok-4.5"));
    }

    #[test]
    fn oauth_profile_saves_without_client_id() {
        // Regression: UI "保存并启用" must not fail with incomplete oauth when only env client missing.
        let dir = tempdir().unwrap();
        let storage = dir.path();
        let p = upsert_profile(
            storage,
            UpsertProfileRequest {
                id: "xai_oauth".into(),
                name: "xAI OAuth".into(),
                preset_id: Some("xai_oauth".into()),
                protocol: None,
                base_url: None,
                model: Some("grok-4.5".into()),
                auth: None,
                api_key: None,
                oauth: None,
                enable: true,
            },
        )
        .expect("oauth soft-save must succeed without CLIENT_ID env");
        assert_eq!(p.auth, "oauth");
        assert!(!p.oauth_logged_in);
        // Built-in public client_id (Grok) — user never sets env
        assert!(
            p.oauth_provisioned,
            "xai_oauth must ship with baked-in public client_id"
        );
        // Login may hit network; if offline, still must not say "set AGENTX_*_CLIENT_ID"
        match oauth_login_start(storage, "xai_oauth") {
            Ok(v) => {
                assert!(
                    v.get("login_url").is_some() || v.get("user_code").is_some() || v.get("status").is_some(),
                    "login start must return browser/pairing fields: {v}"
                );
                let msg = v.get("message").and_then(|m| m.as_str()).unwrap_or("");
                assert!(
                    !msg.contains("AGENTX_XAI_OAUTH_CLIENT_ID"),
                    "must not ask user to set CLIENT_ID env: {msg}"
                );
            }
            Err(e) => {
                assert!(
                    !e.contains("AGENTX_XAI_OAUTH_CLIENT_ID"),
                    "must not ask user to set CLIENT_ID env: {e}"
                );
            }
        }
    }

    #[test]
    fn upsert_enable_list_roundtrip() {
        let dir = tempdir().unwrap();
        let storage = dir.path();
        let p = upsert_profile(
            storage,
            UpsertProfileRequest {
                id: "ds".into(),
                name: "DeepSeek".into(),
                preset_id: Some("deepseek_api".into()),
                protocol: None,
                base_url: None,
                model: None,
                auth: None,
                api_key: Some("sk-test".into()),
                oauth: None,
                enable: true,
            },
        )
        .unwrap();
        assert!(p.enabled);
        assert!(p.has_api_key);
        assert_eq!(p.base_url, "https://api.deepseek.com/v1");

        let p2 = upsert_profile(
            storage,
            UpsertProfileRequest {
                id: "local".into(),
                name: "Ollama".into(),
                preset_id: Some("ollama_local".into()),
                protocol: None,
                base_url: None,
                model: None,
                auth: None,
                api_key: Some("ollama".into()),
                oauth: None,
                enable: false,
            },
        )
        .unwrap();
        assert!(!p2.enabled);

        enable_profile(storage, "local").unwrap();
        let st = status(storage);
        assert_eq!(st.enabled_profile_id.as_deref(), Some("local"));
        assert!(st.has_credential);
        assert!(st.configured, "configured requires credential");
    }

    #[test]
    fn status_not_configured_without_credential() {
        let dir = tempdir().unwrap();
        let storage = dir.path();
        // OAuth profile without completed login → has_credential false
        upsert_profile(
            storage,
            UpsertProfileRequest {
                id: "xai_oauth".into(),
                name: "xAI".into(),
                preset_id: Some("xai_oauth".into()),
                protocol: None,
                base_url: None,
                model: None,
                auth: Some("oauth".into()),
                api_key: None,
                oauth: None,
                enable: true,
            },
        )
        .expect("xai_oauth preset upsert");
        let st = status(storage);
        assert!(!st.has_credential, "oauth without token must not have credential");
        assert!(
            !st.configured,
            "configured must be false without credential even if profile exists"
        );
        assert!(st.profile_count >= 1);
    }

    #[test]
    fn legacy_llm_json_migrates() {
        let dir = tempdir().unwrap();
        let storage = dir.path();
        let ep = LlmEndpoint {
            protocol: LlmProtocol::OpenAiChat,
            base_url: "https://api.openai.com/v1".into(),
            api_key: "sk".into(),
            model: "gpt-4o".into(),
            auth: LlmAuthKind::ApiKey,
            oauth: None,
            ..Default::default()
        };
        write_llm_json(storage, &ep).unwrap();
        let list = list_profiles(storage);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, "default");
        assert!(list[0].enabled);
    }
}
