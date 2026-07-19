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
    pub notes: String,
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
            notes: "platform.openai.com API key".into(),
        },
        PresetView {
            preset_id: "openai_oauth".into(),
            name: "OpenAI (ChatGPT / Codex Login)".into(),
            auth: "oauth".into(),
            protocol: "openai_chat".into(),
            base_url: "https://api.openai.com/v1".into(),
            model: "gpt-4o".into(),
            notes: "Sign in with ChatGPT — device code at auth.openai.com (Codex/OpenClaw path). Env: AGENTX_OPENAI_OAUTH_CLIENT_ID".into(),
        },
        PresetView {
            preset_id: "anthropic_api".into(),
            name: "Anthropic (API Key)".into(),
            auth: "api_key".into(),
            protocol: "anthropic".into(),
            base_url: "https://api.anthropic.com".into(),
            model: "claude-sonnet-4-20250514".into(),
            notes: "console.anthropic.com key — recommended for third-party products".into(),
        },
        PresetView {
            preset_id: "anthropic_oauth".into(),
            name: "Anthropic (Enterprise OAuth / WIF)".into(),
            auth: "oauth".into(),
            protocol: "anthropic".into(),
            base_url: "https://api.anthropic.com".into(),
            model: "claude-sonnet-4-20250514".into(),
            notes: "Platform Workload Identity / short-lived Bearer only. Claude Pro/Max consumer OAuth is first-party only (ToS) — do not paste sk-ant-oat into third-party. Env: AGENTX_ANTHROPIC_OAUTH_CLIENT_ID".into(),
        },
        PresetView {
            preset_id: "xai_api".into(),
            name: "xAI (API Key)".into(),
            auth: "api_key".into(),
            protocol: "openai_chat".into(),
            base_url: "https://api.x.ai/v1".into(),
            model: "grok-3".into(),
            notes: "console API key".into(),
        },
        PresetView {
            preset_id: "xai_oauth".into(),
            name: "xAI (OAuth Login)".into(),
            auth: "oauth".into(),
            protocol: "openai_chat".into(),
            base_url: "https://api.x.ai/v1".into(),
            model: "grok-3".into(),
            notes: "OAuth login. Env: AGENTX_XAI_OAUTH_CLIENT_ID (+ optional ISSUER)".into(),
        },
        PresetView {
            preset_id: "deepseek_api".into(),
            name: "DeepSeek".into(),
            auth: "api_key".into(),
            protocol: "openai_chat".into(),
            base_url: "https://api.deepseek.com/v1".into(),
            model: "deepseek-chat".into(),
            notes: "OpenAI-compatible; no public OAuth for third-party agents (key only)".into(),
        },
        PresetView {
            preset_id: "ollama_local".into(),
            name: "Ollama (local)".into(),
            auth: "api_key".into(),
            protocol: "openai_chat".into(),
            base_url: "http://127.0.0.1:11434/v1".into(),
            model: "llama3".into(),
            notes: "api_key can be placeholder ollama".into(),
        },
        PresetView {
            preset_id: "custom".into(),
            name: "Custom".into(),
            auth: "api_key".into(),
            protocol: "openai_chat".into(),
            base_url: String::new(),
            model: String::new(),
            notes: "Any OpenAI-compatible or anthropic protocol + key or custom oauth block".into(),
        },
        PresetView {
            preset_id: "custom_oauth".into(),
            name: "Custom (OAuth)".into(),
            auth: "oauth".into(),
            protocol: "openai_chat".into(),
            base_url: String::new(),
            model: String::new(),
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

/// Fill `api_key` with bearer material for LlmClient (api_key or oauth access_token).
pub fn materialize_endpoint_for_request(
    storage: &Path,
    endpoint: &LlmEndpoint,
) -> Result<LlmEndpoint, LlmError> {
    match endpoint.auth {
        LlmAuthKind::ApiKey => {
            endpoint.validate()?;
            Ok(endpoint.clone())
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
            let tok = load_oauth_token(storage, o).map_err(|_| LlmError::LoginRequired)?;
            // expired? best-effort check (RFC3339)
            if let Some(exp) = tok.expires_at.as_deref() {
                if let Ok(t) = chrono::DateTime::parse_from_rfc3339(exp) {
                    if t < chrono::Utc::now() {
                        if tok.refresh_token.as_ref().map(|s| !s.is_empty()).unwrap_or(false) {
                            // refresh is async HTTP — product API layer may call refresh_oauth first;
                            // here surface LoginRequired so caller can trigger refresh path.
                            return Err(LlmError::LoginRequired);
                        }
                        return Err(LlmError::LoginRequired);
                    }
                }
            }
            let mut e = endpoint.clone();
            e.api_key = tok.access_token;
            // Client validate expects api_key for ApiKey path — temporarily treat as api_key for HTTP
            e.auth = LlmAuthKind::ApiKey;
            e.validate()?;
            // restore auth label for logging? keep ApiKey for client validate path
            Ok(e)
        }
    }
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
    LlmStatusView {
        configured: enabled
            .map(|v| !v.base_url.is_empty() && !v.model.is_empty())
            .unwrap_or(false),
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
    if routing.profiles.len() <= 1 {
        return Err("cannot_delete_last_profile".into());
    }
    if routing.default_profile_id == id {
        return Err("cannot_delete_enabled_profile_switch_first".into());
    }
    let before = routing.profiles.len();
    routing.profiles.retain(|p| p.id != id);
    if routing.profiles.len() == before {
        return Err(format!("profile_not_found: {id}"));
    }
    routing.routes.retain(|_, v| v != id);
    for (_, fb) in routing.fallbacks.iter_mut() {
        fb.retain(|x| x != id);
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

/// Env keys for multi-vendor OAuth client registration (not xAI-only).
/// | preset | client_id env | issuer env (optional) |
/// | openai_oauth | AGENTX_OPENAI_OAUTH_CLIENT_ID | AGENTX_OPENAI_OAUTH_ISSUER (default auth.openai.com) |
/// | anthropic_oauth | AGENTX_ANTHROPIC_OAUTH_CLIENT_ID | AGENTX_ANTHROPIC_OAUTH_ISSUER |
/// | xai_oauth | AGENTX_XAI_OAUTH_CLIENT_ID | AGENTX_XAI_OAUTH_ISSUER |
/// | custom_oauth | from profile.oauth body | from profile.oauth body |
pub fn oauth_defaults_for_preset(preset_id: &str, profile_id: &str) -> Option<LlmOauthConfig> {
    let token_file = format!("llm_oauth_tokens_{}.json", profile_id);
    match preset_id {
        "openai_oauth" => Some(LlmOauthConfig {
            issuer: std::env::var("AGENTX_OPENAI_OAUTH_ISSUER")
                .unwrap_or_else(|_| "https://auth.openai.com".into()),
            client_id: std::env::var("AGENTX_OPENAI_OAUTH_CLIENT_ID").unwrap_or_default(),
            scopes: vec!["openid".into(), "offline_access".into(), "email".into()],
            flow: "device_code".into(),
            token_file,
            device_authorization_endpoint: Some(
                "https://auth.openai.com/api/accounts/deviceauth/usercode".into(),
            ),
            ..Default::default()
        }),
        "anthropic_oauth" => Some(LlmOauthConfig {
            issuer: std::env::var("AGENTX_ANTHROPIC_OAUTH_ISSUER")
                .unwrap_or_else(|_| "https://platform.claude.com".into()),
            client_id: std::env::var("AGENTX_ANTHROPIC_OAUTH_CLIENT_ID").unwrap_or_default(),
            scopes: vec!["openid".into(), "offline_access".into()],
            flow: "device_code".into(),
            token_file,
            ..Default::default()
        }),
        "xai_oauth" => Some(LlmOauthConfig {
            issuer: std::env::var("AGENTX_XAI_OAUTH_ISSUER")
                .unwrap_or_else(|_| "https://auth.x.ai".into()),
            client_id: std::env::var("AGENTX_XAI_OAUTH_CLIENT_ID").unwrap_or_default(),
            scopes: vec!["openid".into(), "offline_access".into()],
            flow: "device_code".into(),
            token_file,
            ..Default::default()
        }),
        "custom_oauth" => Some(LlmOauthConfig {
            issuer: String::new(),
            client_id: String::new(),
            scopes: vec!["openid".into(), "offline_access".into()],
            flow: "device_code".into(),
            token_file,
            ..Default::default()
        }),
        _ => None,
    }
}

/// Any oauth profile is "provisioned" if client_id non-empty (per-vendor env or custom body).
pub fn oauth_profile_provisioned(oauth: &LlmOauthConfig) -> bool {
    !oauth.client_id.trim().is_empty() && !oauth.issuer.trim().is_empty()
}

#[deprecated(note = "use oauth_profile_provisioned / multi-vendor env")]
pub fn xai_oauth_provisioned() -> bool {
    std::env::var("AGENTX_XAI_OAUTH_CLIENT_ID")
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false)
        || std::env::var("AGENTX_OPENAI_OAUTH_CLIENT_ID")
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false)
        || std::env::var("AGENTX_ANTHROPIC_OAUTH_CLIENT_ID")
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false)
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

/// OAuth login start for UI.
///
/// 1) Re-bind client_id from env if profile stored empty (after soft-save).
/// 2) If device_authorization_endpoint known → RFC 8628 device code request.
/// 3) Else return handoff so UI shows issuer + complete_path instructions.
pub fn oauth_login_start(storage: &Path, profile_id: &str) -> Result<serde_json::Value, String> {
    // Refresh oauth block from env if client_id was empty at save time.
    let mut routing = load_routing(storage);
    let idx = routing
        .profiles
        .iter()
        .position(|p| p.id == profile_id)
        .ok_or_else(|| format!("profile_not_found: {profile_id}"))?;
    if routing.profiles[idx].endpoint.auth != LlmAuthKind::Oauth {
        return Err("profile_not_oauth".into());
    }
    // Re-apply preset oauth defaults when client_id empty
    if let Some(o) = routing.profiles[idx].endpoint.oauth.as_mut() {
        if o.client_id.trim().is_empty() {
            // try env for known issuers
            if let Some(fresh) = rebind_oauth_client_from_env(o) {
                *o = fresh;
                let _ = save_routing(storage, &routing);
            }
        }
    }
    let p = &routing.profiles[idx];
    let oauth = p
        .endpoint
        .oauth
        .as_ref()
        .ok_or("missing_oauth_config")?;
    if !oauth_profile_provisioned(oauth) {
        return Err("oauth_not_provisioned".into());
    }

    // Device code when endpoint available
    if let Some(device_ep) = oauth
        .device_authorization_endpoint
        .as_ref()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    {
        match request_device_code(device_ep, oauth) {
            Ok(dev) => {
                return Ok(serde_json::json!({
                    "status": "pending_user",
                    "flow": "device_code",
                    "profile_id": profile_id,
                    "issuer": oauth.issuer,
                    "client_id": oauth.client_id,
                    "device_code": dev.device_code,
                    "user_code": dev.user_code,
                    "verification_uri": dev.verification_uri,
                    "verification_uri_complete": dev.verification_uri_complete,
                    "expires_in": dev.expires_in,
                    "interval": dev.interval,
                    "token_endpoint": oauth.token_endpoint,
                    "complete_path": "/api/v1/ax/llm/oauth/complete",
                    "message": format!(
                        "Open {} and enter code {} (or open verification_uri_complete). Then poll token_endpoint / complete_path.",
                        dev.verification_uri.as_deref().unwrap_or(&oauth.issuer),
                        dev.user_code.as_deref().unwrap_or("?")
                    ),
                }));
            }
            Err(e) => {
                return Ok(serde_json::json!({
                    "status": "device_code_failed",
                    "error": e,
                    "flow": oauth.flow,
                    "issuer": oauth.issuer,
                    "client_id": oauth.client_id,
                    "profile_id": profile_id,
                    "complete_path": "/api/v1/ax/llm/oauth/complete",
                    "message": format!("Device code request failed: {e}. You can still complete via complete_path if you have a token."),
                }));
            }
        }
    }

    Ok(serde_json::json!({
        "status": "pending_user",
        "flow": oauth.flow,
        "issuer": oauth.issuer,
        "client_id": oauth.client_id,
        "scopes": oauth.scopes,
        "profile_id": profile_id,
        "authorization_endpoint": oauth.authorization_endpoint,
        "token_endpoint": oauth.token_endpoint,
        "complete_path": "/api/v1/ax/llm/oauth/complete",
        "message": "No device_authorization_endpoint on this profile. Complete login with issuer (browser/CLI), then POST access_token to complete_path.",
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

fn rebind_oauth_client_from_env(oauth: &LlmOauthConfig) -> Option<LlmOauthConfig> {
    let mut o = oauth.clone();
    let issuer = o.issuer.to_lowercase();
    if o.client_id.trim().is_empty() {
        if issuer.contains("openai") || issuer.contains("auth.openai") {
            o.client_id = std::env::var("AGENTX_OPENAI_OAUTH_CLIENT_ID").unwrap_or_default();
            if o.device_authorization_endpoint.is_none() {
                o.device_authorization_endpoint = Some(
                    "https://auth.openai.com/api/accounts/deviceauth/usercode".into(),
                );
            }
        } else if issuer.contains("x.ai") || issuer.contains("xai") {
            o.client_id = std::env::var("AGENTX_XAI_OAUTH_CLIENT_ID").unwrap_or_default();
        } else if issuer.contains("anthropic") || issuer.contains("claude") {
            o.client_id = std::env::var("AGENTX_ANTHROPIC_OAUTH_CLIENT_ID").unwrap_or_default();
        } else {
            o.client_id = std::env::var("AGENTX_LLM_OAUTH_CLIENT_ID").unwrap_or_default();
        }
    }
    if o.client_id.trim().is_empty() {
        return None;
    }
    Some(o)
}

fn request_device_code(device_ep: &str, oauth: &LlmOauthConfig) -> Result<DeviceCodeResponse, String> {
    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .map_err(|e| e.to_string())?;
    let scope = oauth.scopes.join(" ");
    let resp = client
        .post(device_ep)
        .header("Accept", "application/json")
        .form(&[
            ("client_id", oauth.client_id.as_str()),
            ("scope", scope.as_str()),
        ])
        .send()
        .map_err(|e| format!("device_code_http: {e}"))?;
    let status = resp.status();
    let body = resp.text().map_err(|e| e.to_string())?;
    if !status.is_success() {
        return Err(format!("device_code_status={status} body={}", body.chars().take(300).collect::<String>()));
    }
    let v: serde_json::Value =
        serde_json::from_str(&body).map_err(|e| format!("device_code_json: {e} body={}", body.chars().take(200).collect::<String>()))?;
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
        expires_in: v.get("expires_in").and_then(|x| x.as_u64()),
        interval: v.get("interval").and_then(|x| x.as_u64()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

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
        assert!(!p.oauth_provisioned);
        let err = oauth_login_start(storage, "xai_oauth").unwrap_err();
        assert_eq!(err, "oauth_not_provisioned");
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
