/// LLM 路由层：多 ModelProfile + 场景→profile 映射。
///
/// - `LlmRoutingConfig` 从调用方传入的 JSON 字符串构建（soul 层禁直接碰 fs）；
///   fs 读取由 product 层（product-agentx/config.rs）负责，将文件内容作为 &str 传入。
/// - 绝不引入 vault: 前缀——no-master-key 明文 sidecar 范式。
use crate::model_access::client::{LlmEndpoint, LlmError};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

// ─── Scenario ────────────────────────────────────────────────────────────────

/// 使用场景枚举，决定从哪个 ModelProfile 选取客户端。
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
)]
pub enum Scenario {
    #[serde(rename = "conversation")]
    Conversation,
    #[serde(rename = "reasoning")]
    Reasoning,
    #[serde(rename = "tool_planning")]
    ToolPlanning,
    #[serde(rename = "embedding")]
    Embedding,
    #[serde(rename = "summarization")]
    Summarization,
}

// ─── ModelProfile ─────────────────────────────────────────────────────────────

/// 一条命名模型配置（包含完整的 LlmEndpoint）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelProfile {
    pub id: String,
    pub name: String,
    pub endpoint: LlmEndpoint,
}

// ─── LlmRoutingConfig ────────────────────────────────────────────────────────

/// 路由配置：profiles 列表 + 场景→profile_id 映射 + 默认 profile_id。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LlmRoutingConfig {
    pub profiles: Vec<ModelProfile>,
    /// 场景 → profile_id 映射。缺失的场景回退到 `default_profile_id`。
    pub routes: BTreeMap<Scenario, String>,
    /// 场景 → 兜底 profile_id 有序列表(主端点之后依次尝试,末位通常是本地模型)。
    #[serde(default)]
    pub fallbacks: BTreeMap<Scenario, Vec<String>>,
    /// 无场景命中时使用的 profile id。
    pub default_profile_id: String,
}

impl LlmRoutingConfig {
    /// 按场景查找对应 `ModelProfile`。
    ///
    /// 优先从 `routes` 拿 profile_id，缺失则用 `default_profile_id`；
    /// 都找不到返回 `None`。
    pub fn profile_for(&self, scenario: Scenario) -> Option<&ModelProfile> {
        let id = self
            .routes
            .get(&scenario)
            .map(|s| s.as_str())
            .unwrap_or(&self.default_profile_id);
        self.profiles.iter().find(|p| p.id == id)
    }

    /// 返回场景的端点链：主 profile + fallbacks(按序、去重、跳过不存在 id)。
    pub fn profile_chain(&self, scenario: Scenario) -> Vec<&ModelProfile> {
        let mut chain: Vec<&ModelProfile> = Vec::new();
        let mut seen: std::collections::BTreeSet<&str> = std::collections::BTreeSet::new();
        if let Some(primary) = self.profile_for(scenario) {
            seen.insert(primary.id.as_str());
            chain.push(primary);
        }
        if let Some(ids) = self.fallbacks.get(&scenario) {
            for id in ids {
                if seen.insert(id.as_str()) {
                    if let Some(p) = self.profiles.iter().find(|p| &p.id == id) {
                        chain.push(p);
                    }
                }
            }
        }
        chain
    }

    /// 校验配置合法性：
    /// - profiles 非空
    /// - default_profile_id 存在于 profiles
    /// - 每个 route 的 profile_id 存在于 profiles
    /// - 每个 profile.endpoint.validate() 通过
    pub fn validate(&self) -> Result<(), String> {
        if self.profiles.is_empty() {
            return Err("llm_routing: profiles 不能为空".to_string());
        }
        if !self.profiles.iter().any(|p| p.id == self.default_profile_id) {
            return Err(format!(
                "llm_routing: default_profile_id {:?} 在 profiles 中不存在",
                self.default_profile_id
            ));
        }
        for (scenario, profile_id) in &self.routes {
            if !self.profiles.iter().any(|p| &p.id == profile_id) {
                return Err(format!(
                    "llm_routing: route {:?} 的 profile_id {:?} 在 profiles 中不存在",
                    scenario, profile_id
                ));
            }
        }
        for profile in &self.profiles {
            profile.endpoint.validate().map_err(|e| {
                format!(
                    "llm_routing: profile {:?} endpoint 校验失败: {}",
                    profile.id, e
                )
            })?;
        }
        Ok(())
    }

    /// 从 JSON 字符串构建路由配置（soul 层不碰 fs，由调用方读文件后传入）。
    ///
    /// 优先尝试解析为完整 `LlmRoutingConfig`（serde + validate 都过才返回）；
    /// 否则尝试从旧 `LlmEndpoint` JSON 迁移为单 profile "default"；
    /// 两者都不行则返回 `None`。
    pub fn from_json(routing_json: Option<&str>, endpoint_json: Option<&str>) -> Option<Self> {
        // 1. 尝试解析完整路由配置
        if let Some(data) = routing_json {
            if let Ok(cfg) = serde_json::from_str::<LlmRoutingConfig>(data) {
                if cfg.validate().is_ok() {
                    return Some(cfg);
                }
            }
        }

        // 2. 迁移旧单 LlmEndpoint JSON → 单 profile "default"
        let endpoint = endpoint_json.and_then(|s| LlmEndpoint::load_from_json(s))?;
        let profile = ModelProfile {
            id: "default".to_string(),
            name: "default".to_string(),
            endpoint,
        };
        Some(LlmRoutingConfig {
            profiles: vec![profile],
            routes: BTreeMap::new(),
            fallbacks: BTreeMap::new(),
            default_profile_id: "default".to_string(),
        })
    }

    /// JSON 序列化（供 product 层写入 fs）。
    pub fn to_json_pretty(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }
}

// ─── LlmError 扩展（re-export 对称） ──────────────────────────────────────────

/// 场景路由失败（profile 缺失或未配置）。
pub type RoutingError = LlmError;

// ─── Tests ───────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model_access::client::{LlmEndpoint, LlmProtocol};

    fn ep(base_url: &str) -> LlmEndpoint {
        LlmEndpoint {
            protocol: LlmProtocol::OpenAiChat,
            base_url: base_url.to_string(),
            api_key: "sk-test".to_string(),
            model: "test-model".to_string(),
            max_tokens: None,
            temperature: None,
            extra_headers: None,
            auth: crate::model_access::client::LlmAuthKind::ApiKey,
            oauth: None,
        }
    }

    fn single_profile_cfg() -> LlmRoutingConfig {
        LlmRoutingConfig {
            profiles: vec![ModelProfile {
                id: "default".to_string(),
                name: "default".to_string(),
                endpoint: ep("https://api.example.com"),
            }],
            routes: BTreeMap::new(),
            fallbacks: BTreeMap::new(),
            default_profile_id: "default".to_string(),
        }
    }

    #[test]
    fn validate_ok() {
        assert!(single_profile_cfg().validate().is_ok());
    }

    #[test]
    fn validate_empty_profiles() {
        let cfg = LlmRoutingConfig::default();
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn validate_missing_default() {
        let mut cfg = single_profile_cfg();
        cfg.default_profile_id = "nonexistent".to_string();
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn validate_route_missing_profile() {
        let mut cfg = single_profile_cfg();
        cfg.routes
            .insert(Scenario::Reasoning, "missing-id".to_string());
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn profile_for_falls_back_to_default() {
        let cfg = single_profile_cfg();
        let p = cfg.profile_for(Scenario::Reasoning).unwrap();
        assert_eq!(p.id, "default");
    }

    #[test]
    fn profile_for_uses_route_when_present() {
        let mut cfg = LlmRoutingConfig {
            profiles: vec![
                ModelProfile {
                    id: "default".to_string(),
                    name: "default".to_string(),
                    endpoint: ep("https://api.default.com"),
                },
                ModelProfile {
                    id: "reasoning".to_string(),
                    name: "reasoning".to_string(),
                    endpoint: ep("https://api.reasoning.com"),
                },
            ],
            routes: BTreeMap::new(),
            fallbacks: BTreeMap::new(),
            default_profile_id: "default".to_string(),
        };
        cfg.routes
            .insert(Scenario::Reasoning, "reasoning".to_string());
        let p = cfg.profile_for(Scenario::Reasoning).unwrap();
        assert_eq!(p.id, "reasoning");
        let p2 = cfg.profile_for(Scenario::Conversation).unwrap();
        assert_eq!(p2.id, "default");
    }

    #[test]
    fn from_json_migrates_endpoint_json() {
        let endpoint_json = r#"{"protocol":"openai_chat","api_key":"sk-x","model":"gpt-4o","base_url":"https://api.openai.com","max_tokens":4096}"#;
        let cfg = LlmRoutingConfig::from_json(None, Some(endpoint_json)).expect("迁移应 Some");
        assert_eq!(cfg.default_profile_id, "default");
        assert_eq!(cfg.profiles.len(), 1);
        assert_eq!(cfg.profiles[0].endpoint.model, "gpt-4o");
    }

    #[test]
    fn from_json_prefers_routing_json() {
        let routing = single_profile_cfg();
        let routing_json = routing.to_json_pretty().unwrap();
        let endpoint_json = r#"{"protocol":"openai_chat","api_key":"sk-old","model":"old-model","base_url":"https://old.api.com"}"#;
        let loaded =
            LlmRoutingConfig::from_json(Some(&routing_json), Some(endpoint_json)).unwrap();
        assert_eq!(
            loaded.profiles[0].endpoint.base_url,
            "https://api.example.com"
        );
    }

    #[test]
    fn from_json_none_when_both_absent() {
        assert!(LlmRoutingConfig::from_json(None, None).is_none());
    }

    #[test]
    fn to_json_pretty_roundtrip() {
        let cfg = single_profile_cfg();
        let json = cfg.to_json_pretty().unwrap();
        let loaded = LlmRoutingConfig::from_json(Some(&json), None).unwrap();
        assert_eq!(loaded.default_profile_id, "default");
    }

    #[test]
    fn profile_chain_appends_fallbacks_in_order_and_dedups() {
        let cfg: LlmRoutingConfig = serde_json::from_str(r#"{
            "profiles":[
                {"id":"primary","name":"p","endpoint":{"protocol":"openai_chat","base_url":"https://a","model":"m","api_key":"k"}},
                {"id":"backup","name":"b","endpoint":{"protocol":"openai_chat","base_url":"https://b","model":"m","api_key":"k"}},
                {"id":"local","name":"l","endpoint":{"protocol":"openai_chat","base_url":"http://127.0.0.1:8080","model":"m","api_key":"x"}}
            ],
            "routes":{"reasoning":"primary"},
            "fallbacks":{"reasoning":["backup","local","primary"]},
            "default_profile_id":"primary"
        }"#).unwrap();
        let chain: Vec<&str> = cfg.profile_chain(Scenario::Reasoning).iter().map(|p| p.id.as_str()).collect();
        assert_eq!(chain, vec!["primary", "backup", "local"]); // primary 去重(主已在首)
    }

    #[test]
    fn profile_chain_without_fallbacks_is_single_primary() {
        let cfg: LlmRoutingConfig = serde_json::from_str(r#"{
            "profiles":[{"id":"primary","name":"p","endpoint":{"protocol":"openai_chat","base_url":"https://a","model":"m","api_key":"k"}}],
            "routes":{},"default_profile_id":"primary"
        }"#).unwrap();
        let chain: Vec<&str> = cfg.profile_chain(Scenario::Conversation).iter().map(|p| p.id.as_str()).collect();
        assert_eq!(chain, vec!["primary"]); // 无 fallbacks 字段(向后兼容),链=单主端点
    }
}
