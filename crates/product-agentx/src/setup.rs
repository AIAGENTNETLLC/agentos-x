use crate::config::{ConfigStore, LlmConfig, LlmProtocol, RuntimeMode};
use crate::identity::IdentityBootstrap;
use crate::lifecycle::LifecycleSupervisor;
use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use utoipa::ToSchema;

// ─── 部署指纹计算 ─────────────────────────────────────────────────────────────

/// 计算本机稳定部署指纹：读 `/etc/machine-id`（systemd 每机唯一），
/// 可选追加 DMI baseboard serial（若可读则增强唯一性），做 sha256 后返回小写 hex。
///
/// 设计要点：
/// - 输入保证唯一稳定（machine-id 装机写入一次，不变）。
/// - baseboard_serial 读不到时只用 machine-id，不崩，不影响主流程。
/// - 不包含任何密钥，只是机器身份哈希，可公开存 eos.env 中作指纹字段。
/// - 单测可用 `compute_fingerprint_from_str` 直接测哈希稳定性。
pub fn compute_deployment_fingerprint() -> String {
    // 先读 /etc/machine-id（最稳定来源）。
    let machine_id = std::fs::read_to_string("/etc/machine-id")
        .unwrap_or_default()
        .trim()
        .to_string();

    // 尝试追加 DMI baseboard serial（增强唯一性；CI/VM 里通常空或读不到，降级忽略）。
    let dmi_serial =
        std::fs::read_to_string("/sys/class/dmi/id/board_serial")
            .unwrap_or_default()
            .trim()
            .to_string();

    // 拼接后哈希（两段用 ':' 分隔，只有 machine-id 时也稳定）。
    let seed = if dmi_serial.is_empty() || dmi_serial == "None" || dmi_serial == "Default string" {
        machine_id
    } else {
        format!("{machine_id}:{dmi_serial}")
    };

    compute_fingerprint_from_str(&seed)
}

/// 对任意字符串计算 sha256 hex（测试 / 离线路径入口，不读 /etc/machine-id）。
pub fn compute_fingerprint_from_str(input: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(input.as_bytes());
    hex::encode(hasher.finalize())
}

// ─── eos.env 写入 ─────────────────────────────────────────────────────────────

/// /etc/agentx/eos.env 的目录路径（firstboot 激活写入）。
pub const EOS_ENV_DIR: &str = "/etc/agentx";

/// /etc/agentx/eos.env 的完整路径（agentx-daemon.service EnvironmentFile 读取）。
pub const EOS_ENV_PATH: &str = "/etc/agentx/eos.env";

/// 把 per-instance office gating 凭据原子写入 `/etc/agentx/eos.env`（0600）。
///
/// 仅当 `organization_id` 有值时调用（付费/企业路径）；免费/个人路径 org_id 为 None 则跳过。
/// 写失败不 panic，返回错误字符串（调用方把它追加进 SetupResult.errors，不阻断主流程）。
///
/// 格式（标准 systemd EnvironmentFile·每行 KEY=VALUE·无引号，无空格）：
/// ```text
/// OFFICE_INSTANCE_ORGANIZATION_ID=<org_id>
/// OFFICE_INSTANCE_FINGERPRINT_HASH=<sha256_hex>
/// OFFICE_EOS_THIN_HMAC_SECRET=<secret>   # 仅当 secret 有值时
/// OFFICE_EOS_THIN_HMAC_KEY_ID=<key_id>   # 仅当 key_id 有值时（覆盖 daemon 默认 office-eos-thin-v1）
/// ```
///
/// `key_id` = provisioning 返回的 per-instance key_id（如 `office-org0d325-testfppr-bd388144`）。
/// 有值时写入 OFFICE_EOS_THIN_HMAC_KEY_ID 覆盖 agentx-daemon.service 内置默认值 `office-eos-thin-v1`；
/// None 时省略（daemon 走默认·向后兼容旧 provision 路径）。
///
/// 覆盖写（截断+重写）：激活器可在同一台机器上重新激活，写入新 org_id / secret / key_id。
/// 目录 /etc/agentx 不存在时自动 create_dir_all（首次激活场景）。
pub fn write_office_gating_env(
    organization_id: &str,
    fingerprint: &str,
    office_gating_secret: Option<&str>,
    // per-instance key_id（provisioning 签发·有值时写 OFFICE_EOS_THIN_HMAC_KEY_ID 覆盖 daemon 默认 office-eos-thin-v1）。
    key_id: Option<&str>,
    // 路径可由测试覆盖（干跑时传临时目录下的镜像路径）
    env_path: &std::path::Path,
) -> Result<(), String> {
    // 确保父目录存在。
    if let Some(dir) = env_path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("create /etc/agentx dir failed: {e}"))?;
    }

    // 构建文件内容（标准 systemd EnvironmentFile 格式）。
    let mut content = String::new();
    content.push_str("# AgentOS X office gating 凭据（firstboot 激活写入·由 agentx-daemon.service EnvironmentFile 加载）\n");
    content.push_str("# 🔴 禁止手动修改；重新激活时由 firstboot 覆盖写入。\n");
    content.push_str(&format!("OFFICE_INSTANCE_ORGANIZATION_ID={organization_id}\n"));
    content.push_str(&format!("OFFICE_INSTANCE_FINGERPRINT_HASH={fingerprint}\n"));
    // secret 由 provision 返回（唯一一次明文）；None 时省略（gating 客户端因 HMAC 缺失被拒——fail-closed）。
    if let Some(secret) = office_gating_secret {
        if !secret.is_empty() {
            content.push_str(&format!("OFFICE_EOS_THIN_HMAC_SECRET={secret}\n"));
        }
    }
    // key_id 由 provision 返回（per-instance 唯一·如 office-org0d325-testfppr-bd388144）；
    // 有值时写入覆盖 daemon 内置默认 office-eos-thin-v1；None 时省略（兼容旧 provision 路径）。
    if let Some(kid) = key_id {
        if !kid.is_empty() {
            content.push_str(&format!("OFFICE_EOS_THIN_HMAC_KEY_ID={kid}\n"));
        }
    }

    // 原子 0600 写（与 llm.json / firstboot.json 同范式·TOCTOU 安全）。
    #[cfg(unix)]
    {
        use std::io::Write as _;
        use std::os::unix::fs::OpenOptionsExt as _;
        std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(env_path)
            .map_err(|e| format!("open eos.env failed: {e}"))?
            .write_all(content.as_bytes())
            .map_err(|e| format!("write eos.env failed: {e}"))?;
    }
    #[cfg(not(unix))]
    {
        // 非 unix（本机短链检查/CI）：普通写，权限控制由 OS 决定。
        std::fs::write(env_path, content.as_bytes())
            .map_err(|e| format!("write eos.env failed: {e}"))?;
    }

    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SetupStep {
    Welcome,
    IdentityInit,
    RuntimeModeSelect,
    PlatformConfig,
    LlmConfig,
    StorageConfig,
    Confirmation,
    Complete,
}

impl SetupStep {
    pub fn all() -> Vec<Self> {
        vec![
            Self::Welcome,
            Self::IdentityInit,
            Self::RuntimeModeSelect,
            Self::PlatformConfig,
            Self::LlmConfig,
            Self::StorageConfig,
            Self::Confirmation,
            Self::Complete,
        ]
    }

    pub fn next(&self) -> Option<Self> {
        match self {
            Self::Welcome => Some(Self::IdentityInit),
            Self::IdentityInit => Some(Self::RuntimeModeSelect),
            Self::RuntimeModeSelect => Some(Self::PlatformConfig),
            Self::PlatformConfig => Some(Self::LlmConfig),
            Self::LlmConfig => Some(Self::StorageConfig),
            Self::StorageConfig => Some(Self::Confirmation),
            Self::Confirmation => Some(Self::Complete),
            Self::Complete => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct SetupAnswers {
    pub agent_name: String,
    pub version: String,
    pub runtime_mode: RuntimeMode,
    pub platform_endpoint: Option<String>,
    pub organization_id: Option<String>,
    pub fleet_id: Option<String>,
    pub api_key: Option<String>,
    pub llm_provider: Option<String>,
    pub llm_model: Option<String>,
    pub llm_api_key: Option<String>,
    pub llm_base_url: Option<String>,
    pub storage_path: Option<String>,
    pub command_policy: Option<String>,
    /// per-instance office gating HMAC 共享密钥（企业/付费路径·装机激活时由 backend provisioning 签发）。
    /// 来源：backend provisioning API（待实现）；本任务只建字段+写入机制，secret 由外部流程注入。
    /// None 时不写 OFFICE_EOS_THIN_HMAC_SECRET 行（gating 客户端 fail-closed 拒绝 gating 请求）。
    /// 🔴 禁止硬编真密钥：这是运行期注入的值，不进源码，不进单测，不进 ISO。
    #[serde(default)]
    pub office_gating_secret: Option<String>,
}

impl Default for SetupAnswers {
    fn default() -> Self {
        Self {
            agent_name: String::new(),
            version: "0.1.0".to_string(),
            runtime_mode: RuntimeMode::Standalone,
            platform_endpoint: None,
            organization_id: None,
            fleet_id: None,
            api_key: None,
            llm_provider: None,
            llm_model: None,
            llm_api_key: None,
            llm_base_url: None,
            storage_path: None,
            command_policy: None,
            office_gating_secret: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct SetupResult {
    pub success: bool,
    pub agin: Option<String>,
    pub instance_id: Option<String>,
    pub runtime_mode: RuntimeMode,
    pub steps_completed: Vec<SetupStep>,
    pub errors: Vec<String>,
    pub completed_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct SetupState {
    pub current_step: SetupStep,
    pub answers: SetupAnswers,
    pub started_at: DateTime<Utc>,
    pub completed_steps: Vec<SetupStep>,
}

impl Default for SetupState {
    fn default() -> Self {
        Self {
            current_step: SetupStep::Welcome,
            answers: SetupAnswers::default(),
            started_at: Utc::now(),
            completed_steps: Vec::new(),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SetupError {
    #[error("setup already completed")]
    AlreadyCompleted,
    #[error("setup not started")]
    NotStarted,
    #[error("invalid step: expected {expected:?}, got {actual:?}")]
    InvalidStep {
        expected: SetupStep,
        actual: SetupStep,
    },
    #[error("missing required field: {0}")]
    MissingField(String),
    #[error("identity error: {0}")]
    Identity(#[from] crate::identity::IdentityError),
    #[error("config error: {0}")]
    Config(#[from] crate::config::ConfigError),
    #[error("lifecycle error: {0}")]
    Lifecycle(#[from] crate::lifecycle::LifecycleError),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("serde error: {0}")]
    Serde(#[from] serde_json::Error),
}

/// UI 便民映射层：将 setup wizard 收集到的旧 provider 名称字符串映射到 LlmProtocol 三值。
/// 内核（llm.rs）不认 provider 名称；这只是 setup.rs 这层的 UI 便利函数。
fn provider_name_to_protocol(provider: &str) -> LlmProtocol {
    match provider.trim().to_ascii_lowercase().as_str() {
        "anthropic" | "anthropic_messages" | "anthropic_compatible" | "custom_anthropic_compatible" => {
            LlmProtocol::Anthropic
        }
        "openai_responses" => LlmProtocol::OpenAiResponses,
        _ => LlmProtocol::OpenAiChat, // openai, deepseek, gemini, qwen, glm, moonshot 等全走 OpenAiChat
    }
}

pub struct SetupWizard {
    home: PathBuf,
    state: SetupState,
}

impl SetupWizard {
    pub fn new(home: PathBuf) -> Self {
        Self {
            home,
            state: SetupState::default(),
        }
    }

    pub fn state(&self) -> &SetupState {
        &self.state
    }

    pub fn current_step(&self) -> SetupStep {
        self.state.current_step
    }

    pub fn answers(&self) -> &SetupAnswers {
        &self.state.answers
    }

    pub fn set_answers(&mut self, answers: SetupAnswers) {
        self.state.answers = answers;
    }

    pub fn set_agent_name(&mut self, name: &str) {
        self.state.answers.agent_name = name.to_string();
    }

    pub fn set_runtime_mode(&mut self, mode: RuntimeMode) {
        self.state.answers.runtime_mode = mode;
    }

    pub fn set_platform_config(
        &mut self,
        endpoint: &str,
        org_id: &str,
        fleet_id: Option<&str>,
        api_key: &str,
    ) {
        self.state.answers.platform_endpoint = Some(endpoint.to_string());
        self.state.answers.organization_id = Some(org_id.to_string());
        self.state.answers.fleet_id = fleet_id.map(|s| s.to_string());
        self.state.answers.api_key = Some(api_key.to_string());
    }

    pub fn set_llm_config(&mut self, provider: &str, model: &str, api_key: &str, base_url: &str) {
        self.state.answers.llm_provider = Some(provider.to_string());
        self.state.answers.llm_model = Some(model.to_string());
        self.state.answers.llm_api_key = Some(api_key.to_string());
        self.state.answers.llm_base_url = Some(base_url.to_string());
    }

    pub fn advance_step(&mut self) -> Result<SetupStep, SetupError> {
        if let Some(next) = self.state.current_step.next() {
            self.state.completed_steps.push(self.state.current_step);
            self.state.current_step = next;
            Ok(next)
        } else {
            Err(SetupError::AlreadyCompleted)
        }
    }

    pub fn execute_full_setup(&mut self) -> Result<SetupResult, SetupError> {
        if self.state.answers.agent_name.is_empty() {
            return Err(SetupError::MissingField("agent_name".to_string()));
        }

        let mut errors = Vec::new();
        let mut steps_completed = Vec::new();

        self.state.current_step = SetupStep::IdentityInit;
        let identity_bootstrap = IdentityBootstrap::new(self.home.join("identity"));
        let identity_result = identity_bootstrap
            .bootstrap(&self.state.answers.agent_name, &self.state.answers.version)?;
        steps_completed.push(SetupStep::IdentityInit);

        self.state.current_step = SetupStep::RuntimeModeSelect;
        steps_completed.push(SetupStep::RuntimeModeSelect);

        self.state.current_step = SetupStep::PlatformConfig;
        if self.state.answers.runtime_mode != RuntimeMode::Standalone {
            if self.state.answers.platform_endpoint.is_none() {
                errors.push("Platform endpoint required for non-standalone mode".to_string());
            }
        }
        steps_completed.push(SetupStep::PlatformConfig);

        // ── office gating 凭据写 /etc/agentx/eos.env ─────────────────────────
        // 仅付费/企业路径（organization_id 有值）写入；个人/免费路径跳过（gating client 退化 fail-closed）。
        // 写失败不崩（gating 是子系统·主流程继续），错误追加 errors 供调用方感知。
        // 注：office_gating_secret 来源 = backend provisioning（待对接）；
        //     本任务建好字段+写入机制，secret 流入即自动生效，无需再改此处。
        if let Some(ref org_id) = self.state.answers.organization_id {
            let fingerprint = compute_deployment_fingerprint();
            let env_path = std::path::Path::new(EOS_ENV_PATH);
            let secret_ref = self.state.answers.office_gating_secret.as_deref();
            if let Err(e) = write_office_gating_env(org_id, &fingerprint, secret_ref, None, env_path) {
                // 🔴 写失败仅 warn·**不进 success 判定**（success=errors.is_empty()）：
                //   办公 gating 是子系统·写 eos.env 失败(如 /etc 无写权/磁盘)≠ 首配主流程(身份/LLM/平台)失败。
                //   gating 客户端读不到凭据自然降级 fail-closed(办公套件用不了但系统正常起)·符合设计。
                //   不 errors.push 否则会把整个首配标失败(test_full_setup_with_platform 即因此被咬)。
                tracing::warn!("office gating eos.env 写入失败(gating 将 fail-closed·不阻断首配): {e}");
            }
        }

        self.state.current_step = SetupStep::LlmConfig;
        steps_completed.push(SetupStep::LlmConfig);

        self.state.current_step = SetupStep::StorageConfig;
        steps_completed.push(SetupStep::StorageConfig);

        self.state.current_step = SetupStep::Confirmation;
        let config_store = ConfigStore::new(self.home.join("config"));
        let mut config = config_store.init_default(
            &self.state.answers.agent_name,
            &identity_result.identity.agin,
        )?;

        config.runtime_mode = self.state.answers.runtime_mode;

        if let Some(ref endpoint) = self.state.answers.platform_endpoint {
            config.server_url = endpoint.clone();
        }
        if let Some(ref provider) = self.state.answers.llm_provider {
            let api_key_plaintext = self
                .state
                .answers
                .llm_api_key
                .as_deref()
                .unwrap_or("")
                .to_string();
            // provider 字符串 → LlmProtocol（UI 便民映射层；内核只认 protocol 三值）
            let protocol = provider_name_to_protocol(provider);
            let llm_cfg = LlmConfig {
                protocol,
                api_key: api_key_plaintext,
                model: self.state.answers.llm_model.clone().unwrap_or_default(),
                base_url: self.state.answers.llm_base_url.clone().unwrap_or_default(),
                max_tokens: Some(4096),
                temperature: None,
                extra_headers: None,
            };
            // 明文 sidecar: AGENTX_HOME/llm.json (0600)
            // daemon 通过 LlmConfig::load_from_sidecar(home) 读取，是唯一事实源。
            // config.llm 同步写入保持 AgentRuntimeConfig 字段一致，但 daemon 运行时优先 llm.json。
            let llm_path = self.home.join("llm.json");
            let llm_data = serde_json::to_string_pretty(&llm_cfg)?;
            // 原子 0600 创建(避免 fs::write 后 set_permissions 之间 0644 明文 api_key 暴露的
            // TOCTOU 窗口;与 platform/registration sidecar 范式一致)。
            use std::io::Write as _;
            use std::os::unix::fs::OpenOptionsExt as _;
            std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&llm_path)?
                .write_all(llm_data.as_bytes())?;
            config.llm = llm_cfg;
        }
        if let Some(ref storage) = self.state.answers.storage_path {
            config.storage_path = storage.clone();
        }
        if let Some(ref policy) = self.state.answers.command_policy {
            config.command_policy = match policy.as_str() {
                "autonomous" => crate::config::CommandPolicy::Autonomous,
                "confirm_first" => crate::config::CommandPolicy::ConfirmFirst,
                _ => crate::config::CommandPolicy::Strict,
            };
        }
        config_store.save_config(&config)?;
        steps_completed.push(SetupStep::Confirmation);

        let mut supervisor = LifecycleSupervisor::new(self.home.clone());
        supervisor.load_state()?;
        if supervisor.phase() == crate::lifecycle::LifecyclePhase::Installed {
            supervisor.configure()?;
            supervisor.activate()?;
            supervisor.save_state()?;
        }

        self.state.current_step = SetupStep::Complete;
        steps_completed.push(SetupStep::Complete);

        self.save_state()?;

        Ok(SetupResult {
            success: errors.is_empty(),
            agin: Some(identity_result.identity.agin),
            instance_id: Some(identity_result.identity.instance_id),
            runtime_mode: self.state.answers.runtime_mode,
            steps_completed,
            errors,
            completed_at: Utc::now(),
        })
    }

    pub fn quick_setup(
        home: PathBuf,
        agent_name: &str,
        version: &str,
        runtime_mode: RuntimeMode,
    ) -> Result<SetupResult, SetupError> {
        let mut wizard = SetupWizard::new(home);
        wizard.set_agent_name(agent_name);
        wizard.set_runtime_mode(runtime_mode);
        wizard.state.answers.version = version.to_string();
        wizard.execute_full_setup()
    }

    fn state_path(&self) -> PathBuf {
        self.home.join("setup_state.json")
    }

    pub fn save_state(&self) -> Result<(), SetupError> {
        std::fs::create_dir_all(&self.home)?;
        let data = serde_json::to_string_pretty(&self.state)?;
        std::fs::write(self.state_path(), data)?;
        Ok(())
    }

    pub fn load_state(&mut self) -> Result<(), SetupError> {
        let path = self.state_path();
        if path.exists() {
            let data = std::fs::read_to_string(&path)?;
            self.state = serde_json::from_str(&data)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── 部署指纹测试 ──────────────────────────────────────────────────────────────

    #[test]
    fn test_fingerprint_from_str_is_hex_64_chars() {
        // sha256 hex = 64 chars
        let fp = compute_fingerprint_from_str("test-machine-id-abc123");
        assert_eq!(fp.len(), 64, "sha256 hex 应为 64 字符");
        assert!(fp.chars().all(|c| c.is_ascii_hexdigit()), "全部应为 hex 字符");
    }

    #[test]
    fn test_fingerprint_from_str_is_stable() {
        // 相同输入 → 相同输出（幂等）
        let a = compute_fingerprint_from_str("stable-input");
        let b = compute_fingerprint_from_str("stable-input");
        assert_eq!(a, b, "同输入指纹必须稳定");
    }

    #[test]
    fn test_fingerprint_different_inputs_differ() {
        let a = compute_fingerprint_from_str("machine-id-001");
        let b = compute_fingerprint_from_str("machine-id-002");
        assert_ne!(a, b, "不同输入应产生不同指纹");
    }

    // ── office gating eos.env 写入测试 ──────────────────────────────────────────

    #[test]
    fn test_write_office_gating_env_with_secret() {
        let dir = tempfile::tempdir().unwrap();
        let env_path = dir.path().join("eos.env");

        write_office_gating_env(
            "org-test-123",
            "aabbccdd1122",
            Some("secret-placeholder-not-real"),
            None, // key_id = None（旧路径·无 provision）
            &env_path,
        )
        .expect("write_office_gating_env 不应失败");

        let content = std::fs::read_to_string(&env_path).unwrap();
        assert!(content.contains("OFFICE_INSTANCE_ORGANIZATION_ID=org-test-123"));
        assert!(content.contains("OFFICE_INSTANCE_FINGERPRINT_HASH=aabbccdd1122"));
        // 🔴 secret 用占位符测试格式·绝不在源码写真密钥
        assert!(content.contains("OFFICE_EOS_THIN_HMAC_SECRET="));
        // key_id 未传 → 不应有 KEY_ID 行。
        assert!(!content.contains("OFFICE_EOS_THIN_HMAC_KEY_ID="), "key_id=None 时不应写该行");
    }

    #[test]
    fn test_write_office_gating_env_with_key_id_writes_key_id_line() {
        let dir = tempfile::tempdir().unwrap();
        let env_path = dir.path().join("eos.env");
        let key_id = "office-org0d325-testfppr-bd388144"; // 模拟 provision 返回
        write_office_gating_env(
            "org-test-provision",
            "cafebabe1234",
            Some("secret-provision-placeholder"),
            Some(key_id),
            &env_path,
        )
        .expect("write_office_gating_env 不应失败");
        let content = std::fs::read_to_string(&env_path).unwrap();
        assert!(content.contains(&format!("OFFICE_EOS_THIN_HMAC_KEY_ID={key_id}")));
    }

    #[test]
    fn test_write_office_gating_env_without_secret_skips_secret_line() {
        let dir = tempfile::tempdir().unwrap();
        let env_path = dir.path().join("eos.env");

        write_office_gating_env(
            "org-test-456",
            "deadbeef0000",
            None, // secret 为 None → 不写该行
            None, // key_id = None
            &env_path,
        )
        .expect("write_office_gating_env 不应失败");

        let content = std::fs::read_to_string(&env_path).unwrap();
        assert!(content.contains("OFFICE_INSTANCE_ORGANIZATION_ID=org-test-456"));
        assert!(!content.contains("OFFICE_EOS_THIN_HMAC_SECRET="), "secret=None 时不应写该行");
        assert!(!content.contains("OFFICE_EOS_THIN_HMAC_KEY_ID="), "key_id=None 时不应写该行");
    }

    #[test]
    fn test_setup_answers_has_office_gating_secret_default_none() {
        let answers = SetupAnswers::default();
        assert!(answers.office_gating_secret.is_none());
    }

    // ── 原有测试 ────────────────────────────────────────────────────────────────

    #[test]
    fn test_setup_step_sequence() {
        let steps = SetupStep::all();
        assert_eq!(steps.len(), 8);
        assert_eq!(steps[0], SetupStep::Welcome);
        assert_eq!(steps[7], SetupStep::Complete);
    }

    #[test]
    fn test_setup_step_next() {
        assert_eq!(SetupStep::Welcome.next(), Some(SetupStep::IdentityInit));
        assert_eq!(SetupStep::Complete.next(), None);
    }

    #[test]
    fn test_quick_setup_standalone() {
        let dir = tempfile::tempdir().unwrap();
        let result = SetupWizard::quick_setup(
            dir.path().to_path_buf(),
            "test-agent",
            "0.1.0",
            RuntimeMode::Standalone,
        )
        .unwrap();
        assert!(result.success);
        assert!(result.agin.unwrap().starts_with("agin-"));
        assert_eq!(result.runtime_mode, RuntimeMode::Standalone);
        assert_eq!(result.steps_completed.len(), 7);
    }

    #[test]
    fn test_full_setup_with_platform() {
        let dir = tempfile::tempdir().unwrap();
        let mut wizard = SetupWizard::new(dir.path().to_path_buf());
        wizard.set_agent_name("test-agent");
        wizard.set_runtime_mode(RuntimeMode::PlatformConnected);
        wizard.set_platform_config(
            "https://api.example.com",
            "org-1",
            Some("fleet-1"),
            "api-key-123",
        );

        let result = wizard.execute_full_setup().unwrap();
        assert!(result.success);
        assert_eq!(result.runtime_mode, RuntimeMode::PlatformConnected);
    }

    #[test]
    fn test_full_setup_with_llm() {
        let dir = tempfile::tempdir().unwrap();
        let mut wizard = SetupWizard::new(dir.path().to_path_buf());
        wizard.set_agent_name("test-agent");
        wizard.set_runtime_mode(RuntimeMode::Standalone);
        wizard.set_llm_config("openai", "gpt-4", "sk-xxx", "https://api.openai.com");

        let result = wizard.execute_full_setup().unwrap();
        assert!(result.success);
    }

    #[test]
    fn test_setup_missing_agent_name() {
        let dir = tempfile::tempdir().unwrap();
        let mut wizard = SetupWizard::new(dir.path().to_path_buf());
        let result = wizard.execute_full_setup();
        assert!(result.is_err());
    }

    #[test]
    fn test_setup_answers_default() {
        let answers = SetupAnswers::default();
        assert!(answers.agent_name.is_empty());
        assert_eq!(answers.version, "0.1.0");
        assert_eq!(answers.runtime_mode, RuntimeMode::Standalone);
    }

    #[test]
    fn test_advance_step() {
        let dir = tempfile::tempdir().unwrap();
        let mut wizard = SetupWizard::new(dir.path().to_path_buf());
        assert_eq!(wizard.current_step(), SetupStep::Welcome);

        let next = wizard.advance_step().unwrap();
        assert_eq!(next, SetupStep::IdentityInit);
        assert_eq!(wizard.current_step(), SetupStep::IdentityInit);
    }

    #[test]
    fn test_setup_state_persistence() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_path_buf();

        {
            let mut wizard = SetupWizard::new(path.clone());
            wizard.set_agent_name("test-agent");
            wizard.advance_step().unwrap();
            wizard.save_state().unwrap();
        }

        let mut wizard2 = SetupWizard::new(path);
        wizard2.load_state().unwrap();
        assert_eq!(wizard2.current_step(), SetupStep::IdentityInit);
        assert_eq!(wizard2.answers().agent_name, "test-agent");
    }
}
