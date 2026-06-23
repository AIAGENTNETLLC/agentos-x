mod oauth;

use clap::{Parser, Subcommand};
use product_agentx::{
    config::{ConfigStore, EntitlementConfig, EntitlementSubject, LlmRoutingSidecarExt},
    delivery::{
        DeliveryManager, ECOMMDeliveryConfig, EnterpriseOSDeliveryConfig, IMDeliveryConfig,
        LocalDeliveryHandoffReceipt,
    },
    delivery_loop::LocalDeliveryLoop,
    evidence::{
        AcceptanceGateStatus, AcceptanceReport, AuditTrailEntry, CommercialDeliveryEvidenceStatus,
        CommercialDeliveryReport, CommercialDeliveryTier, DeliveryEvidence, EvidenceStore,
        EvidenceType, FourProductDeliveryEvidenceStatus, FourProductDeliveryReport,
    },
    identity::IdentityBootstrap,
    install::InstallPipeline,
    lifecycle::{LifecyclePhase, LifecycleSupervisor},
    manifest::HostGuardianPackageManifest,
    platform::{PlatformClient, TaskAckStatus},
    registration::{AgentRole, RegistrationFlow, RuntimeConnectMode},
    runtime::{RestartPolicy, RuntimeShell},
    setup::SetupWizard,
    system::{ServiceConfig, ServiceScope, SystemIntegration},
    upgrade::UpgradeExecutor,
};
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "agentx")]
#[command(about = "AGENT X - Agent Terminal Delivery Product")]
#[command(version = env!("CARGO_PKG_VERSION"))]
struct Cli {
    #[command(subcommand)]
    command: Commands,

    // global=true：允许 `--home` 出现在子命令之后（OS 镜像 service ExecStart 形态
    // `agentx gui --home /opt/agentx --mode auto` 需要；不加 global 时 clap 只接受
    // 子命令之前的 `agentx --home X gui ...`）。env=AGENTX_HOME 兜底（service 已设环境变量）。
    #[arg(long, env = "AGENTX_HOME", default_value = "~/.agentx", global = true)]
    home: String,
}

#[derive(Subcommand)]
enum Commands {
    Install {
        #[arg(long)]
        name: String,
        #[arg(long, default_value = "0.1.0")]
        version: String,
    },
    Setup {
        #[arg(long)]
        name: Option<String>,
    },
    Start {
        #[arg(long, default_value = "on_failure")]
        restart_policy: String,
    },
    Stop,
    Restart,
    /// 作为 PID1 运行（模型 B·OS 镜像 entrypoint）：boot 整机服务 + 监督 + 收割孤儿 + 优雅关停。
    RunInit {
        #[arg(long, default_value = "/etc/agentx/system.json")]
        manifest: std::path::PathBuf,
    },
    /// 拉起图形桌面 shell（模型 B·DRM/KMS 全屏 GUI）。
    ///
    /// `--mode auto`      = installed 系统入口：探测 <home>/firstboot.json，
    ///                      无→firstboot（首启配完切对话）、有→conversation（直接对话）。
    ///                      installed 系统的 agentx-gui.service 用此模式，单一常驻入口。
    /// `--mode installer` = live ISO 启动后的装机引导（选盘→确认→写盘→重启）；
    /// `--mode firstboot` = 首次开机配置三步表单；
    /// `--mode shell`     = agent 对话主入口。
    /// 默认 installer（live ISO system.json 不显式传 --mode 即进装机器）。
    /// `--manifest` 仅 system.json 兼容占位（installer 当前不读），保留向后兼容。
    Gui {
        #[arg(long, default_value = "installer")]
        mode: String,
        #[arg(long, default_value = "/etc/agentx/system.json")]
        manifest: std::path::PathBuf,
        /// dry-run：装盘只打印命令不真写盘 + Complete 步不真重启（等价 AGENTX_INSTALL_DRY_RUN=1）。
        #[arg(long)]
        dry_run: bool,
    },
    Status,
    Doctor,
    Config {
        #[command(subcommand)]
        action: ConfigAction,
    },
    Register {
        #[arg(long)]
        organization_id: Option<String>,
        #[arg(long)]
        fleet_id: Option<String>,
        #[arg(long)]
        endpoint: Option<String>,
        #[arg(long)]
        credential_ref: Option<String>,
        #[arg(long, default_value = "standalone")]
        mode: String,
    },
    Upgrade {
        #[arg(long)]
        to_version: String,
    },
    Rollback,
    Version,
    Evidence {
        #[command(subcommand)]
        action: EvidenceAction,
    },
    Platform {
        #[command(subcommand)]
        action: PlatformAction,
    },
    System {
        #[command(subcommand)]
        action: SystemAction,
    },
    Delivery {
        #[command(subcommand)]
        action: DeliveryAction,
    },
    Wizard,
    Watchdog {
        #[command(subcommand)]
        action: WatchdogAction,
    },
    Conflict {
        #[command(subcommand)]
        action: ConflictAction,
    },
    Network,
    /// T4 网关策略落内核：把基础 nftables 防火墙（default-deny inbound + established/related
    /// + loopback + outbound accept + 声明放行）下到内核（开机由 agentx-firewall.service 调用）。
    Firewall {
        #[command(subcommand)]
        action: FirewallAction,
    },
    Package {
        #[arg(long)]
        product_name: String,
        #[arg(long)]
        version: String,
        #[arg(long)]
        release_name: Option<String>,
        #[arg(long)]
        source_dir: String,
        #[arg(long, default_value = "standard")]
        tier: String,
    },
    HostGuardianManifest {
        #[arg(long, default_value = "agent_x")]
        product_name: String,
        #[arg(long)]
        artifact_path: String,
        #[arg(long, default_value = "systemd")]
        service_manager: String,
        #[arg(long, default_value = "agentx-guardian.service")]
        service_name: String,
    },
    Sync {
        #[arg(long, default_value = "bidirectional")]
        direction: String,
        #[arg(long)]
        peer: String,
    },
    Comm {
        #[command(subcommand)]
        action: CommAction,
    },
    Memory {
        #[command(subcommand)]
        action: MemoryAction,
    },
    Skill {
        #[command(subcommand)]
        action: SkillAction,
    },
    Capability {
        #[command(subcommand)]
        action: CapabilityAction,
    },
    Llm {
        #[command(subcommand)]
        action: LlmAction,
    },
    ContainerEntrypoint {
        #[arg(long, env = "AX_GATEWAY_URL")]
        endpoint: Option<String>,
        #[arg(long, env = "AX_ORG_ID")]
        organization_id: Option<String>,
        #[arg(long, env = "AX_ORG_STATUS")]
        fleet_id: Option<String>,
        #[arg(long, env = "AGENTX_NAME", default_value = "agentx-runner")]
        name: String,
        #[arg(long, env = "AGENTX_VERSION", default_value = "0.1.0")]
        version: String,
        #[arg(long, default_value = "on_failure")]
        restart_policy: String,
        #[arg(long)]
        no_daemon: bool,
    },
    Cmd {
        #[command(subcommand)]
        action: CmdAction,
    },
    Rollout {
        #[command(subcommand)]
        action: RolloutAction,
    },
    #[command(hide = true)]
    RunDaemon {
        #[arg(long, default_value = "on_failure")]
        restart_policy: String,
    },
    /// Bootstrap from AX_ACTIVATION_TOKEN env vars and start the foreground
    /// daemon. This is the entry point invoked by the systemd unit installed
    /// by the install script. It also works when credentials are already cached
    /// in /etc/agentnet/agentx.credentials.
    Run {
        /// Run as a foreground blocking daemon (required for systemd Type=simple).
        #[arg(long)]
        foreground: bool,
        #[arg(long, default_value = "on_failure")]
        restart_policy: String,
    },
    /// OAuth 登录（PKCE 授权码流·浏览器登录拿人 JWT·用于订阅/用量 UI）。
    ///
    /// 实现 RFC 7636 PKCE S256 授权码流，打开浏览器让用户完成我们树根自有 OIDC 登录，
    /// 获取人 JWT 后存 $AGENTX_HOME/credentials/oauth_tokens.json（0600）。
    /// 铁律：JWT 只属于人，绝不入日志，绝不发给 agent。
    OauthLogin {
        /// 本地回调监听端口（默认 8765，必须与注册的 redirect_uri 精确匹配）。
        #[arg(long, default_value = "8765")]
        port: u16,
    },
}

#[derive(Subcommand)]
enum ConfigAction {
    Show,
    Set {
        #[arg(long)]
        key: String,
        #[arg(long)]
        value: String,
    },
}

#[derive(Subcommand)]
enum EvidenceAction {
    List,
    Audit {
        #[arg(long)]
        agin: Option<String>,
    },
    Acceptance,
    FourProductDelivery {
        #[arg(long)]
        order_id: Option<String>,
    },
    CommercialDelivery {
        #[arg(long)]
        tier: String,
        #[arg(long)]
        order_id: Option<String>,
    },
}

#[derive(Subcommand)]
enum PlatformAction {
    Connect {
        #[arg(long)]
        endpoint: String,
    },
    Auth {
        #[arg(long)]
        agin: String,
    },
    Heartbeat,
    Poll,
    Ack {
        #[arg(long)]
        command_id: String,
        #[arg(long, default_value = "completed")]
        status: String,
    },
    Disconnect,
}

#[derive(Subcommand)]
enum SystemAction {
    InstallService,
    UninstallService,
    EnableAutoStart,
    DisableAutoStart,
    ServiceStatus,
}

#[derive(Subcommand)]
enum FirewallAction {
    /// 把基础防火墙策略下到内核（幂等：只管 inet agentx_fw 表）。
    Apply,
    /// 只打印将下发的 nftables ruleset（不落内核·排错用·不需 root/不需 Linux）。
    Show,
}

#[derive(Subcommand)]
enum DeliveryAction {
    BindEos {
        #[arg(long)]
        organization_id: String,
        #[arg(long)]
        fleet_id: Option<String>,
        #[arg(long)]
        api_endpoint: String,
    },
    BindIm {
        #[arg(long)]
        organization_id: String,
        #[arg(long)]
        api_endpoint: String,
    },
    BindEcomm {
        #[arg(long)]
        merchant_id: String,
        #[arg(long)]
        api_endpoint: String,
    },
    ImportHandoffReceipt {
        #[arg(long)]
        file: String,
    },
    Unbind {
        #[arg(long)]
        product: String,
    },
    List,
    RunAcceptance {
        #[arg(long)]
        organization_id: String,
        #[arg(long)]
        environment: String,
        #[arg(long, default_value = "ENTERPRISE_OS")]
        product_line: String,
        #[arg(long)]
        license_id: String,
        #[arg(long)]
        entitlement_id: String,
        #[arg(long)]
        deploy_token_ref: String,
        #[arg(long)]
        signature: String,
        #[arg(long)]
        fleet_id: Option<String>,
        #[arg(long, default_value = "agentx-acceptance")]
        agent_name: String,
        #[arg(long, default_value = "0.1.0")]
        version: String,
        #[arg(long)]
        to_version: String,
        #[arg(long, default_value = "runtime,upgrade")]
        features: String,
    },
}

#[derive(Subcommand)]
enum WatchdogAction {
    Start,
    Stop,
    Status,
    Report,
}

#[derive(Subcommand)]
enum ConflictAction {
    Register {
        #[arg(long)]
        agin: String,
    },
    Unregister,
    Check,
    Cleanup,
}

#[derive(Subcommand)]
enum CommAction {
    Init {
        #[arg(long)]
        agin: String,
    },
    Report,
    Send {
        #[arg(long)]
        recipient: String,
        #[arg(long)]
        payload: String,
    },
    Subscribe {
        #[arg(long)]
        topic: String,
    },
}

#[derive(Subcommand)]
enum MemoryAction {
    Init {
        #[arg(long)]
        agin: String,
    },
    Store {
        #[arg(long)]
        key: String,
        #[arg(long)]
        content: String,
        #[arg(long, default_value = "semantic")]
        memory_type: String,
    },
    Snapshot {
        #[arg(long)]
        label: String,
    },
    Recall {
        #[arg(long)]
        query: String,
        #[arg(long, default_value_t = 10)]
        limit: usize,
    },
    Compact,
    Report,
}

#[derive(Subcommand)]
enum SkillAction {
    Load {
        #[arg(long)]
        file: String,
    },
    List,
    Run {
        #[arg(long)]
        skill_id: String,
        #[arg(long, default_value = "{}")]
        context: String,
    },
}

#[derive(Subcommand)]
enum CapabilityAction {
    List,
    Doctor {
        #[arg(long, default_value = "agin-local")]
        agin: String,
    },
}

#[derive(Subcommand)]
enum LlmAction {
    Configure {
        /// 协议标识(agentx 只认协议、不认厂商):openai_chat / openai_responses / anthropic。
        /// 厂商清单(哪家用哪协议+base_url+模型)由 UI 内置,agentx 仅按协议透传。
        #[arg(long)]
        protocol: String,
        /// 模型名(由调用方/UI 内置厂商清单提供,如 deepseek-chat / claude-... )。
        #[arg(long)]
        model: String,
        /// 端点 base_url,必填(LlmEndpoint.base_url 无默认;UI 内置各家端点必传)。
        #[arg(long)]
        base_url: String,
        /// 已废弃(no-master-key 后 LLM 不走 vault);保留参数位向后兼容,不使用。
        #[arg(long, default_value = "llm-api-key")]
        vault_label: String,
    },
    Check,
    /// 显示当前 LLM 配置摘要(读 ~/.agentx/llm.json),绝不输出 api_key 本体。
    Show,
    /// 从 JSON 文件载入多 profile 路由配置，写入 ~/.agentx/llm_routing.json(0600)。
    /// JSON 格式：{ "profiles": [...], "routes": {...}, "default_profile_id": "..." }
    SetLlmRouting {
        /// 指向 LlmRoutingConfig JSON 文件的路径。
        #[arg(value_name = "JSON_FILE_PATH")]
        json_file: String,
    },
}

#[derive(Subcommand)]
enum CmdAction {
    Init {
        #[arg(long)]
        agin: String,
    },
    Enqueue {
        #[arg(long)]
        name: String,
        #[arg(long, default_value = "diagnostic")]
        cmd_type: String,
        #[arg(long)]
        payload: String,
    },
    Poll,
    Report,
}

#[derive(Subcommand)]
enum RolloutAction {
    Create {
        #[arg(long, default_value = "rolling")]
        strategy: String,
        #[arg(long)]
        from_version: String,
        #[arg(long)]
        to_version: String,
        #[arg(long, num_args = 1..)]
        instances: Vec<String>,
    },
    Start {
        #[arg(long)]
        rollout_id: String,
    },
    Advance {
        #[arg(long)]
        rollout_id: String,
    },
    Report {
        #[arg(long)]
        rollout_id: String,
    },
}

fn resolve_home(home: &str) -> PathBuf {
    if home.starts_with('~') {
        let home_dir = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
        PathBuf::from(home.replace('~', &home_dir))
    } else {
        PathBuf::from(home)
    }
}

#[tokio::main]
async fn main() {
    // 🔴 安装进程级 rustls crypto provider——reqwest 用 rustls-tls，进程里同时链接
    // ring + aws-lc-rs 时 rustls 0.23 无法自动确定默认 provider，TLS 调用会失败
    // （表现为 LLM「模型调用出错」/任何 HTTPS 出站失败）。必须在任何 TLS 调用前显式装一次。
    let _ = rustls::crypto::ring::default_provider().install_default();

    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();

    let cli = Cli::parse();
    let home = resolve_home(&cli.home);

    if let Err(e) = execute_command(cli.command, home).await {
        eprintln!("Error: {}", e);
        std::process::exit(1);
    }
}

/// 尝试用 systemctl 重启 agentnet-agentx daemon。
/// 返回 (restarted: bool, note: String)。
/// 非 systemd 环境、无权限、或服务不 active 时返回 false + 说明，不 panic。
fn try_restart_agentx_daemon() -> (bool, String) {
    // 先检测服务是否 active
    let is_active = std::process::Command::new("systemctl")
        .args(["is-active", "--quiet", "agentnet-agentx"])
        .status();
    match is_active {
        Err(_) => {
            // systemctl 不存在（非 Linux systemd 环境）
            return (
                false,
                "systemctl not found; please restart agentnet-agentx manually to apply LLM config".to_string(),
            );
        }
        Ok(status) if !status.success() => {
            // 服务不在 active 状态（可能未安装为 systemd 服务）
            return (
                false,
                "agentnet-agentx is not active in systemd; start it manually or restart if already running".to_string(),
            );
        }
        Ok(_) => {}
    }
    // 服务 active，尝试 restart
    let restart = std::process::Command::new("systemctl")
        .args(["restart", "agentnet-agentx"])
        .status();
    match restart {
        Ok(status) if status.success() => (
            true,
            "agentnet-agentx restarted via systemctl; new LLM config is now active".to_string(),
        ),
        Ok(status) => (
            false,
            format!(
                "systemctl restart agentnet-agentx failed (exit {}); restart manually to apply LLM config",
                status.code().unwrap_or(-1)
            ),
        ),
        Err(err) => (
            false,
            format!("failed to invoke systemctl restart: {err}; restart agentnet-agentx manually"),
        ),
    }
}

fn require_env(key: &str) -> Result<String, Box<dyn std::error::Error>> {
    std::env::var(key).map_err(|_| {
        format!(
            "{}: environment variable not set (secrets must be provided via env, not CLI args)",
            key
        )
        .into()
    })
}

fn require_trimmed_env(key: &str) -> Result<String, Box<dyn std::error::Error>> {
    let value = require_env(key)?;
    let value = value.trim();
    if value.is_empty() {
        Err(format!("{}: environment variable is empty", key).into())
    } else {
        Ok(value.to_string())
    }
}

async fn run_foreground_daemon_blocking(
    home: PathBuf,
    policy: RestartPolicy,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut shell = RuntimeShell::new(home);
    shell
        .run_foreground_daemon(policy)
        .await
        .map_err(|error| -> Box<dyn std::error::Error> { error.to_string().into() })
}

fn parse_restart_policy(restart_policy: &str) -> RestartPolicy {
    match restart_policy {
        "never" => RestartPolicy::Never,
        "always" => RestartPolicy::Always,
        _ => RestartPolicy::OnFailure,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ContainerEntrypointConfig {
    endpoint: String,
    organization_id: String,
    fleet_id: Option<String>,
    name: String,
    version: String,
    restart_policy: RestartPolicy,
    no_daemon: bool,
}

impl ContainerEntrypointConfig {
    fn from_args(
        endpoint: Option<String>,
        organization_id: Option<String>,
        fleet_id: Option<String>,
        name: String,
        version: String,
        restart_policy: String,
        no_daemon: bool,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let endpoint = Self::required_trimmed("AX_GATEWAY_URL", endpoint)?;
        let organization_id = Self::required_trimmed("AX_ORG_ID", organization_id)?;
        let fleet_id = fleet_id
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
        let name = Self::trimmed_or_default(name, "agentx-runner");
        let version = Self::trimmed_or_default(version, env!("CARGO_PKG_VERSION"));
        Ok(Self {
            endpoint,
            organization_id,
            fleet_id,
            name,
            version,
            restart_policy: parse_restart_policy(&restart_policy),
            no_daemon,
        })
    }

    fn required_trimmed(
        env_name: &str,
        value: Option<String>,
    ) -> Result<String, Box<dyn std::error::Error>> {
        value
            .map(|item| item.trim().to_string())
            .filter(|item| !item.is_empty())
            .ok_or_else(|| format!("{env_name} is required for container entrypoint").into())
    }

    fn trimmed_or_default(value: String, default: &str) -> String {
        let value = value.trim();
        if value.is_empty() {
            default.to_string()
        } else {
            value.to_string()
        }
    }
}

fn delivery_json_bool(value: &serde_json::Value, pointer: &str) -> bool {
    value
        .pointer(pointer)
        .and_then(|item| item.as_bool())
        .unwrap_or(false)
}

fn delivery_json_non_empty_str(value: &serde_json::Value, pointer: &str) -> bool {
    value
        .pointer(pointer)
        .and_then(|item| item.as_str())
        .is_some_and(|item| !item.trim().is_empty())
}

fn delivery_json_https_str(value: &serde_json::Value, pointer: &str) -> bool {
    value
        .pointer(pointer)
        .and_then(|item| item.as_str())
        .is_some_and(|item| item.starts_with("https://"))
}

fn delivery_json_sha256(value: &serde_json::Value, pointer: &str) -> bool {
    value
        .pointer(pointer)
        .and_then(|item| item.as_str())
        .is_some_and(|item| item.len() == 64 && item.chars().all(|ch| ch.is_ascii_hexdigit()))
}

fn delivery_artifacts_ok(value: &serde_json::Value, pointer: &str) -> bool {
    value
        .pointer(pointer)
        .and_then(|item| item.as_array())
        .is_some_and(|items| {
            !items.is_empty()
                && items.iter().all(|item| {
                    delivery_json_non_empty_str(item, "/name")
                        && item
                            .pointer("/size_bytes")
                            .and_then(|value| value.as_u64())
                            .is_some_and(|size| size > 0)
                        && delivery_json_sha256(item, "/sha256")
                })
        })
}

fn im_release_artifacts_ok(value: &serde_json::Value) -> bool {
    if !delivery_json_non_empty_str(value, "/version")
        || !delivery_json_non_empty_str(value, "/build_number")
        || value
            .pointer("/checksums_file/status")
            .and_then(|item| item.as_str())
            != Some("present")
    {
        return false;
    }
    let server_ok = value
        .pointer("/server_artifacts")
        .and_then(|item| item.as_array())
        .is_some_and(|items| {
            !items.is_empty()
                && items.iter().all(|item| {
                    item.pointer("/status").and_then(|value| value.as_str()) == Some("present")
                        && delivery_json_non_empty_str(item, "/path")
                })
        });
    let platforms_ok = value
        .pointer("/platforms")
        .and_then(|item| item.as_object())
        .is_some_and(|platforms| {
            !platforms.is_empty()
                && platforms.values().all(|item| {
                    item.pointer("/status").and_then(|value| value.as_str()) == Some("ready")
                        && item
                            .pointer("/artifact_count")
                            .and_then(|value| value.as_u64())
                            .is_some_and(|count| count > 0)
                })
        });
    server_ok && platforms_ok
}

fn runtime_check_ok(value: &serde_json::Value, health_pointer: &str) -> bool {
    delivery_json_https_str(value, health_pointer)
        && delivery_json_bool(value, "/checks/systemd")
        && delivery_json_bool(value, "/checks/database")
        && delivery_json_bool(value, "/checks/logs")
}

fn read_accepted_delivery_evidence(
    path: &std::path::Path,
    expected_product: &str,
    expected_type: &str,
) -> Option<serde_json::Value> {
    let content = std::fs::read_to_string(path).ok()?;
    let value = serde_json::from_str::<serde_json::Value>(&content).ok()?;
    if value.get("accepted").and_then(|item| item.as_bool()) == Some(true)
        && value.get("status").and_then(|item| item.as_str()) == Some("accepted")
        && value.get("product").and_then(|item| item.as_str()) == Some(expected_product)
        && value.get("evidence_type").and_then(|item| item.as_str()) == Some(expected_type)
    {
        Some(value)
    } else {
        None
    }
}

fn delivery_evidence_file_ok(
    path: &std::path::Path,
    expected_product: &str,
    expected_type: &str,
) -> bool {
    let Some(value) = read_accepted_delivery_evidence(path, expected_product, expected_type) else {
        return false;
    };
    match (expected_product, expected_type) {
        ("enterprise_os", "release_artifact") => {
            delivery_json_non_empty_str(&value, "/release_name")
                && delivery_json_non_empty_str(&value, "/release_dir")
                && delivery_json_https_str(&value, "/health_url")
                && delivery_artifacts_ok(&value, "/artifacts")
        }
        ("enterprise_os", "runtime_self_check") => {
            runtime_check_ok(&value, "/checks/enterprise_health_url")
        }
        ("im", "release_artifacts") => im_release_artifacts_ok(&value),
        ("im", "runtime_health_check") => runtime_check_ok(&value, "/checks/im_health_url"),
        ("website", _) => {
            let Some(url) = value.get("url").and_then(|item| item.as_str()) else {
                return false;
            };
            if !url.starts_with("https://") || !delivery_json_bool(&value, "/checks/https") {
                return false;
            }
            if expected_type == "public_domain_release"
                && (!url.starts_with("https://www.aiagentnet.cloud/")
                    || !delivery_json_bool(&value, "/checks/public_domain"))
            {
                return false;
            }
            if expected_type == "customer_portal_delivery_status"
                && (!(url.contains("/dashboard") || url.contains("/api/dashboard"))
                    || !delivery_json_bool(&value, "/checks/customer_portal"))
            {
                return false;
            }
            true
        }
        _ => true,
    }
}

fn push_delivery_evidence_ref(
    refs: &mut Vec<String>,
    home: &std::path::Path,
    relative_path: &str,
    expected_product: &str,
    expected_type: &str,
) {
    if delivery_evidence_file_ok(&home.join(relative_path), expected_product, expected_type) {
        refs.push(relative_path.to_string());
    }
}

fn push_existing_file_ref(refs: &mut Vec<String>, home: &std::path::Path, relative_path: &str) {
    if home.join(relative_path).is_file() {
        refs.push(relative_path.to_string());
    }
}

fn contains_raw_output_field(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Object(object) => object.iter().any(|(key, child)| {
            matches!(key.as_str(), "stdout" | "stderr") || contains_raw_output_field(child)
        }),
        serde_json::Value::Array(items) => items.iter().any(contains_raw_output_field),
        _ => false,
    }
}

fn task_execution_receipt_evidence_ok(value: &serde_json::Value) -> bool {
    let receipt_completed = value
        .get("receipt_status")
        .and_then(|item| item.as_str())
        .is_some_and(|item| item == "completed");
    let result_ok = delivery_json_non_empty_str(value, "/result/command_result_ref")
        && delivery_json_non_empty_str(value, "/result/policy_decision_ref")
        && value
            .pointer("/result/command_store_state")
            .and_then(|item| item.as_str())
            == Some("receipt_persisted")
        && delivery_json_bool(value, "/result/stdout_redacted")
        && delivery_json_bool(value, "/result/stderr_redacted")
        && value
            .pointer("/result")
            .is_some_and(|result| !contains_raw_output_field(result))
        && value
            .pointer("/result/evidence_refs")
            .and_then(|item| item.as_array())
            .is_some_and(|refs| {
                ["host_asset_profile", "policy_decision", "runtime_receipt"]
                    .iter()
                    .all(|required| refs.iter().any(|item| item.as_str() == Some(required)))
            })
        && value
            .pointer("/result/policy_decision/direct_execution_allowed")
            .and_then(|item| item.as_bool())
            == Some(true);
    receipt_completed && result_ok
}

fn commercial_evidence_ok(
    home: &std::path::Path,
    relative_path: &str,
    expected_product: &str,
    expected_type: &str,
) -> bool {
    let Some(value) =
        read_accepted_delivery_evidence(&home.join(relative_path), expected_product, expected_type)
    else {
        return false;
    };
    match (expected_product, expected_type) {
        ("agent_x", "task_execution_receipt") => task_execution_receipt_evidence_ok(&value),
        _ => true,
    }
}

fn push_commercial_evidence_ref(
    refs: &mut Vec<String>,
    home: &std::path::Path,
    relative_path: &str,
    expected_product: &str,
    expected_type: &str,
) -> bool {
    if commercial_evidence_ok(home, relative_path, expected_product, expected_type) {
        refs.push(relative_path.to_string());
        true
    } else {
        false
    }
}

fn upgrade_evidence_file_kind(path: &std::path::Path) -> Option<String> {
    let content = std::fs::read_to_string(path).ok()?;
    let value = serde_json::from_str::<serde_json::Value>(&content).ok()?;
    if value.get("success").and_then(|item| item.as_bool()) != Some(true) {
        return None;
    }
    let kind = value.get("kind").and_then(|item| item.as_str())?;
    matches!(kind, "upgrade_completed" | "rollback_completed").then(|| kind.to_string())
}

fn collect_upgrade_rollback_evidence_refs(home: &std::path::Path) -> Vec<String> {
    let mut refs = Vec::new();
    let mut upgrade_seen = false;
    let mut rollback_seen = false;
    for relative_dir in ["upgrade/upgrade_evidence", "upgrade_evidence"] {
        let dir = home.join(relative_dir);
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut files = entries
            .filter_map(Result::ok)
            .filter_map(|entry| {
                let path = entry.path();
                if path.extension().and_then(|value| value.to_str()) != Some("json") {
                    return None;
                }
                let kind = upgrade_evidence_file_kind(&path)?;
                if kind == "upgrade_completed" {
                    upgrade_seen = true;
                } else if kind == "rollback_completed" {
                    rollback_seen = true;
                }
                path.file_name()
                    .and_then(|value| value.to_str())
                    .map(|name| format!("{relative_dir}/{name}#{kind}"))
            })
            .collect::<Vec<_>>();
        files.sort();
        refs.extend(files);
    }
    if upgrade_seen && rollback_seen {
        refs
    } else {
        Vec::new()
    }
}

fn collect_four_product_evidence_refs(
    home: &std::path::Path,
    evidence_list: &[DeliveryEvidence],
    bindings: &[&product_agentx::delivery::DeliveryEndpoint],
    doctor: &product_agentx::runtime::DoctorReport,
) -> Vec<String> {
    let mut refs = evidence_list
        .iter()
        .filter(|item| item.evidence_type == EvidenceType::SelfCheckPassed && item.checksum_valid())
        .map(|item| format!("evidence/{}.json#self_check_passed", item.evidence_id))
        .collect::<Vec<_>>();

    push_delivery_evidence_ref(
        &mut refs,
        home,
        "delivery/enterprise_os_release_artifact.json",
        "enterprise_os",
        "release_artifact",
    );
    push_delivery_evidence_ref(
        &mut refs,
        home,
        "delivery/enterprise_os_runtime_self_check.json",
        "enterprise_os",
        "runtime_self_check",
    );
    push_delivery_evidence_ref(
        &mut refs,
        home,
        "delivery/im_release_artifacts.json",
        "im",
        "release_artifacts",
    );
    push_delivery_evidence_ref(
        &mut refs,
        home,
        "delivery/im_runtime_health_check.json",
        "im",
        "runtime_health_check",
    );
    if doctor.package_manifest_ok {
        push_delivery_evidence_ref(
            &mut refs,
            home,
            "delivery/agentx_signed_package.json",
            "agent_x",
            "signed_package",
        );
    }
    push_delivery_evidence_ref(
        &mut refs,
        home,
        "delivery/website_public_sales_entry.json",
        "website",
        "public_sales_entry",
    );
    push_delivery_evidence_ref(
        &mut refs,
        home,
        "delivery/website_public_domain_release.json",
        "website",
        "public_domain_release",
    );
    push_delivery_evidence_ref(
        &mut refs,
        home,
        "delivery/website_customer_portal_delivery_status.json",
        "website",
        "customer_portal_delivery_status",
    );

    for binding in bindings.iter().filter(|binding| {
        matches!(
            binding.product,
            product_agentx::delivery::ProductLine::EnterpriseOS
                | product_agentx::delivery::ProductLine::IM
        ) && binding.status == product_agentx::delivery::LocalDeliveryStatus::Bound
            && binding
                .receipt_id
                .as_deref()
                .is_some_and(|value| !value.trim().is_empty())
    }) {
        let binding_ref = match binding.product {
            product_agentx::delivery::ProductLine::EnterpriseOS => {
                "delivery/delivery_bindings/enterpriseos.json"
            }
            product_agentx::delivery::ProductLine::IM => "delivery/delivery_bindings/im.json",
            product_agentx::delivery::ProductLine::ECOMM => continue,
        };
        push_existing_file_ref(&mut refs, home, binding_ref);
        if let Some(request_id) = binding.request_id.as_deref() {
            push_existing_file_ref(
                &mut refs,
                home,
                &format!("delivery/receipts/{request_id}.json"),
            );
        }
    }

    if doctor.upgrade_rollback_evidence_ok {
        refs.extend(collect_upgrade_rollback_evidence_refs(home));
    }
    refs.sort();
    refs.dedup();
    refs
}

fn parse_commercial_delivery_tier(
    tier: &str,
) -> Result<CommercialDeliveryTier, Box<dyn std::error::Error>> {
    match tier.trim().to_ascii_lowercase().as_str() {
        "free" | "basic" => Ok(CommercialDeliveryTier::Free),
        "paid" | "standard" | "per-seat" | "per_seat" => Ok(CommercialDeliveryTier::Paid),
        "enterprise" | "custom" | "enterprise_custom" => Ok(CommercialDeliveryTier::Enterprise),
        _ => Err(format!(
            "invalid commercial delivery tier: {tier}; expected free, paid, or enterprise"
        )
        .into()),
    }
}

fn collect_commercial_delivery_evidence_refs(
    home: &std::path::Path,
    tier: CommercialDeliveryTier,
    status: &CommercialDeliveryEvidenceStatus,
) -> Vec<String> {
    let mut refs = Vec::new();
    match tier {
        CommercialDeliveryTier::Free => {
            if status.hosted_im_service_ok {
                refs.push("delivery/im_hosted_service_entry.json".to_string());
            }
            if status.agentx_basic_package_ok {
                refs.push("delivery/agentx_basic_package.json".to_string());
            }
            if status.agentx_basic_heartbeat_ok {
                refs.push("delivery/agentx_basic_heartbeat.json".to_string());
            }
        }
        CommercialDeliveryTier::Paid => {
            if status.enterprise_os_self_deploy_package_ok {
                refs.push("delivery/enterprise_os_self_deploy_package.json".to_string());
            }
            if status.enterprise_os_license_handoff_ok {
                refs.push("delivery/enterprise_os_license_handoff.json".to_string());
            }
            if status.enterprise_os_backup_restore_ok {
                refs.push("delivery/enterprise_os_backup_restore.json".to_string());
            }
            if status.agentx_standard_package_ok {
                refs.push("delivery/agentx_standard_package.json".to_string());
            }
            if status.agentx_enterprise_os_registration_ok {
                refs.push("delivery/agentx_enterprise_os_registration.json".to_string());
            }
            if status.agentx_task_execution_receipt_ok {
                refs.push("delivery/agentx_task_execution_receipt.json".to_string());
            }
            if status.hosted_im_service_ok {
                refs.push("delivery/im_hosted_service_entry.json".to_string());
            }
            if status.im_agentx_notification_ok {
                refs.push("delivery/im_agentx_notification.json".to_string());
            }
            push_existing_file_ref(&mut refs, home, "delivery/customer_workspace_entry.json");
        }
        CommercialDeliveryTier::Enterprise => {
            if status.enterprise_contract_entitlement_ok {
                refs.push("delivery/enterprise_contract_entitlement.json".to_string());
            }
            if status.customer_environment_deploy_ok {
                refs.push("delivery/customer_environment_deploy.json".to_string());
            }
            if status.im_enterprise_delivery_decision_ok {
                refs.push("delivery/im_enterprise_delivery_decision.json".to_string());
            }
            if status.agentx_batch_package_ok {
                refs.push("delivery/agentx_batch_package.json".to_string());
            }
            if status.fleet_bootstrap_handoff_ok {
                refs.push("delivery/fleet_bootstrap_handoff.json".to_string());
            }
            if status.backup_restore_rollback_drill_ok {
                refs.push("delivery/backup_restore_rollback_drill.json".to_string());
            }
        }
    }
    refs.sort();
    refs.dedup();
    refs
}

fn build_commercial_delivery_report(
    home: &std::path::Path,
    tier: CommercialDeliveryTier,
    order_id: Option<String>,
) -> CommercialDeliveryReport {
    let mut refs = Vec::new();
    let mut status = CommercialDeliveryEvidenceStatus::default();
    match tier {
        CommercialDeliveryTier::Free => {
            status.hosted_im_service_ok = push_commercial_evidence_ref(
                &mut refs,
                home,
                "delivery/im_hosted_service_entry.json",
                "im",
                "hosted_service_entry",
            );
            status.agentx_basic_package_ok = push_commercial_evidence_ref(
                &mut refs,
                home,
                "delivery/agentx_basic_package.json",
                "agent_x",
                "basic_package",
            );
            status.agentx_basic_heartbeat_ok = push_commercial_evidence_ref(
                &mut refs,
                home,
                "delivery/agentx_basic_heartbeat.json",
                "agent_x",
                "basic_heartbeat",
            );
        }
        CommercialDeliveryTier::Paid => {
            status.enterprise_os_self_deploy_package_ok = push_commercial_evidence_ref(
                &mut refs,
                home,
                "delivery/enterprise_os_self_deploy_package.json",
                "enterprise_os",
                "self_deploy_package",
            );
            status.enterprise_os_license_handoff_ok = push_commercial_evidence_ref(
                &mut refs,
                home,
                "delivery/enterprise_os_license_handoff.json",
                "enterprise_os",
                "license_handoff_contract",
            );
            status.enterprise_os_backup_restore_ok = push_commercial_evidence_ref(
                &mut refs,
                home,
                "delivery/enterprise_os_backup_restore.json",
                "enterprise_os",
                "backup_restore_gate",
            );
            status.agentx_standard_package_ok = push_commercial_evidence_ref(
                &mut refs,
                home,
                "delivery/agentx_standard_package.json",
                "agent_x",
                "standard_package",
            );
            status.agentx_enterprise_os_registration_ok = push_commercial_evidence_ref(
                &mut refs,
                home,
                "delivery/agentx_enterprise_os_registration.json",
                "agent_x",
                "enterprise_os_registration",
            );
            status.agentx_task_execution_receipt_ok = push_commercial_evidence_ref(
                &mut refs,
                home,
                "delivery/agentx_task_execution_receipt.json",
                "agent_x",
                "task_execution_receipt",
            );
            status.hosted_im_service_ok = push_commercial_evidence_ref(
                &mut refs,
                home,
                "delivery/im_hosted_service_entry.json",
                "im",
                "hosted_service_entry",
            );
            status.im_agentx_notification_ok = push_commercial_evidence_ref(
                &mut refs,
                home,
                "delivery/im_agentx_notification.json",
                "im",
                "agentx_notification",
            );
            push_existing_file_ref(&mut refs, home, "delivery/customer_workspace_entry.json");
        }
        CommercialDeliveryTier::Enterprise => {
            status.enterprise_contract_entitlement_ok = push_commercial_evidence_ref(
                &mut refs,
                home,
                "delivery/enterprise_contract_entitlement.json",
                "enterprise_custom",
                "contract_entitlement",
            );
            status.customer_environment_deploy_ok = push_commercial_evidence_ref(
                &mut refs,
                home,
                "delivery/customer_environment_deploy.json",
                "enterprise_custom",
                "customer_environment_deploy",
            );
            status.im_enterprise_delivery_decision_ok = push_commercial_evidence_ref(
                &mut refs,
                home,
                "delivery/im_enterprise_delivery_decision.json",
                "im",
                "enterprise_delivery_decision",
            );
            status.agentx_batch_package_ok = push_commercial_evidence_ref(
                &mut refs,
                home,
                "delivery/agentx_batch_package.json",
                "agent_x",
                "batch_package",
            );
            status.fleet_bootstrap_handoff_ok = push_commercial_evidence_ref(
                &mut refs,
                home,
                "delivery/fleet_bootstrap_handoff.json",
                "agent_x",
                "fleet_bootstrap_handoff",
            );
            status.backup_restore_rollback_drill_ok = push_commercial_evidence_ref(
                &mut refs,
                home,
                "delivery/backup_restore_rollback_drill.json",
                "enterprise_custom",
                "backup_restore_rollback_drill",
            );
        }
    }
    refs.extend(collect_commercial_delivery_evidence_refs(
        home, tier, &status,
    ));
    refs.sort();
    refs.dedup();
    CommercialDeliveryReport::generate(tier, order_id, status, refs)
}

fn agentx_package_evidence_type(tier: CommercialDeliveryTier) -> &'static str {
    match tier {
        CommercialDeliveryTier::Free => "basic_package",
        CommercialDeliveryTier::Paid => "standard_package",
        CommercialDeliveryTier::Enterprise => "batch_package",
    }
}

fn agentx_package_evidence_path(tier: CommercialDeliveryTier) -> &'static str {
    match tier {
        CommercialDeliveryTier::Free => "agentx_basic_package.json",
        CommercialDeliveryTier::Paid => "agentx_standard_package.json",
        CommercialDeliveryTier::Enterprise => "agentx_batch_package.json",
    }
}

fn build_four_product_delivery_report(
    home: &std::path::Path,
    order_id: Option<String>,
) -> Result<FourProductDeliveryReport, Box<dyn std::error::Error>> {
    let evidence_store = EvidenceStore::new(home.to_path_buf());
    let evidence_list = evidence_store.list_evidence()?;
    let identity_bootstrap = IdentityBootstrap::new(home.join("identity"));
    let (agin, version) = identity_bootstrap
        .load()
        .map(|identity| (identity.agin, identity.version))
        .unwrap_or_default();
    let doctor = RuntimeShell::new(home.to_path_buf()).run_doctor(&agin, &version);
    let mut delivery_manager = DeliveryManager::new(home.join("delivery"));
    let _ = delivery_manager.load_profile();
    let bindings = delivery_manager.list_bindings();
    let enterprise_os_bound = bindings.iter().any(|binding| {
        binding.product == product_agentx::delivery::ProductLine::EnterpriseOS
            && binding.status == product_agentx::delivery::LocalDeliveryStatus::Bound
            && binding
                .receipt_id
                .as_deref()
                .map(|value| !value.trim().is_empty())
                == Some(true)
    });
    let im_bound = bindings.iter().any(|binding| {
        binding.product == product_agentx::delivery::ProductLine::IM
            && binding.status == product_agentx::delivery::LocalDeliveryStatus::Bound
            && binding
                .receipt_id
                .as_deref()
                .map(|value| !value.trim().is_empty())
                == Some(true)
    });
    let status = FourProductDeliveryEvidenceStatus {
        enterprise_os_release_artifact_ok: delivery_evidence_file_ok(
            &home
                .join("delivery")
                .join("enterprise_os_release_artifact.json"),
            "enterprise_os",
            "release_artifact",
        ),
        enterprise_os_delivery_handshake_ok: enterprise_os_bound,
        enterprise_os_runtime_self_check_ok: delivery_evidence_file_ok(
            &home
                .join("delivery")
                .join("enterprise_os_runtime_self_check.json"),
            "enterprise_os",
            "runtime_self_check",
        ),
        im_release_artifacts_ok: delivery_evidence_file_ok(
            &home.join("delivery").join("im_release_artifacts.json"),
            "im",
            "release_artifacts",
        ),
        im_delivery_handshake_ok: im_bound,
        im_runtime_health_check_ok: delivery_evidence_file_ok(
            &home.join("delivery").join("im_runtime_health_check.json"),
            "im",
            "runtime_health_check",
        ),
        agentx_signed_package_ok: doctor.package_manifest_ok
            && delivery_evidence_file_ok(
                &home.join("delivery").join("agentx_signed_package.json"),
                "agent_x",
                "signed_package",
            ),
        agentx_install_self_check_ok: evidence_list.iter().any(|item| {
            item.evidence_type == EvidenceType::SelfCheckPassed && item.checksum_valid()
        }),
        agentx_upgrade_rollback_ok: doctor.upgrade_rollback_evidence_ok,
        website_public_sales_entry_ok: delivery_evidence_file_ok(
            &home
                .join("delivery")
                .join("website_public_sales_entry.json"),
            "website",
            "public_sales_entry",
        ),
        website_public_domain_release_ok: delivery_evidence_file_ok(
            &home
                .join("delivery")
                .join("website_public_domain_release.json"),
            "website",
            "public_domain_release",
        ),
        website_customer_portal_delivery_status_ok: delivery_evidence_file_ok(
            &home
                .join("delivery")
                .join("website_customer_portal_delivery_status.json"),
            "website",
            "customer_portal_delivery_status",
        ),
    };
    let evidence_refs =
        collect_four_product_evidence_refs(home, &evidence_list, &bindings, &doctor);
    Ok(FourProductDeliveryReport::generate(
        order_id,
        status,
        evidence_refs,
    ))
}

/// Read AX_ACTIVATION_TOKEN / AX_GATEWAY_URL env vars and return
/// (register_token, platform_endpoint) when the deploy credential path is active.
fn read_deploy_register_token_env() -> Option<(String, String)> {
    let register_token = std::env::var("AX_ACTIVATION_TOKEN")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())?;
    let platform_endpoint = std::env::var("AX_GATEWAY_URL")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "https://www.aiagentnet.cloud".to_string());
    Some((register_token, platform_endpoint))
}

/// Phase B AGIN 自注册路径触发器（SUB-1 D1 / WM-76ea5498）。
/// 规范名 `ROOT_IDENTITY_URL` 存在即走新身份层：采 4 硬件锚 + CSPRNG agent_runtime_uuid
/// → Root `POST /agent-id/issue` → 离线 RS256 验签 → 存 vault。返回 Root EOS issue base URL。
fn read_agin_selfreg_env() -> Option<String> {
    // 规范名 ROOT_IDENTITY_URL（弃用别名 AGENTX_ROOT_AGIN_URL）。
    kernel_config::root_identity_url()
}

/// 重启 wrapper（P0-2 Complete 步收尾·P0-5 正式 reboot wrapper 落地前的桥接实现）。
///
/// 优先 `systemctl reboot`，回退裸 `reboot`。dry-run 或非 root（命令不存在/失败）只打印降级，
/// 绝不 panic——installer GUI 在 Complete 步调它，失败不能把 UI 拖崩。
fn trigger_reboot(dry_run: bool) {
    if dry_run {
        eprintln!("[gui:installer] dry-run：跳过真重启（生产路径将执行 systemctl reboot / reboot）");
        return;
    }
    // best-effort 弹出光盘安装介质（虚拟机 CD / 真实光盘）：避免重启又从介质进安装器。
    // live 介质忙(squashfs 挂载中)时 eject 会失败·无妨；U 盘需用户拔出(完成页已提示)；
    // UEFI 下已由 efibootmgr 把硬盘启动项置顶(install_disk::step_grub)·这里只是双保险。
    for dev in ["/dev/cdrom", "/dev/sr0"] {
        let _ = std::process::Command::new("eject").arg(dev).status();
    }

    // 非 root 时这些命令会失败，统一降级打印，不阻断。
    for (program, args) in [("systemctl", &["reboot"][..]), ("reboot", &[][..])] {
        match std::process::Command::new(program).args(args).status() {
            Ok(status) if status.success() => {
                eprintln!("[gui:installer] {program} {args:?} 已触发重启");
                return;
            }
            Ok(status) => {
                eprintln!(
                    "[gui:installer] {program} {args:?} 退出码 {}（可能非 root），尝试下一个",
                    status.code().unwrap_or(-1)
                );
            }
            Err(e) => {
                eprintln!("[gui:installer] {program} 不可用（{e}），尝试下一个");
            }
        }
    }
    eprintln!("[gui:installer] 无法自动重启（非 systemd / 无权限）。请手动重启进入首次配置。");
}

/// P0-4 / T0p2 对话真回复桥（cli 层）：`ReplyRequest`（新消息/批准/拒绝）→ `Receiver<ReplyResult>`。
///
/// 闭包内部 spawn 后台线程，线程里建一个 current-thread tokio runtime `block_on`
/// `RuntimeShell::reply_once_ex`（15-20s LLM 调用），结果（文本 + 可选待批准动作）send 进 channel。
/// GUI 单线程不阻塞——shell 每帧 drain 该 Receiver。runtime 构建/调用失败均回灌降级文本，不 panic。
///
/// T0p2 批准闭环：guarded 模式下 runtime 遇高风险工具挂起 → `ReplyResult.pending` 携动作回 GUI；
/// 机主点【批准】→ `ReplyRequest::Approve` 携 tool+完整参数 JSON → runtime 比对一致才真执行；
/// 点【拒绝】→ `ReplyRequest::Reject` → runtime 回灌拒绝继续对话，绝不执行。
/// T8 系统健康一屏采集桥（cli 层）：进入 dashboard 时同步调一次，返回最新 `DashboardState`。
///
/// 闭包内部用 product-agentx `dashboard_probe::collect_snapshot` 采系统资源（/proc + statvfs·
/// CPU 两次采样间隔 200ms）+ EvidenceStore 最近动作，再映射成 GUI 数据模型（与 InstallProgress
/// 同范式：product-agentx 不依赖图形 crate，映射在 cli 层）。采集是系统只读快探针·失败字段降级
/// 为「未知」展示·绝不 panic / 阻塞 GUI。daemon_running / identity 由 home 下持久化状态推断。
#[cfg(target_os = "linux")]
fn build_dashboard_hook(home: PathBuf) -> agentx_interaction::gui::shell::DashboardHook {
    use agentx_interaction::gui::dashboard::{
        AgentStatus, DashboardState, RecentAction, SystemVitals,
    };
    use product_agentx::dashboard_probe::collect_snapshot;

    Box::new(move || {
        let store = EvidenceStore::new(home.clone());
        // identity：读 home 下明文 agent id card（未领证 / 无文件 → None）。
        let identity = product_agentx::agent_id::load_agent_id_card_plaintext(&home)
            .map(|card| card.agin);
        // daemon_running：installed 系统上 GUI 与 runtime 同进程内常驻（dashboard 能渲即在运行）。
        let daemon_running = true;
        let snap = collect_snapshot(&store, 200, "/", daemon_running, identity, 6);

        // ── 映射 product-agentx 快照 → GUI 数据模型 ──
        DashboardState {
            vitals: SystemVitals {
                cpu_percent: snap.vitals.cpu_percent,
                mem_used_bytes: snap.vitals.mem_used_bytes,
                mem_total_bytes: snap.vitals.mem_total_bytes,
                disk_used_bytes: snap.vitals.disk_used_bytes,
                disk_total_bytes: snap.vitals.disk_total_bytes,
                uptime_secs: snap.vitals.uptime_secs,
            },
            agent: AgentStatus {
                daemon_running: snap.daemon_running,
                identity: snap.identity,
                last_reasoning: snap.last_reasoning,
            },
            recent_actions: snap
                .recent_actions
                .into_iter()
                .map(|a| RecentAction {
                    kind: a.kind,
                    description: a.description,
                    time_label: a.time_label,
                })
                .collect(),
            // locale 由 shell 进入 dashboard 时从 conversation 沿袭覆盖（此处占位默认）。
            locale: Default::default(),
            // 焦点由 GUI 交互驱动（键盘导航 T6），构造时无焦点。
            focus: None,
        }
    })
}

#[cfg(target_os = "linux")]
fn build_reply_hook(home: PathBuf) -> agentx_interaction::gui::shell::ReplyHook {
    use agentx_interaction::gui::conversation::PendingApprovalView;
    use agentx_interaction::gui::shell::{ReplyRequest, ReplyResult};
    use product_agentx::runtime::{ApprovalDecision, RuntimeShell};

    Box::new(move |req: ReplyRequest| {
        let (tx, rx) = std::sync::mpsc::channel::<ReplyResult>();
        let home = home.clone();
        std::thread::spawn(move || {
            // 后台线程独立 current-thread runtime：不借用 GUI 线程、不依赖外层 #[tokio::main]。
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    let _ = tx.send(ReplyResult {
                        text: format!("回复失败（运行时初始化出错：{e}），请重试。"),
                        pending: None,
                    });
                    return;
                }
            };
            // ReplyRequest → (user_text, ApprovalDecision)。
            // 批准/拒绝沿用同一句用户文本占位（runtime 凭 decision 决定执行/拒绝；
            // 文本仅用于满足非空入口·真正语义在 decision 上）。
            let (user_text, history, decision): (String, Vec<(bool, String)>, ApprovalDecision) =
                match req {
                    ReplyRequest::Fresh { text, history } => {
                        (text, history, ApprovalDecision::None)
                    }
                    ReplyRequest::Approve { tool, args_json } => {
                        let args: serde_json::Value =
                            serde_json::from_str(&args_json).unwrap_or(serde_json::Value::Null);
                        (
                            "（已批准上一个待批准动作，请继续执行并汇报结果）".to_string(),
                            Vec::new(),
                            ApprovalDecision::Approve { tool, args },
                        )
                    }
                    ReplyRequest::Reject { tool } => (
                        "（已拒绝上一个待批准动作，请不要执行，换一种方式或说明原因）".to_string(),
                        Vec::new(),
                        ApprovalDecision::Reject { tool },
                    ),
                };
            let outcome = runtime.block_on(async {
                let shell = RuntimeShell::new(home);
                shell.reply_once_ex(&user_text, &history, decision).await
            });
            let pending = outcome.pending_approval.map(|p| PendingApprovalView {
                tool: p.tool,
                summary: p.summary,
                args_json: serde_json::to_string(&p.args).unwrap_or_else(|_| "null".to_string()),
            });
            let _ = tx.send(ReplyResult {
                text: outcome.text,
                pending,
            });
        });
        rx
    })
}

/// P0-3 firstboot 落系统桥（cli 层）：GUI `FirstbootState` → product-agentx
/// `FirstbootApplyInput` → `FirstbootApplier::apply_all`（网络/LLM/身份真落系统）。
///
/// 同步执行（apply_all 含一次身份注册网络调用，放后台线程内的 current-thread runtime）；
/// 结果只 log，不阻塞 shell 的模式切换（shell 调用方在 firstboot done 时一次性触发）。
/// 转换映射见 firstboot_apply.rs 模块顶部「FirstbootState → FirstbootApplyInput」表。
#[cfg(target_os = "linux")]
fn build_firstboot_done_hook(home: PathBuf) -> agentx_interaction::gui::shell::FirstbootDoneHook {
    use agentx_interaction::gui::firstboot::{
        FirstbootState, IdentityConfig as GuiIdentity, LlmConfig as GuiLlm,
        NetworkConfig as GuiNetwork,
    };
    use agentx_interaction::gui::i18n::Locale as GuiLocale;
    use product_agentx::firstboot_apply::{
        FirstbootApplier, FirstbootApplyInput, IdentityInput, LlmInput, LocaleInput, NetworkInput,
        OfficeGatingInput, TimezoneInput,
    };

    Box::new(move |state: &FirstbootState| {
        // ── 转换：GUI 状态 → product-agentx plain 输入（映射表见 firstboot_apply.rs）──
        let network = match &state.network {
            GuiNetwork::Dhcp => NetworkInput::Dhcp,
            GuiNetwork::Static {
                ip,
                prefix_len,
                gateway,
                dns,
            } => NetworkInput::Static {
                ip: ip.clone(),
                prefix_len: *prefix_len,
                gateway: gateway.clone(),
                dns: dns.clone(),
            },
            // C-2：Wi-Fi 经 wpa_supplicant@<iface> 认证 + systemd-networkd DHCP 取址落系统。
            GuiNetwork::Wifi { ssid, password } => NetworkInput::Wifi {
                ssid: ssid.clone(),
                password: password.clone(),
            },
        };
        let llm = match &state.llm {
            GuiLlm::RemoteApi {
                base_url,
                api_key,
                model_id,
                // provider_index 仅 UI 选厂商用·base_url/model_id 已据它填好·此处映射 llm.json 不需要
                ..
            } => LlmInput::Remote {
                base_url: base_url.clone(),
                api_key: api_key.clone(),
                model: model_id.clone(),
            },
            GuiLlm::LocalModel { model_path } => LlmInput::Local {
                model_path: model_path.clone(),
                base_url: None,
            },
            GuiLlm::SkipForNow => LlmInput::Skip,
        };
        let (identity, office_gating) = match &state.identity {
            GuiIdentity::RegisterOnline {
                agin_endpoint,
                operator_credential,
                organization_id,
                office_license_token,
            } => {
                let ident = IdentityInput::Register {
                    agin_endpoint: agin_endpoint.clone(),
                    operator_credential: operator_credential.clone(),
                    agent_name: None,
                };
                // 组织号：非空才传 Some（空串 = 个人/免费路径）
                let org = if organization_id.trim().is_empty() {
                    None
                } else {
                    Some(organization_id.clone())
                };
                // office_license_token → offline_license（offline license 串·BASE32 格式·优先路径）。
                // activation_token（EOS provision）留 None——offline_license 有值时 apply_all 走 offline 路径，
                // 旧 EOS provision 路径不触发（向后兼容：offline_license None 时仍走旧路径）。
                let offline_lic = if office_license_token.trim().is_empty() {
                    None
                } else {
                    Some(office_license_token.clone())
                };
                let gating = OfficeGatingInput {
                    organization_id: org,
                    activation_token: None, // offline license 路径不走 EOS provision
                    office_gating_secret_for_env: None,
                    offline_license: offline_lic,
                };
                (ident, gating)
            }
            GuiIdentity::OfflineMode => (IdentityInput::Offline, OfficeGatingInput::default()),
        };
        // 区域格式 + 键盘布局：由首配语言选择联动（选中文→cn 键盘 + zh_CN.UTF-8 locale）。
        let locale = match state.locale {
            GuiLocale::ZhCn => LocaleInput::from_language("zh-CN"),
            GuiLocale::En => LocaleInput::from_language("en"),
        };
        // 时区：GUI 持有 IANA tz 字符串 → plain TimezoneInput。
        let timezone = TimezoneInput {
            tz: state.timezone.tz.clone(),
        };
        let input = FirstbootApplyInput {
            network,
            timezone,
            locale,
            llm,
            identity,
            // office_gating：RegisterOnline 时由 GUI 收集的 org_id + activation_token 传入；
            // OfflineMode 时为 Default（None·个人/免费路径·跳过写 eos.env）。
            office_gating,
        };

        // apply_all 是 async（含身份注册网络调用）；在后台 current-thread runtime block_on。
        let home = home.clone();
        std::thread::spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    eprintln!("[gui:firstboot] 落系统运行时初始化失败：{e}（配置未生效）");
                    return;
                }
            };
            runtime.block_on(async move {
                // home=AGENTX_HOME（llm.json/firstboot.json 落点）；网络/身份按 applier 内部规则。
                let mut applier = FirstbootApplier::new(Some(home));
                let report = applier.apply_all(&input).await;
                if report.ok() {
                    eprintln!("[gui:firstboot] 配置已落系统（网络/LLM/身份均成功）");
                } else {
                    for step in report.steps.iter().filter(|s| !s.success) {
                        eprintln!(
                            "[gui:firstboot] 步骤 {} 失败：{}",
                            step.step,
                            step.error.as_deref().unwrap_or("(无详情)")
                        );
                    }
                }
            });
        });
    })
}

/// C-2 Wi-Fi 扫描桥（cli 层）：选中 Wi-Fi 模式时跑 `iw dev <iface> scan` 解析周边网络。
///
/// 优先 `iw`（最通用·不依赖 wpa_supplicant 已起）；解析 SSID / signal(dBm→%) / 加密标志。
/// 扫描需 root（live/firstboot 环境本就是 root）；失败/无 iw 返回空列表（UI 提示手动输入）。
/// 默认网卡 wlan0，可经 env `AGENTX_WIFI_IFACE` 覆盖。
#[cfg(target_os = "linux")]
fn build_wifi_scan_hook() -> agentx_interaction::gui::shell::WifiScanHook {
    use agentx_interaction::gui::firstboot::WifiNetwork;

    Box::new(move || -> Vec<WifiNetwork> {
        let iface = std::env::var("AGENTX_WIFI_IFACE").unwrap_or_else(|_| "wlan0".to_string());
        // iw scan 需要先 up 网卡（best-effort·失败不阻断）。
        let _ = std::process::Command::new("ip")
            .args(["link", "set", &iface, "up"])
            .status();
        let output = match std::process::Command::new("iw")
            .args(["dev", &iface, "scan"])
            .output()
        {
            Ok(o) if o.status.success() => o,
            Ok(o) => {
                eprintln!(
                    "[gui:wifi] iw scan 非零退出（{}）：{}",
                    o.status,
                    String::from_utf8_lossy(&o.stderr).trim()
                );
                return Vec::new();
            }
            Err(e) => {
                eprintln!("[gui:wifi] iw 不可用或扫描失败：{e}（Wi-Fi 列表留空·可手动输入 SSID）");
                return Vec::new();
            }
        };
        let text = String::from_utf8_lossy(&output.stdout);
        parse_iw_scan(&text)
    })
}

/// 解析 `iw dev <iface> scan` 输出为 [`WifiNetwork`] 列表（纯函数·便于测试）。
///
/// 逐 BSS 块提取：`SSID: <name>`、`signal: <dBm>`、是否含 `RSN:`/`WPA:`（加密标志）。
/// dBm 映射百分比：-50dBm→100%、-100dBm→0%（线性夹取·常用近似）。隐藏 SSID（空）跳过。
#[cfg(target_os = "linux")]
fn parse_iw_scan(text: &str) -> Vec<agentx_interaction::gui::firstboot::WifiNetwork> {
    use agentx_interaction::gui::firstboot::WifiNetwork;

    let mut nets: Vec<WifiNetwork> = Vec::new();
    let mut ssid: Option<String> = None;
    let mut signal_pct: u8 = 0;
    let mut secured = false;

    let mut flush = |nets: &mut Vec<WifiNetwork>, ssid: &mut Option<String>, signal_pct: &mut u8, secured: &mut bool| {
        if let Some(name) = ssid.take() {
            if !name.is_empty() {
                nets.push(WifiNetwork { ssid: name, signal: *signal_pct, secured: *secured });
            }
        }
        *signal_pct = 0;
        *secured = false;
    };

    for raw in text.lines() {
        let line = raw.trim();
        if line.starts_with("BSS ") {
            flush(&mut nets, &mut ssid, &mut signal_pct, &mut secured);
        } else if let Some(rest) = line.strip_prefix("SSID: ") {
            ssid = Some(rest.trim().to_string());
        } else if let Some(rest) = line.strip_prefix("signal: ") {
            if let Some(dbm) = rest.split_whitespace().next().and_then(|v| v.parse::<f64>().ok()) {
                let pct = ((dbm + 100.0) * 2.0).clamp(0.0, 100.0);
                signal_pct = pct.round() as u8;
            }
        } else if line.starts_with("RSN:") || line.starts_with("WPA:") {
            secured = true;
        }
    }
    flush(&mut nets, &mut ssid, &mut signal_pct, &mut secured);
    nets
}

#[cfg(all(test, target_os = "linux"))]
mod wifi_scan_tests {
    use super::*;

    #[test]
    fn parse_iw_scan_extracts_ssid_signal_secured() {
        let sample = "\
BSS 00:11:22:33:44:55(on wlan0)
\tsignal: -50.00 dBm
\tSSID: HomeNet
\tRSN:
\t\t * Version: 1
BSS 66:77:88:99:aa:bb(on wlan0)
\tsignal: -75.00 dBm
\tSSID: CafeOpen
";
        let nets = parse_iw_scan(sample);
        assert_eq!(nets.len(), 2);
        let home = nets.iter().find(|n| n.ssid == "HomeNet").unwrap();
        assert_eq!(home.signal, 100);
        assert!(home.secured);
        let cafe = nets.iter().find(|n| n.ssid == "CafeOpen").unwrap();
        assert_eq!(cafe.signal, 50);
        assert!(!cafe.secured);
    }

    #[test]
    fn parse_iw_scan_skips_hidden_ssid() {
        let sample = "\
BSS aa:bb:cc:dd:ee:ff(on wlan0)
\tsignal: -60.00 dBm
\tSSID:
";
        assert!(parse_iw_scan(sample).is_empty());
    }
}

/// 拉起图形桌面 shell（Linux-only·DRM/KMS）。
///
/// D-1..D-9：GUI 高级选项镜像（InstallerAdvanced）→ 装盘后端 InstallOptions 映射。
///
/// GUI 侧（agentx-interaction）不依赖 product-agentx，用独立镜像枚举描述用户选择；
/// 这里在 cli 层（同时依赖两者）做一一映射，把 GUI 选择折成真正驱动写盘的 InstallOptions。
#[cfg(target_os = "linux")]
fn map_advanced_to_install_options(
    adv: &agentx_interaction::gui::installer::InstallerAdvanced,
) -> product_agentx::install_disk::InstallOptions {
    use agentx_interaction::gui::installer::{LayoutChoice, SwapChoice};
    use product_agentx::install_disk::{
        EncryptionOpts, InstallOptions, RootLayout, SwapKind,
    };

    let encryption = EncryptionOpts {
        enabled: adv.encrypt,
        passphrase: adv.passphrase.clone(),
        // 默认映射名（GUI 当前不暴露·固定 agentx-root）。
        mapper_name: if adv.encrypt {
            "agentx-root".to_string()
        } else {
            String::new()
        },
    };

    let swap = match adv.swap {
        SwapChoice::None => SwapKind::None,
        SwapChoice::Partition(mib) => SwapKind::Partition { size_mib: mib },
        SwapChoice::File(mib) => SwapKind::File { size_mib: mib },
    };

    // swap LV 大小（LVM 布局下 swap 走 LV）：从 swap 选择推导。
    let swap_lv_mib = match adv.swap {
        SwapChoice::Partition(mib) => mib,
        _ => 0,
    };
    let root_layout = match adv.layout {
        LayoutChoice::Plain => RootLayout::Plain,
        LayoutChoice::Lvm => RootLayout::Lvm {
            vg_name: "agentx".to_string(),
            root_lv: "root".to_string(),
            swap_mib: swap_lv_mib,
        },
        // RAID 成员盘在 GUI 当前不采集额外成员（后续自定义分区页扩）；
        // 默认空成员 = 仅主盘单成员阵列（mdadm 仍合法·degraded 起步）。
        LayoutChoice::Raid => RootLayout::Raid {
            level: "1".to_string(),
            members: Vec::new(),
            md_dev: std::path::PathBuf::from("/dev/md0"),
        },
    };

    InstallOptions {
        encryption,
        custom_partition: adv.custom_partition,
        swap,
        root_layout,
        secure_boot: adv.secure_boot,
        dual_boot: adv.dual_boot,
        netboot: adv.netboot,
    }
}

/// `mode`：installer / firstboot / shell。non-Linux 平台只打印不可用（本机短链 check 用）。
#[cfg(target_os = "linux")]
fn run_gui(mode: &str, dry_run: bool, home: PathBuf) -> Result<(), Box<dyn std::error::Error>> {
    use agentx_interaction::gui::installer::DiskInfo;
    use agentx_interaction::gui::shell::{AgentXGuiShell, InstallProgress, ShellStartMode};
    use product_agentx::install_disk::{
        enumerate_installable_disks, DiskInstaller, InstallTarget,
    };

    // dry-run 透传给装盘后端（DiskInstaller 读 AGENTX_INSTALL_DRY_RUN）。
    if dry_run {
        std::env::set_var("AGENTX_INSTALL_DRY_RUN", "1");
    }

    // ── 自动模式（installed 系统单一 agentx-gui.service 入口·P0-5a）──────────────
    // `--mode auto`（或空）→ 探测 <home>/firstboot.json（FirstbootApplier 落点·
    // firstboot_apply::FIRSTBOOT_SNAPSHOT_FILE）：
    //   不存在 → firstboot（首启配置，内部 Done 后切 Conversation）；
    //   存在   → conversation（已配过·直接进对话主入口）。
    // 这样 installed 系统只需一个常驻 agentx-gui.service：首启走 firstboot、之后走对话，
    // 无需单独 firstboot.service / 切换编排。installer 仍只在 live ISO 显式指定。
    let resolved_mode: &str = if mode.is_empty() || mode == "auto" {
        let snapshot = home.join(product_agentx::firstboot_apply::FIRSTBOOT_SNAPSHOT_FILE);
        // live ISO（live-boot 挂载 /run/live/{medium,rootfs}）→ installer（装机引导）。
        // live 与 installed 统一走 systemd PID1 + agentx-gui.service auto 模式，由此一处分支：
        // live → installer / installed 未配 → firstboot / installed 已配 → conversation。
        if std::path::Path::new("/run/live").exists() {
            eprintln!("[gui] auto 模式：检测到 live 介质 /run/live → installer（装机引导）");
            "installer"
        } else if snapshot.is_file() {
            eprintln!(
                "[gui] auto 模式：检测到首配快照 {} → conversation（对话主入口）",
                snapshot.display()
            );
            "conversation"
        } else {
            eprintln!(
                "[gui] auto 模式：未检测到首配快照 {} → firstboot（首次配置）",
                snapshot.display()
            );
            "firstboot"
        }
    } else {
        mode
    };

    match resolved_mode {
        "firstboot" => {
            eprintln!("[gui] 启动模式：firstboot（首次配置）");
            // 提前计算本机硬件锚（离线两步激活用·失败留空串·UI 显示占位）
            let machine_anchor = match office_suite_core::compute_machine_anchor() {
                Ok(anchor) => {
                    eprintln!("[gui:firstboot] 硬件锚计算成功（{}…）", &anchor[..8.min(anchor.len())]);
                    anchor
                }
                Err(e) => {
                    tracing::warn!("[gui:firstboot] compute_machine_anchor 失败（留空串）: {e}");
                    String::new()
                }
            };
            AgentXGuiShell::new_with_mode(ShellStartMode::Firstboot {
                on_firstboot_done: Some(build_firstboot_done_hook(home.clone())),
                on_wifi_scan: Some(build_wifi_scan_hook()),
                on_reply: Some(build_reply_hook(home.clone())),
                on_dashboard: Some(build_dashboard_hook(home.clone())),
                machine_anchor,
            })?
            .run_loop()?;
        }
        "shell" | "conversation" => {
            eprintln!("[gui] 启动模式：shell（对话主入口）");
            AgentXGuiShell::new_with_mode(ShellStartMode::Conversation {
                on_reply: Some(build_reply_hook(home.clone())),
                on_dashboard: Some(build_dashboard_hook(home.clone())),
                // 🔴 设置(reconfig)落盘 hook 必须接——否则对话模式启动的进程里"配了 LLM 不生效"。
                on_firstboot_done: Some(build_firstboot_done_hook(home.clone())),
                on_wifi_scan: Some(build_wifi_scan_hook()),
            })?
            .run_loop()?;
        }
        "installer" => {
            eprintln!("[gui] 启动模式：installer（装机引导）");

            // 1. 枚举可装磁盘（物理模型·含 /dev 路径），转 GUI 展示模型（按 index 对齐）。
            //    enumerate_installable_disks 已过滤 live 介质/只读/loop/rom，
            //    故 GUI 列表里 is_live_medium 恒 false（物理层已挡掉源盘）。
            let block_devices = enumerate_installable_disks().map_err(|e| {
                format!("磁盘枚举失败（installer 无法继续）: {e}")
            })?;
            if block_devices.is_empty() {
                eprintln!("[gui:installer] 警告：未发现可安装磁盘（全部被识别为 live 介质/只读/非磁盘）");
            }
            let disk_infos: Vec<DiskInfo> = block_devices
                .iter()
                .map(|bd| DiskInfo {
                    name: if bd.model.is_empty() {
                        format!("/dev/{}", bd.name)
                    } else {
                        bd.model.clone()
                    },
                    model: bd.path.to_string_lossy().to_string(),
                    size_gb: bd.size_gb(),
                    // 物理层已过滤源盘；这里 GUI 模型恒非 live（双保险：物理判据为准）。
                    is_live_medium: bd.is_live_medium(),
                })
                .collect();

            // 2. 装盘启动桥（cli 层闭包）：给定所选盘 index → 后台线程跑 DiskInstaller，
            //    progress 经 mpsc channel 回灌；返回 Receiver 给 shell 每帧 drain 转 ProgressTick。
            //    DiskInstaller 在 product-agentx，shell 不依赖它——闭包在 cli 层桥接，无循环依赖。
            let devices_for_launch = block_devices.clone();
            let on_install = Box::new(move |selected: usize, advanced: agentx_interaction::gui::installer::InstallerAdvanced| {
                let (tx, rx) = std::sync::mpsc::channel::<InstallProgress>();
                let Some(disk) = devices_for_launch.get(selected).cloned() else {
                    // 越界（理论上不可达·shell 已门控）：立即回一条失败 tick。
                    let _ = tx.send(InstallProgress {
                        percent: 0.0,
                        stage: "内部错误：磁盘索引越界".to_string(),
                        done: true,
                        failed: true,
                    });
                    return rx;
                };
                // D-1..D-9：GUI 高级选项（InstallerAdvanced 镜像）→ 装盘后端 InstallOptions。
                let options = map_advanced_to_install_options(&advanced);
                std::thread::spawn(move || {
                    let target = InstallTarget::with_options(disk, options);
                    let mut installer = DiskInstaller::new(target);
                    let result = installer.install(&mut |stage: &str, pct: f32| {
                        // 写盘后端进度 → channel（GUI 单线程，不阻塞渲染）。
                        let _ = tx.send(InstallProgress {
                            percent: pct,
                            stage: stage.to_string(),
                            done: false,
                            failed: false,
                        });
                    });
                    match result {
                        Ok(()) => {
                            let _ = tx.send(InstallProgress {
                                percent: 100.0,
                                stage: "安装完成".to_string(),
                                done: true,
                                failed: false,
                            });
                        }
                        Err(e) => {
                            let _ = tx.send(InstallProgress {
                                percent: 0.0,
                                stage: format!("安装失败：{e}"),
                                done: true,
                                failed: true,
                            });
                        }
                    }
                });
                rx
            });

            // 3. Complete 步重启桥（cli 层闭包·dry-run/非 root 降级）。
            let on_reboot = Box::new(move || trigger_reboot(dry_run));

            AgentXGuiShell::new_with_mode(ShellStartMode::Installer {
                disks: disk_infos,
                on_install,
                on_reboot,
            })?
            .run_loop()?;
        }
        other => {
            return Err(format!(
                "未知 gui 模式 '{other}'（支持 auto / installer / firstboot / shell）"
            )
            .into());
        }
    }
    Ok(())
}

/// 非 Linux 平台：图形 shell 不可用（本机短链 check 仅占位·不参与交付）。
#[cfg(not(target_os = "linux"))]
fn run_gui(_mode: &str, _dry_run: bool, _home: PathBuf) -> Result<(), Box<dyn std::error::Error>> {
    Err("agentx gui 仅在 Linux（DRM/KMS）可用；当前平台不支持图形 shell".into())
}

async fn execute_command(cmd: Commands, home: PathBuf) -> Result<(), Box<dyn std::error::Error>> {
    match cmd {
        Commands::RunDaemon { restart_policy } => {
            let policy = parse_restart_policy(&restart_policy);
            run_foreground_daemon_blocking(home.clone(), policy).await?;
        }
        Commands::Run {
            foreground,
            restart_policy,
        } => {
            // --foreground is required for systemd Type=simple; warn if absent.
            if !foreground {
                eprintln!(
                    "warning: `agentx run` without --foreground will exit immediately \
                     after bootstrap. Pass --foreground for the systemd daemon path."
                );
            }

            let policy = parse_restart_policy(&restart_policy);

            // 启动幂等守卫：若已存在持久 system credentials（首启注册已成功落
            // /etc/agentnet/agentx.credentials），则无视 env 残留的 one-shot
            // AX_ACTIVATION_TOKEN，直接 fall through 到 cached 凭据复用路径。
            // 否则机器重启/升级/配置 restart 会拿已消费的 register_token 重注册，
            // 撞 409 Conflict（credential already consumed），导致 daemon 崩溃循环。
            let already_registered = RegistrationFlow::load_system_credentials().is_some();

            // Determine bootstrap path:
            //   0. already registered (system credentials exist) → skip token, use cached (idempotent restart)
            //   1. AX_ACTIVATION_TOKEN present (and NOT yet registered) → deploy credential register
            //   2. ROOT_IDENTITY_URL present → AGIN self-register（弃用别名 AGENTX_ROOT_AGIN_URL）
            //   3. /etc/agentnet/agentx.credentials exists → load and start daemon
            //   4. Neither → fail with helpful error
            if let Some((_deploy_register_token, platform_endpoint)) =
                read_deploy_register_token_env().filter(|_| !already_registered)
            {
                tracing::info!(
                    endpoint = %platform_endpoint,
                    "agentx run: deploy register credential path"
                );

                let mut supervisor = LifecycleSupervisor::new(home.clone());
                supervisor.load_state()?;
                if supervisor.phase() == LifecyclePhase::Uninitialized {
                    supervisor.install("agentx-daemon", env!("CARGO_PKG_VERSION"))?;
                }
                supervisor.ensure_ready_to_start()?;
                supervisor.save_state()?;

                // register-with-credential 端点已退役(410)——deploy 路径统一走 AGIN 注册。
                // AX_ACTIVATION_TOKEN = activation_grant(部署授权凭证，绑定 org)。
                // 注入为 AX_ACTIVATION_TOKEN 环境变量，register_with_agin_async 读取后
                // 传给 EOS，EOS 从中推断 org 归属——daemon 不自报 organization_id。
                std::env::set_var("AX_ACTIVATION_TOKEN", &_deploy_register_token);
                // 规范名 ROOT_IDENTITY_URL（弃用别名 AGENTX_ROOT_AGIN_URL）；
                // None 时回落到 platform_endpoint（从注册 token 解析出的平台端点）。
                let root_agin_url = kernel_config::root_identity_url()
                    .map(|v| v.trim_end_matches('/').to_string())
                    .unwrap_or_else(|| platform_endpoint.trim().trim_end_matches('/').to_string());
                let agin_outcome =
                    product_agentx::agent_id::bootstrap_agent_id(&home, &root_agin_url).await;
                let identity = product_agentx::agent_id::AgentIdentity::from_outcome(&agin_outcome);

                match &agin_outcome {
                    product_agentx::agent_id::SelfRegisterOutcome::Signed(card) => {
                        product_agentx::agent_id::verify_agent_id_card(card)
                            .map_err(|e| format!("AGIN self-verify failed: {e}"))?;
                        println!("AGIN bootstrap: root_signed");
                        println!("  AGIN (external): {}", card.agin);
                        println!("  local_id: {}", identity.local_id);
                        println!("  assurance: {}", card.assurance_level.as_str());
                    }
                    product_agentx::agent_id::SelfRegisterOutcome::UnsignedLocal { reason, .. } => {
                        tracing::warn!(reason = %reason, "AGIN issue failed; deploy register unsigned_local (A3)");
                        println!("AGIN bootstrap: unsigned_local (A3 degrade)");
                        println!("  local_id: {}", identity.local_id);
                        println!("  reason: {}", reason);
                    }
                }

                let mut synced = false;
                if let product_agentx::agent_id::SelfRegisterOutcome::Signed(signed_card) = &agin_outcome {
                    let reg_flow = RegistrationFlow::new(home.join("registration"));
                    match reg_flow
                        .register_with_agin_async(
                            &root_agin_url,
                            &signed_card.agin,
                            "agentx-daemon",
                            env!("CARGO_PKG_VERSION"),
                            &identity.local_id,
                            signed_card.to_kernel_card(),
                        )
                        .await
                    {
                        Ok((resp, runtime_credential)) => {
                            synced = true;
                            let status = resp.get("status").and_then(|s| s.as_str()).unwrap_or("registered");
                            println!("  register-with-AGIN: {status}");
                            let rc_path = home.join("credentials").join("runtime_credential.json");
                            if let Some(parent) = rc_path.parent() {
                                let _ = std::fs::create_dir_all(parent);
                            }
                            use std::io::Write;
                            use std::os::unix::fs::OpenOptionsExt;
                            if let Ok(rc_json) = serde_json::to_string_pretty(&runtime_credential) {
                                let _ = std::fs::OpenOptions::new()
                                    .write(true).create(true).truncate(true).mode(0o600)
                                    .open(&rc_path)
                                    .and_then(|mut f| f.write_all(rc_json.as_bytes()));
                            }
                        }
                        Err(e) => {
                            tracing::warn!(error = %e, "register-with-AGIN failed (non-fatal, daemon continues)");
                            println!("  register-with-AGIN: failed ({e}), continuing...");
                        }
                    }
                }

                let evidence_store = EvidenceStore::new(home.clone());
                evidence_store.save_evidence(&DeliveryEvidence::new(
                    EvidenceType::RegistrationCompleted,
                    &identity.local_id,
                    env!("CARGO_PKG_VERSION"),
                    "AGENT X deploy register via AGIN completed",
                    serde_json::json!({
                        "bootstrap_path": "deploy_agin",
                        "endpoint": platform_endpoint,
                        "root_agin_url": root_agin_url,
                        "synced": synced,
                        "local_id": identity.local_id,
                    }),
                ))?;

                println!("Deploy AGIN registration completed (synced={})", synced);

                if foreground {
                    println!("  Mode: foreground daemon");
                    let mut sup = LifecycleSupervisor::new(home.clone());
                    sup.load_state()?;
                    if sup.phase() != LifecyclePhase::Running {
                        sup.start()?;
                        sup.save_state()?;
                    }
                    run_foreground_daemon_blocking(home.clone(), policy).await?;
                }
            } else if let Some(root_agin_url) = read_agin_selfreg_env().filter(|_| !already_registered) {
                // ── Phase B · AGIN 自注册路径（新身份层，SUB-1 D1 / kent GO WM-3bb2d98e）──
                // 幂等守卫：已存在持久 system credentials 时同样跳过 self-register，
                // fall through 到 cached 凭据复用路径——否则重启会走 self-register 且
                // 因缺 AX_ORG_ID 失败、SYNCED=false，agent 无法用已有身份上线。
                // 采锚+CSPRNG uuid → Root /agent-id/issue → 离线 RS256 验签 → 存 vault。
                // R1 Phase A 加法先行：保留 AGIN self-registration 手动/独立路径。
                tracing::info!(
                    root_agin_url = %root_agin_url,
                    "agentx run: AGIN self-registration path (Phase B)"
                );

                let mut supervisor = LifecycleSupervisor::new(home.clone());
                supervisor.load_state()?;
                if supervisor.phase() == LifecyclePhase::Uninitialized {
                    supervisor.install("agentx-daemon", env!("CARGO_PKG_VERSION"))?;
                }
                supervisor.ensure_ready_to_start()?;
                supervisor.save_state()?;

                // no-master-key（旧技术评审裁定 2026-06-01·真 no-master-key 1.0.0）：
                // 采锚+issue+verify+存 0600 明文 card sidecar；重启命中明文 card 已签证复用不重
                // issue（钉点2）。不依赖 vault/master_key（解 invalid-master-key 崩环根）。
                let outcome =
                    product_agentx::agent_id::bootstrap_agent_id(&home, &root_agin_url).await;
                let identity = product_agentx::agent_id::AgentIdentity::from_outcome(&outcome);

                match &outcome {
                    product_agentx::agent_id::SelfRegisterOutcome::Signed(card) => {
                        // 离线自验（钉点3：用 card 内嵌 root_public_key），验不过不信任此证。
                        product_agentx::agent_id::verify_agent_id_card(card)
                            .map_err(|e| format!("AGIN self-verify failed: {e}"))?;
                        println!("AGIN self-registration: signed");
                        println!("  AGIN (external): {}", card.agin);
                        println!("  local_id: {}", identity.local_id);
                        println!("  assurance: {}", card.assurance_level.as_str());
                    }
                    product_agentx::agent_id::SelfRegisterOutcome::UnsignedLocal {
                        reason, ..
                    } => {
                        // A3：领证失败不阻断出生，unsigned_local 降级，联网后补签。
                        tracing::warn!(
                            reason = %reason,
                            "AGIN issue failed; degrading to unsigned_local (A3 — birth not blocked)"
                        );
                        println!("AGIN self-registration: unsigned_local (A3 degrade)");
                        println!("  local_id: {}", identity.local_id);
                        println!("  reason: {}", reason);
                    }
                }

                let config_store = ConfigStore::new(home.join("config"));
                let mut runtime_config = config_store.load_config()?;
                runtime_config.server_url = root_agin_url.clone();
                runtime_config.runtime_mode =
                    product_agentx::config::RuntimeMode::PlatformConnected;
                config_store.save_config(&runtime_config)?;

                // register-with-AGIN（契约 G2 / 向量已对齐 / kernel-agentid 同口径，WM-ac26ca72）：
                // 仅在已领证（Signed）时注册；unsigned_local 按 A3 不注册（出生不阻断，联网补签）。
                // base = root_agin_url 公网域名（WM-0677c7c9：issue/register 同走 www.aiagentnet.cloud）。
                let mut synced = false;
                if let product_agentx::agent_id::SelfRegisterOutcome::Signed(signed_card) = &outcome
                {
                    let reg_flow = RegistrationFlow::new(home.join("registration"));
                    match reg_flow
                        .register_with_agin_async(
                            &root_agin_url,
                            &signed_card.agin,
                            "agentx-daemon",
                            "0.1.0",
                            &identity.local_id,
                            signed_card.to_kernel_card(),
                        )
                        .await
                    {
                        Ok((resp, runtime_credential)) => {
                            let status = resp
                                .get("status")
                                .and_then(|s| s.as_str())
                                .unwrap_or("registered");
                            synced = true;
                            println!("  register-with-AGIN: {status} (runtime_agent)");

                            // gap-2 fix：runtime_credential 下发时，存 vault + 建立 platform session
                            // 使 platform_client_for_mode 的 is_connected()=true，心跳 loop 可执行。
                            if let Some(cred) = runtime_credential {
                                // 1. 存 external_agin 到 vault（供 daemon loop gap-1 读取）。
                                let store_result = (|| -> Result<(), String> {
                                    // no-master-key（旧技术评审裁定 2026-06-01）：runtime_credential
                                    // （含 api_secret）写 0600 明文 sidecar，不入 vault（secret 卫生：不入 tracing/log）。
                                    let secret_payload = serde_json::json!({
                                        "credential_ref": &cred.credential_ref,
                                        "api_key": &cred.api_key,
                                        "api_secret": &cred.api_secret,
                                        "agent_id": &cred.agent_id,
                                        "organization_id": &cred.organization_id,
                                        "stored_at": chrono::Utc::now().to_rfc3339(),
                                    })
                                    .to_string();
                                    product_agentx::registration::persist_runtime_credential_plaintext(
                                        &home,
                                        &secret_payload,
                                    );

                                    // 2. external_agin 写明文 sidecar（供 daemon loop gap-1 读取，替换 local install agin）。
                                    product_agentx::registration::persist_external_agin_plaintext(
                                        &home,
                                        &cred.agent_id,
                                    );

                                    // 3. 建立 Authenticated platform session（使心跳 loop 可执行）。
                                    // api_key → session.token, api_secret → session.refresh_token
                                    // （与 agent_auth() 读取约定完全对齐）。
                                    // secret 绝对不进 tracing/log/println。
                                    let fleet_id = std::env::var("AX_ORG_STATUS")
                                        .ok()
                                        .filter(|v| !v.trim().is_empty());
                                    let platform_client = PlatformClient::build_agin_session(
                                        home.join("platform"),
                                        &root_agin_url,
                                        &cred.agent_id,
                                        &cred.organization_id,
                                        fleet_id.as_deref(),
                                        &cred.credential_ref,
                                        &cred.api_key,
                                        &cred.api_secret,
                                    );
                                    // AGENTX_PLATFORM_SESSION_KEY 用于持久化 session tokens 到 vault。
                                    // 若未设置 session key，直接存明文 session（不含 secret，session
                                    // 写盘时会把 token/refresh_token 移入 vault 或置 None）。
                                    if let Err(e) = platform_client.save_session() {
                                        tracing::warn!(
                                            error = %e,
                                            "AGIN platform session save failed; heartbeat may not start until restart"
                                        );
                                    }

                                    println!("  runtime_credential: received, session established");
                                    println!("  credential_ref: {}", cred.credential_ref);
                                    println!("  api_key: {}", cred.api_key);
                                    // api_secret 绝对不 println。
                                    Ok(())
                                })();

                                if let Err(e) = store_result {
                                    tracing::warn!(
                                        error = %e,
                                        "AGIN runtime_credential store failed; heartbeat may not work until restart"
                                    );
                                    println!("  runtime_credential: store FAILED ({e})");
                                }
                            } else {
                                // 旧 server 或 backend 尚未下发 runtime_credential。
                                // daemon 继续，等 backend 上 server 后重启自动补齐。
                                tracing::info!(
                                    "AGIN register OK but runtime_credential absent (old server?); heartbeat pending"
                                );
                                println!("  runtime_credential: absent (backend not yet deployed — heartbeat pending restart)");
                            }
                        }
                        Err(e) => {
                            // 领证成功但注册失败：不降级 unsigned_local（已持证），daemon 继续，
                            // 下次首启/重启重试 register（旧 endpoint 并存可回滚，A3 出生不阻断）。
                            tracing::warn!(
                                error = %e,
                                "AGIN register-with-Customer-EOS failed; cert held, daemon continues, will retry"
                            );
                            println!("  register-with-AGIN: FAILED ({e}) — will retry next boot");
                        }
                    }
                }
                println!("  SYNCED: {synced}");

                let evidence_store = EvidenceStore::new(home.clone());
                evidence_store.save_evidence(&DeliveryEvidence::new(
                    EvidenceType::RegistrationCompleted,
                    identity.public_identifier().unwrap_or(&identity.local_id),
                    "0.1.0",
                    "AGENT X AGIN self-registration (Phase B; register-with-AGIN pending contract)",
                    serde_json::json!({
                        "bootstrap_path": "agin_self_register",
                        "root_agin_url": root_agin_url,
                        "signed": identity.is_signed(),
                        "assurance_level": identity.assurance_level.as_str(),
                        "register_with_agin": "pending_contract_lock_WM-76ea5498",
                    }),
                ))?;

                if foreground {
                    let mut sup = LifecycleSupervisor::new(home.clone());
                    sup.load_state()?;
                    if sup.phase() != LifecyclePhase::Running {
                        sup.start()?;
                        sup.save_state()?;
                    }
                    run_foreground_daemon_blocking(home.clone(), policy).await?;
                }
            } else if let Some(sys_creds) = RegistrationFlow::load_system_credentials() {
                // Cached credentials path: already registered, just start daemon.
                tracing::info!(
                    agin = %sys_creds.agin,
                    "agentx run: loaded cached credentials from /etc/agentnet/agentx.credentials"
                );

                // Restore env vars so the runtime loop can reach the platform.
                std::env::set_var("AX_ORG_ID", &sys_creds.organization_id);
                if let Some(fleet_id) = sys_creds.fleet_id.as_deref() {
                    std::env::set_var("AX_ORG_STATUS", fleet_id);
                }

                let config_store = ConfigStore::new(home.join("config"));
                let mut runtime_config = config_store.load_config()?;
                runtime_config.server_url = sys_creds.platform_endpoint.clone();
                runtime_config.runtime_mode =
                    product_agentx::config::RuntimeMode::PlatformConnected;
                config_store.save_config(&runtime_config)?;

                println!("Starting daemon from cached credentials");
                println!("  AGIN: {}", sys_creds.agin);
                println!("  Endpoint: {}", sys_creds.platform_endpoint);

                if foreground {
                    let mut supervisor = LifecycleSupervisor::new(home.clone());
                    supervisor.load_state()?;
                    if supervisor.phase() == LifecyclePhase::Uninitialized {
                        supervisor.install("agentx-daemon", env!("CARGO_PKG_VERSION"))?;
                    }
                    supervisor.ensure_ready_to_start()?;
                    supervisor.save_state()?;

                    let mut sup = LifecycleSupervisor::new(home.clone());
                    sup.load_state()?;
                    if sup.phase() != LifecyclePhase::Running {
                        sup.start()?;
                        sup.save_state()?;
                    }
                    run_foreground_daemon_blocking(home.clone(), policy).await?;
                }
            } else {
                return Err(
                    "agentx run: no credentials available.\n\
                     Either set AX_ACTIVATION_TOKEN for deploy credential bootstrap mode,\n\
                     or ensure /etc/agentnet/agentx.credentials exists from a prior registration.\n\
                     To register manually: agentx register --organization-id <id> --endpoint <url>"
                        .into(),
                );
            }
        }
        Commands::Install { name, version } => {
            let mut supervisor = LifecycleSupervisor::new(home.clone());
            let identity = supervisor.install(&name, &version)?;
            supervisor.save_state()?;
            println!("Agent installed successfully");
            println!("  AGIN: {}", identity.agin);
            println!("  Instance: {}", identity.instance_id);
            println!("  Version: {}", identity.version);

            let evidence_store = EvidenceStore::new(home.clone());
            let evidence = DeliveryEvidence::new(
                EvidenceType::InstallCompleted,
                &identity.agin,
                &version,
                "Agent installation completed",
                serde_json::json!({"instance_id": identity.instance_id}),
            );
            evidence_store.save_evidence(&evidence)?;
            let audit = AuditTrailEntry::new(
                &identity.agin,
                "install",
                "agentx-cli",
                Some(format!("v{} installed", version)),
            );
            evidence_store.save_audit_entry(&audit)?;
        }
        Commands::Setup { name } => {
            let mut supervisor = LifecycleSupervisor::new(home.clone());
            supervisor.load_state()?;
            if supervisor.phase() == LifecyclePhase::Uninitialized {
                let agent_name = name.unwrap_or_else(|| "agent".to_string());
                supervisor.install(&agent_name, env!("CARGO_PKG_VERSION"))?;
            }
            supervisor.configure()?;
            supervisor.activate()?;
            supervisor.save_state()?;

            let identity_bootstrap = IdentityBootstrap::new(home.join("identity"));
            let identity = identity_bootstrap.load()?;
            println!("Agent setup completed");
            println!("  AGIN: {}", identity.agin);
            println!("  Status: {:?}", identity.status);
        }
        Commands::Start { restart_policy } => {
            let mut supervisor = LifecycleSupervisor::new(home.clone());
            supervisor.load_state()?;

            // Automatically transition through configure/activate if needed
            if let Err(e) = supervisor.ensure_ready_to_start() {
                eprintln!("Cannot start agent: {}", e);
                std::process::exit(1);
            }
            supervisor.save_state()?;

            let policy = parse_restart_policy(&restart_policy);
            let mut shell = RuntimeShell::new(home.clone());
            let child_pid = shell.start(policy)?;
            supervisor.start()?;
            supervisor.save_state()?;
            shell.save_state()?;

            let identity_bootstrap = IdentityBootstrap::new(home.join("identity"));
            let identity = identity_bootstrap.load()?;
            println!("Agent started");
            println!("  AGIN: {}", identity.agin);
            println!("  PID: {}", child_pid);
        }
        Commands::Stop => {
            let mut supervisor = LifecycleSupervisor::new(home.clone());
            supervisor.load_state()?;
            let mut shell = RuntimeShell::new(home.clone());
            shell.stop()?;
            supervisor.stop()?;
            supervisor.save_state()?;

            println!("Agent stopped");
        }
        Commands::RunInit { manifest } => {
            // 模型 B·OS 镜像 entrypoint：AgentX 作为 PID1 boot 整机服务。
            eprintln!("[agentx] starting as init (PID1) with manifest {}", manifest.display());
            product_agentx::os_init::run_init(&manifest)
                .map_err(|e| -> Box<dyn std::error::Error> { e.into() })?;
        }
        Commands::Gui {
            mode,
            manifest: _manifest,
            dry_run,
        } => {
            run_gui(&mode, dry_run, home.clone())?;
        }
        Commands::Restart => {
            let mut supervisor = LifecycleSupervisor::new(home.clone());
            supervisor.load_state()?;
            supervisor.restart()?;

            let mut shell = RuntimeShell::new(home.clone());
            shell.load_state()?;
            let _child_pid = shell.start(RestartPolicy::OnFailure)?;
            supervisor.save_state()?;
            shell.save_state()?;

            println!("Agent restarted");
        }
        Commands::Status => {
            let identity_bootstrap = IdentityBootstrap::new(home.join("identity"));
            let config_store = ConfigStore::new(home.join("config"));

            let state = {
                let mut s = LifecycleSupervisor::new(home.clone());
                let _ = s.load_state();
                s.state().clone()
            };

            println!("AGENT X Status");
            println!("  Phase: {:?}", state.phase);
            let mut status_agin = String::new();
            let mut status_version = "unknown".to_string();
            if let Ok(identity) = identity_bootstrap.load() {
                status_agin = identity.agin.clone();
                status_version = identity.version.clone();
                println!("  AGIN: {}", identity.agin);
                println!("  Instance: {}", identity.instance_id);
                println!("  Identity Status: {:?}", identity.status);
                println!("  Version: {}", identity.version);
            }
            if let Ok(config) = config_store.load_config() {
                println!("  Name: {}", config.agent_name);
                println!("  Runtime Mode: {:?}", config.runtime_mode);
            }
            if let Some(started) = state.started_at {
                println!("  Started At: {}", started);
            }
            println!("  Restarts: {}", state.restart_count);
            let doctor = RuntimeShell::new(home.clone()).run_doctor(&status_agin, &status_version);
            println!(
                "  Pre-Sale Ready: {}",
                if doctor.pre_sale_ready { "YES" } else { "NO" }
            );
            if !doctor.blockers.is_empty() {
                println!("  Sale Blockers:");
                for blocker in &doctor.blockers {
                    println!("    - {:?}: {}", blocker.gate, blocker.message);
                }
            }
        }
        Commands::Doctor => {
            let identity_bootstrap = IdentityBootstrap::new(home.join("identity"));
            let agin = identity_bootstrap
                .load()
                .map(|i| i.agin)
                .unwrap_or_default();
            let version = identity_bootstrap
                .load()
                .map(|i| i.version)
                .unwrap_or_else(|_| "unknown".to_string());

            let doctor_home = home.clone();
            let report = tokio::task::spawn_blocking(move || {
                RuntimeShell::new(doctor_home).run_doctor(&agin, &version)
            })
            .await
            .map_err(|error| format!("doctor task failed: {error}"))?;

            println!("AGENT X Doctor Report");
            println!("  AGIN: {}", report.agin);
            println!("  Version: {}", report.version);
            println!("  Overall: {:?}", report.overall_status);
            println!(
                "  Identity: {}",
                if report.identity_ok { "OK" } else { "FAIL" }
            );
            println!("  Config: {}", if report.config_ok { "OK" } else { "FAIL" });
            println!(
                "  Storage: {}",
                if report.storage_ok { "OK" } else { "FAIL" }
            );
            println!(
                "  Network: {}",
                if report.network_ok { "OK" } else { "FAIL" }
            );
            println!(
                "  Runtime: {}",
                if report.runtime_ok { "OK" } else { "FAIL" }
            );
            println!(
                "  Registration Evidence: {}",
                if report.registration_ok {
                    "OK"
                } else {
                    "BLOCKED"
                }
            );
            println!(
                "  System Integration Evidence: {}",
                if report.system_integration_ok {
                    "OK"
                } else {
                    "BLOCKED"
                }
            );
            println!(
                "  Upgrade/Rollback Evidence: {}",
                if report.upgrade_rollback_evidence_ok {
                    "OK"
                } else {
                    "BLOCKED"
                }
            );
            println!(
                "  Package Manifest Evidence: {}",
                if report.package_manifest_ok {
                    "OK"
                } else {
                    "BLOCKED"
                }
            );
            println!(
                "  Runtime Heartbeat Evidence: {}",
                if report.runtime_heartbeat_ok {
                    "OK"
                } else {
                    "BLOCKED"
                }
            );
            println!(
                "  Safety Decision Evidence: {}",
                if report.safety_decision_ok {
                    "OK"
                } else {
                    "BLOCKED"
                }
            );
            println!(
                "  Pre-Sale Ready: {}",
                if report.pre_sale_ready { "YES" } else { "NO" }
            );
            if !report.blockers.is_empty() {
                println!("  Sale Blockers:");
                for blocker in &report.blockers {
                    println!("    - {:?}: {}", blocker.gate, blocker.message);
                    println!("      remediation: {}", blocker.remediation);
                }
            }
            if !report.issues.is_empty() {
                println!("  Issues:");
                for issue in &report.issues {
                    println!("    - {}", issue);
                }
            }
            if !report.recommendations.is_empty() {
                println!("  Recommendations:");
                for rec in &report.recommendations {
                    println!("    - {}", rec);
                }
            }
        }
        Commands::Config { action } => {
            let config_store = ConfigStore::new(home.join("config"));
            match action {
                ConfigAction::Show => {
                    let config = config_store.load_config()?;
                    println!("{}", serde_json::to_string_pretty(&config)?);
                }
                ConfigAction::Set { key, value } => {
                    let mut config = config_store.load_config()?;
                    match key.as_str() {
                        "server_url" => config.server_url = value.clone(),
                        "command_policy" => {
                            config.command_policy = match value.as_str() {
                                "autonomous" => product_agentx::config::CommandPolicy::Autonomous,
                                "strict" => product_agentx::config::CommandPolicy::Strict,
                                "confirm_first" => {
                                    product_agentx::config::CommandPolicy::ConfirmFirst
                                }
                                _ => product_agentx::config::CommandPolicy::Strict,
                            };
                        }
                        "runtime_mode" => {
                            config.runtime_mode = match value.as_str() {
                                "standalone" => product_agentx::config::RuntimeMode::Standalone,
                                "platform_connected" => {
                                    product_agentx::config::RuntimeMode::PlatformConnected
                                }
                                "hybrid" => product_agentx::config::RuntimeMode::Hybrid,
                                _ => product_agentx::config::RuntimeMode::Standalone,
                            };
                        }
                        "task_poll_interval_ms" => {
                            config.task_poll_interval_ms =
                                value.parse::<u64>().map_err(|error| {
                                    format!("invalid task_poll_interval_ms '{}': {}", value, error)
                                })?;
                        }
                        "llm.protocol" => {
                            config.llm.protocol = serde_json::from_value(
                                serde_json::Value::String(value.clone()),
                            )
                            .map_err(|error| {
                                format!("invalid llm.protocol '{}': {}", value, error)
                            })?;
                        }
                        "llm.model" => config.llm.model = value.clone(),
                        "llm.base_url" => config.llm.base_url = value.clone(),
                        "llm.api_key" => {
                            // B-2(lead review):no-master-key,api_key 明文存,不再 require vault: 前缀。
                            config.llm.api_key = value.clone();
                        }
                        "llm.max_tokens" => {
                            config.llm.max_tokens = Some(value.parse::<u32>().map_err(|error| {
                                format!("invalid llm.max_tokens '{}': {}", value, error)
                            })?);
                        }
                        _ => {
                            eprintln!("Unknown config key: {}", key);
                            std::process::exit(1);
                        }
                    }
                    config_store.save_config(&config)?;
                    println!("Config updated: {} = {}", key, value);
                }
            }
        }
        Commands::Register {
            organization_id,
            fleet_id,
            endpoint,
            credential_ref,
            mode,
        } => {
            let identity_bootstrap = IdentityBootstrap::new(home.join("identity"));
            let identity = identity_bootstrap.load()?;

            let flow = RegistrationFlow::new(home.join("registration"));
            let connect_mode = match mode.as_str() {
                "platform_connected" => RuntimeConnectMode::PlatformConnected,
                "hybrid" => RuntimeConnectMode::Hybrid,
                _ => RuntimeConnectMode::Standalone,
            };

            if let Some(credential_ref) = credential_ref.as_deref() {
                let config_store = ConfigStore::new(home.join("config"));
                let mut config = config_store.load_config()?;
                config.server_url = endpoint.clone().unwrap_or(config.server_url);
                config_store.save_config(&config)?;
                let vault_dir = home.join("vault");
                std::fs::create_dir_all(&vault_dir)?;
                std::fs::write(
                    vault_dir.join("enterprise-os-credential-ref"),
                    credential_ref,
                )?;
            }

            let result = match flow
                .register_async(
                    &identity.agin,
                    &identity.issuer,
                    &identity.version,
                    &identity.fingerprint,
                    connect_mode,
                    endpoint.as_deref(),
                    organization_id.as_deref(),
                    fleet_id.as_deref(),
                )
                .await
            {
                Ok(result) => result,
                Err(err) => {
                    eprintln!(
                        "Registration failed: {}",
                        product_agentx::registration::RegistrationFlow::sanitize_error_message(
                            &err.to_string()
                        )
                    );
                    if let Ok(persisted) = flow.load_registration() {
                        if let Some(detail) = persisted.failure_detail {
                            eprintln!("  Failure Kind: {:?}", detail.kind);
                            eprintln!("  Retryable: {}", detail.retryable);
                            eprintln!("  Remediation: {}", detail.remediation);
                            if let Some(status) = detail.http_status {
                                eprintln!("  HTTP Status: {}", status);
                            }
                        }
                    }
                    return Err(Box::new(err));
                }
            };

            if let Some(ref org_id) = result.organization_id {
                flow.bind_organization(
                    org_id,
                    org_id,
                    AgentRole::Worker,
                    result.environment.as_deref().unwrap_or("production"),
                )?;
            }
            if let (Some(fid), Some(org)) = (
                result.fleet_id.as_deref(),
                result.organization_id.as_deref(),
            ) {
                flow.bind_fleet(fid, fid, org)?;
            }
            if let (Some(org), Some(credential_ref), Some(endpoint)) = (
                result.organization_id.as_deref(),
                result.credential_ref.as_deref(),
                result.platform_endpoint.as_deref(),
            ) {
                flow.connect_platform(endpoint, org, result.fleet_id.as_deref(), credential_ref)?;
            }

            println!("Registration completed");
            println!("  Status: {:?}", result.status);
            println!("  AGIN: {}", result.agin);
        }
        Commands::Upgrade { to_version } => {
            let identity_bootstrap = IdentityBootstrap::new(home.join("identity"));
            let identity = identity_bootstrap.load()?;

            let mut executor = UpgradeExecutor::new(home.clone());
            let plan = executor.create_plan(&identity.version, &to_version, None, &[])?;
            println!(
                "Upgrade plan created: {} -> {}",
                plan.from_version, plan.to_version
            );

            let result = executor.execute()?;
            println!("Upgrade completed: {:?}", result.status);
        }
        Commands::Rollback => {
            let mut executor = UpgradeExecutor::new(home.clone());
            executor.load_latest_plan()?;
            let result = executor.rollback()?;
            if result.success {
                println!(
                    "Rollback completed: {} -> {}",
                    result.from_version, result.to_version
                );
            } else {
                println!("Rollback failed: {:?}", result.error);
            }
        }
        Commands::Version => {
            println!("AGENT X v0.1.0");
            println!("Product: Agent Terminal Delivery");
        }
        Commands::Evidence { action } => {
            let evidence_store = EvidenceStore::new(home.clone());
            match action {
                EvidenceAction::List => {
                    let evidence_list = evidence_store.list_evidence()?;
                    if evidence_list.is_empty() {
                        println!("No evidence records found");
                    } else {
                        for ev in &evidence_list {
                            println!(
                                "[{}] {:?} - {} ({})",
                                ev.evidence_id, ev.evidence_type, ev.description, ev.agin
                            );
                        }
                    }
                }
                EvidenceAction::Audit { agin } => {
                    let entries = evidence_store.list_audit_entries(agin.as_deref())?;
                    if entries.is_empty() {
                        println!("No audit entries found");
                    } else {
                        for entry in &entries {
                            println!(
                                "[{}] {} - {} by {}",
                                entry.entry_id, entry.action, entry.agin, entry.actor
                            );
                        }
                    }
                }
                EvidenceAction::Acceptance => {
                    let identity_bootstrap = IdentityBootstrap::new(home.join("identity"));
                    let identity = identity_bootstrap.load()?;

                    let install_pipeline = InstallPipeline::new(home.clone());
                    let self_check = install_pipeline.run_self_check(&identity.agin);

                    let doctor_home = home.clone();
                    let doctor_agin = identity.agin.clone();
                    let doctor_version = identity.version.clone();
                    let doctor = tokio::task::spawn_blocking(move || {
                        RuntimeShell::new(doctor_home).run_doctor(&doctor_agin, &doctor_version)
                    })
                    .await
                    .map_err(|error| format!("acceptance doctor task failed: {error}"))?;
                    let mut blockers: Vec<String> = self_check
                        .blockers
                        .iter()
                        .map(|blocker| format!("{}: {}", blocker.check_name, blocker.message))
                        .collect();
                    blockers.extend(
                        doctor
                            .blockers
                            .iter()
                            .map(|blocker| format!("{:?}: {}", blocker.gate, blocker.message)),
                    );
                    blockers.sort();
                    blockers.dedup();
                    let mut evidence_list = evidence_store.list_evidence()?;
                    let install_ok = evidence_list.iter().any(|item| {
                        item.evidence_type == EvidenceType::InstallCompleted
                            && item.checksum_valid()
                    });
                    if self_check.overall_status == product_agentx::install::CheckStatus::Pass
                        && !evidence_list.iter().any(|item| {
                            item.evidence_type == EvidenceType::SelfCheckPassed
                                && item.checksum_valid()
                        })
                    {
                        let evidence = DeliveryEvidence::new(
                            EvidenceType::SelfCheckPassed,
                            &identity.agin,
                            &identity.version,
                            "Agent installation self-check passed",
                            serde_json::to_value(&self_check)?,
                        );
                        evidence_store.save_evidence(&evidence)?;
                        evidence_list.push(evidence);
                    }
                    let report = AcceptanceReport::generate_complete_with_readiness(
                        &identity.agin,
                        &identity.version,
                        AcceptanceGateStatus {
                            install_ok,
                            self_check_ok: self_check.overall_status
                                == product_agentx::install::CheckStatus::Pass,
                            registration_ok: doctor.registration_ok,
                            runtime_ok: doctor.runtime_ok && doctor.runtime_heartbeat_ok,
                            package_ok: doctor.package_manifest_ok,
                            secrets_ok: doctor.credential_security_ok,
                            upgrade_ok: doctor.upgrade_rollback_evidence_ok,
                            rollback_ok: doctor.upgrade_rollback_evidence_ok,
                            safety_ok: doctor.safety_decision_ok,
                        },
                        vec![],
                        evidence_list
                            .iter()
                            .map(|item| item.evidence_id.clone())
                            .collect(),
                        blockers,
                        Some(doctor.pre_sale_ready),
                    );
                    evidence_store.save_acceptance_report(&report)?;

                    println!("Acceptance Report: {}", report.report_id);
                    println!(
                        "  Overall: {}",
                        if report.overall_accepted {
                            "ACCEPTED"
                        } else {
                            "REJECTED"
                        }
                    );
                    println!(
                        "  Install: {}",
                        if report.install_ok { "OK" } else { "FAIL" }
                    );
                    println!(
                        "  Self-Check: {}",
                        if report.self_check_ok { "OK" } else { "FAIL" }
                    );
                    println!(
                        "  Registration: {}",
                        if report.registration_ok { "OK" } else { "FAIL" }
                    );
                    println!(
                        "  Runtime: {}",
                        if report.runtime_ok { "OK" } else { "FAIL" }
                    );
                    println!(
                        "  Upgrade/Rollback: {}",
                        if report.upgrade_ok && report.rollback_ok {
                            "OK"
                        } else {
                            "FAIL"
                        }
                    );
                    println!(
                        "  Package: {}",
                        if report.package_ok { "OK" } else { "FAIL" }
                    );
                    println!(
                        "  Secrets: {}",
                        if report.secrets_ok { "OK" } else { "FAIL" }
                    );
                    println!("  Safety: {}", if report.safety_ok { "OK" } else { "FAIL" });
                    println!(
                        "  Pre-Sale Ready: {}",
                        if report.pre_sale_ready { "YES" } else { "NO" }
                    );
                    if !report.required_blockers.is_empty() {
                        println!("  Required Blockers:");
                        for blocker in &report.required_blockers {
                            println!("    - {}", blocker);
                        }
                    }
                }
                EvidenceAction::FourProductDelivery { order_id } => {
                    let report_home = home.clone();
                    let report_json =
                        tokio::task::spawn_blocking(move || -> Result<String, String> {
                            let report = build_four_product_delivery_report(&report_home, order_id)
                                .map_err(|error| error.to_string())?;
                            let report_path = report_home
                                .join("delivery")
                                .join("four_product_delivery_report.json");
                            std::fs::create_dir_all(
                                report_path.parent().ok_or_else(|| {
                                    "delivery report path has no parent".to_string()
                                })?,
                            )
                            .map_err(|error| error.to_string())?;
                            let json = serde_json::to_string_pretty(&report)
                                .map_err(|error| error.to_string())?;
                            std::fs::write(&report_path, &json)
                                .map_err(|error| error.to_string())?;
                            Ok(json)
                        })
                        .await
                        .map_err(|error| {
                            format!("four-product delivery report task failed: {error}")
                        })??;
                    println!("{}", report_json);
                }
                EvidenceAction::CommercialDelivery { tier, order_id } => {
                    let delivery_tier = parse_commercial_delivery_tier(&tier)?;
                    let report_home = home.clone();
                    let report_json =
                        tokio::task::spawn_blocking(move || -> Result<String, String> {
                            let report = build_commercial_delivery_report(
                                &report_home,
                                delivery_tier,
                                order_id,
                            );
                            let report_path =
                                report_home.join("delivery").join(match delivery_tier {
                                    CommercialDeliveryTier::Free => {
                                        "commercial_delivery_free_report.json"
                                    }
                                    CommercialDeliveryTier::Paid => {
                                        "commercial_delivery_paid_report.json"
                                    }
                                    CommercialDeliveryTier::Enterprise => {
                                        "commercial_delivery_enterprise_report.json"
                                    }
                                });
                            std::fs::create_dir_all(
                                report_path.parent().ok_or_else(|| {
                                    "delivery report path has no parent".to_string()
                                })?,
                            )
                            .map_err(|error| error.to_string())?;
                            let json = serde_json::to_string_pretty(&report)
                                .map_err(|error| error.to_string())?;
                            std::fs::write(&report_path, &json)
                                .map_err(|error| error.to_string())?;
                            std::fs::write(
                                report_home
                                    .join("delivery")
                                    .join("commercial_delivery_report.json"),
                                &json,
                            )
                            .map_err(|error| error.to_string())?;
                            Ok(json)
                        })
                        .await
                        .map_err(|error| {
                            format!("commercial delivery report task failed: {error}")
                        })??;
                    println!("{}", report_json);
                }
            }
        }
        Commands::Platform { action } => {
            let mut client = PlatformClient::new(home.join("platform"));
            match action {
                PlatformAction::Connect { endpoint } => {
                    let ep =
                        product_agentx::platform::PlatformEndpoint::try_from_base_url(&endpoint)?;
                    client.connect_with_health_check(&ep).await?;
                    if let Some(api_key) = product_agentx::platform::runtime_agent_api_key() {
                        let identity_bootstrap = IdentityBootstrap::new(home.join("identity"));
                        let identity = identity_bootstrap.load()?;
                        client
                            .authenticate_http(
                                &identity.agin,
                                &identity.fingerprint,
                                &identity.issuer,
                                &identity.version,
                                &identity.instance_id,
                                &api_key,
                            )
                            .await?;
                        println!("Platform connected and authenticated: {}", endpoint);
                    } else {
                        println!("Platform connected: {}", endpoint);
                    }
                }
                PlatformAction::Auth { agin } => {
                    let api_key = product_agentx::platform::runtime_agent_api_key()
                        .ok_or("AX_AUTH_KEY is required")?;
                    let identity_bootstrap = IdentityBootstrap::new(home.join("identity"));
                    let identity = identity_bootstrap.load()?;
                    client.load_session()?;
                    client
                        .authenticate_http(
                            &agin,
                            &identity.fingerprint,
                            &identity.issuer,
                            &identity.version,
                            &identity.instance_id,
                            &api_key,
                        )
                        .await?;
                    println!("Authenticated to platform");
                }
                PlatformAction::Heartbeat => {
                    let identity_bootstrap = IdentityBootstrap::new(home.join("identity"));
                    let identity = identity_bootstrap.load()?;
                    client.load_session()?;
                    let resp = client
                        .send_heartbeat_http(&identity.agin, &identity.instance_id, "healthy", 0, 0)
                        .await?;
                    println!(
                        "Heartbeat sent: {}",
                        if resp.acknowledged { "ACK" } else { "NACK" }
                    );
                }
                PlatformAction::Poll => {
                    client.load_session()?;
                    let tasks = client.poll_tasks_http().await?;
                    println!("Commands polled: {}", tasks.len());
                    for task in tasks {
                        println!("  {} {}", task.task_id, task.task_type);
                    }
                }
                PlatformAction::Ack { command_id, status } => {
                    let identity_bootstrap = IdentityBootstrap::new(home.join("identity"));
                    let identity = identity_bootstrap.load()?;
                    client.load_session()?;
                    let status = match status.as_str() {
                        "completed" => TaskAckStatus::Completed,
                        "failed" => TaskAckStatus::Failed,
                        "rejected" => TaskAckStatus::Rejected,
                        "delivered" => TaskAckStatus::Accepted,
                        other => {
                            return Err(format!(
                                "invalid ack status: {other}; expected completed, failed, rejected, or delivered"
                            )
                            .into())
                        }
                    };
                    client
                        .ack_task_http(
                            &command_id,
                            &identity.agin,
                            status,
                            Some(serde_json::json!({"source":"agentx-cli"})),
                            None,
                        )
                        .await?;
                    println!("Command receipt sent: {}", command_id);
                }
                PlatformAction::Disconnect => {
                    client.disconnect()?;
                    println!("Platform disconnected");
                }
            }
        }
        Commands::System { action } => {
            let mut sys = SystemIntegration::new(home.join("system"));
            match action {
                SystemAction::InstallService => {
                    sys.load_state()?;
                    let config =
                        ServiceConfig::for_agentx(&home.to_string_lossy(), "/usr/local/bin/agentx");
                    let info = sys.install_service(&config)?;
                    println!("Service installed: {}", info.service_name);
                    println!("  Name: {}", info.service_name);
                    println!("  Status: {:?}", info.status);
                    println!("  Scope: {:?}", info.scope);
                    if info.scope == ServiceScope::User {
                        println!("  Fallback: user-mode service installed because system service was unavailable");
                    }

                    if let Ok(identity) = IdentityBootstrap::new(home.join("identity")).load() {
                        let evidence_store = EvidenceStore::new(home.clone());
                        evidence_store.save_evidence(&DeliveryEvidence::new(
                            EvidenceType::InstallCompleted,
                            &identity.agin,
                            &identity.version,
                            "AGENT X service installation completed",
                            serde_json::json!({
                                "service_name": info.service_name,
                                "status": info.status,
                                "scope": info.scope,
                                "user_mode_fallback": info.scope == ServiceScope::User,
                            }),
                        ))?;
                        evidence_store.save_audit_entry(&AuditTrailEntry::new(
                            &identity.agin,
                            "install_service",
                            "agentx-cli",
                            Some(format!("service installed with {:?} scope", info.scope)),
                        ))?;
                    }
                }
                SystemAction::UninstallService => {
                    sys.load_state()?;
                    let service = sys.state().service.clone();
                    sys.uninstall_service()?;
                    println!("Service uninstalled");
                    if let Some(service) = service.as_ref() {
                        println!("  Name: {}", service.service_name);
                        println!("  Scope: {:?}", service.scope);
                    }

                    if let Ok(identity) = IdentityBootstrap::new(home.join("identity")).load() {
                        let evidence_store = EvidenceStore::new(home.clone());
                        evidence_store.save_evidence(&DeliveryEvidence::new(
                            EvidenceType::UninstallCompleted,
                            &identity.agin,
                            &identity.version,
                            "AGENT X service uninstallation completed",
                            serde_json::json!({
                                "service_name": service.as_ref().map(|item| item.service_name.clone()),
                                "scope": service.as_ref().map(|item| item.scope),
                                "status": "uninstalled"
                            }),
                        ))?;
                        evidence_store.save_audit_entry(&AuditTrailEntry::new(
                            &identity.agin,
                            "uninstall_service",
                            "agentx-cli",
                            Some("service uninstalled".to_string()),
                        ))?;
                    }
                }
                SystemAction::EnableAutoStart => {
                    let config =
                        ServiceConfig::for_agentx(&home.to_string_lossy(), "/usr/local/bin/agentx");
                    sys.enable_auto_start(&config)?;
                    println!("Auto-start enabled");
                }
                SystemAction::DisableAutoStart => {
                    sys.disable_auto_start()?;
                    println!("Auto-start disabled");
                }
                SystemAction::ServiceStatus => {
                    sys.load_state()?;
                    let live_status = sys.refresh_service_status();
                    let state = sys.state();
                    println!("System Integration Status");
                    println!("  Service Installed: {}", state.service.is_some());
                    println!("  Service Status: {:?}", live_status);
                    if let Some(service) = &state.service {
                        println!(
                            "  PID: {}",
                            service
                                .pid
                                .map(|pid| pid.to_string())
                                .unwrap_or_else(|| "n/a".to_string())
                        );
                    }
                    println!("  Auto Start: {}", state.auto_start.enabled);
                    println!("  OS: {:?}", state.platform);
                }
            }
        }
        Commands::Delivery { action } => {
            let mut mgr = DeliveryManager::new(home.join("delivery"));
            mgr.load_profile().ok();
            match action {
                DeliveryAction::BindEos {
                    organization_id,
                    fleet_id,
                    api_endpoint,
                } => {
                    let auth_token_ref = require_env("AGENTX_AUTH_TOKEN_REF")?;
                    if mgr.profile().is_none() {
                        let identity_bootstrap = IdentityBootstrap::new(home.join("identity"));
                        let identity = identity_bootstrap.load()?;
                        mgr.create_profile(
                            &identity.agin,
                            &identity.version,
                            product_agentx::delivery::DeliveryMode::MultiProduct,
                        )?;
                    }
                    let result = mgr.bind_enterprise_os(&EnterpriseOSDeliveryConfig {
                        organization_id,
                        fleet_id,
                        api_endpoint,
                        auth_token_ref,
                        task_poll_interval_ms: 5000,
                        command_endpoint: String::new(),
                        event_webhook: None,
                        role: product_agentx::registration::AgentRole::Worker,
                    })?;
                    println!("ENTERPRISE_OS bound: {:?}", result.binding_id);
                }
                DeliveryAction::BindIm {
                    organization_id,
                    api_endpoint,
                } => {
                    let auth_token_ref = require_env("AGENTX_AUTH_TOKEN_REF")?;
                    if mgr.profile().is_none() {
                        let identity_bootstrap = IdentityBootstrap::new(home.join("identity"));
                        let identity = identity_bootstrap.load()?;
                        mgr.create_profile(
                            &identity.agin,
                            &identity.version,
                            product_agentx::delivery::DeliveryMode::MultiProduct,
                        )?;
                    }
                    let result = mgr.bind_im(&IMDeliveryConfig {
                        organization_id,
                        user_id: None,
                        api_endpoint,
                        auth_token_ref,
                        presence_mode: product_agentx::delivery::IMPresenceMode::OnDemand,
                        message_endpoint: String::new(),
                        notification_endpoint: None,
                    })?;
                    println!("IM bound: {:?}", result.binding_id);
                }
                DeliveryAction::BindEcomm {
                    merchant_id,
                    api_endpoint,
                } => {
                    let auth_token_ref = require_env("AGENTX_AUTH_TOKEN_REF")?;
                    if mgr.profile().is_none() {
                        let identity_bootstrap = IdentityBootstrap::new(home.join("identity"));
                        let identity = identity_bootstrap.load()?;
                        mgr.create_profile(
                            &identity.agin,
                            &identity.version,
                            product_agentx::delivery::DeliveryMode::MultiProduct,
                        )?;
                    }
                    let result = mgr.bind_ecomm(&ECOMMDeliveryConfig {
                        merchant_id,
                        platform_id: None,
                        api_endpoint,
                        auth_token_ref,
                        store_scope: product_agentx::delivery::ECOMMStoreScope::SingleStore,
                        order_endpoint: String::new(),
                        product_endpoint: None,
                    })?;
                    println!("ECOMM bound: {:?}", result.binding_id);
                }
                DeliveryAction::ImportHandoffReceipt { file } => {
                    if mgr.profile().is_none() {
                        let identity_bootstrap = IdentityBootstrap::new(home.join("identity"));
                        let (agin, version) = identity_bootstrap
                            .load()
                            .map(|identity| (identity.agin, identity.version))
                            .unwrap_or_else(|_| {
                                (
                                    "agin-local-delivery-import".to_string(),
                                    "0.1.0".to_string(),
                                )
                            });
                        mgr.create_profile(
                            &agin,
                            &version,
                            product_agentx::delivery::DeliveryMode::MultiProduct,
                        )?;
                    }
                    let content = std::fs::read_to_string(&file)?;
                    let receipt: LocalDeliveryHandoffReceipt = serde_json::from_str(&content)?;
                    let result = mgr.import_local_handoff_receipt(receipt)?;
                    println!(
                        "{:?} handoff receipt imported: {}",
                        result.product, result.request_id
                    );
                }
                DeliveryAction::Unbind { product } => {
                    let pl = match product.to_lowercase().as_str() {
                        "eos" | "enterprise_os" => {
                            product_agentx::delivery::ProductLine::EnterpriseOS
                        }
                        "im" => product_agentx::delivery::ProductLine::IM,
                        "ecomm" => product_agentx::delivery::ProductLine::ECOMM,
                        _ => {
                            eprintln!("Unknown product: {}. Use: eos, im, ecomm", product);
                            std::process::exit(1);
                        }
                    };
                    mgr.unbind(&pl)?;
                    println!("Unbound from {:?}", pl);
                }
                DeliveryAction::List => {
                    let bindings = mgr.list_bindings();
                    if bindings.is_empty() {
                        println!("No delivery bindings");
                    } else {
                        for b in &bindings {
                            println!("  {:?}: {} ({:?})", b.product, b.api_base_url, b.status);
                        }
                    }
                }
                DeliveryAction::RunAcceptance {
                    organization_id,
                    environment,
                    product_line,
                    license_id,
                    entitlement_id,
                    deploy_token_ref,
                    signature,
                    fleet_id,
                    agent_name,
                    version,
                    to_version,
                    features,
                } => {
                    let feature_list = features
                        .split(',')
                        .map(str::trim)
                        .filter(|feature| !feature.is_empty())
                        .map(ToString::to_string)
                        .collect::<Vec<_>>();
                    let entitlement = EntitlementConfig {
                        license_id,
                        entitlement_id,
                        deploy_token_ref,
                        subject: EntitlementSubject {
                            organization_id,
                            environment,
                            product_line,
                            fleet_id,
                        },
                        issued_at: chrono::Utc::now(),
                        expires_at: Some(chrono::Utc::now() + chrono::Duration::days(7)),
                        features: feature_list,
                        signature: Some(signature),
                    };
                    let report = LocalDeliveryLoop::new(home.clone())
                        .run_install_self_check_status_upgrade_rollback(
                            &agent_name,
                            &version,
                            &to_version,
                            entitlement,
                        )?;
                    let report_dir = home.join("delivery");
                    std::fs::create_dir_all(&report_dir)?;
                    let report_path =
                        report_dir.join("agentx-installer-upgrade-health-acceptance.json");
                    std::fs::write(&report_path, serde_json::to_string_pretty(&report)?)?;
                    println!("AGENT X delivery acceptance loop accepted");
                    println!("  AGIN: {}", report.agin);
                    println!("  Instance: {}", report.instance_id);
                    println!("  Runtime: {:?}", report.runtime_status.health_status);
                    println!("  Upgrade: {:?}", report.upgrade_plan.status);
                    println!("  Rollback: {}", report.rollback_result.success);
                    println!("  Watchdog: {}", report.watchdog.is_healthy);
                    println!("  Evidence Count: {}", report.evidence_count);
                    println!("  Report: {}", report_path.display());
                }
            }
        }
        Commands::Wizard => {
            let mut wizard = SetupWizard::new(home.clone());
            wizard.load_state().ok();

            if wizard.current_step() == product_agentx::setup::SetupStep::Complete {
                println!("Setup already completed. Use 'agentx status' to check.");
                return Ok(());
            }

            let identity_bootstrap = IdentityBootstrap::new(home.join("identity"));
            let agent_name = if let Ok(identity) = identity_bootstrap.load() {
                identity.issuer.clone()
            } else {
                "agent".to_string()
            };

            let result = SetupWizard::quick_setup(
                home,
                &agent_name,
                "0.1.0",
                product_agentx::config::RuntimeMode::Standalone,
            )?;

            println!("Setup completed");
            if let Some(agin) = result.agin {
                println!("  AGIN: {}", agin);
            }
            println!("  Runtime Mode: {:?}", result.runtime_mode);
            println!("  Steps: {}/7", result.steps_completed.len());
            if !result.errors.is_empty() {
                println!("  Warnings:");
                for e in &result.errors {
                    println!("    - {}", e);
                }
            }
        }
        Commands::Watchdog { action } => {
            let mut watchdog =
                product_agentx::watchdog::ProcessWatchdog::new(home.join("watchdog"));
            match action {
                WatchdogAction::Start => {
                    watchdog.start_watch()?;
                    println!("Watchdog started, pid: {}", std::process::id());
                }
                WatchdogAction::Stop => {
                    let _ = watchdog.load_state();
                    watchdog.stop_watch()?;
                    println!("Watchdog stopped");
                }
                WatchdogAction::Status => {
                    let _ = watchdog.load_state();
                    if watchdog.is_running() {
                        let proc = watchdog.process().unwrap();
                        println!("Watchdog: active");
                        println!("  PID: {}", proc.pid);
                        println!("  Restarts: {}", proc.restart_count);
                        println!("  State: {:?}", proc.state);
                    } else {
                        println!("Watchdog: inactive");
                    }
                }
                WatchdogAction::Report => {
                    let _ = watchdog.load_state();
                    let report = watchdog.generate_report();
                    println!("Watchdog Report");
                    println!("  State: {:?}", report.state);
                    println!("  Healthy: {}", report.is_healthy);
                    println!("  Total Restarts: {}", report.total_restarts);
                    println!("  Recent Crashes: {}", report.recent_crashes.len());
                    if !report.recommendations.is_empty() {
                        println!("  Recommendations:");
                        for rec in &report.recommendations {
                            println!("    - {}", rec);
                        }
                    }
                }
            }
        }
        Commands::Conflict { action } => {
            let mut detector =
                product_agentx::conflict::InstanceConflictDetector::new(home.join("conflict"));
            match action {
                ConflictAction::Register { agin } => {
                    let _ = detector.load_registry();
                    let instance = product_agentx::conflict::InstanceInfo::new(
                        &agin,
                        home.to_str().unwrap_or("."),
                    );
                    detector.register_local(instance)?;
                    println!("Instance registered: {}", agin);
                }
                ConflictAction::Unregister => {
                    let _ = detector.load_registry();
                    detector.unregister_local()?;
                    println!("Instance unregistered");
                }
                ConflictAction::Check => {
                    let _ = detector.load_registry();
                    let report = detector.detect_conflicts();
                    println!("Conflict Report");
                    println!("  Has Conflicts: {}", report.has_conflicts);
                    println!("  Is Primary: {}", report.is_primary);
                    println!("  Running Instances: {}", report.running_instances.len());
                    if !report.conflicts.is_empty() {
                        println!("  Conflicts:");
                        for c in &report.conflicts {
                            println!(
                                "    [{:?}] {:?} - {}",
                                c.conflict_type, c.severity, c.detail
                            );
                        }
                    }
                    if !report.recommendations.is_empty() {
                        println!("  Recommendations:");
                        for rec in &report.recommendations {
                            println!("    - {}", rec);
                        }
                    }
                }
                ConflictAction::Cleanup => {
                    let _ = detector.load_registry();
                    let cleaned = detector.cleanup_stale()?;
                    if cleaned.is_empty() {
                        println!("No stale instances found");
                    } else {
                        println!("Cleaned {} stale instance(s)", cleaned.len());
                    }
                }
            }
        }
        Commands::Network => {
            let checker = product_agentx::runtime::NetworkHealthChecker::new();
            let report = checker.run_checks_sync();
            println!("Network Health Report");
            println!("  Overall: {:?}", report.overall_status);
            println!(
                "  DNS: {}",
                if report.dns_resolution_ok {
                    "OK"
                } else {
                    "FAIL"
                }
            );
            println!(
                "  Internet: {}",
                if report.internet_reachable {
                    "OK"
                } else {
                    "FAIL"
                }
            );
            println!(
                "  Platform: {}",
                if report.platform_reachable {
                    "OK"
                } else {
                    "N/A"
                }
            );
            if let Some(latency) = report.avg_latency_ms {
                println!("  Avg Latency: {}ms", latency);
            }
            if let Some(loss) = report.packet_loss_percent {
                println!("  Packet Loss: {:.1}%", loss);
            }
            for probe in &report.probes {
                println!(
                    "  [{}] {} - {} ({}ms)",
                    probe.endpoint_label,
                    if probe.reachable { "OK" } else { "FAIL" },
                    probe.url,
                    probe.latency_ms.unwrap_or(0)
                );
            }
            if !report.recommendations.is_empty() {
                println!("  Recommendations:");
                for rec in &report.recommendations {
                    println!("    - {}", rec);
                }
            }
        }
        Commands::Firewall { action } => {
            use agentx_mechanism::firewall::FirewallPolicy;
            // 首版基础策略：default-deny inbound + established/related + loopback + outbound accept。
            // 入站放行留空（最安全默认）；后续按声明叠加。WireGuard = phase2 不做。
            let policy = FirewallPolicy::new();
            match action {
                FirewallAction::Show => {
                    print!("{}", policy.render_nft_ruleset());
                }
                FirewallAction::Apply => {
                    agentx_mechanism::firewall::apply_firewall_policy(&policy)
                        .map_err(|e| format!("firewall apply failed: {e}"))?;
                    println!("AgentOS X firewall applied (table inet agentx_fw).");
                }
            }
        }
        Commands::HostGuardianManifest {
            product_name,
            artifact_path,
            service_manager,
            service_name,
        } => {
            let identity = IdentityBootstrap::new(home.join("identity")).load()?;
            let manifest = product_agentx::manifest::host_guardian_manifest_from_artifact(
                &product_name,
                &identity.version,
                &identity.agin,
                &identity.instance_id,
                PathBuf::from(&artifact_path),
                &service_manager,
                &service_name,
                Some("system/system_integration.json".to_string()),
            )?;
            product_agentx::manifest::validate_host_guardian_current(&manifest)
                .map_err(|reason| format!("host guardian manifest rejected: {reason}"))?;
            let manifest_dir = home.join("manifests");
            std::fs::create_dir_all(&manifest_dir)?;
            let manifest_path = manifest_dir.join("host_guardian_manifest.json");
            std::fs::write(&manifest_path, serde_json::to_string_pretty(&manifest)?)?;
            println!("Host Guardian Manifest Created");
            println!("  Product: {}", manifest.product);
            println!("  Version: {}", manifest.version);
            println!("  Platform: {}", manifest.target_triple);
            println!("  Artifact: {}", manifest.artifact_path);
            println!("  Size: {}", manifest.size_bytes);
            println!("  Manifest: {}", manifest_path.display());
        }
        Commands::Package {
            product_name,
            version,
            release_name,
            source_dir,
            tier,
        } => {
            let packager = product_agentx::packager::ReleasePackager::new(home.join("releases"));
            let notes = product_agentx::packager::ReleaseNotes {
                version: version.clone(),
                product: product_name.clone(),
                summary: format!("Release {} for {}", version, product_name),
                features: vec![],
                fixes: vec![],
                breaking_changes: vec![],
                upgrade_notes: vec![],
                generated_at: chrono::Utc::now(),
            };
            let rel_name = release_name.unwrap_or_else(|| format!("v{}", version));
            let (manifest, results) = packager.create_release(
                &product_name,
                &version,
                &rel_name,
                &notes,
                PathBuf::from(&source_dir),
                None,
            )?;
            println!("Release Package Created");
            println!("  Product: {}", manifest.product);
            println!("  Version: {}", manifest.version);
            println!("  Release: {}", manifest.release_name);
            println!("  Artifacts: {}", results.len());
            for r in &results {
                println!(
                    "    [{}] {} ({} bytes, sha256: {}...)",
                    r.platform.to_target_triple(),
                    r.filename,
                    r.size_bytes,
                    &r.checksum_sha256[..16]
                );
            }
            let transparency =
                product_agentx::manifest::release_transparency_report_with_root(&manifest, Some(&home.join("releases")));
            println!(
                "  Manifest Ready For Distribution: {}",
                if transparency.ready_for_distribution {
                    "YES"
                } else {
                    "NO"
                }
            );
            if !transparency.blockers.is_empty() {
                println!("  Manifest Blockers:");
                for blocker in &transparency.blockers {
                    println!("    - {}", blocker);
                }
            } else {
                let delivery_tier = parse_commercial_delivery_tier(&tier)?;
                let delivery_dir = home.join("delivery");
                std::fs::create_dir_all(&delivery_dir)?;
                let evidence_path = delivery_dir.join(agentx_package_evidence_path(delivery_tier));
                let evidence = serde_json::json!({
                    "product": "agent_x",
                    "tier": delivery_tier,
                    "evidence_type": agentx_package_evidence_type(delivery_tier),
                    "accepted": true,
                    "status": "accepted",
                    "source": "AGENT X/apps/agentx-cli/src/main.rs",
                    "generated_at": chrono::Utc::now().to_rfc3339(),
                    "manifest_version": manifest.version,
                    "release_name": manifest.release_name,
                    "artifact_count": transparency.artifact_count,
                    "expected_platform_count": transparency.expected_platform_count,
                    "checksum_manifest_valid": transparency.checksum_manifest_valid,
                });
                std::fs::write(&evidence_path, serde_json::to_string_pretty(&evidence)?)?;
                println!(
                    "  AGENT X {:?} delivery evidence saved to {}",
                    delivery_tier,
                    evidence_path.display()
                );
            }
        }
        Commands::Sync { direction, peer } => {
            let dir = match direction.as_str() {
                "push" => product_agentx::state_sync::SyncDirection::Push,
                "pull" => product_agentx::state_sync::SyncDirection::Pull,
                _ => product_agentx::state_sync::SyncDirection::Bidirectional,
            };
            let mut mgr =
                product_agentx::state_sync::StateSyncManager::new(home.join("state_sync"));
            let _ = mgr.load_state();
            let record = match dir {
                product_agentx::state_sync::SyncDirection::Push => mgr.sync_push(&peer)?,
                product_agentx::state_sync::SyncDirection::Pull => mgr.sync_pull(&peer)?,
                product_agentx::state_sync::SyncDirection::Bidirectional => {
                    mgr.sync_bidirectional(&peer)?
                }
            };
            mgr.save_state()?;
            println!("State Sync Completed");
            println!("  Direction: {}", direction);
            println!("  Peer: {}", peer);
            println!("  Synced: {} entries", record.entries_synced);
            println!("  Conflicts: {}", record.entries_conflicted);
            println!("  Skipped: {}", record.entries_skipped);
        }
        Commands::Comm { action } => match action {
            CommAction::Init { agin } => {
                let mut mgr =
                    product_agentx::agent_comm::AgentCommManager::new(home.join("agent_comm"));
                mgr.init_profile(&agin);
                mgr.save_state()?;
                println!("Communication initialized for {}", agin);
            }
            CommAction::Report => {
                let mut mgr =
                    product_agentx::agent_comm::AgentCommManager::new(home.join("agent_comm"));
                let _ = mgr.load_state();
                let report = mgr.generate_report();
                println!("Communication Report");
                println!("  Sent: {}", report.total_sent);
                println!("  Received: {}", report.total_received);
                println!("  Acked: {}", report.total_acked);
                println!("  Failed: {}", report.total_failed);
                println!("  Pending: {}", report.pending_count);
                println!("  Peers: {}", report.known_peers);
            }
            CommAction::Send { recipient, payload } => {
                let mut mgr =
                    product_agentx::agent_comm::AgentCommManager::new(home.join("agent_comm"));
                let _ = mgr.load_state();
                let agin = mgr
                    .profile()
                    .map(|p| p.agent_agin.clone())
                    .unwrap_or_default();
                let msg = product_agentx::agent_comm::AgentMessage::new_direct(
                    &agin, &recipient, &payload,
                );
                let msg_id = mgr.send(msg)?;
                mgr.save_state()?;
                println!("Message sent: {}", msg_id);
            }
            CommAction::Subscribe { topic } => {
                let mut mgr =
                    product_agentx::agent_comm::AgentCommManager::new(home.join("agent_comm"));
                let _ = mgr.load_state();
                let sub_id =
                    mgr.subscribe(product_agentx::agent_comm::ChannelType::Topic, Some(&topic));
                mgr.save_state()?;
                println!("Subscribed to topic '{}': {}", topic, sub_id);
            }
        },
        Commands::Memory { action } => match action {
            MemoryAction::Init { agin } => {
                let mut mgr = product_agentx::memory::MemoryManager::new(home.join("memory"));
                mgr.init_profile(&agin);
                mgr.save_state()?;
                println!("Memory initialized for {}", agin);
            }
            MemoryAction::Store {
                key,
                content,
                memory_type,
            } => {
                let mut mgr = product_agentx::memory::MemoryManager::new(home.join("memory"));
                let _ = mgr.load_state();
                let mt = match memory_type.as_str() {
                    "episodic" => product_agentx::memory::MemoryType::Episodic,
                    "procedural" => product_agentx::memory::MemoryType::Procedural,
                    "working" => product_agentx::memory::MemoryType::Working,
                    "long_term" => product_agentx::memory::MemoryType::LongTerm,
                    _ => product_agentx::memory::MemoryType::Semantic,
                };
                let entry = product_agentx::memory::MemoryEntry::new(mt, &key, &content, "cli");
                let id = mgr.store(entry).await?;
                mgr.save_state()?;
                println!("Memory stored: {} (key={})", id, key);
            }
            MemoryAction::Snapshot { label } => {
                let mut mgr = product_agentx::memory::MemoryManager::new(home.join("memory"));
                let _ = mgr.load_state();
                let snap_id = mgr.create_snapshot_with_reason(&label, "cli")?;
                mgr.save_state()?;
                println!("Memory snapshot created: {} (label={})", snap_id, label);
            }
            MemoryAction::Recall { query, limit } => {
                let mut mgr = product_agentx::memory::MemoryManager::new(home.join("memory"));
                let _ = mgr.load_state();
                let results = mgr
                    .recall(
                        product_agentx::memory::MemoryRecallQuery::new(&query).with_limit(limit),
                    )
                    .await;
                println!("{}", serde_json::to_string_pretty(&results)?);
            }
            MemoryAction::Compact => {
                let mut mgr = product_agentx::memory::MemoryManager::new(home.join("memory"));
                let _ = mgr.load_state();
                let cleaned = mgr.compact();
                mgr.save_state()?;
                println!("Memory compacted: {} expired entries removed", cleaned);
            }
            MemoryAction::Report => {
                let mut mgr = product_agentx::memory::MemoryManager::new(home.join("memory"));
                let _ = mgr.load_state();
                let report = mgr.generate_report();
                println!("Memory Report");
                println!("  Total entries: {}", report.total_entries);
                println!("  Expired: {}", report.expired_entries);
                println!(
                    "  Snapshots: {} (active: {})",
                    report.total_snapshots, report.active_snapshots
                );
                println!("  Size: {} bytes", report.total_size_bytes);
            }
        },
        Commands::Skill { action } => match action {
            SkillAction::Load { file } => {
                let mut bootstrap =
                    product_agentx::capability::CapabilityBootstrap::new(home.join("capability"));
                let _ = bootstrap.load_all();
                let result = bootstrap.load_skill_from_file(file)?;
                println!("{}", serde_json::to_string_pretty(&result)?);
            }
            SkillAction::List => {
                let mut bootstrap =
                    product_agentx::capability::CapabilityBootstrap::new(home.join("capability"));
                let _ = bootstrap.load_all();
                println!("{}", serde_json::to_string_pretty(bootstrap.list_skills())?);
            }
            SkillAction::Run { skill_id, context } => {
                let mut bootstrap =
                    product_agentx::capability::CapabilityBootstrap::new(home.join("capability"));
                let _ = bootstrap.load_all();
                let parsed_context: serde_json::Value = serde_json::from_str(&context)?;
                let receipt = bootstrap.run_skill(product_agentx::capability::SkillRunRequest {
                    skill_id: Some(skill_id),
                    task_id: parsed_context
                        .get("task_id")
                        .and_then(|value| value.as_str())
                        .map(|value| value.to_string()),
                    agin: parsed_context
                        .get("agin")
                        .and_then(|value| value.as_str())
                        .unwrap_or("agin-local")
                        .to_string(),
                    scenario: parsed_context
                        .get("scenario")
                        .and_then(|value| value.as_str())
                        .unwrap_or("manual skill run")
                        .to_string(),
                    context: parsed_context,
                    memory_refs: Vec::new(),
                    available_tools: Vec::new(),
                }).await?;
                println!("{}", serde_json::to_string_pretty(&receipt)?);
            }
        },
        Commands::Capability { action } => match action {
            CapabilityAction::List => {
                let mut bootstrap =
                    product_agentx::capability::CapabilityBootstrap::new(home.join("capability"));
                let _ = bootstrap.load_all();
                println!(
                    "{}",
                    serde_json::to_string_pretty(bootstrap.list_capabilities())?
                );
            }
            CapabilityAction::Doctor { agin } => {
                let mut bootstrap =
                    product_agentx::capability::CapabilityBootstrap::new(home.join("capability"));
                let _ = bootstrap.load_all();
                let report = bootstrap.doctor(&agin);
                println!("{}", serde_json::to_string_pretty(&report)?);
            }
        },
        Commands::Llm { action } => match action {
            LlmAction::Configure {
                protocol,
                model,
                base_url,
                // 方案③(kent 拍):LLM 不再走 vault/master_key;vault_label 保留参数位向后兼容但不使用。
                vault_label: _vault_label,
            } => {
                // WP-A 后 agentx 只认协议(LlmProtocol),不认厂商。当次校验 --protocol 合法,
                // 否则写进 llm.json 后 daemon load_from_sidecar 会静默解析失败 → not_configured。
                let _proto: agentx_soul::model_access::client::LlmProtocol =
                    serde_json::from_value(serde_json::Value::String(protocol.clone())).map_err(
                        |_| {
                            format!(
                                "invalid --protocol '{}': must be one of openai_chat / openai_responses / anthropic",
                                protocol
                            )
                        },
                    )?;
                if base_url.trim().is_empty() {
                    return Err("--base-url must not be empty".into());
                }
                // 方案③:api_key 经 env AGENTX_LLM_API_KEY 读入,直接落 ~/.agentx/llm.json(0600)。
                // 不再 require AGENTX_MASTER_KEY、不写 vault——SSH 直达只需 export AGENTX_LLM_API_KEY。
                // 安全靠 0600 文件权限 + agentx 不对外暴露 key(同机 vault 本就防不住 root)。
                let api_key = require_env("AGENTX_LLM_API_KEY")?;
                let llm_json = home.join("llm.json");
                // 父目录 0o700:不让 llm.json 路径被同组/其它用户穿越。
                if let Some(parent) = llm_json.parent() {
                    use std::os::unix::fs::DirBuilderExt;
                    if !parent.exists() {
                        std::fs::DirBuilder::new()
                            .recursive(true)
                            .mode(0o700)
                            .create(parent)?;
                    }
                }
                let record = serde_json::json!({
                    "protocol": protocol,
                    "model": model,
                    "base_url": base_url,
                    "api_key": api_key,
                    "max_tokens": 4096,
                    "updated_at": chrono::Utc::now().to_rfc3339(),
                });
                // 原子地以 0600 创建文件再写 api_key:消除「默认权限创建→后置 chmod」之间
                // 文件 world-readable 的 TOCTOU 窗口(方案③ 安全前提就是 0600 保护 key)。
                {
                    use std::io::Write;
                    use std::os::unix::fs::OpenOptionsExt;
                    let mut f = std::fs::OpenOptions::new()
                        .write(true)
                        .create(true)
                        .truncate(true)
                        .mode(0o600)
                        .open(&llm_json)?;
                    f.write_all(serde_json::to_string_pretty(&record)?.as_bytes())?;
                }
                println!(
                    "LLM configured: protocol={} model={} (stored ~/.agentx/llm.json 0600)",
                    protocol, model
                );

                // 尝试自动重启 systemd daemon，让配置立刻生效
                let (restarted, note) = try_restart_agentx_daemon();
                let status_json = serde_json::json!({
                    "llm_configure": "ok",
                    "protocol": protocol,
                    "model": model,
                    "restarted": restarted,
                    "note": note,
                });
                println!("{}", serde_json::to_string(&status_json)?);
            }
            LlmAction::Check => {
                // 方案③:从 ~/.agentx/llm.json 读配置(含 api_key 明文),不再 require master_key/vault。
                let llm_json = home.join("llm.json");
                let data = std::fs::read_to_string(&llm_json).map_err(|e| {
                    format!("LLM not configured (cannot read {}): {e}", llm_json.display())
                })?;
                let v: serde_json::Value = serde_json::from_str(&data)
                    .map_err(|e| format!("llm.json parse error: {e}"))?;
                let llm_config: product_agentx::config::LlmConfig =
                    serde_json::from_value(v)
                        .map_err(|e| format!("llm.json field error: {e}"))?;
                let _network: std::sync::Arc<dyn agentx_mechanism::network::NetworkAccess> = std::sync::Arc::new(agentx_mechanism::reqwest_network::ReqwestNetwork::new());
                let client = agentx_soul::model_access::client::LlmClient::new(llm_config, _network)?;
                let started_at = std::time::Instant::now();
                let result = client.health_check().await;
                let latency_ms = started_at.elapsed().as_millis() as u64;
                match result {
                    Ok(check) if check.ok => {
                        println!("LLM check: ok");
                        println!("  provider: {}", check.provider);
                        println!("  model: {}", check.model);
                        println!("  base_url: {}", check.base_url);
                        println!("  response_preview: {}", check.response_preview);
                        let out = serde_json::json!({
                            "llm_check": "ok",
                            "provider": check.provider,
                            "model": check.model,
                            "base_url": check.base_url,
                            "latency_ms": latency_ms,
                        });
                        println!("{}", serde_json::to_string(&out)?);
                    }
                    Ok(check) => {
                        let msg = format!(
                            "provider response did not match expected sentinel (provider={} model={} base_url={} preview={})",
                            check.provider, check.model, check.base_url, check.response_preview
                        );
                        eprintln!("LLM check failed: {msg}");
                        let out = serde_json::json!({
                            "llm_check": "failed",
                            "error": msg,
                            "latency_ms": latency_ms,
                        });
                        println!("{}", serde_json::to_string(&out)?);
                        std::process::exit(1);
                    }
                    Err(err) => {
                        let msg = err.to_string();
                        eprintln!("LLM check failed: {msg}");
                        let out = serde_json::json!({
                            "llm_check": "failed",
                            "error": msg,
                            "latency_ms": latency_ms,
                        });
                        println!("{}", serde_json::to_string(&out)?);
                        std::process::exit(1);
                    }
                }
            }
            LlmAction::Show => {
                // 读 ~/.agentx/llm.json 报当前 LLM 摘要;绝不输出 api_key 本体,只报 set 与否。
                let llm_json = home.join("llm.json");
                let out = match std::fs::read_to_string(&llm_json) {
                    Ok(data) => match serde_json::from_str::<serde_json::Value>(&data) {
                        Ok(v) => {
                            let api_key_set = v
                                .get("api_key")
                                .and_then(|x| x.as_str())
                                .map(|s| !s.trim().is_empty())
                                .unwrap_or(false);
                            serde_json::json!({
                                "llm": "configured",
                                "protocol": v.get("protocol").and_then(|x| x.as_str()).unwrap_or_default(),
                                "model": v.get("model").and_then(|x| x.as_str()).unwrap_or_default(),
                                "base_url": v.get("base_url").and_then(|x| x.as_str()).unwrap_or_default(),
                                "api_key_set": api_key_set,
                            })
                        }
                        Err(_) => serde_json::json!({ "llm": "not_configured" }),
                    },
                    Err(_) => serde_json::json!({ "llm": "not_configured" }),
                };
                println!("{}", serde_json::to_string(&out)?);
            }
            LlmAction::SetLlmRouting { json_file } => {
                // 读取 JSON 文件 → 解析 LlmRoutingConfig → validate() → 写 0600 llm_routing.json。
                let data = std::fs::read_to_string(&json_file)
                    .map_err(|e| format!("无法读取 {json_file}: {e}"))?;
                let cfg: agentx_soul::model_access::routing::LlmRoutingConfig =
                    serde_json::from_str(&data)
                        .map_err(|e| format!("JSON 解析失败: {e}"))?;
                cfg.validate().map_err(|e| format!("路由配置校验失败: {e}"))?;
                cfg.save_to_sidecar(&home)
                    .map_err(|e| format!("写入 llm_routing.json 失败: {e}"))?;
                let profile_ids: Vec<&str> =
                    cfg.profiles.iter().map(|p| p.id.as_str()).collect();
                println!(
                    "LLM routing configured: {} profile(s) [{profiles}], default={default} (stored ~/.agentx/llm_routing.json 0600)",
                    cfg.profiles.len(),
                    profiles = profile_ids.join(", "),
                    default = cfg.default_profile_id,
                );
                let out = serde_json::json!({
                    "set_llm_routing": "ok",
                    "profiles": profile_ids,
                    "default_profile_id": cfg.default_profile_id,
                });
                println!("{}", serde_json::to_string(&out)?);
            }
        },
        Commands::ContainerEntrypoint {
            endpoint,
            organization_id,
            fleet_id,
            name,
            version,
            restart_policy,
            no_daemon,
        } => {
            let entrypoint = ContainerEntrypointConfig::from_args(
                endpoint,
                organization_id,
                fleet_id,
                name,
                version,
                restart_policy,
                no_daemon,
            )?;
            let api_key = require_trimmed_env("AX_AUTH_KEY")?;
            let _api_secret = require_trimmed_env("AX_AUTH_TOKEN")?;
            std::env::set_var("AX_ORG_ID", &entrypoint.organization_id);
            if let Some(fleet_id) = entrypoint.fleet_id.as_deref() {
                std::env::set_var("AX_ORG_STATUS", fleet_id);
            } else {
                std::env::remove_var("AX_ORG_STATUS");
            }

            let mut supervisor = LifecycleSupervisor::new(home.clone());
            supervisor.load_state()?;
            if supervisor.phase() == LifecyclePhase::Uninitialized {
                supervisor.install(&entrypoint.name, &entrypoint.version)?;
            }
            supervisor.ensure_ready_to_start()?;
            supervisor.save_state()?;

            let config_store = ConfigStore::new(home.join("config"));
            let mut runtime_config = config_store.load_config()?;
            runtime_config.server_url = entrypoint.endpoint.clone();
            runtime_config.runtime_mode = product_agentx::config::RuntimeMode::PlatformConnected;
            config_store.save_config(&runtime_config)?;

            let identity_bootstrap = IdentityBootstrap::new(home.join("identity"));
            let identity = identity_bootstrap.load()?;
            let registration = RegistrationFlow::new(home.join("registration"))
                .register_async(
                    &identity.agin,
                    &identity.issuer,
                    &identity.version,
                    &identity.fingerprint,
                    RuntimeConnectMode::PlatformConnected,
                    Some(&entrypoint.endpoint),
                    Some(&entrypoint.organization_id),
                    entrypoint.fleet_id.as_deref(),
                )
                .await?;
            let mut client = PlatformClient::new(home.join("platform"));
            let platform_endpoint = product_agentx::platform::PlatformEndpoint::try_from_base_url(
                &entrypoint.endpoint,
            )?;
            client.connect_with_health_check(&platform_endpoint).await?;
            client
                .authenticate_http(
                    &identity.agin,
                    &identity.fingerprint,
                    &identity.issuer,
                    &identity.version,
                    &identity.instance_id,
                    &api_key,
                )
                .await?;
            let heartbeat = client
                .send_heartbeat_http(&identity.agin, &identity.instance_id, "healthy", 0, 0)
                .await?;
            let tasks = client.poll_tasks_http().await?;

            let evidence_store = EvidenceStore::new(home.clone());
            evidence_store.save_evidence(&DeliveryEvidence::new(
                EvidenceType::RegistrationCompleted,
                &identity.agin,
                &identity.version,
                "AGENT X container entrypoint bootstrap completed",
                serde_json::json!({
                    "endpoint": entrypoint.endpoint,
                    "organization_id": entrypoint.organization_id,
                    "fleet_id": entrypoint.fleet_id,
                    "registration_status": registration.status,
                    "registration_receipt_id": registration.receipt_id,
                    "runtime_binding_id": registration.binding_id,
                    "platform_credential_ref": client.session().credential_ref,
                    "daemon_started": !entrypoint.no_daemon,
                    "heartbeat_acknowledged": heartbeat.acknowledged,
                    "commands_polled": tasks.len(),
                }),
            ))?;
            evidence_store.save_audit_entry(&AuditTrailEntry::new(
                &identity.agin,
                "container_entrypoint_bootstrap",
                "agentx-cli",
                Some("container entrypoint connected to platform".to_string()),
            ))?;

            println!("Container entrypoint bootstrap completed");
            println!("  AGIN: {}", identity.agin);
            println!("  Endpoint: {}", runtime_config.server_url);
            println!(
                "  Heartbeat: {}",
                if heartbeat.acknowledged {
                    "ACK"
                } else {
                    "NACK"
                }
            );
            println!("  Commands polled: {}", tasks.len());
            if entrypoint.no_daemon {
                println!("  Daemon: skipped");
                return Ok(());
            }

            let mut supervisor = LifecycleSupervisor::new(home.clone());
            supervisor.load_state()?;
            if supervisor.phase() != LifecyclePhase::Running {
                supervisor.start()?;
                supervisor.save_state()?;
            }
            println!("  Daemon: foreground");
            run_foreground_daemon_blocking(home.clone(), entrypoint.restart_policy).await?;
        }
        Commands::Cmd { action } => match action {
            CmdAction::Init { agin } => {
                let mut mgr = product_agentx::command::CommandManager::new(home.join("command"));
                mgr.init_profile(&agin);
                mgr.save_state()?;
                println!("Command manager initialized for {}", agin);
            }
            CmdAction::Enqueue {
                name,
                cmd_type,
                payload,
            } => {
                let mut mgr = product_agentx::command::CommandManager::new(home.join("command"));
                let _ = mgr.load_state();
                let ct = match cmd_type.as_str() {
                    "shell" => product_agentx::command::CommandType::Shell,
                    "config_update" => product_agentx::command::CommandType::ConfigUpdate,
                    "host.security.audit" => {
                        product_agentx::command::CommandType::HostSecurityAudit
                    }
                    "host.firewall.audit" => {
                        product_agentx::command::CommandType::HostFirewallAudit
                    }
                    "host.ssh.policy.check" => {
                        product_agentx::command::CommandType::HostSshPolicyCheck
                    }
                    "host.security.manage" => {
                        product_agentx::command::CommandType::HostSecurityManage
                    }
                    "upgrade" => product_agentx::command::CommandType::Upgrade,
                    "restart" => product_agentx::command::CommandType::Restart,
                    "custom" => product_agentx::command::CommandType::Custom,
                    _ => product_agentx::command::CommandType::Diagnostic,
                };
                let agin = mgr
                    .profile()
                    .map(|p| p.agent_agin.clone())
                    .unwrap_or_default();
                let cmd = product_agentx::command::Command::new(ct, &name, &payload, &agin);
                let cmd_id = mgr.enqueue(cmd)?;
                mgr.save_state()?;
                println!("Command enqueued: {} ({})", cmd_id, name);
            }
            CmdAction::Poll => {
                let mut mgr = product_agentx::command::CommandManager::new(home.join("command"));
                let _ = mgr.load_state();
                let result = mgr.poll()?;
                let _ = mgr.execute_next()?;
                mgr.save_state()?;
                println!("Command poll completed");
                println!("  Received: {}", result.commands_received);
                println!("  Processed: {}", result.commands_processed);
                println!("  Pending: {}", result.commands_pending);
            }
            CmdAction::Report => {
                let mut mgr = product_agentx::command::CommandManager::new(home.join("command"));
                let _ = mgr.load_state();
                let report = mgr.generate_report();
                println!("Command Report");
                println!("  Total: {}", report.total_commands);
                println!("  Pending: {}", report.pending_count);
                println!("  Running: {}", report.running_count);
                println!("  Completed: {}", report.completed_count);
                println!("  Failed: {}", report.failed_count);
            }
        },
        Commands::Rollout { action } => match action {
            RolloutAction::Create {
                strategy,
                from_version,
                to_version,
                instances,
            } => {
                let mut mgr = product_agentx::rollout::RolloutManager::new(home.join("rollout"));
                let _ = mgr.load_state();
                let config = match strategy.as_str() {
                    "canary" => {
                        product_agentx::rollout::RolloutConfig::canary(&from_version, &to_version)
                    }
                    "all_at_once" => product_agentx::rollout::RolloutConfig::all_at_once(
                        &from_version,
                        &to_version,
                    ),
                    "blue_green" => product_agentx::rollout::RolloutConfig::blue_green(
                        &from_version,
                        &to_version,
                    ),
                    _ => {
                        product_agentx::rollout::RolloutConfig::rolling(&from_version, &to_version)
                    }
                };
                let id = mgr.create_rollout(config, &instances);
                mgr.save_state()?;
                println!("Rollout created: {}", id);
                println!("  Strategy: {}", strategy);
                println!("  {} -> {}", from_version, to_version);
                println!("  Instances: {}", instances.len());
            }
            RolloutAction::Start { rollout_id } => {
                let mut mgr = product_agentx::rollout::RolloutManager::new(home.join("rollout"));
                let _ = mgr.load_state();
                mgr.start_rollout(&rollout_id)?;
                mgr.save_state()?;
                println!("Rollout started: {}", rollout_id);
            }
            RolloutAction::Advance { rollout_id } => {
                let mut mgr = product_agentx::rollout::RolloutManager::new(home.join("rollout"));
                let _ = mgr.load_state();
                let batch = mgr.advance_batch(&rollout_id)?;
                mgr.save_state()?;
                if batch == 0 {
                    println!("Rollout completed: {}", rollout_id);
                } else {
                    println!("Rollout advanced to batch {}", batch);
                }
            }
            RolloutAction::Report { rollout_id } => {
                let mut mgr = product_agentx::rollout::RolloutManager::new(home.join("rollout"));
                let _ = mgr.load_state();
                let report = mgr.generate_report(&rollout_id)?;
                println!("Rollout Report: {}", rollout_id);
                println!("  Strategy: {}", report.strategy);
                println!("  Phase: {}", report.phase);
                println!("  Progress: {:.1}%", report.progress_pct);
                println!(
                    "  Instances: {} (succeeded: {}, failed: {})",
                    report.total_instances, report.succeeded, report.failed
                );
                println!("  Failure rate: {:.1}%", report.failure_rate_pct);
                println!("  Batch: {}/{}", report.current_batch, report.total_batches);
            }
        },
        Commands::OauthLogin { port } => {
            oauth::login(home, port).await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_home(label: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("agentx-cli-{label}-{nonce}"))
    }

    #[test]
    fn deploy_register_env_reads_token_and_default_endpoint() {
        std::env::set_var("AX_ACTIVATION_TOKEN", " dpc_test_token ");
        std::env::remove_var("AX_GATEWAY_URL");

        let (token, endpoint) = read_deploy_register_token_env()
            .expect("AX_ACTIVATION_TOKEN should activate deploy register path");

        assert_eq!(token, "dpc_test_token");
        assert_eq!(endpoint, "https://www.aiagentnet.cloud");

        std::env::remove_var("AX_ACTIVATION_TOKEN");
    }

    #[test]
    fn container_entrypoint_config_requires_endpoint_and_organization() {
        let err = ContainerEntrypointConfig::from_args(
            None,
            Some("org-1".to_string()),
            None,
            "agent".to_string(),
            "0.1.0".to_string(),
            "on_failure".to_string(),
            true,
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("AX_GATEWAY_URL"));

        let err = ContainerEntrypointConfig::from_args(
            Some("http://127.0.0.1:28082".to_string()),
            None,
            None,
            "agent".to_string(),
            "0.1.0".to_string(),
            "on_failure".to_string(),
            true,
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("AX_ORG_ID"));
    }

    #[test]
    fn container_entrypoint_config_trims_inputs_and_defaults_name_version() {
        let config = ContainerEntrypointConfig::from_args(
            Some(" http://127.0.0.1:28082 ".to_string()),
            Some(" org-1 ".to_string()),
            Some(" fleet-a ".to_string()),
            "  ".to_string(),
            "  ".to_string(),
            "always".to_string(),
            true,
        )
        .unwrap();

        assert_eq!(config.endpoint, "http://127.0.0.1:28082");
        assert_eq!(config.organization_id, "org-1");
        assert_eq!(config.fleet_id.as_deref(), Some("fleet-a"));
        assert_eq!(config.name, "agentx-runner");
        assert_eq!(config.version, "0.1.0");
        assert_eq!(config.restart_policy, RestartPolicy::Always);
        assert!(config.no_daemon);
    }

    #[test]
    fn require_trimmed_env_rejects_missing_and_empty_values() {
        std::env::remove_var("AGENTX_TEST_REQUIRED_ENV");
        assert!(require_trimmed_env("AGENTX_TEST_REQUIRED_ENV")
            .unwrap_err()
            .to_string()
            .contains("environment variable not set"));

        std::env::set_var("AGENTX_TEST_REQUIRED_ENV", "  ");
        assert!(require_trimmed_env("AGENTX_TEST_REQUIRED_ENV")
            .unwrap_err()
            .to_string()
            .contains("environment variable is empty"));
        std::env::remove_var("AGENTX_TEST_REQUIRED_ENV");
    }

    #[test]
    fn require_trimmed_env_does_not_fall_back_to_legacy_agentx_api_key() {
        std::env::remove_var("AX_AUTH_KEY");
        std::env::set_var("AX_AUTH_KEY", "legacy-key");
        assert!(require_trimmed_env("AX_AUTH_KEY")
            .unwrap_err()
            .to_string()
            .contains("AX_AUTH_KEY"));
        std::env::remove_var("AX_AUTH_KEY");
    }

    #[tokio::test]
    async fn install_command_writes_install_completed_evidence() {
        let home = temp_home("install-evidence");
        execute_command(
            Commands::Install {
                name: "agent".to_string(),
                version: "1.2.3".to_string(),
            },
            home.clone(),
        )
        .await
        .unwrap();

        let evidence = EvidenceStore::new(home.clone()).list_evidence().unwrap();
        assert!(evidence.iter().any(|item| {
            item.evidence_type == EvidenceType::InstallCompleted
                && item.version == "1.2.3"
                && item.checksum_valid()
        }));
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn commercial_delivery_paid_report_accepts_local_self_deploy_evidence() {
        let home = temp_home("commercial-paid-report");
        fs::create_dir_all(home.join("delivery")).unwrap();
        for (path, product, evidence_type) in [
            (
                "delivery/enterprise_os_self_deploy_package.json",
                "enterprise_os",
                "self_deploy_package",
            ),
            (
                "delivery/enterprise_os_license_handoff.json",
                "enterprise_os",
                "license_handoff_contract",
            ),
            (
                "delivery/enterprise_os_backup_restore.json",
                "enterprise_os",
                "backup_restore_gate",
            ),
            (
                "delivery/agentx_standard_package.json",
                "agent_x",
                "standard_package",
            ),
            (
                "delivery/agentx_enterprise_os_registration.json",
                "agent_x",
                "enterprise_os_registration",
            ),
            (
                "delivery/agentx_task_execution_receipt.json",
                "agent_x",
                "task_execution_receipt",
            ),
            (
                "delivery/im_hosted_service_entry.json",
                "im",
                "hosted_service_entry",
            ),
            (
                "delivery/im_agentx_notification.json",
                "im",
                "agentx_notification",
            ),
        ] {
            fs::write(
                home.join(path),
                serde_json::json!({
                    "product": product,
                    "evidence_type": evidence_type,
                    "accepted": true,
                    "status": "accepted"
                })
                .to_string(),
            )
            .unwrap();
        }
        fs::write(
            home.join("delivery/agentx_task_execution_receipt.json"),
            serde_json::json!({
                "product": "agent_x",
                "evidence_type": "task_execution_receipt",
                "accepted": true,
                "status": "accepted",
                "receipt_status": "completed",
                "result": {
                    "command_result_ref": "task_receipts/cmd-1.json",
                    "policy_decision_ref": "policy_decision",
                    "command_store_state": "receipt_persisted",
                    "stdout_redacted": true,
                    "stderr_redacted": true,
                    "evidence_refs": ["host_asset_profile", "policy_decision", "runtime_receipt"],
                    "policy_decision": { "direct_execution_allowed": true }
                }
            })
            .to_string(),
        )
        .unwrap();
        fs::write(
            home.join("delivery/customer_workspace_entry.json"),
            r#"{"workspace":"ready"}"#,
        )
        .unwrap();

        let report = build_commercial_delivery_report(
            &home,
            CommercialDeliveryTier::Paid,
            Some("order-paid".to_string()),
        );

        assert!(report.accepted);
        assert_eq!(report.order_id.as_deref(), Some("order-paid"));
        assert!(report.product_entry("enterprise_os").unwrap().accepted);
        assert!(report.product_entry("agent_x").unwrap().accepted);
        assert!(report.product_entry("im").unwrap().accepted);
        assert!(report
            .evidence_refs
            .contains(&"delivery/enterprise_os_self_deploy_package.json".to_string()));
        assert!(report
            .evidence_refs
            .contains(&"delivery/agentx_task_execution_receipt.json".to_string()));
        assert!(report
            .evidence_refs
            .contains(&"delivery/customer_workspace_entry.json".to_string()));
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn commercial_delivery_paid_report_rejects_task_receipt_without_local_execution_proof() {
        let home = temp_home("commercial-paid-weak-receipt");
        fs::create_dir_all(home.join("delivery")).unwrap();
        for (path, product, evidence_type) in [
            (
                "delivery/enterprise_os_self_deploy_package.json",
                "enterprise_os",
                "self_deploy_package",
            ),
            (
                "delivery/enterprise_os_license_handoff.json",
                "enterprise_os",
                "license_handoff_contract",
            ),
            (
                "delivery/enterprise_os_backup_restore.json",
                "enterprise_os",
                "backup_restore_gate",
            ),
            (
                "delivery/agentx_standard_package.json",
                "agent_x",
                "standard_package",
            ),
            (
                "delivery/agentx_enterprise_os_registration.json",
                "agent_x",
                "enterprise_os_registration",
            ),
            (
                "delivery/im_hosted_service_entry.json",
                "im",
                "hosted_service_entry",
            ),
            (
                "delivery/im_agentx_notification.json",
                "im",
                "agentx_notification",
            ),
        ] {
            fs::write(
                home.join(path),
                serde_json::json!({
                    "product": product,
                    "evidence_type": evidence_type,
                    "accepted": true,
                    "status": "accepted"
                })
                .to_string(),
            )
            .unwrap();
        }
        fs::write(
            home.join("delivery/agentx_task_execution_receipt.json"),
            r#"{"product":"agent_x","evidence_type":"task_execution_receipt","accepted":true,"status":"accepted"}"#,
        )
        .unwrap();

        let report = build_commercial_delivery_report(
            &home,
            CommercialDeliveryTier::Paid,
            Some("order-paid".to_string()),
        );

        assert!(!report.accepted);
        let agentx = report.product_entry("agent_x").unwrap();
        assert!(!agentx.accepted);
        assert_eq!(
            agentx.blockers,
            vec!["agentx_task_execution_receipt_required"]
        );
        assert!(!report
            .evidence_refs
            .contains(&"delivery/agentx_task_execution_receipt.json".to_string()));
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn commercial_delivery_paid_report_rejects_task_receipt_with_raw_output() {
        let home = temp_home("commercial-paid-raw-output-receipt");
        fs::create_dir_all(home.join("delivery")).unwrap();
        for (path, product, evidence_type) in [
            (
                "delivery/enterprise_os_self_deploy_package.json",
                "enterprise_os",
                "self_deploy_package",
            ),
            (
                "delivery/enterprise_os_license_handoff.json",
                "enterprise_os",
                "license_handoff_contract",
            ),
            (
                "delivery/enterprise_os_backup_restore.json",
                "enterprise_os",
                "backup_restore_gate",
            ),
            (
                "delivery/agentx_standard_package.json",
                "agent_x",
                "standard_package",
            ),
            (
                "delivery/agentx_enterprise_os_registration.json",
                "agent_x",
                "enterprise_os_registration",
            ),
            (
                "delivery/im_hosted_service_entry.json",
                "im",
                "hosted_service_entry",
            ),
            (
                "delivery/im_agentx_notification.json",
                "im",
                "agentx_notification",
            ),
        ] {
            fs::write(
                home.join(path),
                serde_json::json!({
                    "product": product,
                    "evidence_type": evidence_type,
                    "accepted": true,
                    "status": "accepted"
                })
                .to_string(),
            )
            .unwrap();
        }
        fs::write(
            home.join("delivery/agentx_task_execution_receipt.json"),
            serde_json::json!({
                "product": "agent_x",
                "evidence_type": "task_execution_receipt",
                "accepted": true,
                "status": "accepted",
                "receipt_status": "completed",
                "result": {
                    "command_result_ref": "task_receipts/cmd-1.json",
                    "policy_decision_ref": "policy_decision",
                    "command_store_state": "receipt_persisted",
                    "nested": {
                        "stdout": "sensitive stdout",
                        "stderr": "sensitive stderr"
                    },
                    "stdout_redacted": true,
                    "stderr_redacted": true,
                    "evidence_refs": ["host_asset_profile", "policy_decision", "runtime_receipt"],
                    "policy_decision": { "direct_execution_allowed": true }
                }
            })
            .to_string(),
        )
        .unwrap();

        let report = build_commercial_delivery_report(
            &home,
            CommercialDeliveryTier::Paid,
            Some("order-paid".to_string()),
        );

        assert!(!report.accepted);
        let agentx = report.product_entry("agent_x").unwrap();
        assert!(!agentx.accepted);
        assert_eq!(
            agentx.blockers,
            vec!["agentx_task_execution_receipt_required"]
        );
        assert!(!report
            .evidence_refs
            .contains(&"delivery/agentx_task_execution_receipt.json".to_string()));
        fs::remove_dir_all(home).unwrap();
    }

    #[tokio::test]
    async fn commercial_delivery_command_writes_tiered_report_files() {
        let home = temp_home("commercial-command");
        fs::create_dir_all(home.join("delivery")).unwrap();
        fs::write(
            home.join("delivery/agentx_basic_package.json"),
            r#"{"product":"agent_x","evidence_type":"basic_package","accepted":true,"status":"accepted"}"#,
        )
        .unwrap();

        execute_command(
            Commands::Evidence {
                action: EvidenceAction::CommercialDelivery {
                    tier: "free".to_string(),
                    order_id: None,
                },
            },
            home.clone(),
        )
        .await
        .unwrap();

        let tiered_path = home.join("delivery/commercial_delivery_free_report.json");
        let latest_path = home.join("delivery/commercial_delivery_report.json");
        assert!(tiered_path.is_file());
        assert!(latest_path.is_file());
        let report: CommercialDeliveryReport =
            serde_json::from_str(&fs::read_to_string(tiered_path).unwrap()).unwrap();
        assert_eq!(report.tier, CommercialDeliveryTier::Free);
        assert!(!report.accepted);
        assert!(report.product_entry("agent_x_basic").is_some());
        assert!(report.product_entry("enterprise_os").is_none());
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn four_product_report_refs_only_accepted_local_delivery_evidence() {
        let home = temp_home("four-product-refs");
        fs::create_dir_all(home.join("delivery")).unwrap();
        fs::write(
            home.join("delivery/enterprise_os_release_artifact.json"),
            r#"{"product":"enterprise_os","evidence_type":"release_artifact","accepted":true,"status":"accepted","release_name":"release-1","release_dir":"/opt/agentnet/enterprise-os/releases/release-1","health_url":"https://www.aiagentnet.cloud/enterprise-os/health","artifacts":[{"name":"enterprise-os-control-plane-api","path":"/opt/agentnet/enterprise-os/releases/release-1/bin/enterprise-os-control-plane-api","size_bytes":10,"sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}]}"#,
        )
        .unwrap();
        fs::write(
            home.join("delivery/im_release_artifacts.json"),
            r#"{"product":"im","evidence_type":"release_artifacts","accepted":true,"status":"accepted"}"#,
        )
        .unwrap();
        fs::write(
            home.join("delivery/website_public_domain_release.json"),
            r#"{"product":"website","evidence_type":"public_domain_release","accepted":true,"status":"accepted","url":"https://www.aiagentnet.cloud/","checks":{"https":true,"public_domain":true}}"#,
        )
        .unwrap();
        fs::write(
            home.join("delivery/website_public_sales_entry.json"),
            r#"{"product":"website","evidence_type":"public_sales_entry","accepted":true,"status":"accepted"}"#,
        )
        .unwrap();
        let evidence_store = EvidenceStore::new(home.clone());
        let install_evidence = DeliveryEvidence::new(
            EvidenceType::InstallCompleted,
            "agin-test",
            "0.1.0",
            "Install completed",
            serde_json::json!({}),
        );
        evidence_store.save_evidence(&install_evidence).unwrap();
        let self_check_evidence = DeliveryEvidence::new(
            EvidenceType::SelfCheckPassed,
            "agin-test",
            "0.1.0",
            "Self-check passed",
            serde_json::json!({}),
        );
        evidence_store.save_evidence(&self_check_evidence).unwrap();
        fs::create_dir_all(home.join("upgrade_evidence")).unwrap();
        fs::write(
            home.join("upgrade_evidence/upgrade-completed.json"),
            r#"{"kind":"upgrade_completed","success":true}"#,
        )
        .unwrap();
        fs::write(
            home.join("upgrade_evidence/rollback-completed.json"),
            r#"{"kind":"rollback_completed","success":true}"#,
        )
        .unwrap();
        fs::write(
            home.join("upgrade_evidence/upgrade-failed.json"),
            r#"{"kind":"upgrade_failed","success":false}"#,
        )
        .unwrap();

        let report =
            build_four_product_delivery_report(&home, Some("order-test".to_string())).unwrap();

        assert!(!report.accepted);
        assert!(report
            .evidence_refs
            .contains(&"delivery/enterprise_os_release_artifact.json".to_string()));
        assert!(report
            .evidence_refs
            .contains(&"delivery/website_public_domain_release.json".to_string()));
        assert!(!report
            .evidence_refs
            .contains(&"delivery/website_public_sales_entry.json".to_string()));
        assert!(report.evidence_refs.contains(&format!(
            "evidence/{}.json#self_check_passed",
            self_check_evidence.evidence_id
        )));
        assert!(!report.evidence_refs.contains(&format!(
            "evidence/{}.json#install_completed",
            install_evidence.evidence_id
        )));
        assert!(!report
            .evidence_refs
            .contains(&"delivery/im_release_artifacts.json".to_string()));

        let upgrade_refs = collect_upgrade_rollback_evidence_refs(&home);
        assert!(upgrade_refs
            .contains(&"upgrade_evidence/upgrade-completed.json#upgrade_completed".to_string()));
        assert!(upgrade_refs
            .contains(&"upgrade_evidence/rollback-completed.json#rollback_completed".to_string()));
        assert!(!upgrade_refs
            .contains(&"upgrade_evidence/upgrade-failed.json#upgrade_failed".to_string()));
        fs::remove_dir_all(home).unwrap();
    }
}
