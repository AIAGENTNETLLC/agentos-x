mod commands;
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
    registration::RegistrationFlow,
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
    Status,
    /// 等待网络就绪（默认路由 + DNS 解析），供 systemd `ExecStartPre` 门控。
    /// best-effort：超时仍退出 0 让 daemon 起（降级态），运行期周期自检兜底；
    /// `--strict` 才在超时退出 1。
    WaitNetworkReady {
        #[arg(long, default_value = "60")]
        timeout_secs: u64,
        #[arg(long, default_value = "false")]
        strict: bool,
    },
    /// Project IM Talk local-agent status JSON (no secrets) for every customer install.
    ImStatusProject,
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
    /// Runtime / OS 升级入口。子命令 `check/download/install/status/reboot/
    /// history/diagnostics/cancel` 走 D-Bus 调用 `agentos-updated`（共享状态机，
    /// 新的 A/B 原子 OTA 路径）。`legacy` 子命令保留旧 tar 覆盖式 `UpgradeExecutor`
    /// 作为只读迁移与诊断通道（过渡期）。
    Upgrade {
        #[command(subcommand)]
        action: UpgradeAction,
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
    /// OS 系统维生闭环（CPU/内存/磁盘监测 + 策略清理 + 回执）。
    /// 由 daemon 常驻周期执行；也可手动 / systemd timer 调用。
    Housekeep {
        #[command(subcommand)]
        action: HousekeepAction,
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
    /// AGPK — Agent Package lifecycle (apt-style CLI). Pairs with AGIN.
    ///
    /// Channels: preinstall | agent_package. Human approval required for
    /// install/upgrade/remove; unsigned AHCP needs explicit -y / --ack-unsigned.
    Agpk {
        #[command(subcommand)]
        action: AgpkAction,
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
    /// A-17：Share 应用市场客户端（只读发现 + 安装到本机能力目录）。
    ///
    /// 默认从 `AGENTOSX_MARKET_ENDPOINT` 读取市场源；未配置时可用 `--demo` 走占位示例源。
    Market {
        #[command(subcommand)]
        action: MarketAction,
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
    /// 主账号登录：网站邮箱+密码 → **只**调 IM `POST /api/v1/im/auth/account-login`。
    /// Server 机房无屏：访客配网后 SSH 执行本命令切主账号。密码不落日志。
    Login {
        #[arg(long)]
        email: String,
        #[arg(long)]
        password: String,
        /// IM API base（默认 https://im.aiagentnet.cloud 或 env AGENTX_IM_API_BASE）
        #[arg(long)]
        im_base: Option<String>,
    },
    /// 切回访客（清主账号会话；IM/Office 不可见，网络/系统仍可用）
    Guest,
    /// 登出 = 切访客
    Logout,
    /// 当前人会话摘要（role / principal / 产品可见性；无 token）
    Whoami,
    /// 刷新本机 Office 解锁探测（license.dat / flag / 可选 entitlement URL）
    OfficeRefresh,
    /// 显式标记 Office 开权（主账号；写入 $AGENTX_HOME/office/unlocked.flag）
    OfficeUnlock {
        #[arg(long)]
        set: bool,
        #[arg(long)]
        clear: bool,
    },
    /// 树根 SESSION_DEVICE 静默续期 session access
    SessionRenew,
    /// Desktop 方案③：AGIN / HMAC 发信 / 深链 / 预装清单（D1–D7 本机入口）
    Scheme3 {
        #[command(subcommand)]
        action: Scheme3Action,
    },
    /// 驱动：列表 / 加载 / HTTPS 下载安装（主账号；访客可 list）
    Driver {
        #[command(subcommand)]
        action: DriverAction,
    },
    /// 成熟 OS 设置门面（网络/会话/防火墙/用户/Office/驱动摘要）
    Settings {
        #[command(subcommand)]
        action: SettingsAction,
    },
    /// 系统通知总线（云端→本机 · Windows/macOS 同级模型；UI 只订阅）
    Notify {
        #[command(subcommand)]
        action: NotifyAction,
    },
}

/// `agentx upgrade <action>` 子命令枚举。
///
/// 前 8 个子命令（check/download/install/status/reboot/history/diagnostics/cancel）
/// 走 D-Bus 调用 `agentos-updated`（`cloud.aiagentnet.UpdateManager`），与 Desktop UI
/// 共享同一状态机；`legacy` 保留旧 tar 覆盖式 `UpgradeExecutor` 作为只读迁移与诊断通道
/// （过渡期保留，不再承担新版本 apply）。
#[derive(Subcommand)]
enum UpgradeAction {
    /// 检查 channel 是否有可用更新（`agentos-updated` Check D-Bus method）。
    Check(commands::upgrade_check::UpgradeCheckArgs),
    /// 下载 OTA bundle 到本地缓存（`agentos-updated` Download D-Bus method）。
    Download(commands::upgrade_download::UpgradeDownloadArgs),
    /// 把已下载的 bundle 写入 inactive A/B 槽并 verify（`agentos-updated` Install）。
    Install(commands::upgrade_install::UpgradeInstallArgs),
    /// 显示当前 OTA 状态（`agentos-updated` GetStatus；七类 phase 全覆盖）。
    Status(commands::upgrade_status::UpgradeStatusArgs),
    /// 请求重启进入新槽（`agentos-updated` RequestReboot；默认需 `--yes` 确认）。
    Reboot(commands::upgrade_reboot::UpgradeRebootArgs),
    /// 列出最近的升级历史（`agentos-updated` GetHistory）。
    History(commands::upgrade_history::UpgradeHistoryArgs),
    /// 导出指定 update attempt 的失败诊断报告（`agentos-updated` GetFailureReport）。
    Diagnostics(commands::upgrade_diagnostics::UpgradeDiagnosticsArgs),
    /// 取消进行中的下载（`agentos-updated` Cancel；仅下载阶段允许）。
    Cancel(commands::upgrade_cancel::UpgradeCancelArgs),
    /// Legacy tar 覆盖式 OTA（`UpgradeExecutor`），仅作过渡期只读迁移与诊断通道，
    /// 不再承担新版本 apply。生产路径应使用 `check/download/install/...` 子命令。
    Legacy {
        #[arg(long)]
        to_version: String,
        /// 已下载的 runtime 制品路径（二进制/包）
        #[arg(long)]
        package: Option<std::path::PathBuf>,
        /// 签名 manifest JSON：product/channel/version/build/artifact_sha256/artifact_size/download_url + signature
        #[arg(long)]
        ota_manifest: Option<std::path::PathBuf>,
        /// 显式允许降级（默认拒）
        #[arg(long, default_value_t = false)]
        force_downgrade: bool,
        /// 仅测试：允许无 OTA 签名的本地计划（默认 false）
        #[arg(long, default_value_t = false)]
        allow_unsigned: bool,
    },
}

#[derive(Subcommand)]
enum NotifyAction {
    /// 探测 CDN latest.json 并入队更新通知（timer / 手动）
    Poll,
    /// 列出通知中心
    List {
        #[arg(long, default_value_t = false)]
        unread_only: bool,
        #[arg(long, default_value_t = false)]
        include_dismissed: bool,
        #[arg(long)]
        limit: Option<usize>,
    },
    /// 未读角标 JSON
    Unread,
    /// 确认/忽略/稍后：read|dismiss|later|acted
    Ack {
        id: String,
        #[arg(long, default_value = "read")]
        action: String,
    },
    /// 清理过期项
    Prune,
}

#[derive(Subcommand)]
enum SettingsAction {
    /// 全量摘要 JSON
    Show,
    /// 仅网络健康
    Network,
    /// 仅会话/可见性
    Session,
    /// 防火墙规则预览
    FirewallShow,
    /// 应用基础防火墙
    FirewallApply,
    /// 本机用户列表（无密码）
    Users,
    /// Office 锁态
    Office,
    /// 设置主机名（访客可）
    SetHostname {
        #[arg(long)]
        name: String,
    },
    /// 设置时区 IANA（访客可，如 Asia/Shanghai）
    SetTimezone {
        #[arg(long)]
        tz: String,
    },
    /// 应用网络：dhcp | static | wifi（访客可）
    ApplyNetwork {
        #[arg(long, value_parser = ["dhcp", "static", "wifi"])]
        mode: String,
        #[arg(long)]
        ip: Option<String>,
        #[arg(long)]
        prefix_len: Option<u8>,
        #[arg(long)]
        gateway: Option<String>,
        #[arg(long)]
        dns: Vec<String>,
        #[arg(long)]
        ssid: Option<String>,
        #[arg(long)]
        password: Option<String>,
    },
    /// SSH 状态
    SshStatus,
    /// 启用并启动 SSH（访客可 · Server 首启）
    SshEnable,
    /// 重启 SSH（访客可）
    SshRestart,
    /// 禁用 SSH
    SshDisable,
    /// 服务器运维一览：会话+网络+SSH+防火墙+Office 门禁（无头）
    Doctor,
    /// 查看区域/键盘
    LocaleShow,
    /// 设置区域与键盘（访客可）
    SetLocale {
        #[arg(long)]
        locale: String,
        #[arg(long)]
        keymap: String,
    },
    /// 按语言代码联动（zh-CN / en）
    SetLanguage {
        #[arg(long)]
        language: String,
    },
}

#[derive(Subcommand)]
enum Scheme3Action {
    /// 本机主 agent 获取/持久化 AGIN（D1）
    Agin {
        #[arg(long, default_value = "desktop-main")]
        name: String,
        #[arg(long, default_value = "1.0.0")]
        version: String,
    },
    /// 打印 IM agent HMAC 头（D1；secret 来自 --secret 或 env AGENTX_IM_HMAC_SECRET）
    HmacHeaders {
        #[arg(long)]
        principal_id: String,
        #[arg(long, default_value = "POST")]
        method: String,
        #[arg(long, default_value = "/api/v1/im/agent/messages")]
        path: String,
        #[arg(long)]
        secret: Option<String>,
    },
    /// 校验 HMAC 签名（好/坏 secret）（D1 门禁）
    HmacVerify {
        #[arg(long)]
        principal_id: String,
        #[arg(long)]
        secret: String,
        #[arg(long)]
        timestamp: i64,
        #[arg(long)]
        nonce: String,
        #[arg(long)]
        signature: String,
        #[arg(long, default_value = "POST")]
        method: String,
        #[arg(long, default_value = "/api/v1/im/agent/messages")]
        path: String,
    },
    /// 主账号登录（同 `login`，方案③入口）（D3）
    Login {
        #[arg(long)]
        email: String,
        #[arg(long)]
        password: String,
        #[arg(long)]
        im_base: Option<String>,
    },
    /// 访客（D3）
    Guest,
    /// 写 Day-0 llm.json（D6）
    Llm {
        #[arg(long)]
        base_url: String,
        #[arg(long)]
        model: String,
        #[arg(long)]
        api_key: String,
    },
    /// 打印分身场/会话深链（D4/D5）
    DeepLink {
        #[arg(long)]
        agent: Option<String>,
        #[arg(long)]
        conversation: Option<String>,
    },
    /// 打印 Desktop 预装清单 JSON（D7）
    PreinstallManifest,
    /// 人票认领 agent 并绑分身/会话（D1 HTTP）
    BindAgent {
        #[arg(long)]
        agent_principal_id: String,
        #[arg(long)]
        access_token: String,
        #[arg(long)]
        im_base: Option<String>,
    },
    /// 人票 enroll 本机 AGIN（D1 HTTP · POST /api/v1/im/agent/enroll）
    Enroll {
        #[arg(long)]
        access_token: String,
        #[arg(long)]
        agin: String,
        #[arg(long, default_value = "desktop-main")]
        display_name: String,
        #[arg(long)]
        instance_id: String,
        #[arg(long)]
        principal_id: Option<String>,
        #[arg(long)]
        im_base: Option<String>,
    },
    /// enroll + claim + human-agent 会话一站式（D1）
    EnrollBind {
        #[arg(long)]
        access_token: String,
        #[arg(long)]
        agent_principal_id: String,
        #[arg(long)]
        agin: String,
        #[arg(long, default_value = "desktop-main")]
        display_name: String,
        #[arg(long)]
        instance_id: String,
        #[arg(long)]
        im_base: Option<String>,
    },
    /// Agent HMAC 发文本（D1 HTTP）
    Send {
        #[arg(long)]
        principal_id: String,
        #[arg(long)]
        secret: String,
        #[arg(long)]
        conversation_id: String,
        #[arg(long)]
        text: String,
        #[arg(long)]
        im_base: Option<String>,
    },
    /// 人票发文本到会话（D3/D4 人机面 API · 非完整 GUI）
    HumanSend {
        #[arg(long)]
        access_token: String,
        #[arg(long)]
        conversation_id: String,
        #[arg(long)]
        text: String,
        #[arg(long)]
        im_base: Option<String>,
    },
    /// Headless D1 two-way: enroll_bind + human/agent send + list agents/messages.
    /// Env: AGENTX_IM_API_BASE / IM_BASE, HUMAN_TOKEN or --access-token, AGENT_HMAC_SECRET.
    TwoWayProbe {
        #[arg(long)]
        access_token: Option<String>,
        #[arg(long)]
        secret: Option<String>,
        #[arg(long)]
        agent_principal_id: Option<String>,
        #[arg(long)]
        agin: Option<String>,
        #[arg(long)]
        instance_id: Option<String>,
        #[arg(long, default_value = "desktop-main")]
        display_name: String,
        #[arg(long)]
        im_base: Option<String>,
        /// Also read AGIN/instance from agentos identity.json
        #[arg(long, default_value = "true")]
        use_local_agin: bool,
    },
}

#[derive(Subcommand)]
enum DriverAction {
    /// 已加载模块（lsmod）
    Lsmod,
    /// 可用模块扫描
    Available,
    /// 诊断：PCI 无驱动 / firmware / dmesg（docs: driver.diagnose）
    Diagnose,
    /// ensure：对 diagnose 建议的模块尝试 modprobe（docs: driver.ensure）
    Ensure,
    /// modprobe 加载
    Load {
        #[arg(long)]
        module: String,
        #[arg(long)]
        arg: Vec<String>,
    },
    /// HTTPS 下载驱动文件（可选 sha256 + 下载后 modprobe）
    DownloadInstall {
        #[arg(long)]
        url: String,
        #[arg(long)]
        sha256: Option<String>,
        #[arg(long)]
        modprobe: Option<String>,
        #[arg(long, default_value = "/var/lib/agentx/drivers")]
        dest_dir: String,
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
    UninstallService {
        /// 🔴 不可逆：连同本地卸载一起，通知树根**彻底注销 agent 身份**（删 principal·吊销 HMAC 凭据 + AGIN card）。
        /// 仅显式带此 flag 才远端注销；不带则只卸载本地 service（身份保留，可重装复用）。
        #[arg(long)]
        decommission: bool,
    },
    EnableAutoStart,
    DisableAutoStart,
    ServiceStatus,
}

#[derive(Subcommand)]
enum HousekeepAction {
    /// 跑一轮监测→阈值→策略清理→回执（默认 dry-run 安全清理，除非 --force-cleanup 或配置 auto_apply_safe）。
    Run {
        /// 立即对安全路径真实删除（仍仅限 AGENTX_HOME 下 cache/tmp 等白名单）。
        #[arg(long)]
        force_cleanup: bool,
    },
    /// 打印最近一次维生状态与配置。
    Status,
    /// 仅采集并打印当前 vitals（不写清理）。
    Vitals,
}

#[derive(Subcommand)]
enum FirewallAction {
    /// 把基础防火墙策略下到内核（幂等：只管 inet agentx_fw 表）。
    Apply,
    /// 只打印将下发的 nftables ruleset（不落内核·排错用·不需 root/不需 Linux）。
    Show,
    /// 产品状态：unit 是否 active + ruleset 摘要 + 档位名（default）。
    Status,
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
    /// D-9 人工录入一条 skill 到 pg skill_embeddings 表（state=Active·extraction_method=Manual）。
    ///
    /// 用法示例：
    ///   agentx skill create \
    ///     --name "客服工单搜索" \
    ///     --description "按关键词搜索客户工单并返回列表" \
    ///     --function customer_service \
    ///     --keyword "工单" --keyword "ticket" \
    ///     --step "调用工单搜索API|office.customerservice.ticket.search|返回非空数组|true" \
    ///     --step "格式化结果|office.customerservice.ticket.format|JSON合法|false" \
    ///     --created-by "user:alice"
    ///
    /// --step 格式：description|action|validation|critical(true/false)
    /// --function 支持中英文：customer_service/客服/finance/财务/...（未知值落 Custom）
    /// --skill-id 缺省时自动生成 manual-<timestamp>
    Create {
        #[arg(long)]
        name: String,
        #[arg(long)]
        description: String,
        #[arg(long)]
        skill_id: Option<String>,
        #[arg(long, default_value = "agin-local")]
        agent_id: String,
        /// 可重复·职能类型（customer_service/finance/hr/...·支持中文·未知落 Custom）
        #[arg(long)]
        function: Vec<String>,
        /// 可重复·格式 "description|action|validation|critical(true/false)"
        #[arg(long)]
        step: Vec<String>,
        /// 可重复·触发关键词
        #[arg(long)]
        keyword: Vec<String>,
        /// 可重复·场景模式
        #[arg(long)]
        pattern: Vec<String>,
        #[arg(long, default_value = "user:cli")]
        created_by: String,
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
enum MarketAction {
    /// 列出市场能力。
    List {
        /// 使用占位示例市场源（无需 `AGENTOSX_MARKET_ENDPOINT`）。
        #[arg(long)]
        demo: bool,
    },
    /// 按 capability_id / 名称 / 描述搜索市场能力。
    Search {
        #[arg(long)]
        query: String,
        /// 使用占位示例市场源（无需 `AGENTOSX_MARKET_ENDPOINT`）。
        #[arg(long)]
        demo: bool,
    },
    /// 查看单个能力完整契约。
    Show {
        app_id: String,
        /// 使用占位示例市场源（无需 `AGENTOSX_MARKET_ENDPOINT`）。
        #[arg(long)]
        demo: bool,
    },
    /// 把市场能力注册到本机能力目录（agent 开机即自知可调）。
    Install {
        app_id: String,
        /// 使用占位示例市场源（无需 `AGENTOSX_MARKET_ENDPOINT`）。
        #[arg(long)]
        demo: bool,
    },
    /// 发现全部市场能力并同步到本机能力目录。
    SyncCatalog {
        /// 使用占位示例市场源（无需 `AGENTOSX_MARKET_ENDPOINT`）。
        #[arg(long)]
        demo: bool,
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
    /// 多 profile 总览（不回显密钥）
    Status,
    /// 内置供应商预设表
    Presets,
    /// 列出 profiles
    List,
    /// 启用 profile（default + routes）
    Switch {
        profile_id: String,
    },
    /// 测连通（可选 profile）
    Test {
        #[arg(long)]
        profile: Option<String>,
    },
    /// OAuth 登录启动（返回 issuer/client 或 oauth_not_provisioned）
    Login {
        #[arg(long)]
        profile: String,
    },
    /// OAuth 登出（删 token 文件）
    Logout {
        #[arg(long)]
        profile: String,
    },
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

/// AGPK apt-style subcommands (Spec v2.1).
#[derive(Subcommand)]
enum AgpkAction {
    /// List installed + preinstall packages.
    List,
    /// List registered agent command faces after install (A0 C3 first-class discovery).
    ListCommands {
        /// Optional package_id filter.
        #[arg(long)]
        package_id: Option<String>,
    },
    /// Invoke a registered command by id (A0 C4 first-class use).
    Invoke {
        /// Command id from list-commands (e.g. demo.cli.run).
        command_id: String,
        /// Optional JSON object string of extra args (default {}).
        #[arg(long, default_value = "{}")]
        args: String,
    },
    /// Show one package by id/name.
    Show {
        id: String,
    },
    /// Search / list_options (catalog + preinstall + installed).
    Search {
        query: String,
    },
    /// Structured options for human choice (creates session gate).
    ListOptions {
        #[arg(long)]
        query: Option<String>,
        #[arg(long, default_value = "zh-CN")]
        locale: String,
        #[arg(long)]
        conversation_id: Option<String>,
        /// After listing, prompt for ordinal and install the chosen option (TTY).
        #[arg(long)]
        interactive: bool,
        /// With --interactive: pass --approve semantics after selection.
        #[arg(long)]
        approve: bool,
        /// With --interactive: ack unsigned packages (y).
        #[arg(long, short = 'y')]
        ack_unsigned: bool,
    },
    /// Apply human choice against active/latest gate (local TTY menu).
    ///
    /// Without --ordinal/--option-id, prints options and reads a number from stdin.
    /// With --install, runs install for the selected option's source_ref.
    Choose {
        #[arg(long)]
        gate_id: Option<String>,
        #[arg(long)]
        conversation_id: Option<String>,
        /// Ordinal number (1-based) from list-options.
        #[arg(long, short = 'n')]
        ordinal: Option<u32>,
        #[arg(long)]
        option_id: Option<String>,
        /// After select, install the chosen package.
        #[arg(long)]
        install: bool,
        #[arg(long)]
        approve: bool,
        #[arg(long, short = 'y')]
        ack_unsigned: bool,
        #[arg(long)]
        local_prompt: bool,
        #[arg(long, default_value = "local")]
        channel: String,
        #[arg(long)]
        actor: Option<String>,
    },
    /// Dry-run plan for path or source_ref / package_id@version.
    Plan {
        target: String,
    },
    /// Install from path, source_ref, or package_id[@version].
    Install {
        target: String,
        /// Human approved (session or UI).
        #[arg(long)]
        approve: bool,
        /// Explicit ack for packages without AHCP signature (checkbox / y).
        #[arg(long, short = 'y')]
        ack_unsigned: bool,
        /// Prefer session channel label in receipt.
        #[arg(long, default_value = "session")]
        channel: String,
        /// Actor label (human id / AGIN id).
        #[arg(long)]
        actor: Option<String>,
        /// Allow interactive local TTY prompt if not pre-approved.
        #[arg(long)]
        local_prompt: bool,
        #[arg(long)]
        gate_id: Option<String>,
        #[arg(long)]
        fingerprint: Option<String>,
    },
    /// Upgrade = reinstall from path or source_ref.
    Upgrade {
        target: String,
        #[arg(long)]
        approve: bool,
        #[arg(long, short = 'y')]
        ack_unsigned: bool,
        #[arg(long, default_value = "session")]
        channel: String,
        #[arg(long)]
        actor: Option<String>,
        #[arg(long)]
        local_prompt: bool,
        #[arg(long)]
        gate_id: Option<String>,
        #[arg(long)]
        fingerprint: Option<String>,
    },
    /// Remove installed agent package by id.
    Remove {
        id: String,
        #[arg(long)]
        approve: bool,
        #[arg(long, short = 'y')]
        ack_unsigned: bool,
        #[arg(long, default_value = "session")]
        channel: String,
        #[arg(long)]
        actor: Option<String>,
        #[arg(long)]
        local_prompt: bool,
    },
    /// Verify package directory or installed id.
    Verify {
        target: String,
    },
    /// Validate package directory (no install).
    Validate {
        path: String,
    },
    /// Pack: write DIGESTS + validate.
    Pack {
        path: String,
    },
    /// Official AHCP sign: DIGESTS + Ed25519 into agpk.json (needs AGPK_AHCP_SIGNING_KEY_ED25519).
    Sign {
        path: String,
    },
    /// Scaffold a minimal sample package directory.
    Scaffold {
        path: String,
        #[arg(long, default_value = "demo.sample")]
        id: String,
        #[arg(long, default_value = "Sample")]
        name: String,
        #[arg(long, default_value = "1.0.0")]
        version: String,
        #[arg(long)]
        signed: bool,
    },
    /// Write AHCP surface.json scaffold into a directory.
    SurfaceScaffold {
        path: String,
        #[arg(long, default_value = "my.app")]
        software: String,
        #[arg(long, default_value = "Vendor")]
        vendor: String,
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

/// 退场②：读 runtime_credential 明文 sidecar → 取 (principal_id, api_secret) 用于自签注销。
/// principal_id = runtime_credential.agent_id（树根 register 下发的 principal）。
/// 缺失/字段不全/secret 空返 None（api_secret 绝不打印/回显）。
fn read_decommission_credential(home: &std::path::Path) -> Option<(String, String)> {
    let raw = product_agentx::registration::read_runtime_credential_plaintext(home)?;
    let v: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let principal_id = v.get("agent_id").and_then(|x| x.as_str())?.trim().to_string();
    let api_secret = v.get("api_secret").and_then(|x| x.as_str())?.trim().to_string();
    if principal_id.is_empty() || api_secret.is_empty() {
        return None;
    }
    Some((principal_id, api_secret))
}

#[tokio::main]
async fn main() {
    // 🔴 安装进程级 rustls crypto provider——reqwest 用 rustls-tls，进程里同时链接
    // ring + aws-lc-rs 时 rustls 0.23 无法自动确定默认 provider，TLS 调用会失败
    // （表现为 LLM「模型调用出错」/任何 HTTPS 出站失败）。必须在任何 TLS 调用前显式装一次。
    let _ = rustls::crypto::ring::default_provider().install_default();

    // RUST_LOG 未设时默认 info——2026-08-07 宇机事故：from_default_env() 无兜底指令时
    // 默认 ERROR 级，daemon 的 tracing::info!（identity retry / WSS 状态 / enroll）全被吞，
    // journalctl 只剩 println! 与子进程 stderr，排障如盲人，差点误判主循环卡死。
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::from_default_env()
                .add_directive("info".parse().expect("valid log directive")),
        )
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
    // Reproducible IM Talk path: project local agent status (no secrets) for every customer.
    match product_agentx::im_agent_status_projection::write_projection(&home) {
        Ok(path) => tracing::info!(
            path = %path.display(),
            "projected agent-status.json for IM Talk probe"
        ),
        Err(e) => tracing::warn!(error = %e, "IM agent-status projection failed (non-fatal)"),
    }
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

/// After tree-root issue(+optional register), rewrite `identity/identity.json` so IM
/// enroll / Talk probes stop treating leftover local `agin-uuid` as the product AGIN.
fn project_root_identity_files(
    home: &std::path::Path,
    card: &product_agentx::agent_id::StoredAgentIdCard,
    synced: bool,
) {
    let principal = card
        .principal_id
        .clone()
        .or_else(|| {
            card.canonical.as_ref().and_then(|c| {
                serde_json::from_str::<serde_json::Value>(c)
                    .ok()
                    .and_then(|v| {
                        v.get("principal_id")
                            .and_then(|p| p.as_str())
                            .map(str::to_string)
                    })
            })
        })
        .unwrap_or_default();
    let instance_id = format!("inst-{}", chrono::Utc::now().timestamp_millis());
    // Prefer stable instance from existing file if present.
    let identity_path = home.join("identity").join("identity.json");
    let existing = std::fs::read_to_string(&identity_path)
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok());
    let existing_instance = existing
        .as_ref()
        .and_then(|v| {
            v.get("instance_id")
                .and_then(|x| x.as_str())
                .map(str::to_string)
        })
        .filter(|s| !s.is_empty());
    // Preserve Talk enroll owner binding — register rewrite used to wipe binding:null
    // and force chat_ready=false until manual re-bind (宇 2026-08-02).
    let preserved_binding = existing
        .as_ref()
        .and_then(|v| v.get("binding"))
        .filter(|b| !b.is_null())
        .cloned()
        .or_else(|| {
            // Sidecar written by IM desktop enroll
            let p = home.join("identity").join("owner_binding.json");
            std::fs::read_to_string(p)
                .ok()
                .and_then(|s| serde_json::from_str(&s).ok())
        });
    let body = serde_json::json!({
        "agin": card.agin,
        "principal_id": principal,
        "instance_id": existing_instance.unwrap_or(instance_id),
        "issued_at": card.issued_at,
        "issuer": "agent-identity-service",
        "status": "active",
        "binding": preserved_binding.unwrap_or(serde_json::Value::Null),
        "root_synced": synced,
        "assurance_level": card.assurance_level.as_str(),
        "version": "1.0.0",
    });
    if let Some(parent) = identity_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(blob) = serde_json::to_string_pretty(&body) {
        let _ = std::fs::write(&identity_path, blob);
    }
    // external_agin sidecar for runtime heartbeat / IM
    product_agentx::registration::persist_external_agin_plaintext(home, &card.agin);
}

/// A-17：构造 Share 市场客户端。
///
/// `--demo` 时使用本机占位示例源；否则从 `AGENTOSX_MARKET_ENDPOINT` 读取真实/测试市场源。
/// 返回 `Box<dyn MarketTransport>` 以统一 `PlaceholderMarketSource` 与 `HttpMarketTransport` 两种类型。
fn build_market_client(
    demo: bool,
) -> Result<
    product_agentx::market_client::MarketClient<Box<dyn product_agentx::market_client::MarketTransport>>,
    Box<dyn std::error::Error>,
> {
    use product_agentx::market_client::{HttpMarketTransport, MarketClient, MarketTransport, PlaceholderMarketSource};
    if demo {
        Ok(MarketClient::with_transport(
            Box::new(PlaceholderMarketSource) as Box<dyn MarketTransport>,
        ))
    } else {
        Ok(MarketClient::with_transport(Box::new(
            HttpMarketTransport::from_env()?,
        ) as Box<dyn MarketTransport>))
    }
}

async fn execute_command(cmd: Commands, home: PathBuf) -> Result<(), Box<dyn std::error::Error>> {
    match cmd {
        Commands::ImStatusProject => {
            let path = product_agentx::im_agent_status_projection::write_projection(&home)?;
            let st = product_agentx::im_agent_status_projection::build_projection(&home);
            println!(
                "{}",
                serde_json::json!({
                    "path": path.display().to_string(),
                    "principal_id": st.principal_id,
                    "running": st.running,
                    "has_agin": st.has_agin,
                    "bound": st.bound,
                    "ready_for_im_chat": st.is_ready_for_im_chat(),
                })
            );
        }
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
                        match product_agentx::agent_id::verify_agent_id_card(card) {
                            Ok(()) => println!("AGIN bootstrap: root_signed+verified"),
                            Err(e) => {
                                tracing::error!(
                                    error = %e,
                                    "AGIN self-verify failed after root issue; continuing with stored card"
                                );
                                println!("AGIN bootstrap: root_signed (verify_warn: {e})");
                            }
                        }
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
                            tracing::warn!(error = %e, "register-with-AGIN failed (non-fatal, agentX continues)");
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
                    println!("  Mode: foreground agentX");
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
                        // 离线自验（钉点3：card 内嵌 root_public_key，含 Ed25519 OKP x/crv）。
                        // 验不过：打 error 但不退出进程——issue 已成功落 card；硬退会导致
                        // systemd crash-loop（宇 2026-08-02：verify 漏 OKP 字段时 exit 1）。
                        match product_agentx::agent_id::verify_agent_id_card(card) {
                            Ok(()) => println!("AGIN self-registration: signed+verified"),
                            Err(e) => {
                                tracing::error!(
                                    error = %e,
                                    "AGIN self-verify failed after root issue; continuing with stored card"
                                );
                                println!(
                                    "AGIN self-registration: signed (verify_warn: {e})"
                                );
                            }
                        }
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

                // Project identity.json + IM status so Talk enroll sees tree-root AGIN
                // (not leftover local `agin-uuid` / issuer=agentx-agentx-daemon).
                if let product_agentx::agent_id::SelfRegisterOutcome::Signed(card) = &outcome {
                    project_root_identity_files(&home, card, synced);
                    let _ = product_agentx::im_agent_status_projection::write_projection(&home);
                }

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

                println!("Starting agentX from cached credentials");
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
                // P0 激活：无 AX_ACTIVATION_TOKEN / 无 system credentials 时不得 exit
                // （systemd Restart=on-failure 会 crash loop）。与 server 口径一致：
                // unsigned_local 降级常驻，等人登录/首启写入凭据后再正式注册。
                tracing::warn!(
                    "agentx run: no credentials — unsigned_local degrade (P0 stop crash loop)"
                );
                eprintln!(
                    "agentx run: no credentials yet — starting in unsigned_local degrade mode.\n\
                     Set AX_ACTIVATION_TOKEN or complete firstboot registration for full platform link.\n\
                     Manual: agentx register --organization-id <id> --endpoint <url>"
                );

                let mut supervisor = LifecycleSupervisor::new(home.clone());
                supervisor.load_state()?;
                if supervisor.phase() == LifecyclePhase::Uninitialized {
                    supervisor.install("agentx-daemon", env!("CARGO_PKG_VERSION"))?;
                }
                // ensure_ready_to_start 可能在未配置时失败——尽量降级推进，不因缺激活令退出
                if let Err(e) = supervisor.ensure_ready_to_start() {
                    tracing::warn!(error = %e, "ensure_ready_to_start failed; continue unsigned_local");
                    let _ = supervisor.configure();
                    let _ = supervisor.activate();
                }
                supervisor.save_state()?;

                let config_store = ConfigStore::new(home.join("config"));
                if let Ok(mut runtime_config) = config_store.load_config() {
                    runtime_config.runtime_mode = product_agentx::config::RuntimeMode::Standalone;
                    let _ = config_store.save_config(&runtime_config);
                }

                if foreground {
                    let mut sup = LifecycleSupervisor::new(home.clone());
                    sup.load_state()?;
                    if sup.phase() != LifecyclePhase::Running {
                        let _ = sup.start();
                        let _ = sup.save_state();
                    }
                    run_foreground_daemon_blocking(home.clone(), policy).await?;
                } else {
                    eprintln!(
                        "unsigned_local bootstrap done (no --foreground); \
                         pass --foreground for systemd daemon path."
                    );
                }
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
        Commands::WaitNetworkReady {
            timeout_secs,
            strict,
        } => {
            // 2026-08-06：身份认证启动竞态根因之一——daemon 起时网络/DNS 未就绪，
            // 一次性认证失败降级 unsigned_local。此前置门把「起太早」消在 systemd 层；
            // 门是 best-effort（超时放行），真正的兜底是 runtime tick 的周期身份自检。
            fn has_default_route() -> bool {
                std::fs::read_to_string("/proc/net/route")
                    .map(|t| {
                        t.lines()
                            .skip(1)
                            .any(|l| l.split_whitespace().nth(1) == Some("00000000"))
                    })
                    .unwrap_or(false)
            }
            fn dns_ok(host: &str) -> bool {
                use std::net::ToSocketAddrs as _;
                (host, 443)
                    .to_socket_addrs()
                    .map(|mut it| it.next().is_some())
                    .unwrap_or(false)
            }
            let probe_host = std::env::var("ROOT_IDENTITY_URL")
                .ok()
                .and_then(|u| {
                    u.trim_start_matches("https://")
                        .trim_start_matches("http://")
                        .split('/')
                        .next()
                        .map(|h| h.to_string())
                })
                .filter(|h| !h.is_empty())
                .unwrap_or_else(|| "api.agentnet.ink".to_string());
            let deadline =
                std::time::Instant::now() + std::time::Duration::from_secs(timeout_secs);
            loop {
                let route = has_default_route();
                let dns = route && dns_ok(&probe_host);
                if route && dns {
                    println!("wait-network-ready: OK (default route + DNS {probe_host})");
                    break;
                }
                if std::time::Instant::now() >= deadline {
                    let msg = format!(
                        "wait-network-ready: TIMEOUT after {timeout_secs}s (route={route} dns={dns})"
                    );
                    if strict {
                        eprintln!("{msg}");
                        std::process::exit(1);
                    }
                    println!("{msg} — continue anyway (best-effort gate)");
                    break;
                }
                std::thread::sleep(std::time::Duration::from_secs(1));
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
            organization_id: _organization_id,
            fleet_id: _fleet_id,
            endpoint,
            credential_ref,
            mode: _mode,
        } => {
            // EOS 退役收口（kent 拍·精简=只身份）：`agentx register` 走树根 agent-identity。
            // 路径 = bootstrap_agent_id（向 Root issue AGIN card）→ register_with_agin_async
            //        （提交 card 的 canonical+signature 到 POST /api/v1/agent-identity/agents/register）。
            // 旧 EOS `/api/v1/runtime/agents/register` HMAC handshake 已退役（502），不再调用。
            // organization_id/fleet_id/mode 是 EOS 组织号/舰队/连接语义遗物：树根只发身份不发组织号，
            // 故此处不再使用（组织/席位语义在已退役的 EOS 薄层）。保留 clap 参数仅为向后兼容 CLI 调用。
            let flow = RegistrationFlow::new(home.join("registration"));

            // 根 URL 解析：--endpoint > ROOT_IDENTITY_URL > 公网网关默认。
            let root_agin_url = endpoint
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(|v| v.trim_end_matches('/').to_string())
                .or_else(|| {
                    kernel_config::root_identity_url()
                        .map(|v| v.trim_end_matches('/').to_string())
                })
                .unwrap_or_else(|| "https://www.aiagentnet.cloud".to_string());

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

            // 步 1：issue —— 采锚 + CSPRNG uuid → Root /agent-id/issue → 签证 AGIN card（落明文 sidecar）。
            let outcome = product_agentx::agent_id::bootstrap_agent_id(&home, &root_agin_url).await;
            let identity = product_agentx::agent_id::AgentIdentity::from_outcome(&outcome);
            let signed_card = match &outcome {
                product_agentx::agent_id::SelfRegisterOutcome::Signed(card) => {
                    if let Err(e) = product_agentx::agent_id::verify_agent_id_card(card) {
                        tracing::error!(error = %e, "AGIN self-verify failed; continuing with root-issued card");
                        println!("AGIN bootstrap: root_signed (verify_warn: {e})");
                    } else {
                        println!("AGIN bootstrap: root_signed+verified");
                    }
                    println!("  AGIN: {}", card.agin);
                    println!("  local_id: {}", identity.local_id);
                    println!("  assurance: {}", card.assurance_level.as_str());
                    card.clone()
                }
                product_agentx::agent_id::SelfRegisterOutcome::UnsignedLocal { reason, .. } => {
                    eprintln!("Registration failed: AGIN issue not signed: {reason}");
                    return Err(format!("AGIN issue failed (unsigned_local): {reason}").into());
                }
            };

            // 步 2：register —— 用 AGIN card（canonical+signature）向树根注册，mint HMAC runtime 凭据。
            let (resp, runtime_credential) = match flow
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
                Ok(pair) => pair,
                Err(err) => {
                    eprintln!(
                        "Registration failed: {}",
                        product_agentx::registration::RegistrationFlow::sanitize_error_message(
                            &err.to_string()
                        )
                    );
                    return Err(Box::new(err));
                }
            };

            // 落 HMAC runtime 凭据（principal_id + api_secret），0600。
            if let Some(rc) = runtime_credential.as_ref() {
                let rc_path = home.join("credentials").join("runtime_credential.json");
                if let Some(parent) = rc_path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                use std::io::Write;
                use std::os::unix::fs::OpenOptionsExt;
                if let Ok(rc_json) = serde_json::to_string_pretty(rc) {
                    std::fs::OpenOptions::new()
                        .write(true)
                        .create(true)
                        .truncate(true)
                        .mode(0o600)
                        .open(&rc_path)
                        .and_then(|mut f| f.write_all(rc_json.as_bytes()))?;
                }
            }

            let status = resp
                .get("status")
                .and_then(|s| s.as_str())
                .unwrap_or("registered");
            println!("Registration completed");
            println!("  Status: {status}");
            println!("  AGIN: {}", signed_card.agin);
            println!(
                "  Runtime credential: {}",
                if runtime_credential.is_some() {
                    "minted"
                } else {
                    "not_returned"
                }
            );
        }
        Commands::Upgrade { action } => {
            // Dispatch to either the new D-Bus backed subcommands
            // (check/download/install/status/reboot/history/diagnostics/cancel) which share
            // the `agentos-updated` state machine, or the Legacy tar-OTA path preserved
            // as read-only migration / diagnostic channel.
            match action {
                UpgradeAction::Check(args) => {
                    let code = commands::upgrade_check::run(&args).await;
                    std::process::exit(code);
                }
                UpgradeAction::Download(args) => {
                    let code = commands::upgrade_download::run(&args).await;
                    std::process::exit(code);
                }
                UpgradeAction::Install(args) => {
                    let code = commands::upgrade_install::run(&args).await;
                    std::process::exit(code);
                }
                UpgradeAction::Status(args) => {
                    let code = commands::upgrade_status::run(&args).await;
                    std::process::exit(code);
                }
                UpgradeAction::Reboot(args) => {
                    let code = commands::upgrade_reboot::run(&args).await;
                    std::process::exit(code);
                }
                UpgradeAction::History(args) => {
                    let code = commands::upgrade_history::run(&args).await;
                    std::process::exit(code);
                }
                UpgradeAction::Diagnostics(args) => {
                    let code = commands::upgrade_diagnostics::run(&args).await;
                    std::process::exit(code);
                }
                UpgradeAction::Cancel(args) => {
                    let code = commands::upgrade_cancel::run(&args).await;
                    std::process::exit(code);
                }
                UpgradeAction::Legacy {
                    to_version,
                    package,
                    ota_manifest,
                    force_downgrade,
                    allow_unsigned,
                } => {
                    // Legacy tar-OTA path (UpgradeExecutor). Retained as read-only migration
                    // / diagnostic channel during the transition window; new A/B atomic OTA
                    // path goes through `agentos-updated` via the subcommands above.
                    // T1: disk stamps beat identity (often stuck at 1.0.0)
                    let current_version = {
                        let mut v = None;
                        for stamp in [
                            std::path::Path::new("/opt/agentx/version"),
                            std::path::Path::new("/etc/agentx/version"),
                            home.join("version").as_path(),
                        ] {
                            if let Ok(s) = std::fs::read_to_string(stamp) {
                                let s = s.trim().to_string();
                                if !s.is_empty() {
                                    v = Some(s);
                                    break;
                                }
                            }
                        }
                        v.or_else(|| {
                            IdentityBootstrap::new(home.join("identity"))
                                .load()
                                .ok()
                                .map(|id| id.version)
                        })
                        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string())
                    };

                    let mut executor = UpgradeExecutor::new(home.clone());
                    if let Some(pkg) = package.as_ref() {
                        executor.set_local_package_path(pkg.clone());
                    }

                    // P2：runtime 升级强制 OTA 验签链（Ed25519 + sha256 + 拒降级），除非 allow_unsigned
                    if let Some(manifest_path) = ota_manifest.as_ref() {
                        let raw = std::fs::read_to_string(manifest_path)
                            .map_err(|e| format!("read ota_manifest: {e}"))?;
                        let v: serde_json::Value = serde_json::from_str(&raw)
                            .map_err(|e| format!("parse ota_manifest JSON: {e}"))?;
                        let m = product_agentx::ota_verify::OtaManifest {
                            product: v["product"].as_str().unwrap_or("").to_string(),
                            channel: v["channel"].as_str().unwrap_or("").to_string(),
                            version: v["version"]
                                .as_str()
                                .unwrap_or(&to_version)
                                .to_string(),
                            build: v["build"].as_u64().unwrap_or(0),
                            artifact_sha256: v["artifact_sha256"].as_str().unwrap_or("").to_string(),
                            artifact_size: v["artifact_size"].as_u64().unwrap_or(0),
                            download_url: v["download_url"].as_str().unwrap_or("").to_string(),
                        };
                        let sig = v["signature"]
                            .as_str()
                            .or_else(|| v["signature_b64"].as_str())
                            .ok_or("ota_manifest missing signature")?
                            .to_string();
                        let ctx = product_agentx::upgrade::OtaUpgradeContext::new(m, sig)
                            .with_force_downgrade(force_downgrade);
                        executor.set_ota_context(ctx);
                        println!("OTA context: Ed25519 verify + anti-downgrade armed");
                    } else if !allow_unsigned {
                        return Err(
                            "P2 OTA: runtime upgrade requires --ota-manifest (Ed25519 signed). \
                             Refusing unsigned upgrade. Test-only: --allow-unsigned"
                                .into(),
                        );
                    } else {
                        eprintln!("warning: --allow-unsigned: skipping OTA signature chain");
                    }

                    let plan = executor.create_plan(&current_version, &to_version, None, &[])?;
                    println!(
                        "Upgrade plan created: {} -> {}",
                        plan.from_version, plan.to_version
                    );

                    let result = executor.execute()?;
                    // T0: Completed=0 · RolledBack=2（失败已自动回滚）· Failed=1
                    let code = product_agentx::upgrade::upgrade_process_exit_code(&result.status);
                    match result.status {
                        product_agentx::upgrade::UpgradeStatus::Completed => {
                            println!("Upgrade completed: {:?}", result.status);
                        }
                        product_agentx::upgrade::UpgradeStatus::RolledBack => {
                            eprintln!(
                                "upgrade: FAILED then AUTO-ROLLED BACK to {} (from attempted {})",
                                result.from_version, result.to_version
                            );
                            if let Some(ref e) = result.error {
                                eprintln!("upgrade: detail: {e}");
                            }
                            eprintln!("upgrade: status=RolledBack — exiting {code}");
                            std::process::exit(code);
                        }
                        other => {
                            eprintln!("upgrade: status={other:?} — exiting {code}");
                            if let Some(ref e) = result.error {
                                eprintln!("upgrade: error: {e}");
                            }
                            std::process::exit(code);
                        }
                    }
                }
            }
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
        Commands::Notify { action } => match action {
            NotifyAction::Poll => {
                let r = product_agentx::ota_notify::poll_cloud_and_enqueue(&home)?;
                println!("{}", serde_json::to_string_pretty(&r)?);
            }
            NotifyAction::List {
                unread_only,
                include_dismissed,
                limit,
            } => {
                let items = product_agentx::ota_notify::list_notifications(
                    &home,
                    &product_agentx::ota_notify::ListFilter {
                        unread_only,
                        include_dismissed,
                        category: None,
                        limit,
                    },
                )?;
                println!("{}", serde_json::to_string_pretty(&items)?);
            }
            NotifyAction::Unread => {
                let s = product_agentx::ota_notify::unread_summary(&home)?;
                println!("{}", serde_json::to_string_pretty(&s)?);
            }
            NotifyAction::Ack { id, action } => {
                let item = product_agentx::ota_notify::ack_notification(&home, &id, &action)?;
                println!("{}", serde_json::to_string_pretty(&item)?);
            }
            NotifyAction::Prune => {
                let n = product_agentx::ota_notify::prune_expired(&home)?;
                println!("{{\"ok\":true,\"removed\":{n}}}");
            }
        },
        Commands::Housekeep { action } => {
            let agin = std::env::var("AGENTX_AGIN").unwrap_or_else(|_| "local".into());
            match action {
                HousekeepAction::Run { force_cleanup } => {
                    match product_agentx::host_housekeep::run_once(&home, &agin, force_cleanup) {
                        Ok(r) => {
                            println!("{}", serde_json::to_string_pretty(&r).unwrap_or_default());
                        }
                        Err(e) => {
                            eprintln!("housekeep failed: {e}");
                            std::process::exit(1);
                        }
                    }
                }
                HousekeepAction::Status => {
                    let cfg = product_agentx::host_housekeep::load_or_init_config(&home);
                    let st = product_agentx::host_housekeep::load_status(&home);
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&serde_json::json!({
                            "config": cfg,
                            "status": st,
                        }))
                        .unwrap_or_default()
                    );
                }
                HousekeepAction::Vitals => {
                    let cfg = product_agentx::host_housekeep::load_or_init_config(&home);
                    let raw = product_agentx::dashboard_probe::collect_vitals(
                        cfg.cpu_sample_ms,
                        &cfg.root_mount,
                    );
                    let vitals = product_agentx::host_housekeep::VitalsSnapshotSerde::from(&raw);
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&serde_json::json!({
                            "vitals": vitals,
                            "root_mount": cfg.root_mount,
                        }))
                        .unwrap_or_default()
                    );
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
                SystemAction::UninstallService { decommission } => {
                    // 🔴 退场②强守护：远端注销（删 principal·不可逆）仅在显式 --decommission 下执行。
                    // 默认（无 flag）只卸载本地 service，agent 身份保留（可重装复用）。
                    if decommission {
                        eprintln!(
                            "⚠️  --decommission: 将永久注销 agent 身份（删除 principal·吊销 HMAC 凭据 + AGIN card）——此操作不可逆。"
                        );
                        match read_decommission_credential(&home) {
                            Some((principal_id, api_secret)) => {
                                // 根 URL：ROOT_IDENTITY_URL > 公网网关默认（经横切网关，不直连树根裸端口）。
                                let base_url = kernel_config::root_identity_url()
                                    .map(|v| v.trim_end_matches('/').to_string())
                                    .unwrap_or_else(|| "https://www.aiagentnet.cloud".to_string());
                                let flow = RegistrationFlow::new(home.join("registration"));
                                let rt = tokio::runtime::Builder::new_current_thread()
                                    .enable_all()
                                    .build()?;
                                match rt.block_on(flow.decommission_self_async(
                                    &base_url,
                                    &principal_id,
                                    &api_secret,
                                )) {
                                    Ok(result) if result.accepted => {
                                        println!(
                                            "Remote decommission accepted (principal={}, HTTP {})",
                                            result.principal_id, result.http_status
                                        );
                                    }
                                    Ok(result) => {
                                        // 注销失败不阻断本地卸载：身份可能仍在树根，提示人工跟进。
                                        eprintln!(
                                            "⚠️  Remote decommission NOT accepted (HTTP {}): {} — continuing local uninstall; agent identity may still exist on root.",
                                            result.http_status,
                                            result.reason.as_deref().unwrap_or("unknown")
                                        );
                                    }
                                    Err(e) => {
                                        eprintln!(
                                            "⚠️  Remote decommission errored: {} — continuing local uninstall; agent identity may still exist on root.",
                                            e
                                        );
                                    }
                                }
                            }
                            None => {
                                eprintln!(
                                    "⚠️  --decommission requested but no runtime credential found (principal_id/api_secret) — cannot self-sign decommission. Skipping remote decommission; local uninstall continues."
                                );
                            }
                        }
                    }

                    sys.load_state()?;
                    let service = sys.state().service.clone();
                    sys.uninstall_service()?;
                    // 显式注销时，连本地注册产物一并 purge（身份已远端删除，本地不留残）。
                    if decommission {
                        let flow = RegistrationFlow::new(home.join("registration"));
                        if let Err(e) = flow.unregister() {
                            eprintln!("⚠️  local registration purge failed: {}", e);
                        }
                    }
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
            use agentx_mechanism::firewall::{FirewallPolicy, InboundAllow};
            // 产品：default-deny inbound，但始终放行 SSH:22（装完可远程）。
            let policy = FirewallPolicy::new()
                .with_inbound(InboundAllow::tcp(22, "AgentOS X SSH remote access"));
            let profile = "default-ssh22";
            match action {
                FirewallAction::Show => {
                    print!("{}", policy.render_nft_ruleset());
                }
                FirewallAction::Apply => {
                    agentx_mechanism::firewall::apply_firewall_policy(&policy)
                        .map_err(|e| format!("firewall apply failed: {e}"))?;
                    // 运维回执（本地文件，非身份产品）
                    let receipt_dir = home.join("firewall");
                    let _ = std::fs::create_dir_all(&receipt_dir);
                    let receipt = serde_json::json!({
                        "action": "apply",
                        "profile": profile,
                        "table": FirewallPolicy::TABLE,
                        "applied_at": chrono::Utc::now().to_rfc3339(),
                        "idempotent": true,
                    });
                    let _ = std::fs::write(
                        receipt_dir.join("last_apply.json"),
                        serde_json::to_string_pretty(&receipt).unwrap_or_default(),
                    );
                    println!("AgentOS X firewall applied (table inet agentx_fw, profile={profile}).");
                }
                FirewallAction::Status => {
                    let unit_active = std::process::Command::new("systemctl")
                        .args(["is-active", "agentx-firewall.service"])
                        .output()
                        .ok()
                        .and_then(|o| {
                            if o.status.success() {
                                Some(String::from_utf8_lossy(&o.stdout).trim().to_string())
                            } else {
                                Some(String::from_utf8_lossy(&o.stdout).trim().to_string())
                            }
                        })
                        .unwrap_or_else(|| "unknown".into());
                    let ruleset = policy.render_nft_ruleset();
                    let summary_lines: Vec<&str> = ruleset.lines().take(12).collect();
                    let status = serde_json::json!({
                        "profile": profile,
                        "table": FirewallPolicy::TABLE,
                        "unit": "agentx-firewall.service",
                        "unit_state": unit_active,
                        "inbound_policy": "drop",
                        "outbound_policy": "accept",
                        "ruleset_summary": summary_lines,
                        "ruleset_chars": ruleset.len(),
                        "note": "OS built-in network firewall (not antivirus AGPK)",
                    });
                    println!("{}", serde_json::to_string_pretty(&status).unwrap_or_default());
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
        Commands::Agpk { action } => {
            use product_agentx::agpk::{
                apply_agentx_sources_env, apply_choice, list_options, make_choice, pack_dir,
                render_options_markdown, render_unsigned_prompt, scaffold_sample, selected_option,
                validate_package_dir, AgpkService, AgpkStore, ApprovalInput, GateStore,
            };
            use product_agentx::agpk::host::sdk::write_surface_scaffold;
            use std::io::{self, Write as IoWrite};
            // Ensure AGPK sees same home as CLI + factory sources.env
            std::env::set_var("AGENTX_HOME", &home);
            apply_agentx_sources_env();
            let mut svc = AgpkService::from_env();
            let agpk_err = |e: product_agentx::agpk::AgpkError| -> ! {
                eprintln!("{}", serde_json::to_string(&e.to_json()).unwrap_or_else(|_| e.to_string()));
                std::process::exit(e.exit_code());
            };
            match action {
                AgpkAction::List => {
                    let pkgs = svc.list()?;
                    println!("{}", serde_json::to_string_pretty(&pkgs)?);
                }
                AgpkAction::ListCommands { package_id } => {
                    let commands = svc.list_commands(package_id.as_deref())?;
                    let faces = svc.list_command_faces()?;
                    let faces: Vec<_> = if let Some(ref pid) = package_id {
                        faces.into_iter().filter(|f| f.package_id == *pid).collect()
                    } else {
                        faces
                    };
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&serde_json::json!({
                            "commands": commands,
                            "faces": faces,
                            "count": commands.len(),
                            "package_id": package_id,
                        }))?
                    );
                }
                AgpkAction::Invoke { command_id, args } => {
                    let args_v: serde_json::Value = serde_json::from_str(&args)
                        .unwrap_or_else(|_| serde_json::json!({}));
                    let out = svc.invoke(&command_id, &args_v)?;
                    println!("{}", serde_json::to_string_pretty(&out)?);
                }
                AgpkAction::Show { id } => {
                    let pkg = svc.show(&id)?;
                    println!("{}", serde_json::to_string_pretty(&pkg)?);
                }
                AgpkAction::Search { query } => {
                    let store = AgpkStore::from_env();
                    let gate =
                        list_options(&store, Some(&query), None, "zh-CN", true)?;
                    println!("{}", render_options_markdown(&gate));
                    println!("{}", serde_json::to_string_pretty(&gate)?);
                }
                AgpkAction::ListOptions {
                    query,
                    locale,
                    conversation_id,
                    interactive,
                    approve,
                    ack_unsigned,
                } => {
                    let store = AgpkStore::from_env();
                    let gate = list_options(
                        &store,
                        query.as_deref(),
                        conversation_id.clone(),
                        &locale,
                        true,
                    )?;
                    println!("{}", render_options_markdown(&gate));
                    if !interactive {
                        let _ = (approve, ack_unsigned);
                        println!("{}", serde_json::to_string_pretty(&gate)?);
                    } else {
                        // TTY: number select → optional install
                        eprint!("选择序号 (cancel 取消): ");
                        let _ = io::stderr().flush();
                        let mut line = String::new();
                        io::stdin().read_line(&mut line)?;
                        let text = line.trim();
                        if text.is_empty()
                            || matches!(
                                text.to_ascii_lowercase().as_str(),
                                "cancel" | "取消" | "q" | "n"
                            )
                        {
                            println!(
                                "{}",
                                serde_json::json!({"ok": false, "cancelled": true, "gate_id": gate.gate_id})
                            );
                            return Ok(());
                        }
                        let gs = GateStore::from_agpk_root(store.root());
                        let choice = product_agentx::agpk::parse_choice_text(&gate, text)?;
                        let mut gate = apply_choice(&gs, &choice)?;
                        if gate.state
                            == product_agentx::agpk::GateState::AwaitingUnsignedAck
                        {
                            let opt = selected_option(&gate)?;
                            eprintln!("{}", render_unsigned_prompt(opt));
                            if !ack_unsigned {
                                eprint!("无签确认 (y): ");
                                let _ = io::stderr().flush();
                                let mut yline = String::new();
                                io::stdin().read_line(&mut yline)?;
                                if !matches!(
                                    yline.trim().to_ascii_lowercase().as_str(),
                                    "y" | "yes" | "我已知晓"
                                ) {
                                    println!(
                                        "{}",
                                        serde_json::json!({
                                            "ok": false,
                                            "error": "unsigned_ack_required",
                                            "gate_id": gate.gate_id
                                        })
                                    );
                                    std::process::exit(1);
                                }
                            }
                            gate = product_agentx::agpk::ack_unsigned(&gs, &gate.gate_id)?;
                        }
                        let opt = selected_option(&gate)?.clone();
                        let _ = approve; // selection implies human confirmed
                        let approval = ApprovalInput {
                            confirmed: true,
                            ack_unsigned: ack_unsigned || gate.ack_unsigned,
                            channel: Some("local".into()),
                            actor: None,
                            allow_local_prompt: false,
                            session_approved: true,
                            gate_id: Some(gate.gate_id.clone()),
                            options_fingerprint: Some(gate.message.options_fingerprint.clone()),
                        };
                        let result = svc.install_ref(&opt.source_ref, &approval)?;
                        println!("{}", serde_json::to_string_pretty(&result)?);
                        if !result.ok {
                            std::process::exit(1);
                        }
                    }
                }
                AgpkAction::Choose {
                    gate_id,
                    conversation_id,
                    ordinal,
                    option_id,
                    install,
                    approve,
                    ack_unsigned,
                    local_prompt,
                    channel,
                    actor,
                } => {
                    let store = AgpkStore::from_env();
                    let gs = GateStore::from_agpk_root(store.root());
                    let gid = gs.resolve_gate_id(gate_id.as_deref(), conversation_id.as_deref())?;
                    let gate = gs.load(&gid)?;
                    println!("{}", render_options_markdown(&gate));
                    let text = if let Some(oid) = option_id {
                        oid
                    } else if let Some(n) = ordinal {
                        n.to_string()
                    } else {
                        eprint!("选择序号 (cancel 取消): ");
                        let _ = io::stderr().flush();
                        let mut line = String::new();
                        io::stdin().read_line(&mut line)?;
                        line.trim().to_string()
                    };
                    if text.is_empty()
                        || matches!(
                            text.to_ascii_lowercase().as_str(),
                            "cancel" | "取消" | "q" | "n"
                        )
                    {
                        let choice = make_choice(&gid, "reject", None, None, false, &text);
                        let gate = apply_choice(&gs, &choice)?;
                        println!("{}", serde_json::to_string_pretty(&gate)?);
                        return Ok(());
                    }
                    let choice = product_agentx::agpk::parse_choice_text(&gate, &text)?;
                    let mut gate = apply_choice(&gs, &choice)?;
                    if gate.state == product_agentx::agpk::GateState::AwaitingUnsignedAck {
                        let opt = selected_option(&gate)?;
                        eprintln!("{}", render_unsigned_prompt(opt));
                        if !ack_unsigned {
                            eprint!("无签确认 (y): ");
                            let _ = io::stderr().flush();
                            let mut yline = String::new();
                            io::stdin().read_line(&mut yline)?;
                            if !matches!(
                                yline.trim().to_ascii_lowercase().as_str(),
                                "y" | "yes" | "我已知晓"
                            ) {
                                println!(
                                    "{}",
                                    serde_json::json!({
                                        "ok": false,
                                        "error": "unsigned_ack_required",
                                        "gate_id": gate.gate_id,
                                        "hint": "pass -y or reply y"
                                    })
                                );
                                std::process::exit(1);
                            }
                        }
                        gate = product_agentx::agpk::ack_unsigned(&gs, &gate.gate_id)?;
                    }
                    if !install {
                        println!("{}", serde_json::to_string_pretty(&gate)?);
                    } else {
                        if local_prompt {
                            svc.approver.allow_interactive_local = true;
                        }
                        let opt = selected_option(&gate)?.clone();
                        let _ = approve;
                        let approval = ApprovalInput {
                            confirmed: true,
                            ack_unsigned: ack_unsigned || gate.ack_unsigned,
                            channel: Some(channel),
                            actor,
                            allow_local_prompt: local_prompt,
                            session_approved: true,
                            gate_id: Some(gate.gate_id.clone()),
                            options_fingerprint: Some(gate.message.options_fingerprint.clone()),
                        };
                        let result = svc.install_ref(&opt.source_ref, &approval)?;
                        println!("{}", serde_json::to_string_pretty(&result)?);
                        if !result.ok {
                            std::process::exit(1);
                        }
                    }
                }
                AgpkAction::Plan { target } => {
                    let plan = if std::path::Path::new(&target).is_dir() {
                        svc.plan(std::path::Path::new(&target))
                    } else {
                        svc.plan_ref(&target)
                    };
                    let plan = match plan {
                        Ok(p) => p,
                        Err(e) => agpk_err(e),
                    };
                    println!("{}", serde_json::to_string_pretty(&plan)?);
                }
                AgpkAction::Install {
                    target,
                    approve,
                    ack_unsigned,
                    channel,
                    actor,
                    local_prompt,
                    gate_id,
                    fingerprint,
                } => {
                    if local_prompt {
                        svc.approver.allow_interactive_local = true;
                    }
                    let approval = ApprovalInput {
                        confirmed: approve || local_prompt,
                        ack_unsigned,
                        channel: Some(channel),
                        actor,
                        allow_local_prompt: local_prompt,
                        session_approved: approve,
                        gate_id,
                        options_fingerprint: fingerprint,
                    };
                    let result = if std::path::Path::new(&target).is_dir() {
                        svc.install(std::path::Path::new(&target), &approval)?
                    } else {
                        svc.install_ref(&target, &approval)?
                    };
                    println!("{}", serde_json::to_string_pretty(&result)?);
                    if !result.ok {
                        std::process::exit(1);
                    }
                }
                AgpkAction::Upgrade {
                    target,
                    approve,
                    ack_unsigned,
                    channel,
                    actor,
                    local_prompt,
                    gate_id,
                    fingerprint,
                } => {
                    if local_prompt {
                        svc.approver.allow_interactive_local = true;
                    }
                    let approval = ApprovalInput {
                        confirmed: approve || local_prompt,
                        ack_unsigned,
                        channel: Some(channel),
                        actor,
                        allow_local_prompt: local_prompt,
                        session_approved: approve,
                        gate_id,
                        options_fingerprint: fingerprint,
                    };
                    let result = if std::path::Path::new(&target).is_dir() {
                        svc.upgrade(std::path::Path::new(&target), &approval)?
                    } else {
                        let mut r = svc.install_ref(&target, &approval)?;
                        r.receipt.op = "upgrade".into();
                        r
                    };
                    println!("{}", serde_json::to_string_pretty(&result)?);
                    if !result.ok {
                        std::process::exit(1);
                    }
                }
                AgpkAction::Remove {
                    id,
                    approve,
                    ack_unsigned,
                    channel,
                    actor,
                    local_prompt,
                } => {
                    if local_prompt {
                        svc.approver.allow_interactive_local = true;
                    }
                    let approval = ApprovalInput {
                        confirmed: approve || local_prompt,
                        ack_unsigned,
                        channel: Some(channel),
                        actor,
                        allow_local_prompt: local_prompt,
                        session_approved: approve,
                        gate_id: None,
                        options_fingerprint: None,
                    };
                    let result = svc.remove(&id, &approval)?;
                    println!("{}", serde_json::to_string_pretty(&result)?);
                    if !result.ok {
                        std::process::exit(1);
                    }
                }
                AgpkAction::Verify { target } => {
                    let report = svc.verify(&target)?;
                    println!("{}", serde_json::to_string_pretty(&report)?);
                }
                AgpkAction::Validate { path } => {
                    let report = validate_package_dir(std::path::Path::new(&path))?;
                    println!("{}", serde_json::to_string_pretty(&report)?);
                    if !report.ok {
                        std::process::exit(1);
                    }
                }
                AgpkAction::Pack { path } => {
                    let report = pack_dir(std::path::Path::new(&path))?;
                    println!("{}", serde_json::to_string_pretty(&report)?);
                }
                AgpkAction::Sign { path } => {
                    let sig = product_agentx::agpk::sign_package_dir(std::path::Path::new(&path))?;
                    let report = validate_package_dir(std::path::Path::new(&path))?;
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&serde_json::json!({
                            "signature": sig,
                            "validate": report,
                        }))?
                    );
                    if !report.ok {
                        std::process::exit(1);
                    }
                }
                AgpkAction::Scaffold {
                    path,
                    id,
                    name,
                    version,
                    signed,
                } => {
                    let p = scaffold_sample(std::path::Path::new(&path), &id, &name, &version, signed)?;
                    println!("scaffolded {}", p.display());
                }
                AgpkAction::SurfaceScaffold {
                    path,
                    software,
                    vendor,
                } => {
                    let p = write_surface_scaffold(std::path::Path::new(&path), &software, &vendor)?;
                    println!("surface scaffold {}", p.display());
                }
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
            SkillAction::Create {
                name,
                description,
                skill_id,
                agent_id,
                function,
                step,
                keyword,
                pattern,
                created_by,
            } => {
                use product_agentx::skill_manual::{
                    create_manual_skill, ManualSkillInput, ManualSkillStepInput,
                };
                use product_agentx::agent_function::AgentFunction;

                let skill_id = skill_id.unwrap_or_else(|| {
                    format!("manual-{}", chrono::Utc::now().timestamp())
                });

                // 解析 --function（中英文都支持·未知落 Custom）。
                let functions: Vec<AgentFunction> = function
                    .iter()
                    .map(|s| AgentFunction::from_str_ci(s))
                    .collect();

                // 解析 --step "description|action|validation|critical(true/false)"。
                let steps: Vec<ManualSkillStepInput> = step
                    .iter()
                    .map(|raw| {
                        let parts: Vec<&str> = raw.splitn(4, '|').collect();
                        ManualSkillStepInput {
                            description: parts.first().unwrap_or(&"").to_string(),
                            action: parts.get(1).unwrap_or(&"").to_string(),
                            validation: parts.get(2).unwrap_or(&"done").to_string(),
                            fallback: None,
                            critical: parts
                                .get(3)
                                .map(|c| {
                                    let lc = c.trim().to_ascii_lowercase();
                                    lc == "true" || lc == "1" || lc == "yes"
                                })
                                .unwrap_or(true),
                        }
                    })
                    .collect();

                let input = ManualSkillInput {
                    skill_id: skill_id.clone(),
                    agent_id: agent_id.clone(),
                    name: name.clone(),
                    description: description.clone(),
                    steps,
                    functions,
                    trigger_keywords: keyword,
                    scenario_patterns: pattern,
                    preconditions: Vec::new(),
                    postconditions: Vec::new(),
                    tags: Vec::new(),
                    created_by,
                };

                match create_manual_skill(&input, &home).await {
                    Ok((skill, dim)) => {
                        let summary = serde_json::json!({
                            "status": "created",
                            "skill_id": skill.skill_id,
                            "name": skill.name,
                            "agent_id": skill.agent_id,
                            "state": format!("{:?}", skill.state),
                            "extraction_method": format!("{:?}", skill.provenance.extraction_method),
                            "steps_count": skill.steps.len(),
                            "embedding_dim": dim,
                            "functions": input.functions.iter().map(|f| format!("{f:?}")).collect::<Vec<_>>(),
                            "hint": "skill 已写入 pg skill_embeddings 表·daemon 下次启动 load_skill_store_with_pg 时自动加载",
                        });
                        println!("{}", serde_json::to_string_pretty(&summary)?);
                    }
                    Err(e) => {
                        return Err(format!(
                            "skill create 失败: {e}\n\
                             提示：确保 pg 已起（设 DATABASE_URL/AX_DATABASE_URL 或先跑 `agentx` daemon 让 embedded pg 起来）"
                        ).into());
                    }
                }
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
        Commands::Market { action } => {
            // Product path for 装新软件 = AGPK + share；capability market is optional/legacy.
            eprintln!(
                "{{\"warning\":\"agentx_market_deprecated_for_software_install\",\"message\":\"装新软件主路径 = agentx agpk (share AGPK sources). agentx market 为 capability 目录兼容面，需 AGENTOSX_MARKET_ENDPOINT。\",\"prefer\":\"agentx agpk list-options | plan | install\"}}"
            );
            match action {
            MarketAction::List { demo } => {
                let client = build_market_client(demo)?;
                let caps = client.list_capabilities()?;
                println!("{}", serde_json::to_string_pretty(&caps)?);
            }
            MarketAction::Search { query, demo } => {
                let client = build_market_client(demo)?;
                let caps = client.list_capabilities()?;
                let query = query.to_ascii_lowercase();
                let filtered: Vec<_> = caps
                    .into_iter()
                    .filter(|c| {
                        c.capability_id.to_ascii_lowercase().contains(&query)
                            || c.name.to_ascii_lowercase().contains(&query)
                            || c.description.to_ascii_lowercase().contains(&query)
                    })
                    .collect();
                println!("{}", serde_json::to_string_pretty(&filtered)?);
            }
            MarketAction::Show { app_id, demo } => {
                let client = build_market_client(demo)?;
                let contract = client.fetch_contract(&app_id)?;
                println!("{}", serde_json::to_string_pretty(&contract)?);
            }
            MarketAction::Install { app_id, demo } => {
                let client = build_market_client(demo)?;
                let contract = client.fetch_contract(&app_id)?;
                let mut bootstrap =
                    product_agentx::capability::CapabilityBootstrap::new(home.join("capability"));
                let _ = bootstrap.load_all();
                let descriptor = client.register_into_catalog(&mut bootstrap, &contract.capability)?;
                println!("{}", serde_json::to_string_pretty(&descriptor)?);
            }
            MarketAction::SyncCatalog { demo } => {
                let client = build_market_client(demo)?;
                let mut bootstrap =
                    product_agentx::capability::CapabilityBootstrap::new(home.join("capability"));
                let _ = bootstrap.load_all();
                let registered = client.discover_and_register_all(&mut bootstrap)?;
                println!("{}", serde_json::to_string_pretty(&registered)?);
            }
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
            LlmAction::Status => {
                let st = product_agentx::llm_profiles::status(&home);
                println!("{}", serde_json::to_string_pretty(&st)?);
            }
            LlmAction::Presets => {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&product_agentx::llm_profiles::builtin_presets())?
                );
            }
            LlmAction::List => {
                let list = product_agentx::llm_profiles::list_profiles(&home);
                println!("{}", serde_json::to_string_pretty(&list)?);
            }
            LlmAction::Switch { profile_id } => {
                product_agentx::llm_profiles::enable_profile(&home, &profile_id)?;
                println!(
                    "{}",
                    serde_json::json!({ "enabled": profile_id, "status": "ok" })
                );
            }
            LlmAction::Test { profile } => {
                let rt = tokio::runtime::Runtime::new()?;
                let v = rt.block_on(product_agentx::llm_profiles::test_profile(
                    &home,
                    profile.as_deref(),
                ))?;
                println!("{}", serde_json::to_string_pretty(&v)?);
            }
            LlmAction::Login { profile } => {
                match product_agentx::llm_profiles::oauth_login_start(&home, &profile) {
                    Ok(v) => println!("{}", serde_json::to_string_pretty(&v)?),
                    Err(e) => {
                        println!(
                            "{}",
                            serde_json::json!({ "error": e, "fallback_preset": "xai_api" })
                        );
                        return Err(e.into());
                    }
                }
            }
            LlmAction::Logout { profile } => {
                product_agentx::llm_profiles::logout_oauth(&home, &profile)?;
                println!("{}", serde_json::json!({ "status": "ok", "logged_in": false }));
            }
            LlmAction::Check => {
                // Prefer multi-profile store (oauth materialize + model normalize); fall back to llm.json.
                use agentx_soul::model_access::client::LlmClient;
                use agentx_soul::model_access::routing::Scenario;
                use product_agentx::config::LlmRoutingSidecarExt;
                use product_agentx::llm_profiles::{
                    materialize_endpoint_for_request, materialize_routing_for_scenario,
                };
                let _network: std::sync::Arc<dyn agentx_mechanism::network::NetworkAccess> =
                    std::sync::Arc::new(agentx_mechanism::reqwest_network::ReqwestNetwork::new());
                let client = if let Some(routing) =
                    agentx_soul::model_access::routing::LlmRoutingConfig::load_from_sidecar(&home)
                {
                    let routing = materialize_routing_for_scenario(
                        &home,
                        &routing,
                        Scenario::Conversation,
                    )
                    .map_err(|e| e.to_string())?;
                    LlmClient::for_scenario(&routing, Scenario::Conversation, _network)?
                } else {
                    let llm_json = home.join("llm.json");
                    let data = std::fs::read_to_string(&llm_json).map_err(|e| {
                        format!("LLM not configured (cannot read {}): {e}", llm_json.display())
                    })?;
                    let v: serde_json::Value = serde_json::from_str(&data)
                        .map_err(|e| format!("llm.json parse error: {e}"))?;
                    let llm_config: product_agentx::config::LlmConfig = serde_json::from_value(v)
                        .map_err(|e| format!("llm.json field error: {e}"))?;
                    let llm_config = materialize_endpoint_for_request(&home, &llm_config)
                        .map_err(|e| e.to_string())?;
                    LlmClient::new(llm_config, _network)?
                };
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
                // Prefer multi-profile status (auth + oauth login); fall back to llm.json summary.
                let st = product_agentx::llm_profiles::status(&home);
                if st.configured || st.profile_count > 0 {
                    println!(
                        "{}",
                        serde_json::json!({
                            "llm": if st.configured { "configured" } else { "partial" },
                            "auth": st.auth,
                            "protocol": st.protocol,
                            "model": st.model,
                            "base_url": st.base_url,
                            "has_credential": st.has_credential,
                            "enabled_profile_id": st.enabled_profile_id,
                            "profile_count": st.profile_count,
                            // legacy field: true when api_key track has key OR oauth logged in
                            "api_key_set": st.has_credential && st.auth == "api_key",
                        })
                    );
                } else {
                    let llm_json = home.join("llm.json");
                    let out = match std::fs::read_to_string(&llm_json) {
                        Ok(data) => match serde_json::from_str::<serde_json::Value>(&data) {
                            Ok(v) => {
                                let api_key_set = v
                                    .get("api_key")
                                    .and_then(|x| x.as_str())
                                    .map(|s| !s.trim().is_empty())
                                    .unwrap_or(false);
                                let auth = v
                                    .get("auth")
                                    .and_then(|x| x.as_str())
                                    .unwrap_or("api_key");
                                serde_json::json!({
                                    "llm": "configured",
                                    "auth": auth,
                                    "protocol": v.get("protocol").and_then(|x| x.as_str()).unwrap_or_default(),
                                    "model": v.get("model").and_then(|x| x.as_str()).unwrap_or_default(),
                                    "base_url": v.get("base_url").and_then(|x| x.as_str()).unwrap_or_default(),
                                    "api_key_set": api_key_set,
                                    "has_credential": api_key_set || auth == "oauth",
                                })
                            }
                            Err(_) => serde_json::json!({ "llm": "not_configured" }),
                        },
                        Err(_) => serde_json::json!({ "llm": "not_configured" }),
                    };
                    println!("{}", serde_json::to_string(&out)?);
                }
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

            // EOS 退役收口：注册走树根 agent-identity（issue AGIN card → register_with_agin_async）。
            // 旧 EOS `/api/v1/runtime/agents/register` HMAC handshake 已退役（502），不再调用。
            // ⚠️ 注意：本入口后续的 PlatformClient.authenticate_http / send_heartbeat_http /
            // poll_tasks_http 仍打 EOS `/api/v1/runtime/agents` 运行时数据面（platform.rs:76-80），
            // 那条数据面 EOS 耦合是独立议题，不在本次 register/decommission 收口范围内（见交接报告）。
            let root_agin_url = kernel_config::root_identity_url()
                .map(|v| v.trim_end_matches('/').to_string())
                .unwrap_or_else(|| entrypoint.endpoint.trim_end_matches('/').to_string());
            let flow = RegistrationFlow::new(home.join("registration"));
            let agin_outcome =
                product_agentx::agent_id::bootstrap_agent_id(&home, &root_agin_url).await;
            let agin_identity =
                product_agentx::agent_id::AgentIdentity::from_outcome(&agin_outcome);
            let signed_card = match &agin_outcome {
                product_agentx::agent_id::SelfRegisterOutcome::Signed(card) => {
                    if let Err(e) = product_agentx::agent_id::verify_agent_id_card(card) {
                        tracing::error!(
                            error = %e,
                            "AGIN self-verify failed; continuing with root-issued card"
                        );
                    }
                    card.clone()
                }
                product_agentx::agent_id::SelfRegisterOutcome::UnsignedLocal { reason, .. } => {
                    return Err(
                        format!("container entrypoint: AGIN issue unsigned_local: {reason}").into(),
                    );
                }
            };
            let (register_resp, runtime_credential) = flow
                .register_with_agin_async(
                    &root_agin_url,
                    &signed_card.agin,
                    &entrypoint.name,
                    &entrypoint.version,
                    &agin_identity.local_id,
                    signed_card.to_kernel_card(),
                )
                .await?;
            if let Some(rc) = runtime_credential.as_ref() {
                let rc_path = home.join("credentials").join("runtime_credential.json");
                if let Some(parent) = rc_path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                use std::io::Write;
                use std::os::unix::fs::OpenOptionsExt;
                if let Ok(rc_json) = serde_json::to_string_pretty(rc) {
                    std::fs::OpenOptions::new()
                        .write(true)
                        .create(true)
                        .truncate(true)
                        .mode(0o600)
                        .open(&rc_path)
                        .and_then(|mut f| f.write_all(rc_json.as_bytes()))?;
                }
            }
            let register_status = register_resp
                .get("status")
                .and_then(|s| s.as_str())
                .unwrap_or("registered")
                .to_string();

            // 运行时数据面身份仍来自 IdentityBootstrap（EOS runtime API 遗留，独立议题）。
            let identity_bootstrap = IdentityBootstrap::new(home.join("identity"));
            let identity = identity_bootstrap.load()?;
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
                    "registration_status": register_status,
                    "registration_agin": signed_card.agin,
                    "runtime_credential_minted": runtime_credential.is_some(),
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
        Commands::Login {
            email,
            password,
            im_base,
        } => {
            if let Some(base) = im_base {
                std::env::set_var("AGENTX_IM_API_BASE", base);
            }
            // 密码仅传给 IM 客户端；不 println
            match product_agentx::human_session::login_main_with_im(&home, &email, &password) {
                Ok(s) => {
                    let v = product_agentx::human_session::SessionPublicView::from(&s);
                    println!("{}", serde_json::to_string_pretty(&v)?);
                }
                Err(e) => {
                    eprintln!("login failed: {e}");
                    std::process::exit(1);
                }
            }
        }
        Commands::Guest | Commands::Logout => {
            let s = product_agentx::human_session::switch_to_guest(&home)?;
            let v = product_agentx::human_session::SessionPublicView::from(&s);
            println!("{}", serde_json::to_string_pretty(&v)?);
        }
        Commands::Whoami => {
            // E-13 单脑：whoami 反映 Talk 登录态（派生加载）。
            let s = product_agentx::human_session::load_session_with_im_fallback(&home)?;
            let v = product_agentx::human_session::SessionPublicView::from(&s);
            println!("{}", serde_json::to_string_pretty(&v)?);
        }
        Commands::OfficeRefresh => {
            // E-13：先派生（Talk 已登则合成 Main 落盘），再走既有权益探测。
            let _ = product_agentx::human_session::load_session_with_im_fallback(&home);
            match product_agentx::human_session::refresh_office_unlock(&home) {
                Ok(s) => {
                    let v = product_agentx::human_session::SessionPublicView::from(&s);
                    println!("{}", serde_json::to_string_pretty(&v)?);
                }
                Err(e) => {
                    eprintln!("office-refresh failed: {e}");
                    std::process::exit(1);
                }
            }
        }
        Commands::OfficeUnlock { set, clear } => {
            if set == clear {
                eprintln!("use exactly one of --set or --clear");
                std::process::exit(2);
            }
            match product_agentx::human_session::set_office_unlocked(&home, set) {
                Ok(s) => {
                    let v = product_agentx::human_session::SessionPublicView::from(&s);
                    println!("{}", serde_json::to_string_pretty(&v)?);
                }
                Err(e) => {
                    eprintln!("office-unlock failed: {e}");
                    std::process::exit(1);
                }
            }
        }
        Commands::SessionRenew => {
            match product_agentx::human_session::renew_session_access(&home) {
                Ok(s) => {
                    let v = product_agentx::human_session::SessionPublicView::from(&s);
                    println!("{}", serde_json::to_string_pretty(&v)?);
                }
                Err(e) => {
                    eprintln!("session-renew failed: {e}");
                    std::process::exit(1);
                }
            }
        }
        Commands::Scheme3 { action } => match action {
            Scheme3Action::Agin { name, version } => {
                let id = product_agentx::desktop_scheme3::obtain_local_agin(&home, &name, &version)
                    .map_err(|e| e.to_string())?;
                println!(
                    "{}",
                    serde_json::json!({
                        "agin": id.agin,
                        "instance_id": id.instance_id,
                        "status": format!("{:?}", id.status),
                        "fingerprint": id.fingerprint,
                    })
                );
            }
            Scheme3Action::HmacHeaders {
                principal_id,
                method,
                path,
                secret,
            } => {
                let secret = secret
                    .or_else(|| std::env::var("AGENTX_IM_HMAC_SECRET").ok())
                    .ok_or_else(|| "--secret or AGENTX_IM_HMAC_SECRET required".to_string())?;
                let signer =
                    product_agentx::desktop_scheme3::hmac_signer_from_secret(&principal_id, &secret);
                let map =
                    product_agentx::desktop_scheme3::sign_headers_map(&signer, &method, &path);
                println!("{}", serde_json::to_string_pretty(&map)?);
            }
            Scheme3Action::HmacVerify {
                principal_id,
                secret,
                timestamp,
                nonce,
                signature,
                method,
                path,
            } => {
                let ok = product_agentx::desktop_scheme3::verify_im_agent_hmac_local(
                    &principal_id,
                    &secret,
                    &method,
                    &path,
                    timestamp,
                    &nonce,
                    &signature,
                );
                println!("{}", serde_json::json!({ "valid": ok }));
                if !ok {
                    std::process::exit(2);
                }
            }
            Scheme3Action::Login {
                email,
                password,
                im_base,
            } => {
                if let Some(base) = im_base {
                    std::env::set_var("AGENTX_IM_API_BASE", base);
                }
                match product_agentx::desktop_scheme3::main_login(&home, &email, &password) {
                    Ok(s) => {
                        product_agentx::desktop_scheme3::assert_main_can_use_im(&s)
                            .map_err(|e| e.to_string())?;
                        let v = product_agentx::human_session::SessionPublicView::from(&s);
                        println!("{}", serde_json::to_string_pretty(&v)?);
                    }
                    Err(e) => {
                        eprintln!("scheme3 login failed: {e}");
                        std::process::exit(1);
                    }
                }
            }
            Scheme3Action::Guest => {
                let s = product_agentx::desktop_scheme3::guest_session(&home)
                    .map_err(|e| e.to_string())?;
                product_agentx::desktop_scheme3::assert_guest_cannot_use_im(&s)
                    .map_err(|e| e.to_string())?;
                let v = product_agentx::human_session::SessionPublicView::from(&s);
                println!("{}", serde_json::to_string_pretty(&v)?);
            }
            Scheme3Action::Llm {
                base_url,
                model,
                api_key,
            } => {
                let path = product_agentx::desktop_scheme3::write_day0_llm(
                    &home, &base_url, &model, &api_key,
                )
                .map_err(|e| e.to_string())?;
                println!("{}", serde_json::json!({ "path": path, "ok": true }));
            }
            Scheme3Action::DeepLink {
                agent,
                conversation,
            } => {
                if let Some(c) = conversation {
                    println!(
                        "{}",
                        product_agentx::desktop_scheme3::deep_link_conversation(&c)
                    );
                } else {
                    println!(
                        "{}",
                        product_agentx::desktop_scheme3::deep_link_avatar_field(agent.as_deref())
                    );
                }
            }
            Scheme3Action::PreinstallManifest => {
                print!(
                    "{}",
                    product_agentx::desktop_scheme3::preinstall_manifest_json()
                );
            }
            Scheme3Action::BindAgent {
                agent_principal_id,
                access_token,
                im_base,
            } => {
                let base = im_base.unwrap_or_else(product_agentx::human_session::im_api_base);
                let v = product_agentx::desktop_scheme3::bind_agent_to_main_account_http(
                    &base,
                    &access_token,
                    &agent_principal_id,
                )
                .map_err(|e| e.to_string())?;
                println!("{}", serde_json::to_string_pretty(&v)?);
            }
            Scheme3Action::Enroll {
                access_token,
                agin,
                display_name,
                instance_id,
                principal_id,
                im_base,
            } => {
                let base = im_base.unwrap_or_else(product_agentx::human_session::im_api_base);
                let req = product_agentx::desktop_scheme3::AgentImEnrollRequest {
                    agin,
                    display_name,
                    instance_id,
                    principal_id,
                };
                let v = product_agentx::desktop_scheme3::enroll_agent_http(
                    &base,
                    &access_token,
                    &req,
                )
                .map_err(|e| e.to_string())?;
                println!("{}", serde_json::to_string_pretty(&v)?);
            }
            Scheme3Action::EnrollBind {
                access_token,
                agent_principal_id,
                agin,
                display_name,
                instance_id,
                im_base,
            } => {
                let base = im_base.unwrap_or_else(product_agentx::human_session::im_api_base);
                let req = product_agentx::desktop_scheme3::AgentImEnrollRequest {
                    agin,
                    display_name,
                    instance_id,
                    principal_id: Some(agent_principal_id.clone()),
                };
                let v = product_agentx::desktop_scheme3::enroll_bind_main_agent_http(
                    &base,
                    &access_token,
                    &req,
                    &agent_principal_id,
                )
                .map_err(|e| e.to_string())?;
                println!("{}", serde_json::to_string_pretty(&v)?);
            }
            Scheme3Action::Send {
                principal_id,
                secret,
                conversation_id,
                text,
                im_base,
            } => {
                let base = im_base.unwrap_or_else(product_agentx::human_session::im_api_base);
                let signer =
                    product_agentx::desktop_scheme3::hmac_signer_from_secret(&principal_id, &secret);
                let mid = product_agentx::desktop_scheme3::agent_hmac_send_text_http(
                    &base,
                    &signer,
                    &conversation_id,
                    &text,
                )
                .map_err(|e| e.to_string())?;
                println!("{}", serde_json::json!({ "message_id": mid }));
            }
            Scheme3Action::HumanSend {
                access_token,
                conversation_id,
                text,
                im_base,
            } => {
                let base = im_base.unwrap_or_else(product_agentx::human_session::im_api_base);
                let mid = product_agentx::desktop_scheme3::human_send_text_http(
                    &base,
                    &access_token,
                    &conversation_id,
                    &text,
                )
                .map_err(|e| e.to_string())?;
                println!("{}", serde_json::json!({ "message_id": mid }));
            }
            Scheme3Action::TwoWayProbe {
                access_token,
                secret,
                agent_principal_id,
                agin,
                instance_id,
                display_name,
                im_base,
                use_local_agin,
            } => {
                let base = im_base
                    .or_else(|| std::env::var("IM_BASE").ok())
                    .unwrap_or_else(product_agentx::human_session::im_api_base);
                let token = access_token
                    .or_else(|| std::env::var("HUMAN_TOKEN").ok())
                    .ok_or_else(|| "--access-token or HUMAN_TOKEN required".to_string())?;
                let secret = secret
                    .or_else(|| std::env::var("AGENT_HMAC_SECRET").ok())
                    .or_else(|| std::env::var("AGENTX_IM_HMAC_SECRET").ok())
                    .ok_or_else(|| "--secret or AGENT_HMAC_SECRET required".to_string())?;
                let mk_uuid = || {
                    use std::time::{SystemTime, UNIX_EPOCH};
                    let t = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map(|d| d.as_nanos())
                        .unwrap_or(0);
                    // UUID-shaped agent principal (im-api PrincipalId requires agent:<uuid>)
                    format!(
                        "{:08x}-{:04x}-4{:03x}-a{:03x}-{:012x}",
                        (t & 0xffff_ffff) as u32,
                        ((t >> 32) & 0xffff) as u16,
                        ((t >> 48) & 0x0fff) as u16,
                        ((t >> 60) & 0x0fff) as u16,
                        (t >> 72) & 0xffff_ffff_ffff
                    )
                };
                let (agin_v, inst_v) = if use_local_agin {
                    match product_agentx::desktop_scheme3::obtain_local_agin(
                        &home, "desktop-main", "1.0.0",
                    ) {
                        Ok(id) => (id.agin, id.instance_id),
                        Err(_) => (
                            agin.unwrap_or_else(|| format!("agin-{}", mk_uuid())),
                            instance_id.unwrap_or_else(|| format!("inst-{}", mk_uuid())),
                        ),
                    }
                } else {
                    (
                        agin.ok_or_else(|| "--agin required when --use-local-agin=false".to_string())?,
                        instance_id
                            .ok_or_else(|| "--instance-id required when --use-local-agin=false".to_string())?,
                    )
                };
                let agent_pid = agent_principal_id.unwrap_or_else(|| format!("agent:{}", mk_uuid()));
                let req = product_agentx::desktop_scheme3::AgentImEnrollRequest {
                    agin: agin_v,
                    display_name,
                    instance_id: inst_v,
                    principal_id: Some(agent_pid.clone()),
                };
                let evidence = product_agentx::desktop_scheme3::two_way_probe_http(
                    &base, &token, &secret, &req, &agent_pid,
                )
                .map_err(|e| e.to_string())?;
                // Stable evidence line for guest serial / skeptic grep
                println!("IM_CLIENT_EVIDENCE {}", serde_json::to_string(&evidence)?);
                println!("{}", serde_json::to_string_pretty(&evidence)?);
                let ok = evidence
                    .get("agent_message_id")
                    .and_then(|v| v.as_str())
                    .is_some_and(|s| !s.is_empty())
                    && evidence
                        .get("human_message_id")
                        .and_then(|v| v.as_str())
                        .is_some_and(|s| !s.is_empty())
                    && evidence
                        .get("bad_hmac_rejected")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                if !ok {
                    std::process::exit(2);
                }
            }
        },
        Commands::Driver { action } => match action {
            DriverAction::Lsmod => {
                let rows = product_agentx::driver_manager::lsmod()?;
                println!("{}", serde_json::to_string_pretty(&rows)?);
            }
            DriverAction::Available => {
                let rows = product_agentx::driver_manager::available_modules()?;
                println!("{}", serde_json::to_string_pretty(&rows)?);
            }
            DriverAction::Diagnose => {
                let report = product_agentx::driver_manager::diagnose_drivers()?;
                println!("{}", serde_json::to_string_pretty(&report)?);
                println!(
                    "DRIVER_DIAGNOSE_EVIDENCE pci_total={} pci_without_driver={} firmware_missing={} issues={}",
                    report.pci_total,
                    report.pci_without_driver,
                    report.firmware_missing,
                    report.issues.len()
                );
            }
            DriverAction::Ensure => {
                let r = product_agentx::driver_manager::ensure_drivers()?;
                println!("{}", serde_json::to_string_pretty(&r)?);
                println!("DRIVER_ENSURE_EVIDENCE ok=true");
            }
            DriverAction::Load { module, arg } => {
                // 访客也可做系统驱动（真源：系统能力访客可用）
                let r = product_agentx::driver_manager::modprobe_load(&module, &arg)?;
                println!("{}", serde_json::to_string_pretty(&r)?);
                if !r.success {
                    std::process::exit(1);
                }
            }
            DriverAction::DownloadInstall {
                url,
                sha256,
                modprobe,
                dest_dir,
            } => {
                // 下载装驱动：访客可用（系统能力）；与 Office/IM 无关
                let r = product_agentx::driver_manager::download_and_install_driver(
                    &url,
                    std::path::Path::new(&dest_dir),
                    sha256.as_deref(),
                    modprobe.as_deref(),
                )?;
                println!("{}", serde_json::to_string_pretty(&r)?);
            }
        },
        Commands::Settings { action } => match action {
            SettingsAction::Show => {
                let home2 = home.clone();
                let s = tokio::task::spawn_blocking(move || {
                    product_agentx::os_settings::settings_summary(&home2)
                })
                .await
                .map_err(|e| format!("settings join: {e}"))?
                .map_err(|e| format!("{e}"))?;
                println!("{}", serde_json::to_string_pretty(&s)?);
            }
            SettingsAction::Network => {
                let home2 = home.clone();
                let s = tokio::task::spawn_blocking(move || {
                    product_agentx::os_settings::settings_summary(&home2)
                })
                .await
                .map_err(|e| format!("settings join: {e}"))?
                .map_err(|e| format!("{e}"))?;
                println!("{}", serde_json::to_string_pretty(&s.network)?);
            }
            SettingsAction::Session => {
                let s = product_agentx::human_session::load_session(&home)?;
                let v = product_agentx::human_session::SessionPublicView::from(&s);
                println!("{}", serde_json::to_string_pretty(&v)?);
            }
            SettingsAction::FirewallShow => {
                print!("{}", product_agentx::os_settings::firewall_preview());
            }
            SettingsAction::FirewallApply => {
                product_agentx::os_settings::firewall_apply().map_err(|e| format!("{e}"))?;
                println!("firewall applied");
            }
            SettingsAction::Users => {
                let u = product_agentx::os_settings::list_users_safe().map_err(|e| format!("{e}"))?;
                println!("{}", serde_json::to_string_pretty(&u)?);
            }
            SettingsAction::Office => {
                let home2 = home.clone();
                let s = tokio::task::spawn_blocking(move || {
                    product_agentx::os_settings::settings_summary(&home2)
                })
                .await
                .map_err(|e| format!("settings join: {e}"))?
                .map_err(|e| format!("{e}"))?;
                println!("{}", serde_json::to_string_pretty(&s.office)?);
            }
            SettingsAction::SetHostname { name } => {
                product_agentx::os_settings::set_hostname(&name).map_err(|e| format!("{e}"))?;
                println!("hostname set to {name}");
            }
            SettingsAction::SetTimezone { tz } => {
                product_agentx::os_settings::set_timezone(&home, &tz)
                    .map_err(|e| format!("{e}"))?;
                println!("timezone set to {tz}");
            }
            SettingsAction::ApplyNetwork {
                mode,
                ip,
                prefix_len,
                gateway,
                dns,
                ssid,
                password,
            } => {
                use product_agentx::os_settings::NetworkApplyRequest;
                let req = match mode.as_str() {
                    "dhcp" => NetworkApplyRequest::Dhcp,
                    "static" => NetworkApplyRequest::Static {
                        ip: ip.ok_or("static requires --ip")?,
                        prefix_len: prefix_len.ok_or("static requires --prefix-len")?,
                        gateway: gateway.ok_or("static requires --gateway")?,
                        dns,
                    },
                    "wifi" => NetworkApplyRequest::Wifi {
                        ssid: ssid.ok_or("wifi requires --ssid")?,
                        password: password.unwrap_or_default(),
                    },
                    other => return Err(format!("unknown network mode: {other}").into()),
                };
                let path = product_agentx::os_settings::apply_network(&home, req.into())
                    .map_err(|e| format!("{e}"))?;
                println!("network applied → {}", path.display());
            }
            SettingsAction::SshStatus => {
                let s = product_agentx::os_settings::ssh_status();
                println!("{}", serde_json::to_string_pretty(&s)?);
            }
            SettingsAction::SshEnable => {
                let s = product_agentx::os_settings::ssh_enable().map_err(|e| format!("{e}"))?;
                println!("{}", serde_json::to_string_pretty(&s)?);
            }
            SettingsAction::SshRestart => {
                let s = product_agentx::os_settings::ssh_restart().map_err(|e| format!("{e}"))?;
                println!("{}", serde_json::to_string_pretty(&s)?);
            }
            SettingsAction::SshDisable => {
                let s = product_agentx::os_settings::ssh_disable().map_err(|e| format!("{e}"))?;
                println!("{}", serde_json::to_string_pretty(&s)?);
            }
            SettingsAction::Doctor => {
                let home2 = home.clone();
                let s = tokio::task::spawn_blocking(move || {
                    product_agentx::os_settings::settings_summary(&home2)
                })
                .await
                .map_err(|e| format!("settings join: {e}"))?
                .map_err(|e| format!("{e}"))?;
                println!("=== AgentOS X settings doctor (server/headless) ===");
                println!("hostname: {}", s.hostname);
                println!("kernel:   {}", s.kernel);
                println!("timezone: {} | local={}", s.timezone, s.time_local);
                println!(
                    "locale:   LANG={} KEYMAP={}",
                    s.locale.lang, s.locale.keymap
                );
                println!(
                    "session:  role={:?} email={:?} office_unlocked={}",
                    s.session.role, s.session.email, s.session.office_unlocked
                );
                println!(
                    "ssh:      unit={} active={} enabled={:?}",
                    s.ssh.unit, s.ssh.active, s.ssh.enabled
                );
                println!(
                    "network:  {} dns={} internet={}",
                    s.network.overall, s.network.dns_ok, s.network.internet_ok
                );
                println!(
                    "office:   visible={} usable={} reason={:?}",
                    s.office.visible, s.office.usable, s.office.lock_reason
                );
                println!(
                    "policy:   system_write={} office_write={} role={}",
                    s.policy.system_write_allowed,
                    s.policy.office_write_allowed,
                    s.policy.role
                );
                println!("users={} drivers_loaded={}", s.users_count, s.drivers_loaded);
                for n in &s.notes {
                    println!("note: {n}");
                }
                println!("=== full JSON ===");
                println!("{}", serde_json::to_string_pretty(&s)?);
            }
            SettingsAction::LocaleShow => {
                let loc = product_agentx::os_settings::locale_status();
                println!("{}", serde_json::to_string_pretty(&loc)?);
            }
            SettingsAction::SetLocale { locale, keymap } => {
                product_agentx::os_settings::set_locale(&home, &locale, &keymap)
                    .map_err(|e| format!("{e}"))?;
                println!("locale={locale} keymap={keymap}");
            }
            SettingsAction::SetLanguage { language } => {
                product_agentx::os_settings::set_locale_from_language(&home, &language)
                    .map_err(|e| format!("{e}"))?;
                println!("language={language} applied");
            }
        },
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
        assert_eq!(config.version, env!("CARGO_PKG_VERSION"));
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
    fn require_trimmed_env_returns_trimmed_value_when_set() {
        std::env::set_var("AX_AUTH_KEY", "legacy-key");
        assert_eq!(require_trimmed_env("AX_AUTH_KEY").unwrap(), "legacy-key");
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

        assert_eq!(report.order_id.as_deref(), Some("order-paid"));
        assert!(report.status.enterprise_os_self_deploy_package_ok);
        assert!(report.status.agentx_task_execution_receipt_ok);
        assert!(report.status.im_agentx_notification_ok);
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

        assert!(!report.status.agentx_task_execution_receipt_ok);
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

        assert!(!report.status.agentx_task_execution_receipt_ok);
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
        assert!(report.status.agentx_basic_package_ok);
        assert!(!report.status.enterprise_os_self_deploy_package_ok);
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
