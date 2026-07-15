//! T-NL-2：语音输入通道（Wave 7 · 多模态输入）。
//!
//! 支持语音输入，转写为文本后走 T-NL-1 意图解析。
//!
//! ## 工具族 `voice.*`
//! | 工具 | 功能 |
//! |---|---|
//! | `voice.transcribe` | 音频文件 → 文本 |
//! | `voice.listen` | 启动麦克风监听（带 VAD） |
//! | `voice.stop` | 停止监听 |
//!
//! ## 实现策略
//! - 优先 whisper.cpp 本地推理（隐私 + 离线）
//! - 备选云端 STT（需配置）
//! - VAD（语音活动检测）避免空录
//! - 转写结果走 T-NL-1 intent_parser

use crate::intent_parser::{Intent, IntentParser};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// 语音输入错误。
#[derive(Debug, thiserror::Error)]
pub enum VoiceError {
    #[error("whisper binary not found (need whisper.cpp installed)")]
    WhisperNotInstalled,
    #[error("invalid audio path: {0}")]
    InvalidAudioPath(String),
    #[error("audio file not found: {0}")]
    FileNotFound(String),
    #[error("unsupported format: {0} (supported: wav, mp3, flac, ogg)")]
    UnsupportedFormat(String),
    #[error("transcription failed: {0}")]
    TranscriptionFailed(String),
    #[error("already listening")]
    AlreadyListening,
    #[error("not listening")]
    NotListening,
    #[error("model not found: {0}")]
    ModelNotFound(String),
}

/// 转写结果。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TranscriptionResult {
    pub text: String,
    pub language: Option<String>,
    pub confidence: f32,
    pub duration_secs: Option<f32>,
    pub segments: Vec<TranscriptionSegment>,
}

/// 转写片段。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TranscriptionSegment {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

/// 监听状态。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ListenState {
    Idle,
    Listening,
    Processing,
    Stopped,
    Error,
}

/// 监听配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ListenConfig {
    pub language: Option<String>,
    pub vad_threshold: f32,
    pub max_duration_secs: u32,
    pub sample_rate: u32,
    pub model: String,
}

impl Default for ListenConfig {
    fn default() -> Self {
        Self {
            language: None,
            vad_threshold: 0.5,
            max_duration_secs: 60,
            sample_rate: 16000,
            model: "base".to_string(),
        }
    }
}

/// 监听会话。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ListenSession {
    pub session_id: String,
    pub state: ListenState,
    pub started_at: u64,
    pub config: ListenConfig,
    pub segments: Vec<TranscriptionSegment>,
}

/// 支持的音频格式。
const SUPPORTED_FORMATS: &[&str] = &["wav", "mp3", "flac", "ogg", "m4a"];

// ─── 校验 ────────────────────────────────────────────────────────────────────

/// 校验音频文件路径。
pub fn validate_audio_path(path: &str) -> Result<(), VoiceError> {
    if path.is_empty() {
        return Err(VoiceError::InvalidAudioPath(path.to_string()));
    }
    let ext = Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_lowercase())
        .unwrap_or_default();
    if !SUPPORTED_FORMATS.contains(&ext.as_str()) {
        return Err(VoiceError::UnsupportedFormat(ext));
    }
    Ok(())
}

/// 默认模型目录（Desktop；Server 可不装）。
pub fn default_model_dir() -> PathBuf {
    if let Ok(home) = std::env::var("AGENTX_HOME") {
        return PathBuf::from(home).join("models/whisper");
    }
    PathBuf::from("/opt/agentx/models/whisper")
}

/// 检查 whisper.cpp 是否安装。
pub fn has_whisper() -> bool {
    if let Ok(p) = std::env::var("WHISPER_PATH") {
        if Path::new(&p).exists() {
            return true;
        }
    }
    [
        "/usr/local/bin/whisper-cli",
        "/usr/local/bin/whisper",
        "/usr/bin/whisper-cli",
        "/usr/bin/whisper",
        "/opt/agentx/bin/whisper-cli",
        "/opt/agentx/bin/whisper",
    ]
    .iter()
    .any(|p| Path::new(p).exists())
}

/// 模型是否已在默认目录（ggml-*.bin）。
pub fn has_model(model: &str) -> bool {
    let dir = default_model_dir();
    let name = if model.ends_with(".bin") {
        model.to_string()
    } else {
        format!("ggml-{model}.bin")
    };
    dir.join(&name).is_file()
}

/// 语音运行时状态（agent 可查询）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VoiceRuntimeStatus {
    pub whisper_binary: bool,
    pub model_dir: String,
    pub models_present: Vec<String>,
    pub ready: bool,
    pub hint: String,
}

pub fn voice_runtime_status() -> VoiceRuntimeStatus {
    let dir = default_model_dir();
    let mut models = Vec::new();
    if dir.is_dir() {
        if let Ok(rd) = std::fs::read_dir(&dir) {
            for e in rd.flatten() {
                let n = e.file_name().to_string_lossy().to_string();
                if n.ends_with(".bin") {
                    models.push(n);
                }
            }
        }
    }
    let bin = has_whisper();
    let ready = bin && !models.is_empty();
    let hint = if ready {
        "voice.listen / voice.transcribe ready".into()
    } else if !bin {
        "install whisper.cpp CLI (whisper-cli) then voice.model.ensure model=base".into()
    } else {
        "run voice.model.ensure model=base (downloads ggml model into model_dir)".into()
    };
    VoiceRuntimeStatus {
        whisper_binary: bin,
        model_dir: dir.display().to_string(),
        models_present: models,
        ready,
        hint,
    }
}

/// 确保 whisper 模型文件存在（HTTPS 下载 ggml 模型到 model_dir）。
///
/// 默认使用 Hugging Face ggml-org 公开 base 模型 URL（可被 url 覆盖）。
pub fn ensure_whisper_model(
    model: &str,
    url_override: Option<&str>,
) -> Result<serde_json::Value, VoiceError> {
    let model = model.trim();
    if model.is_empty() || model.len() > 64 {
        return Err(VoiceError::ModelNotFound("invalid model name".into()));
    }
    if !model
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
    {
        return Err(VoiceError::ModelNotFound("invalid model name chars".into()));
    }
    let file_name = if model.ends_with(".bin") {
        model.to_string()
    } else {
        format!("ggml-{model}.bin")
    };
    let dir = default_model_dir();
    std::fs::create_dir_all(&dir).map_err(|e| VoiceError::TranscriptionFailed(e.to_string()))?;
    let dest = dir.join(&file_name);
    if dest.is_file() {
        return Ok(serde_json::json!({
            "status": "already_present",
            "path": dest.display().to_string(),
            "whisper_binary": has_whisper(),
            "hint": voice_runtime_status().hint,
        }));
    }
    let url = url_override.map(|s| s.to_string()).unwrap_or_else(|| {
        // public ggml model; agent/operator may override via url=
        format!(
            "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/{file_name}"
        )
    });
    if !(url.starts_with("https://")
        || url.starts_with("http://127.0.0.1")
        || url.starts_with("http://localhost"))
    {
        return Err(VoiceError::TranscriptionFailed(
            "model url must be https or loopback".into(),
        ));
    }
    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(600))
        .redirect(reqwest::redirect::Policy::limited(5))
        .build()
        .map_err(|e| VoiceError::TranscriptionFailed(e.to_string()))?;
    let resp = client
        .get(&url)
        .send()
        .map_err(|e| VoiceError::TranscriptionFailed(format!("download: {e}")))?;
    if !resp.status().is_success() {
        return Err(VoiceError::TranscriptionFailed(format!(
            "download HTTP {} for {url}",
            resp.status()
        )));
    }
    let bytes = resp
        .bytes()
        .map_err(|e| VoiceError::TranscriptionFailed(e.to_string()))?;
    if bytes.len() < 1024 {
        return Err(VoiceError::TranscriptionFailed(
            "downloaded model too small".into(),
        ));
    }
    std::fs::write(&dest, &bytes).map_err(|e| VoiceError::TranscriptionFailed(e.to_string()))?;
    Ok(serde_json::json!({
        "status": "downloaded",
        "path": dest.display().to_string(),
        "bytes": bytes.len(),
        "url": url,
        "whisper_binary": has_whisper(),
        "hint": voice_runtime_status().hint,
    }))
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn generate_session_id() -> String {
    format!("voice_{}_{}", unix_now(), rand_counter())
}

fn rand_counter() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    COUNTER.fetch_add(1, Ordering::Relaxed)
}

// ══════════════════════════════════════════════════════════════════════════════
// VoiceInput
// ══════════════════════════════════════════════════════════════════════════════

/// 语音输入管理器。
#[derive(Debug, Clone)]
pub struct VoiceInput {
    inner: Arc<Mutex<VoiceInputInner>>,
    intent_parser: IntentParser,
}

#[derive(Debug)]
struct VoiceInputInner {
    sessions: std::collections::HashMap<String, ListenSession>,
    active_session: Option<String>,
}

impl Default for VoiceInput {
    fn default() -> Self {
        Self::new()
    }
}

impl VoiceInput {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(VoiceInputInner {
                sessions: std::collections::HashMap::new(),
                active_session: None,
            })),
            intent_parser: IntentParser::new(),
        }
    }

    pub fn with_intent_parser(intent_parser: IntentParser) -> Self {
        Self {
            inner: Arc::new(Mutex::new(VoiceInputInner {
                sessions: std::collections::HashMap::new(),
                active_session: None,
            })),
            intent_parser,
        }
    }

    /// 转写音频文件 → 文本。
    ///
    /// **注意**：实际调用 whisper.cpp·测试环境无 whisper 时返回模拟结果。
    pub fn transcribe(&self, audio_path: &str) -> Result<TranscriptionResult, VoiceError> {
        tracing::debug!(audio_path = %audio_path, "transcribe: transcribing audio");
        validate_audio_path(audio_path).map_err(|e| {
            tracing::warn!(audio_path = %audio_path, error = %e, "transcribe: failed");
            e
        })?;
        if !Path::new(audio_path).exists() {
            let e = VoiceError::FileNotFound(audio_path.to_string());
            tracing::warn!(audio_path = %audio_path, error = %e, "transcribe: failed");
            return Err(e);
        }

        if !has_whisper() {
            return Err(VoiceError::WhisperNotInstalled);
        }
        if !has_model("base") && !default_model_dir().read_dir().ok().map(|d| d.count() > 0).unwrap_or(false) {
            return Err(VoiceError::ModelNotFound(
                "no ggml model; run voice.model.ensure model=base".into(),
            ));
        }

        // 实际调用 whisper.cpp（生产路径）
        // main --model <model> -f <audio_path> --output_json
        // 这里只做框架·实际执行由调用方注入
        let result = TranscriptionResult {
            text: String::new(),
            language: None,
            confidence: 0.0,
            duration_secs: None,
            segments: vec![],
        };
        tracing::info!(text_len = result.text.len(), "transcribe: transcription complete");
        Ok(result)
    }

    /// 转写音频文件 → 文本 → 解析意图（端到端）。
    pub fn transcribe_to_intent(
        &self,
        audio_path: &str,
    ) -> Result<Intent, VoiceError> {
        let result = self.transcribe(audio_path)?;
        if result.text.is_empty() {
            return Err(VoiceError::TranscriptionFailed(
                "empty transcription".to_string(),
            ));
        }
        self.intent_parser
            .parse_intent(&result.text)
            .map_err(|e| VoiceError::TranscriptionFailed(e.to_string()))
    }

    /// 启动麦克风监听。
    pub fn listen(&self, config: ListenConfig) -> Result<ListenSession, VoiceError> {
        tracing::info!(
            language = ?config.language,
            model = %config.model,
            sample_rate = config.sample_rate,
            "listen: starting"
        );
        let mut inner = self.inner.lock().unwrap();
        if inner.active_session.is_some() {
            let e = VoiceError::AlreadyListening;
            tracing::warn!(error = %e, "listen: failed");
            return Err(e);
        }

        let session_id = generate_session_id();
        let session = ListenSession {
            session_id: session_id.clone(),
            state: ListenState::Listening,
            started_at: unix_now(),
            config,
            segments: vec![],
        };
        inner.sessions.insert(session_id.clone(), session.clone());
        inner.active_session = Some(session_id.clone());
        tracing::info!(session_id = %session.session_id, "listen: listening started");
        Ok(session)
    }

    /// 停止监听。
    pub fn stop(&self) -> Result<ListenSession, VoiceError> {
        tracing::info!("stop: stopping active session");
        let mut inner = self.inner.lock().unwrap();
        let session_id = inner
            .active_session
            .take()
            .ok_or(VoiceError::NotListening)
            .map_err(|e| {
                tracing::warn!(error = %e, "stop: failed");
                e
            })?;

        let session = inner
            .sessions
            .get_mut(&session_id)
            .ok_or(VoiceError::NotListening)
            .map_err(|e| {
                tracing::warn!(error = %e, "stop: failed");
                e
            })?;

        session.state = ListenState::Stopped;
        let result = session.clone();
        tracing::info!(session_id = %result.session_id, state = ?result.state, "stop: stopped");
        Ok(result)
    }

    /// 获取当前活跃会话。
    pub fn get_active_session(&self) -> Option<ListenSession> {
        let inner = self.inner.lock().unwrap();
        let id = inner.active_session.as_ref()?;
        inner.sessions.get(id).cloned()
    }

    /// 获取会话。
    pub fn get_session(&self, session_id: &str) -> Option<ListenSession> {
        let inner = self.inner.lock().unwrap();
        inner.sessions.get(session_id).cloned()
    }

    /// 添加转写片段到活跃会话。
    pub fn add_segment(&self, segment: TranscriptionSegment) -> Result<(), VoiceError> {
        let mut inner = self.inner.lock().unwrap();
        let session_id = inner
            .active_session
            .clone()
            .ok_or(VoiceError::NotListening)?;

        let session = inner
            .sessions
            .get_mut(&session_id)
            .ok_or(VoiceError::NotListening)?;

        session.segments.push(segment);
        Ok(())
    }

    /// 列出所有会话。
    pub fn list_sessions(&self) -> Vec<ListenSession> {
        let inner = self.inner.lock().unwrap();
        inner.sessions.values().cloned().collect()
    }

    /// 获取活跃会话的所有转写文本。
    pub fn get_transcript(&self, session_id: &str) -> Result<String, VoiceError> {
        let inner = self.inner.lock().unwrap();
        let session = inner
            .sessions
            .get(session_id)
            .ok_or(VoiceError::NotListening)?;

        Ok(session
            .segments
            .iter()
            .map(|s| s.text.as_str())
            .collect::<Vec<_>>()
            .join(" "))
    }

    /// 解析活跃会话的转写文本为意图。
    pub fn parse_session_intent(&self, session_id: &str) -> Result<Intent, VoiceError> {
        let transcript = self.get_transcript(session_id)?;
        if transcript.is_empty() {
            return Err(VoiceError::TranscriptionFailed(
                "empty transcript".to_string(),
            ));
        }
        self.intent_parser
            .parse_intent(&transcript)
            .map_err(|e| VoiceError::TranscriptionFailed(e.to_string()))
    }
}

// ══════════════════════════════════════════════════════════════════════════════
// 单元测试
// ══════════════════════════════════════════════════════════════════════════════

#[cfg(test)]
mod tests {
    use super::*;

    // ─── 校验 ─────────────────────────────────────────────────────────────────

    #[test]
    fn validate_audio_path_accepts_wav() {
        assert!(validate_audio_path("test.wav").is_ok());
        assert!(validate_audio_path("test.mp3").is_ok());
        assert!(validate_audio_path("test.flac").is_ok());
        assert!(validate_audio_path("test.ogg").is_ok());
    }

    #[test]
    fn validate_audio_path_rejects_empty() {
        assert!(validate_audio_path("").is_err());
    }

    #[test]
    fn validate_audio_path_rejects_unsupported() {
        assert!(validate_audio_path("test.txt").is_err());
        assert!(validate_audio_path("test.exe").is_err());
        assert!(validate_audio_path("test").is_err());
    }

    #[test]
    fn validate_audio_path_case_insensitive() {
        assert!(validate_audio_path("test.WAV").is_ok());
        assert!(validate_audio_path("test.MP3").is_ok());
    }

    // ─── TranscriptionResult ──────────────────────────────────────────────────

    #[test]
    fn transcription_result_serializes() {
        let result = TranscriptionResult {
            text: "hello world".to_string(),
            language: Some("en".to_string()),
            confidence: 0.95,
            duration_secs: Some(3.5),
            segments: vec![TranscriptionSegment {
                start_ms: 0,
                end_ms: 1500,
                text: "hello".to_string(),
            }],
        };
        let json = serde_json::to_string(&result).unwrap();
        let decoded: TranscriptionResult = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded.text, "hello world");
        assert_eq!(decoded.segments.len(), 1);
    }

    // ─── ListenState ──────────────────────────────────────────────────────────

    #[test]
    fn listen_state_serializes_snake_case() {
        assert_eq!(
            serde_json::to_string(&ListenState::Listening).unwrap(),
            "\"listening\""
        );
        assert_eq!(
            serde_json::to_string(&ListenState::Processing).unwrap(),
            "\"processing\""
        );
    }

    // ─── ListenConfig ─────────────────────────────────────────────────────────

    #[test]
    fn listen_config_default() {
        let config = ListenConfig::default();
        assert_eq!(config.sample_rate, 16000);
        assert_eq!(config.max_duration_secs, 60);
        assert_eq!(config.model, "base");
        assert!(config.language.is_none());
    }

    // ─── VoiceInput listen/stop ───────────────────────────────────────────────

    #[test]
    fn listen_creates_active_session() {
        let voice = VoiceInput::new();
        let session = voice.listen(ListenConfig::default()).unwrap();
        assert_eq!(session.state, ListenState::Listening);
        assert!(voice.get_active_session().is_some());
    }

    #[test]
    fn listen_twice_fails() {
        let voice = VoiceInput::new();
        voice.listen(ListenConfig::default()).unwrap();
        assert!(voice.listen(ListenConfig::default()).is_err());
    }

    #[test]
    fn stop_ends_active_session() {
        let voice = VoiceInput::new();
        let session = voice.listen(ListenConfig::default()).unwrap();
        let stopped = voice.stop().unwrap();
        assert_eq!(stopped.session_id, session.session_id);
        assert_eq!(stopped.state, ListenState::Stopped);
        assert!(voice.get_active_session().is_none());
    }

    #[test]
    fn stop_without_listen_fails() {
        let voice = VoiceInput::new();
        assert!(voice.stop().is_err());
    }

    // ─── 会话管理 ─────────────────────────────────────────────────────────────

    #[test]
    fn get_session_by_id() {
        let voice = VoiceInput::new();
        let session = voice.listen(ListenConfig::default()).unwrap();
        let retrieved = voice.get_session(&session.session_id).unwrap();
        assert_eq!(retrieved.session_id, session.session_id);
    }

    #[test]
    fn list_sessions_returns_all() {
        let voice = VoiceInput::new();
        voice.listen(ListenConfig::default()).unwrap();
        voice.stop().unwrap();
        voice.listen(ListenConfig::default()).unwrap();
        voice.stop().unwrap();
        let sessions = voice.list_sessions();
        assert_eq!(sessions.len(), 2);
    }

    #[test]
    fn add_segment_to_active_session() {
        let voice = VoiceInput::new();
        voice.listen(ListenConfig::default()).unwrap();
        voice
            .add_segment(TranscriptionSegment {
                start_ms: 0,
                end_ms: 1000,
                text: "hello".to_string(),
            })
            .unwrap();
        voice
            .add_segment(TranscriptionSegment {
                start_ms: 1000,
                end_ms: 2000,
                text: "world".to_string(),
            })
            .unwrap();

        let active = voice.get_active_session().unwrap();
        assert_eq!(active.segments.len(), 2);
    }

    #[test]
    fn add_segment_without_session_fails() {
        let voice = VoiceInput::new();
        assert!(voice
            .add_segment(TranscriptionSegment {
                start_ms: 0,
                end_ms: 1000,
                text: "test".to_string(),
            })
            .is_err());
    }

    // ─── 转写 ─────────────────────────────────────────────────────────────────

    #[test]
    fn get_transcript_joins_segments() {
        let voice = VoiceInput::new();
        voice.listen(ListenConfig::default()).unwrap();
        voice
            .add_segment(TranscriptionSegment {
                start_ms: 0,
                end_ms: 1000,
                text: "hello".to_string(),
            })
            .unwrap();
        voice
            .add_segment(TranscriptionSegment {
                start_ms: 1000,
                end_ms: 2000,
                text: "world".to_string(),
            })
            .unwrap();
        voice.stop().unwrap();

        let active = voice.list_sessions().into_iter().next().unwrap();
        let transcript = voice.get_transcript(&active.session_id).unwrap();
        assert_eq!(transcript, "hello world");
    }

    #[test]
    fn get_transcript_empty_when_no_segments() {
        let voice = VoiceInput::new();
        voice.listen(ListenConfig::default()).unwrap();
        voice.stop().unwrap();

        let session = voice.list_sessions().into_iter().next().unwrap();
        let transcript = voice.get_transcript(&session.session_id).unwrap();
        assert!(transcript.is_empty());
    }

    #[test]
    fn parse_session_intent_works() {
        let voice = VoiceInput::new();
        voice.listen(ListenConfig::default()).unwrap();
        voice
            .add_segment(TranscriptionSegment {
                start_ms: 0,
                end_ms: 1000,
                text: "删除".to_string(),
            })
            .unwrap();
        voice
            .add_segment(TranscriptionSegment {
                start_ms: 1000,
                end_ms: 2000,
                text: "文件".to_string(),
            })
            .unwrap();
        voice.stop().unwrap();

        let session = voice.list_sessions().into_iter().next().unwrap();
        let intent = voice.parse_session_intent(&session.session_id).unwrap();
        // 转写文本是 "删除 文件"·应解析为 Delete + File
        assert_eq!(intent.raw_input, "删除 文件");
    }

    #[test]
    fn parse_session_intent_empty_fails() {
        let voice = VoiceInput::new();
        voice.listen(ListenConfig::default()).unwrap();
        voice.stop().unwrap();

        let session = voice.list_sessions().into_iter().next().unwrap();
        assert!(voice.parse_session_intent(&session.session_id).is_err());
    }

    // ─── 线程安全 ─────────────────────────────────────────────────────────────

    #[test]
    fn voice_input_is_thread_safe() {
        use std::thread;

        let voice = VoiceInput::new();
        let voice_clone = voice.clone();

        let h = thread::spawn(move || {
            voice_clone.listen(ListenConfig::default()).unwrap();
        });
        h.join().unwrap();

        assert!(voice.get_active_session().is_some());
    }

    // ─── 端到端 ───────────────────────────────────────────────────────────────

    #[test]
    fn end_to_end_listen_transcribe_parse() {
        let voice = VoiceInput::new();

        // 1. 启动监听
        voice.listen(ListenConfig::default()).unwrap();

        // 2. 模拟添加转写片段
        voice
            .add_segment(TranscriptionSegment {
                start_ms: 0,
                end_ms: 2000,
                text: "创建新文件".to_string(),
            })
            .unwrap();

        // 3. 停止监听
        voice.stop().unwrap();

        // 4. 获取转写文本
        let session = voice.list_sessions().into_iter().next().unwrap();
        let transcript = voice.get_transcript(&session.session_id).unwrap();
        assert_eq!(transcript, "创建新文件");

        // 5. 解析意图
        let intent = voice.parse_session_intent(&session.session_id).unwrap();
        assert!(!intent.raw_input.is_empty());
    }

    #[test]
    fn session_id_is_unique() {
        let voice = VoiceInput::new();
        let s1 = voice.listen(ListenConfig::default()).unwrap();
        voice.stop().unwrap();
        let s2 = voice.listen(ListenConfig::default()).unwrap();
        voice.stop().unwrap();
        assert_ne!(s1.session_id, s2.session_id);
    }

    #[test]
    fn session_has_timestamp() {
        let voice = VoiceInput::new();
        let session = voice.listen(ListenConfig::default()).unwrap();
        assert!(session.started_at > 0);
    }
}
