//! F3 Memory 向量检索。
//!
//! `MemoryEntry.semantic_vector` 此前永远为 `None`，recall 只能关键字 contain 匹配，
//! 用户说"上次类似的事"完全 match 不到。本模块给 memory 模块加一条向量检索旁路：
//!
//! - `EmbeddingProvider` trait：把任意文本编码成 f32 向量
//! - `LocalDeterministicEmbedding`：零依赖、确定性、本地 hash-trick 实现（默认免费版用）
//! - `LlmHttpEmbedding`（后续）：调 OpenAI / 本地 ST model / Claude 等远端 API
//! - `cosine_similarity()` + `top_k_by_similarity()`：cosine rank
//!
//! 设计选择：
//! - 维度 384（兼容 sentence-transformers 主流模型；OpenAI 1536 / Claude 1024 等可在
//!   配置时 override，运行时按实际向量长度自动对齐）
//! - `Vec<f32>` 而不是 `f64`：内存减半，向量加法/点乘性能更好
//! - L2 normalize 后存储：cosine = dot product，加速 recall
//! - 维度不匹配的两向量直接判 0 similarity（不报错，让 recall 平滑降级）

use serde::{Deserialize, Serialize};
use serde_json;

/// 默认向量维度。可由具体 provider 重写。
pub const DEFAULT_EMBEDDING_DIM: usize = 384;

/// embedding 失败原因。
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum EmbeddingError {
    #[error("empty input text")]
    EmptyInput,
    #[error("provider call failed: {0}")]
    ProviderFailed(String),
    #[error("invalid dimension: expected {expected}, got {actual}")]
    DimensionMismatch { expected: usize, actual: usize },
}

/// 文本 → 向量的抽象。
pub trait EmbeddingProvider: Send + Sync {
    /// 把文本编码为 L2-normalized 向量。
    fn embed(&self, text: &str) -> Result<Vec<f32>, EmbeddingError>;

    /// 返回该 provider 的向量维度。recall 时校验 query 与 entry 维度一致。
    fn dimension(&self) -> usize;

    /// provider 名称（telemetry 用）。
    fn name(&self) -> &'static str;
}

/// 零依赖确定性 embedding。基于"hash trick"：
/// 1. 把文本切成 token（按非字母数字分隔，小写化）
/// 2. 每个 token sha256 → 取前 8 字节作 u64 → 模 dim 得 bucket index
/// 3. 在该 bucket 上 +1
/// 4. L2 normalize
///
/// 同文本 → 同向量（哈希确定性）；共享 token 多的文本向量相似度高。这不是真"语义"，
/// 但满足"模糊匹配比关键字 contain 强"的免费版底线需求，零外部依赖、零延迟、可离线。
pub struct LocalDeterministicEmbedding {
    dim: usize,
}

impl Default for LocalDeterministicEmbedding {
    fn default() -> Self {
        Self::new(DEFAULT_EMBEDDING_DIM)
    }
}

impl LocalDeterministicEmbedding {
    pub fn new(dim: usize) -> Self {
        assert!(dim > 0, "embedding dimension must be > 0");
        Self { dim }
    }
}

impl EmbeddingProvider for LocalDeterministicEmbedding {
    fn embed(&self, text: &str) -> Result<Vec<f32>, EmbeddingError> {
        if text.trim().is_empty() {
            return Err(EmbeddingError::EmptyInput);
        }
        let mut vec = vec![0.0f32; self.dim];
        // 中英文混合分词：英文按非字母数字切，中文按单字切（因为中文不像英文有空格）
        for token in tokenize_mixed(text) {
            let bucket = hash_token_to_bucket(&token, self.dim);
            vec[bucket] += 1.0;
            let bucket2 = hash_token_to_bucket(&format!("{token}_2"), self.dim);
            vec[bucket2] += 0.5;
        }
        normalize_l2(&mut vec);
        Ok(vec)
    }

    fn dimension(&self) -> usize {
        self.dim
    }

    fn name(&self) -> &'static str {
        "local_deterministic_hashtrick"
    }
}

/// 混合分词：英文/数字按非字母数字切，CJK 按单字切。
/// 输出全部 lowercase。
fn tokenize_mixed(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current_ascii = String::new();
    for c in text.chars() {
        if is_cjk(c) {
            // CJK 字符单独成 token
            if !current_ascii.is_empty() {
                tokens.push(current_ascii.to_lowercase());
                current_ascii = String::new();
            }
            tokens.push(c.to_string());
        } else if c.is_alphanumeric() {
            current_ascii.push(c);
        } else {
            // 分隔符
            if !current_ascii.is_empty() {
                tokens.push(current_ascii.to_lowercase());
                current_ascii = String::new();
            }
        }
    }
    if !current_ascii.is_empty() {
        tokens.push(current_ascii.to_lowercase());
    }
    tokens
}

/// CJK 字符也算 token 字符（中文按字处理而不是按空白切）。
fn is_cjk(c: char) -> bool {
    matches!(c as u32,
        0x4E00..=0x9FFF
        | 0x3400..=0x4DBF
        | 0x20000..=0x2A6DF
        | 0x2A700..=0x2B73F
        | 0x2B740..=0x2B81F
        | 0x2B820..=0x2CEAF
    )
}

fn hash_token_to_bucket(token: &str, dim: usize) -> usize {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(token.as_bytes());
    let digest = hasher.finalize();
    let mut as_u64 = 0u64;
    for &b in digest.iter().take(8) {
        as_u64 = (as_u64 << 8) | b as u64;
    }
    (as_u64 as usize) % dim
}

/// 把向量 L2 标准化到单位长度（如果原本是零向量则原样保留）。
pub fn normalize_l2(vec: &mut Vec<f32>) {
    let sum_sq: f32 = vec.iter().map(|v| v * v).sum();
    if sum_sq <= 0.0 {
        return;
    }
    let norm = sum_sq.sqrt();
    for v in vec.iter_mut() {
        *v /= norm;
    }
}

/// Cosine similarity。预期两向量都已 L2-normalized（cosine = dot product）。
///
/// 维度不匹配 → 返回 0.0（让 recall 平滑降级，不报错）。
/// 任一向量空 → 返回 0.0。
pub fn cosine_similarity(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    a.iter().zip(b.iter()).map(|(x, y)| x * y).sum::<f32>().clamp(-1.0, 1.0)
}

/// 在一组带向量的候选中找出与 query 最近的 top_k 个。返回 (index, similarity)。
///
/// `candidates` 列表中向量为 None 的项跳过（视为关键字-only 旧 entry，由调用方降级处理）。
pub fn top_k_by_similarity<'a, I>(
    query: &[f32],
    candidates: I,
    top_k: usize,
) -> Vec<(usize, f32)>
where
    I: IntoIterator<Item = (usize, Option<&'a Vec<f32>>)>,
{
    let mut scored: Vec<(usize, f32)> = candidates
        .into_iter()
        .filter_map(|(idx, vec_opt)| {
            vec_opt.map(|v| (idx, cosine_similarity(query, v)))
        })
        .collect();
    // 倒序排（相似度高的在前）
    scored.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    scored.truncate(top_k.max(1));
    scored
}

// ─── LlmHttpEmbedding ────────────────────────────────────────────────────────

/// 真 LLM HTTP 嵌入 provider。走 OpenAI 兼容的 `/v1/embeddings` 端点。
///
/// 用于生产场景（需要真语义向量）；`LocalDeterministicEmbedding` 用于离线/小设备降级。
///
/// 向量维度由模型决定，通过 `dim` 字段配置（默认 1536，对应 text-embedding-ada-002 / v3-small）。
/// **必须按实际模型调整 `dim`**：text-embedding-3-large = 3072，sentence-transformers/all-MiniLM-L6-v2 = 384，等。
///
/// 使用 `reqwest::blocking` 同步调用，与 `EmbeddingProvider` 的同步 `embed()` 接口对齐；
/// 超时 30s（embedding 调用通常 < 1s，给网络抖动留裕量）。
pub struct LlmHttpEmbedding {
    /// LLM 端点配置（base_url / api_key / model）。
    endpoint: agentx_soul::model_access::client::LlmEndpoint,
    /// 向量维度（必须与模型实际输出维度一致）。
    /// 默认 1536（OpenAI text-embedding-ada-002 / text-embedding-3-small 默认维度）。
    dim: usize,
}

impl LlmHttpEmbedding {
    /// 从 `LlmEndpoint` 构建，使用默认维度 1536。
    pub fn new(endpoint: agentx_soul::model_access::client::LlmEndpoint) -> Self {
        Self { endpoint, dim: 1536 }
    }

    /// 指定向量维度（按实际模型调整）。
    pub fn with_dim(mut self, dim: usize) -> Self {
        assert!(dim > 0, "embedding dimension must be > 0");
        self.dim = dim;
        self
    }

    /// 从路由配置加载 Embedding 场景的 profile 并构建 provider。
    ///
    /// `home`：agentx home 目录（含 llm_routing.json / llm.json）。
    /// 找不到 Embedding profile 时返回 `None`（调用方用 `LocalDeterministicEmbedding` 降级）。
    pub fn from_sidecar(home: &std::path::Path) -> Option<Self> {
        use crate::config::LlmRoutingSidecarExt;
        let cfg = crate::config::LlmRoutingConfig::load_from_sidecar(home)?;
        let profile = cfg.profile_for(agentx_soul::model_access::routing::Scenario::Embedding)?;
        Some(Self::new(profile.endpoint.clone()))
    }
}

impl EmbeddingProvider for LlmHttpEmbedding {
    fn embed(&self, text: &str) -> Result<Vec<f32>, EmbeddingError> {
        if text.trim().is_empty() {
            return Err(EmbeddingError::EmptyInput);
        }

        // 构建 OpenAI 兼容的嵌入请求体。
        let body = serde_json::json!({
            "model": self.endpoint.model,
            "input": text,
        });

        let url = format!(
            "{}/v1/embeddings",
            self.endpoint.base_url.trim_end_matches('/')
        );

        let client = reqwest::blocking::Client::builder()
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .map_err(|e| EmbeddingError::ProviderFailed(format!("reqwest build failed: {e}")))?;

        let mut req = client.post(&url);

        // 认证头
        use agentx_soul::model_access::client::AuthKind;
        match self.endpoint.protocol.auth_kind() {
            AuthKind::Bearer => {
                req = req.bearer_auth(&self.endpoint.api_key);
            }
            AuthKind::AnthropicApiKey => {
                // Anthropic 不支持 embeddings API；此路径配置错误，给出明确提示。
                return Err(EmbeddingError::ProviderFailed(
                    "Anthropic protocol does not support embeddings; \
                     configure an OpenAI-compatible embedding endpoint"
                        .to_string(),
                ));
            }
        }

        // 透传额外 header（如 org-id、custom auth 等）
        if let Some(extra) = &self.endpoint.extra_headers {
            for (k, v) in extra {
                req = req.header(k.as_str(), v.as_str());
            }
        }

        let resp = req
            .json(&body)
            .send()
            .map_err(|e| EmbeddingError::ProviderFailed(format!("http send failed: {e}")))?;

        if !resp.status().is_success() {
            let status = resp.status();
            let body_text = resp.text().unwrap_or_default();
            return Err(EmbeddingError::ProviderFailed(format!(
                "embedding endpoint returned {status}: {body_text}"
            )));
        }

        // 解析 OpenAI embeddings 响应：data[0].embedding
        let json: serde_json::Value = resp
            .json()
            .map_err(|e| EmbeddingError::ProviderFailed(format!("response parse failed: {e}")))?;

        let embedding: Vec<f32> = json
            .get("data")
            .and_then(|d| d.get(0))
            .and_then(|item| item.get("embedding"))
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .ok_or_else(|| {
                EmbeddingError::ProviderFailed(
                    "embedding response missing data[0].embedding".to_string(),
                )
            })?;

        if embedding.len() != self.dim {
            tracing::warn!(
                "LlmHttpEmbedding: expected dim={}, got {}; \
                 adjust dim with .with_dim() to match model output",
                self.dim,
                embedding.len()
            );
            // 不报错——接受实际维度，仅警告。调用方存储时记录实际维度。
        }

        let mut out = embedding;
        normalize_l2(&mut out);
        Ok(out)
    }

    fn dimension(&self) -> usize {
        self.dim
    }

    fn name(&self) -> &'static str {
        "llm_http_embedding"
    }
}

// ─── Serde/Import glue ───────────────────────────────────────────────────────

/// embedding 元数据（持久化时跟向量一起存，避免不同 provider 互相污染）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EmbeddingMetadata {
    pub provider_name: String,
    pub dimension: usize,
    pub generated_at: chrono::DateTime<chrono::Utc>,
}

impl EmbeddingMetadata {
    pub fn for_provider(provider: &dyn EmbeddingProvider) -> Self {
        Self {
            provider_name: provider.name().to_string(),
            dimension: provider.dimension(),
            generated_at: chrono::Utc::now(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_embedding_is_deterministic_for_same_input() {
        let p = LocalDeterministicEmbedding::default();
        let a = p.embed("the quick brown fox").unwrap();
        let b = p.embed("the quick brown fox").unwrap();
        assert_eq!(a, b);
    }

    #[test]
    fn local_embedding_dimension_matches_default() {
        let p = LocalDeterministicEmbedding::default();
        let v = p.embed("hello world").unwrap();
        assert_eq!(v.len(), DEFAULT_EMBEDDING_DIM);
        assert_eq!(p.dimension(), DEFAULT_EMBEDDING_DIM);
    }

    #[test]
    fn local_embedding_is_l2_normalized() {
        let p = LocalDeterministicEmbedding::default();
        let v = p.embed("normalize me please please please").unwrap();
        let norm_sq: f32 = v.iter().map(|x| x * x).sum();
        // 浮点容差
        assert!(
            (norm_sq - 1.0).abs() < 1e-5,
            "expected unit norm, got {norm_sq}"
        );
    }

    #[test]
    fn empty_input_returns_error() {
        let p = LocalDeterministicEmbedding::default();
        assert!(matches!(
            p.embed(""),
            Err(EmbeddingError::EmptyInput)
        ));
        assert!(matches!(
            p.embed("   "),
            Err(EmbeddingError::EmptyInput)
        ));
    }

    #[test]
    fn similar_texts_have_higher_similarity_than_unrelated() {
        let p = LocalDeterministicEmbedding::default();
        // "deploy nginx server" / "deploy apache server" 共享 deploy + server
        let a = p.embed("deploy nginx server").unwrap();
        let b = p.embed("deploy apache server").unwrap();
        let c = p.embed("buy milk and bread").unwrap();
        let sim_ab = cosine_similarity(&a, &b);
        let sim_ac = cosine_similarity(&a, &c);
        assert!(
            sim_ab > sim_ac,
            "shared-token texts should be more similar ({sim_ab} vs {sim_ac})"
        );
    }

    #[test]
    fn chinese_tokens_are_processed() {
        let p = LocalDeterministicEmbedding::default();
        let a = p.embed("帮我总结这个文件").unwrap();
        let b = p.embed("帮我总结一下报告").unwrap();
        let c = p.embed("打开冰箱拿牛奶").unwrap();
        let sim_ab = cosine_similarity(&a, &b);
        let sim_ac = cosine_similarity(&a, &c);
        assert!(
            sim_ab > sim_ac,
            "中文相同主题应更相似 ({sim_ab} vs {sim_ac})"
        );
    }

    #[test]
    fn cosine_similarity_handles_dim_mismatch() {
        let a = vec![1.0, 0.0, 0.0];
        let b = vec![1.0, 0.0];
        // 不报错，返回 0
        assert_eq!(cosine_similarity(&a, &b), 0.0);
    }

    #[test]
    fn cosine_similarity_handles_empty() {
        assert_eq!(cosine_similarity(&[], &[]), 0.0);
    }

    #[test]
    fn cosine_similarity_identical_vectors() {
        let p = LocalDeterministicEmbedding::default();
        let v = p.embed("anything goes").unwrap();
        let sim = cosine_similarity(&v, &v);
        assert!((sim - 1.0).abs() < 1e-5, "identical → cosine ≈ 1.0, got {sim}");
    }

    #[test]
    fn cosine_similarity_bounded_minus1_to_1() {
        let p = LocalDeterministicEmbedding::default();
        let a = p.embed("apple orange banana").unwrap();
        let b = p.embed("car bus train").unwrap();
        let sim = cosine_similarity(&a, &b);
        assert!(
            sim >= -1.0 && sim <= 1.0,
            "cosine out of [-1, 1]: {sim}"
        );
    }

    #[test]
    fn top_k_returns_sorted_by_similarity_descending() {
        let p = LocalDeterministicEmbedding::default();
        let query = p.embed("deploy nginx server").unwrap();
        let v1 = p.embed("install postgres database").unwrap();
        let v2 = p.embed("deploy apache server config").unwrap();
        let v3 = p.embed("eat ice cream and cookies").unwrap();
        let candidates = vec![
            (0, Some(&v1)),
            (1, Some(&v2)),
            (2, Some(&v3)),
        ];
        let top = top_k_by_similarity(&query, candidates, 3);
        assert_eq!(top.len(), 3);
        // index 1 (apache server) 应排第一（共享 deploy/server token）
        assert_eq!(top[0].0, 1);
        // 各项 score 单调递减
        assert!(top[0].1 >= top[1].1);
        assert!(top[1].1 >= top[2].1);
    }

    #[test]
    fn top_k_skips_none_vectors() {
        let p = LocalDeterministicEmbedding::default();
        let query = p.embed("hello").unwrap();
        let v = p.embed("hi").unwrap();
        let candidates = vec![
            (0, Some(&v)),
            (1, None),
            (2, None),
        ];
        let top = top_k_by_similarity(&query, candidates, 3);
        assert_eq!(top.len(), 1);
        assert_eq!(top[0].0, 0);
    }

    #[test]
    fn metadata_captures_provider_info() {
        let p = LocalDeterministicEmbedding::default();
        let meta = EmbeddingMetadata::for_provider(&p);
        assert_eq!(meta.provider_name, "local_deterministic_hashtrick");
        assert_eq!(meta.dimension, DEFAULT_EMBEDDING_DIM);
    }

    #[test]
    fn provider_name_stable_for_telemetry() {
        let p = LocalDeterministicEmbedding::default();
        assert_eq!(p.name(), "local_deterministic_hashtrick");
    }

    #[test]
    fn case_insensitive_tokenization() {
        let p = LocalDeterministicEmbedding::default();
        let a = p.embed("Hello World").unwrap();
        let b = p.embed("hello world").unwrap();
        let c = p.embed("HELLO WORLD").unwrap();
        assert_eq!(a, b);
        assert_eq!(b, c);
    }
}
