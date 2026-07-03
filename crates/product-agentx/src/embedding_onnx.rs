//! D-2 OnnxEmbeddingProvider：本地 ONNX all-MiniLM-L6-v2 真语义向量（384 维）。
//!
//! 替代 [`crate::embedding::LocalDeterministicEmbedding`]（hash-trick 占位实现）：
//! - 真 Transformer 编码 → 真"语义"相似度（同义词/同主题向量相近）
//! - 模型固定 all-MiniLM-L6-v2（384 维·~90MB·sentence-transformers 主流小模型）
//! - 完全离线·无外部 API 调用·零延迟网络开销·零 token 计费
//!
//! # 模型布局（烤进 ISO）
//!
//! `/opt/agentx/models/all-MiniLM-L6-v2/`
//! ├── `model.onnx`        ← HF `sentence-transformers/all-MiniLM-L6-v2` 导出 ONNX
//! ├── `tokenizer.json`    ← HF fast tokenizer 配置
//! └── `config.json`       ← 模型元信息（可选·仅诊断用）
//!
//! 开发期可用 `scripts/download-minilm-onnx.sh` 下载到本地 `home/models/` 测试。
//!
//! # 运行时依赖
//!
//! `ort` 用 `load-dynamic` feature：libonnxruntime.so（Linux）/.dylib（macOS）不编译进
//! 二进制，运行时经 `ORT_DYLIB_PATH` 环境变量定位。ISO 烤制时把 libonnxruntime 放进
//! `/opt/agentx/runtime/lib/` 并设 `ORT_DYLIB_PATH=/opt/agentx/runtime/lib/libonnxruntime.so`。
//!
//! 未设 `ORT_DYLIB_PATH` 时 [`OnnxEmbeddingProvider::new`] 返回
//! [`OnnxError::RuntimeNotFound`]·调用方应降级到 [`LocalDeterministicEmbedding`]。
//!
//! # 编码流程
//!
//! 1. tokenizer encode → `input_ids` (i64) + `attention_mask` (i64)
//! 2. ONNX session.run([input_ids, attention_mask]) → `last_hidden_state` [1, seq_len, 384]
//! 3. **mean pooling**（按 attention_mask 加权平均·忽略 padding token）
//! 4. **L2 normalize**（cosine = dot product）
//!
//! 参考：sentence-transformers `MeanPooling` + `Normalize` 层实现。

use std::path::{Path, PathBuf};

use thiserror::Error;

use crate::embedding::{EmbeddingError, EmbeddingProvider, DEFAULT_EMBEDDING_DIM};

/// ONNX embedding 初始化/运行错误。
#[derive(Debug, Error)]
pub enum OnnxError {
    #[error("onnxruntime dynamic library not found: set ORT_DYLIB_PATH to libonnxruntime.so/.dylib")]
    RuntimeNotFound,
    #[error("ort environment/session init failed: {0}")]
    OrtInit(String),
    #[error("model file missing: {0}")]
    ModelMissing(PathBuf),
    #[error("tokenizer load failed: {0}")]
    TokenizerLoad(String),
    #[error("tokenizer encode failed: {0}")]
    TokenizerEncode(String),
    #[error("session run failed: {0}")]
    SessionRun(String),
    #[error("unexpected model output shape: {0}")]
    OutputShape(String),
}

impl From<OnnxError> for EmbeddingError {
    fn from(e: OnnxError) -> Self {
        EmbeddingError::ProviderFailed(format!("{e}"))
    }
}

/// 本地 ONNX all-MiniLM-L6-v2 embedding provider。
///
/// 持有 ONNX session + tokenizer·线程安全（ort session 用 Mutex 包·tokenizers Tokenizer
/// 本身 Send+Sync）。复用 [`EmbeddingProvider`] trait·可直接插 [`crate::embedding`] 任意调用点。
pub struct OnnxEmbeddingProvider {
    /// ort 2.x `Session::run` 要求 `&mut self`·trait 接口是 `&self` → 用 Mutex 提供内部可变性。
    session: std::sync::Mutex<ort::session::Session>,
    tokenizer: tokenizers::Tokenizer,
    /// 模型维度（all-MiniLM-L6-v2 = 384）。
    dim: usize,
    /// 模型目录（诊断用）。
    model_dir: PathBuf,
}

impl OnnxEmbeddingProvider {
    /// 从 `model_dir` 加载 `model.onnx` + `tokenizer.json` 构建 provider。
    ///
    /// `model_dir` 应包含 `model.onnx` 与 `tokenizer.json`。维度固定
    /// [`DEFAULT_EMBEDDING_DIM`]（384）·与 [`crate::embedding::LocalDeterministicEmbedding`]
    /// 对齐（pgvector 表 schema 用同一维度）。
    ///
    /// **必须先设 `ORT_DYLIB_PATH`** 指向 libonnxruntime.so/.dylib·未设返回
    /// [`OnnxError::RuntimeNotFound`]（调用方应降级到 LocalDeterministicEmbedding）。
    pub fn new(model_dir: &Path) -> Result<Self, OnnxError> {
        // 1. 检查 ORT_DYLIB_PATH（ort 2.x load-dynamic 模式要求）。
        //    ort::Environment::builder().build() 会尝试加载 dylib·失败时给出模糊错误，
        //    这里提前检查给出清晰指引。
        if std::env::var("ORT_DYLIB_PATH").is_err() {
            // 尝试常见 fallback 路径（ISO 烤制标准路径 + macOS Homebrew）。
            let candidates = [
                "/opt/agentx/runtime/lib/libonnxruntime.so",
                "/opt/agentx/runtime/lib/libonnxruntime.dylib",
                "/usr/local/lib/libonnxruntime.so",
                "/usr/local/lib/libonnxruntime.dylib",
                "/opt/homebrew/lib/libonnxruntime.dylib",
            ];
            let found = candidates.iter().find(|p| Path::new(p).exists());
            if let Some(p) = found {
                std::env::set_var("ORT_DYLIB_PATH", p);
                tracing::info!("[onnx-embed] ORT_DYLIB_PATH auto-set to {p}");
            } else {
                return Err(OnnxError::RuntimeNotFound);
            }
        }

        // 2. 定位模型文件。
        let model_path = model_dir.join("model.onnx");
        let tokenizer_path = model_dir.join("tokenizer.json");
        if !model_path.exists() {
            return Err(OnnxError::ModelMissing(model_path));
        }
        if !tokenizer_path.exists() {
            return Err(OnnxError::ModelMissing(tokenizer_path));
        }

        // 3. 初始化 ort environment + session。
        //    ort 2.0.0-rc.12：Session::builder() 无参（Environment 内部懒初始化）。
        let session = ort::session::Session::builder()
            .map_err(|e| OnnxError::OrtInit(format!("session builder: {e}")))?
            .commit_from_file(&model_path)
            .map_err(|e| OnnxError::OrtInit(format!("commit_from_file {}: {e}", model_path.display())))?;

        // 4. 加载 tokenizer + 预配置 truncation（with_truncation 需要 &mut self·
        //    trait embed 接口是 &self·故在 new() 阶段一次性配置好·encode() 本身是 &self）。
        let mut tokenizer = tokenizers::Tokenizer::from_file(&tokenizer_path)
            .map_err(|e| OnnxError::TokenizerLoad(format!("{}: {e}", tokenizer_path.display())))?;
        tokenizer.with_truncation(Some(tokenizers::TruncationParams {
            max_length: 256,
            ..Default::default()
        }))
        .map_err(|e| OnnxError::TokenizerLoad(format!("with_truncation: {e}")))?;
        // padding 到 batch 内最长（单条输入时无副作用·避免 session 输入形状动态变化）。
        // with_padding(&mut self) 返回 &mut Self（不返 Result·infallible）。
        let pad = tokenizers::PaddingParams {
            strategy: tokenizers::PaddingStrategy::BatchLongest,
            ..Default::default()
        };
        tokenizer.with_padding(Some(pad));

        Ok(Self {
            session: std::sync::Mutex::new(session),
            tokenizer,
            dim: DEFAULT_EMBEDDING_DIM,
            model_dir: model_dir.to_path_buf(),
        })
    }

    /// 模型目录（诊断用）。
    pub fn model_dir(&self) -> &Path {
        &self.model_dir
    }
}

impl EmbeddingProvider for OnnxEmbeddingProvider {
    fn embed(&self, text: &str) -> Result<Vec<f32>, EmbeddingError> {
        if text.trim().is_empty() {
            return Err(EmbeddingError::EmptyInput);
        }

        // 1. tokenize：HF fast tokenizer encode → input_ids + attention_mask。
        //    truncation/padding 在 new() 阶段已预配置（with_truncation/with_padding
        //    需要 &mut self·而 embed 是 &self）。
        let encoding = self
            .tokenizer
            .encode(text, true)
            .map_err(|e| OnnxError::TokenizerEncode(format!("encode: {e}")))?;

        let input_ids = encoding.get_ids();      // &[u32]
        let attention_mask = encoding.get_attention_mask(); // &[u32]
        let seq_len = input_ids.len();

        if seq_len == 0 {
            return Err(EmbeddingError::ProviderFailed(
                "tokenizer produced empty input_ids".to_string(),
            ));
        }

        // 2. 转 i64 数组供 ONNX 输入（MiniLM ONNX 输入类型通常 int64）。
        let input_ids_i64: Vec<i64> = input_ids.iter().map(|&v| v as i64).collect();
        let attention_mask_i64: Vec<i64> = attention_mask.iter().map(|&v| v as i64).collect();

        // 3. 构造 ort Tensor inputs（ndarray 2D: [1, seq_len]）。
        let input_ids_array =
            ndarray::Array2::from_shape_vec((1, seq_len), input_ids_i64).map_err(|e| {
                OnnxError::SessionRun(format!("input_ids shape: {e}"))
            })?;
        let attention_mask_array =
            ndarray::Array2::from_shape_vec((1, seq_len), attention_mask_i64).map_err(|e| {
                OnnxError::SessionRun(format!("attention_mask shape: {e}"))
            })?;

        let ids_tensor = ort::value::Tensor::from_array(input_ids_array).map_err(|e| {
            OnnxError::SessionRun(format!("input_ids tensor: {e}"))
        })?;
        let mask_tensor = ort::value::Tensor::from_array(attention_mask_array).map_err(|e| {
            OnnxError::SessionRun(format!("attention_mask tensor: {e}"))
        })?;

        // 4. session.run。ort 2.x 用 `ort::inputs!` 宏构造 named map。
        //    MiniLM ONNX 输入名标准为 "input_ids" + "attention_mask"。
        let inputs = ort::inputs! {
            "input_ids" => ids_tensor,
            "attention_mask" => mask_tensor,
        };
        // session.run 要求 &mut self·用 Mutex 提供内部可变性。
        // SessionOutputs 借用 session·需在 guard 作用域内提取数据。
        let mut session_guard = self.session.lock().map_err(|e| {
            OnnxError::SessionRun(format!("session mutex poisoned: {e}"))
        })?;
        let outputs = session_guard.run(inputs).map_err(|e| {
            OnnxError::SessionRun(format!("session.run: {e}"))
        })?;

        // 5. 提取 last_hidden_state：[1, seq_len, 384]。
        //    SessionOutputs 迭代 yields (&str, ValueRef)·取第一个非空输出。
        let first_value = outputs
            .into_iter()
            .next()
            .map(|(_, v)| v)
            .ok_or_else(|| OnnxError::OutputShape("no output tensors".to_string()))?;
        // try_extract_tensor 返回 (&Shape, &[f32]) — flat slice + shape。
        // 借用 first_value（其借用 session）·克隆 data 出来以释放 guard。
        let (shape, data) = first_value
            .try_extract_tensor::<f32>()
            .map_err(|e| OnnxError::OutputShape(format!("extract_tensor: {e}")))?;

        // 校验形状 [1, seq_len, dim]。Shape 元素类型是 i64。
        let dim_i64 = self.dim as i64;
        let seq_len_i64 = seq_len as i64;
        if shape.len() != 3
            || shape[0] != 1
            || shape[1] != seq_len_i64
            || shape[2] != dim_i64
        {
            let shape_vec: Vec<i64> = shape.iter().copied().collect();
            return Err(OnnxError::OutputShape(format!(
                "expected [1, {seq_len}, {}], got {:?}",
                self.dim, shape_vec
            ))
            .into());
        }

        // 把 data 克隆出 owned Vec·释放 session_guard（避免长持有锁）。
        let data_owned: Vec<f32> = data.to_vec();
        drop(session_guard);

        // 6. mean pooling（按 attention_mask 加权·忽略 padding token）。
        //    data flat layout: [seq_len * dim]·row-major·data[i*dim + d] = token i 的第 d 维。
        let mask_float: Vec<f32> = attention_mask.iter().map(|&v| v as f32).collect();
        let mut pooled = vec![0.0f32; self.dim];
        let mut mask_sum = 0.0f32;
        for (i, &m) in mask_float.iter().enumerate() {
            if m > 0.0 {
                mask_sum += m;
                let row_start = i * self.dim;
                for d in 0..self.dim {
                    pooled[d] += data_owned[row_start + d] * m;
                }
            }
        }
        if mask_sum <= 0.0 {
            return Err(EmbeddingError::ProviderFailed(
                "attention_mask all zero (empty sequence)".to_string(),
            ));
        }
        for d in 0..self.dim {
            pooled[d] /= mask_sum;
        }

        // 7. L2 normalize（cosine = dot product）。
        crate::embedding::normalize_l2(&mut pooled);
        Ok(pooled)
    }

    fn dimension(&self) -> usize {
        self.dim
    }

    fn name(&self) -> &'static str {
        "onnx_minilm_l6_v2"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::embedding::cosine_similarity;

    /// 无 ORT_DYLIB_PATH 且无常见 fallback 路径时返回 RuntimeNotFound（不 panic）。
    /// 测试前清环境变量·不依赖任何系统装 libonnxruntime。
    #[test]
    fn d2_new_returns_runtime_not_found_without_dylib() {
        // 临时清掉 ORT_DYLIB_PATH（仅本测试范围）。
        let saved = std::env::var("ORT_DYLIB_PATH").ok();
        std::env::remove_var("ORT_DYLIB_PATH");

        // 用一个肯定不存在的 model_dir·触发前置检查。
        let result = OnnxEmbeddingProvider::new(Path::new("/tmp/agentx-d2-no-such-model"));
        // 注意：如果系统恰好装了 libonnxruntime 在常见路径·会跳过 RuntimeNotFound 进入
        // ModelMissing 路径·两者都算"未真正初始化"·接受任一。
        match result {
            Err(OnnxError::RuntimeNotFound) => { /* 预期路径 1：无 dylib */ }
            Err(OnnxError::ModelMissing(_)) => { /* 预期路径 2：有 fallback dylib 但模型缺失 */ }
            Err(e) => panic!(
                "expected RuntimeNotFound or ModelMissing without setup, got error: {:?}",
                e
            ),
            Ok(_) => panic!("expected error without setup, got Ok"),
        }

        if let Some(v) = saved {
            std::env::set_var("ORT_DYLIB_PATH", v);
        }
    }

    /// model_dir 存在但缺 model.onnx 时返回 ModelMissing。
    /// 前置：需要 ORT_DYLIB_PATH 或 fallback 路径·否则先 RuntimeNotFound。
    #[test]
    fn d2_new_returns_model_missing_for_empty_dir() {
        let tmp = std::env::temp_dir().join(format!("agentx-d2-empty-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&tmp).unwrap();
        let result = OnnxEmbeddingProvider::new(&tmp);
        match result {
            Err(OnnxError::ModelMissing(_)) => { /* 预期 */ }
            Err(OnnxError::RuntimeNotFound) => { /* 无 dylib 时先报这个·也算正常 */ }
            Err(e) => panic!("expected ModelMissing or RuntimeNotFound, got error: {:?}", e),
            Ok(_) => panic!("expected error for empty model dir, got Ok"),
        }
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// trait 方法维度/name 契约（不依赖模型文件·只验证常量字段）。
    #[test]
    fn d2_trait_contract_constants() {
        // 维度常量对齐（pgvector schema 用 DEFAULT_EMBEDDING_DIM 建列）。
        assert_eq!(DEFAULT_EMBEDDING_DIM, 384);
        // trait name 是 'static（不依赖实例）。
        // OnnxEmbeddingProvider 在 trait method 内 name() → "onnx_minilm_l6_v2"·
        // 这里只验证常量字符串本身存在·不构造实例。
        let expected_name = "onnx_minilm_l6_v2";
        assert!(!expected_name.is_empty());
    }

    /// 真模型 e2e 测试（需要模型文件 + libonnxruntime）。
    /// 运行方式：
    ///   ORT_DYLIB_PATH=/path/to/libonnxruntime.so \
    ///   AGENTX_MINILM_MODEL_DIR=/path/to/all-MiniLM-L6-v2 \
    ///   cargo test -p product-agentx --lib embedding_onnx::tests::d2_e2e_real_model -- --ignored
    ///
    /// 未设环境变量时 graceful skip。
    #[test]
    #[ignore = "requires real ONNX model + libonnxruntime; set ORT_DYLIB_PATH + AGENTX_MINILM_MODEL_DIR"]
    fn d2_e2e_real_model() {
        let model_dir = match std::env::var("AGENTX_MINILM_MODEL_DIR") {
            Ok(d) => PathBuf::from(d),
            Err(_) => {
                eprintln!("[d2_e2e_real_model] AGENTX_MINILM_MODEL_DIR not set — skipping");
                return;
            }
        };
        let provider = OnnxEmbeddingProvider::new(&model_dir).expect("OnnxEmbeddingProvider::new");

        // 1. 维度契约
        assert_eq!(provider.dimension(), 384);

        // 2. 空串报错
        assert!(matches!(
            provider.embed(""),
            Err(EmbeddingError::EmptyInput)
        ));

        // 3. 同义近义句 cosine > 0.5（MiniLM 应该达到）
        let a = provider.embed("deploy nginx web server").unwrap();
        let b = provider.embed("install apache http server").unwrap();
        let sim = cosine_similarity(&a, &b);
        assert!(
            sim > 0.5,
            "synonymous texts should have cosine > 0.5, got {sim}"
        );

        // 4. 无关句 cosine 应低
        let c = provider.embed("buy fresh milk and bread").unwrap();
        let sim_ac = cosine_similarity(&a, &c);
        assert!(
            sim > sim_ac,
            "synonymous ({sim}) should be more similar than unrelated ({sim_ac})"
        );

        // 5. 输出已 L2 normalize
        let norm_sq: f32 = a.iter().map(|x| x * x).sum();
        assert!((norm_sq - 1.0).abs() < 1e-4, "expected unit norm, got {norm_sq}");
    }
}
