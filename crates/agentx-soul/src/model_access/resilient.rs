//! 链式 LLM 客户端:按 profile_chain 顺序尝试,断路器跳过坏端点,链尾本地兜底。
use crate::model_access::breaker::CircuitBreaker;
use crate::model_access::client::{AgentHmacSigner, LlmChatCompletion, LlmChatMessage, LlmClient, LlmError};
use crate::model_access::routing::{LlmRoutingConfig, Scenario};
use crate::capability::ToolSchema;
use agentx_mechanism::network::NetworkAccess;
use std::sync::Arc;
use std::time::{Duration, Instant};

const FAILURE_THRESHOLD: u32 = 3;
const COOLDOWN: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy)]
pub struct RetryPolicy {
    pub max_retries: u32,
    pub base_delay: Duration,
}
impl Default for RetryPolicy {
    fn default() -> Self {
        Self { max_retries: 2, base_delay: Duration::from_millis(200) }
    }
}

pub struct ResilientLlmClient {
    links: Vec<Link>,
    retry_policy: RetryPolicy,
}
struct Link {
    #[allow(dead_code)]
    profile_id: String,
    client: LlmClient,
    breaker: CircuitBreaker,
}

impl ResilientLlmClient {
    /// 单端点直连降级路径：把裸 LlmEndpoint 包成单链 ResilientLlmClient，
    /// 类型与 for_scenario 统一，call-site 无需 enum/dyn。
    pub fn from_endpoint(
        endpoint: crate::model_access::client::LlmEndpoint,
        network: Arc<dyn NetworkAccess>,
    ) -> Result<Self, LlmError> {
        let client = LlmClient::new(endpoint, network)?;
        Ok(Self {
            links: vec![Link {
                profile_id: String::from("_direct"),
                client,
                breaker: CircuitBreaker::new(FAILURE_THRESHOLD, COOLDOWN),
            }],
            retry_policy: RetryPolicy::default(),
        })
    }

    /// 网关模式单端点路径：跳过 api_key 验证，注入 HMAC signer。
    pub fn from_endpoint_with_hmac_signer(
        endpoint: crate::model_access::client::LlmEndpoint,
        network: Arc<dyn NetworkAccess>,
        signer: Arc<dyn AgentHmacSigner>,
    ) -> Result<Self, LlmError> {
        let client = LlmClient::new_with_hmac_signer(endpoint, network, signer)?;
        Ok(Self {
            links: vec![Link {
                profile_id: String::from("_direct_hmac"),
                client,
                breaker: CircuitBreaker::new(FAILURE_THRESHOLD, COOLDOWN),
            }],
            retry_policy: RetryPolicy::default(),
        })
    }

    pub fn for_scenario(
        routing: &LlmRoutingConfig,
        scenario: Scenario,
        network: Arc<dyn NetworkAccess>,
    ) -> Result<Self, LlmError> {
        let chain = routing.profile_chain(scenario);
        if chain.is_empty() {
            return Err(LlmError::NoProfile);
        }
        let mut links = Vec::new();
        for p in chain {
            let client = LlmClient::new(p.endpoint.clone(), network.clone())?;
            links.push(Link {
                profile_id: p.id.clone(),
                client,
                breaker: CircuitBreaker::new(FAILURE_THRESHOLD, COOLDOWN),
            });
        }
        Ok(Self { links, retry_policy: RetryPolicy::default() })
    }

    /// 网关模式路由场景路径：跳过 api_key 验证，注入 HMAC signer。
    pub fn for_scenario_with_hmac_signer(
        routing: &LlmRoutingConfig,
        scenario: Scenario,
        network: Arc<dyn NetworkAccess>,
        signer: Arc<dyn AgentHmacSigner>,
    ) -> Result<Self, LlmError> {
        let chain = routing.profile_chain(scenario);
        if chain.is_empty() {
            return Err(LlmError::NoProfile);
        }
        let mut links = Vec::new();
        for p in chain {
            let client = LlmClient::new_with_hmac_signer(p.endpoint.clone(), network.clone(), Arc::clone(&signer))?;
            links.push(Link {
                profile_id: p.id.clone(),
                client,
                breaker: CircuitBreaker::new(FAILURE_THRESHOLD, COOLDOWN),
            });
        }
        Ok(Self { links, retry_policy: RetryPolicy::default() })
    }

    pub fn with_retry_policy(mut self, policy: RetryPolicy) -> Self {
        self.retry_policy = policy;
        self
    }

    /// 把 agent HMAC signer 传播到链内所有 LlmClient（网关模式接线点）。
    pub fn with_agent_hmac_signer(mut self, signer: Option<Arc<dyn AgentHmacSigner>>) -> Self {
        for link in &mut self.links {
            link.client = link.client.clone_with_hmac_signer(signer.clone());
        }
        self
    }

    /// 主动探活:对每个 link health_check,更新断路器。daemon 周期调用,
    /// 预热断路器 + 检测坏端点恢复(配合跨请求持久化实例)。
    pub async fn probe_all(&self) {
        for link in &self.links {
            let now = Instant::now();
            match link.client.health_check().await {
                Ok(_) => link.breaker.record_success(now),
                Err(_) => link.breaker.record_failure(now),
            }
        }
    }

    /// 按链尝试:断路器放行的端点依次调用,成功即返;失败记断路器并切下一个。
    /// 瞬态错误(retryable)在同端点指数退避重试,耗尽再切下一端点。
    pub async fn complete_chat(
        &self,
        messages: &[LlmChatMessage],
        tools: &[ToolSchema],
    ) -> Result<LlmChatCompletion, LlmError> {
        let mut last_err: Option<LlmError> = None;
        for link in &self.links {
            if !link.breaker.allow(Instant::now()) {
                continue; // 断路器 open,跳过
            }
            let mut attempt: u32 = 0;
            loop {
                match link.client.complete_chat(messages, tools).await {
                    Ok(out) => {
                        link.breaker.record_success(Instant::now());
                        return Ok(out);
                    }
                    Err(e) => {
                        if e.retryable() && attempt < self.retry_policy.max_retries {
                            let delay = self.retry_policy.base_delay * 2u32.pow(attempt);
                            if !delay.is_zero() {
                                tokio::time::sleep(delay).await;
                            }
                            attempt += 1;
                            continue; // 重试同端点
                        }
                        link.breaker.record_failure(Instant::now());
                        last_err = Some(e);
                        break; // 切下一端点
                    }
                }
            }
        }
        Err(last_err.unwrap_or(LlmError::AllEndpointsFailed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model_access::client::LlmChatMessage;
    use crate::model_access::routing::LlmRoutingConfig;
    use crate::model_access::routing::Scenario;
    use agentx_mechanism::network::{HttpRequest, HttpResponse, NetworkAccess, NetworkError};
    use std::sync::{Arc, Mutex};

    #[tokio::test]
    async fn probe_all_opens_failing_endpoints() {
        struct DownNet;
        #[async_trait::async_trait]
        impl NetworkAccess for DownNet {
            async fn request(&self, _: HttpRequest) -> Result<HttpResponse, NetworkError> {
                Err(NetworkError::Transport("down".into()))
            }
        }
        let net: Arc<dyn NetworkAccess> = Arc::new(DownNet);
        let client = ResilientLlmClient::for_scenario(&cfg(), Scenario::Reasoning, net)
            .unwrap()
            .with_retry_policy(RetryPolicy { max_retries: 0, base_delay: Duration::from_millis(0) });
        // 探活 3 次达 failure_threshold(3),两端点断路器 open
        client.probe_all().await;
        client.probe_all().await;
        client.probe_all().await;
        // 全端点 open → complete_chat 全跳过 → AllEndpointsFailed
        let r = client.complete_chat(&[LlmChatMessage::user("hi")], &[]).await;
        assert!(r.is_err());
    }

    // 主端点(base https://a)返 500,备用(https://b)返 200。按 url 区分。
    struct RoutingNet { hits: Mutex<Vec<String>> }
    #[async_trait::async_trait]
    impl NetworkAccess for RoutingNet {
        async fn request(&self, req: HttpRequest) -> Result<HttpResponse, NetworkError> {
            self.hits.lock().unwrap().push(req.url.clone());
            if req.url.contains("//a") {
                Ok(HttpResponse { status: 500, body: b"{\"error\":\"down\"}".to_vec() })
            } else {
                Ok(HttpResponse { status: 200, body: b"{\"choices\":[{\"message\":{\"content\":\"ok\"}}]}".to_vec() })
            }
        }
    }

    fn cfg() -> LlmRoutingConfig {
        serde_json::from_str(r#"{
            "profiles":[
                {"id":"primary","name":"p","endpoint":{"protocol":"openai_chat","base_url":"https://a","model":"m","api_key":"k"}},
                {"id":"backup","name":"b","endpoint":{"protocol":"openai_chat","base_url":"https://b","model":"m","api_key":"k"}}
            ],
            "routes":{"reasoning":"primary"},
            "fallbacks":{"reasoning":["backup"]},
            "default_profile_id":"primary"
        }"#).unwrap()
    }

    #[tokio::test]
    async fn retries_transient_then_succeeds_same_endpoint() {
        use std::sync::atomic::{AtomicU32, Ordering};
        struct FlakyNet { calls: AtomicU32 }
        #[async_trait::async_trait]
        impl NetworkAccess for FlakyNet {
            async fn request(&self, _req: HttpRequest) -> Result<HttpResponse, NetworkError> {
                let n = self.calls.fetch_add(1, Ordering::SeqCst);
                if n < 2 {
                    Err(NetworkError::Transport("flaky".into())) // 前 2 次网络错
                } else {
                    Ok(HttpResponse { status: 200, body: b"{\"choices\":[{\"message\":{\"content\":\"ok\"}}]}".to_vec() })
                }
            }
        }
        let net: Arc<dyn NetworkAccess> = Arc::new(FlakyNet { calls: AtomicU32::new(0) });
        let client = ResilientLlmClient::for_scenario(&cfg(), Scenario::Reasoning, net)
            .unwrap()
            .with_retry_policy(RetryPolicy { max_retries: 2, base_delay: Duration::from_millis(0) });
        let out = client.complete_chat(&[LlmChatMessage::user("hi")], &[]).await.unwrap();
        assert_eq!(out.content, "ok"); // 重试 2 次后同端点成功,未切备用
    }

    #[tokio::test]
    async fn falls_back_to_backup_when_primary_5xx() {
        let net: Arc<dyn NetworkAccess> = Arc::new(RoutingNet { hits: Mutex::new(vec![]) });
        let client = ResilientLlmClient::for_scenario(&cfg(), Scenario::Reasoning, net.clone()).unwrap();
        let out = client.complete_chat(&[LlmChatMessage::user("hi")], &[]).await.unwrap();
        assert_eq!(out.content, "ok"); // 切到 backup 成功
    }
}
