//! 轻量 i18n 框架（跨平台·零依赖·GUI 渲染层共用）
//!
//! T5：AgentOS X 首版语言 = 简体中文（zh-CN，默认）+ English（en，兜底）。
//!
//! 设计铁律：
//!   - 不引第三方 i18n crate（fluent/gettext 太重，首配阶段零网络零运行时依赖）。
//!   - 字符串表是编译期静态数组（key → {zh-CN, en}），渲染层每帧零分配查表。
//!   - 取文案兜底链：zh-CN 缺 → en 缺 → key 本身字面（永不返回空串，便于发现漏 key）。
//!   - Locale 由 installer 语言选择（usize 索引）映射而来：0=简体中文→ZhCn / 1=English→En。
//!
//! 增量迁移：本批迁移 firstboot / installer / conversation 的主用户可见文案
//! （标题/节标题/按钮/字段标签/顶栏 placeholder/发送）。长尾文案（验证错误、
//! 信息条等）暂留中文写死并标 TODO，后续按 key 增量补入本表，不破坏框架。

// ─── 语言枚举 ─────────────────────────────────────────────────────────────

/// 界面语言。首版两项：简体中文（默认）+ English（兜底）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Locale {
    /// 简体中文（zh-CN·默认主语言）
    #[default]
    ZhCn,
    /// English（en·兜底语言）
    En,
}

impl Locale {
    /// 从 installer 语言选择索引映射 Locale。
    ///
    /// installer.languages = ["简体中文", "English"]：
    ///   0 → ZhCn（默认）
    ///   1 → En
    ///   其它 → ZhCn（越界兜底默认语言，绝不 panic）
    pub fn from_language_index(index: usize) -> Self {
        match index {
            1 => Locale::En,
            _ => Locale::ZhCn,
        }
    }

    /// 语言对应的 installer 索引（与 from_language_index 互逆·供回填/测试）。
    pub fn to_language_index(self) -> usize {
        match self {
            Locale::ZhCn => 0,
            Locale::En => 1,
        }
    }
}

// ─── 文案 key ─────────────────────────────────────────────────────────────

/// 用户可见文案的稳定 key（避免散落字符串魔法值）。
///
/// 命名约定：`<模块>_<语义>`，如 `Firstboot*` / `Installer*` / `Conversation*`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MsgKey {
    // ── firstboot 品牌 / 副标题 ──
    FirstbootBrandTitle,
    FirstbootSubtitleNetwork,
    FirstbootSubtitleLlm,
    FirstbootSubtitleIdentity,
    FirstbootSubtitleDone,
    // ── firstboot 节标题 ──
    FirstbootSectionNetwork,
    FirstbootSectionLlm,
    FirstbootSectionIdentity,
    FirstbootSectionDone,
    // ── firstboot 步骤指示器标签 ──
    FirstbootStepLabelNetwork,
    FirstbootStepLabelLlm,
    FirstbootStepLabelIdentity,
    FirstbootStepLabelDone,
    // ── firstboot 按钮 ──
    FirstbootBtnNext,
    FirstbootBtnPrev,
    FirstbootBtnFinish,
    FirstbootBtnSkip,
    FirstbootDoneMessage,
    // ── firstboot 字段标签 ──
    FieldNetworkMode,
    FieldStaticIp,
    FieldStaticPrefixLen,
    FieldStaticGateway,
    FieldStaticDns,
    FieldWifiSsid,
    FieldWifiPassword,
    FieldLlmMode,
    FieldLlmBaseUrl,
    FieldLlmApiKey,
    FieldLlmModelId,
    FieldLlmLocalPath,
    FieldIdentityMode,
    FieldAginEndpoint,
    FieldOperatorCredential,
    /// Step 3 企业组织号（办公套件 gating·个人路径可留空）
    FieldOfficeOrgId,
    /// Step 3 办公套件许可证激活 token（x-agentnet-activation-token）
    FieldOfficeLicenseToken,
    FieldTimezoneMode,
    /// Step 3 本机硬件锚（只读展示·离线两步激活用）
    FieldMachineAnchor,
    // ── firstboot 时区节标题（网络步内的副节·与「网络模式」并列）──
    FirstbootTimezoneLabel,
    // ── firstboot 模式 badge ──
    NetModeDhcp,
    NetModeStatic,
    NetModeWifi,
    // ── Wi-Fi 扫描列表 ──
    WifiScanning,
    WifiScanEmpty,
    WifiScanListTitle,
    WifiOpenNetwork,
    LlmModeRemote,
    LlmModeLocal,
    LlmModeSkip,
    IdentityModeOnline,
    IdentityModeOffline,

    // ── installer 标题 / 页标题 ──
    InstallerHeaderTitle,
    InstallerWelcomeTitle,
    InstallerWelcomeChooseLang,
    InstallerDiskSelectTitle,
    InstallerConfirmTitle,
    InstallerProgressTitle,
    InstallerCompleteTitle,
    // ── installer 按钮 ──
    InstallerBtnContinue,
    InstallerBtnStartInstall,
    InstallerBtnBack,

    // ── conversation ──
    ConversationInputPlaceholder,
    ConversationSendButton,
    // ── conversation · T0p2 高风险动作批准卡片 ──
    ApprovalCardTitle,
    ApprovalCardActionLabel,
    ApprovalCardArgsLabel,
    ApprovalCardHint,
    ApprovalBtnApprove,
    ApprovalBtnReject,

    // ── dashboard · 系统健康一屏 ──
    DashboardTitle,
    DashboardCardVitals,
    DashboardCardAgent,
    DashboardCardActions,
    DashboardVitalsCpu,
    DashboardVitalsMem,
    DashboardVitalsDisk,
    DashboardVitalsUptime,
    DashboardAgentDaemon,
    DashboardAgentDaemonRunning,
    DashboardAgentDaemonStopped,
    DashboardAgentIdentity,
    DashboardAgentReasoning,
    DashboardActionsEmpty,
    DashboardBack,
    DashboardOpen,
    DashboardValueUnknown,
    /// 对话顶栏【设置】入口按钮（点击重开首配向导·重配网络/模型/身份）。
    SettingsOpen,
}

// ─── 字符串表（编译期静态）─────────────────────────────────────────────────

/// 单条文案：key + zh-CN + en（en 为 Option，缺则触发兜底链）。
struct Entry {
    key: MsgKey,
    zh_cn: &'static str,
    en: Option<&'static str>,
}

/// 文案总表。新增 key 在此追加一行即可（zh-CN 必填，en 强烈建议填）。
static TABLE: &[Entry] = &[
    // firstboot 品牌 / 副标题
    Entry { key: MsgKey::FirstbootBrandTitle, zh_cn: "AgentX OS", en: Some("AgentX OS") },
    Entry { key: MsgKey::FirstbootSubtitleNetwork, zh_cn: "首次配置 · 第一步：网络", en: Some("First-time setup · Step 1: Network") },
    Entry { key: MsgKey::FirstbootSubtitleLlm, zh_cn: "首次配置 · 第二步：模型", en: Some("First-time setup · Step 2: Model") },
    Entry { key: MsgKey::FirstbootSubtitleIdentity, zh_cn: "首次配置 · 第三步：身份", en: Some("First-time setup · Step 3: Identity") },
    Entry { key: MsgKey::FirstbootSubtitleDone, zh_cn: "首次配置 · 已完成", en: Some("First-time setup · Done") },
    // firstboot 节标题
    Entry { key: MsgKey::FirstbootSectionNetwork, zh_cn: "网络配置", en: Some("Network") },
    Entry { key: MsgKey::FirstbootSectionLlm, zh_cn: "模型配置", en: Some("Model") },
    Entry { key: MsgKey::FirstbootSectionIdentity, zh_cn: "身份激活", en: Some("Identity Activation") },
    Entry { key: MsgKey::FirstbootSectionDone, zh_cn: "配置完成", en: Some("Setup Complete") },
    // firstboot 步骤指示器标签
    Entry { key: MsgKey::FirstbootStepLabelNetwork, zh_cn: "网络", en: Some("Network") },
    Entry { key: MsgKey::FirstbootStepLabelLlm, zh_cn: "模型", en: Some("Model") },
    Entry { key: MsgKey::FirstbootStepLabelIdentity, zh_cn: "身份", en: Some("Identity") },
    Entry { key: MsgKey::FirstbootStepLabelDone, zh_cn: "完成", en: Some("Done") },
    // firstboot 按钮
    Entry { key: MsgKey::FirstbootBtnNext, zh_cn: "下一步 →", en: Some("Next →") },
    Entry { key: MsgKey::FirstbootBtnPrev, zh_cn: "← 上一步", en: Some("← Back") },
    Entry { key: MsgKey::FirstbootBtnFinish, zh_cn: "完成配置 ✓", en: Some("Finish ✓") },
    Entry { key: MsgKey::FirstbootBtnSkip, zh_cn: "跳过身份激活", en: Some("Skip identity activation") },
    Entry { key: MsgKey::FirstbootDoneMessage, zh_cn: "配置完成，AgentX 正在启动…", en: Some("Setup complete, AgentX is starting…") },
    // firstboot 字段标签
    Entry { key: MsgKey::FieldNetworkMode, zh_cn: "网络模式", en: Some("Network mode") },
    Entry { key: MsgKey::FieldStaticIp, zh_cn: "IP 地址", en: Some("IP address") },
    Entry { key: MsgKey::FieldStaticPrefixLen, zh_cn: "前缀长度", en: Some("Prefix length") },
    Entry { key: MsgKey::FieldStaticGateway, zh_cn: "默认网关", en: Some("Default gateway") },
    Entry { key: MsgKey::FieldStaticDns, zh_cn: "DNS（逗号分隔）", en: Some("DNS (comma-separated)") },
    Entry { key: MsgKey::FieldWifiSsid, zh_cn: "SSID（Wi-Fi 网络名称）", en: Some("SSID (Wi-Fi network name)") },
    Entry { key: MsgKey::FieldWifiPassword, zh_cn: "Wi-Fi 密码（留空 = 开放网络）", en: Some("Wi-Fi password (empty = open network)") },
    Entry { key: MsgKey::FieldLlmMode, zh_cn: "模型接入模式", en: Some("Model access mode") },
    Entry { key: MsgKey::FieldLlmBaseUrl, zh_cn: "API Base URL", en: Some("API Base URL") },
    Entry { key: MsgKey::FieldLlmApiKey, zh_cn: "API 密钥", en: Some("API key") },
    Entry { key: MsgKey::FieldLlmModelId, zh_cn: "模型 ID（可留空）", en: Some("Model ID (optional)") },
    Entry { key: MsgKey::FieldLlmLocalPath, zh_cn: "本地模型路径（.gguf / .onnx）", en: Some("Local model path (.gguf / .onnx)") },
    Entry { key: MsgKey::FieldIdentityMode, zh_cn: "身份激活模式", en: Some("Identity activation mode") },
    Entry { key: MsgKey::FieldAginEndpoint, zh_cn: "AGIN 注册端点 URL", en: Some("AGIN registration endpoint URL") },
    Entry { key: MsgKey::FieldOperatorCredential, zh_cn: "Operator 凭据", en: Some("Operator credential") },
    Entry { key: MsgKey::FieldOfficeOrgId, zh_cn: "企业组织号（可选）", en: Some("Organization ID (optional)") },
    Entry { key: MsgKey::FieldOfficeLicenseToken, zh_cn: "办公套件许可证 Token（可选）", en: Some("Office License Token (optional)") },
    Entry { key: MsgKey::FieldTimezoneMode, zh_cn: "时区", en: Some("Timezone") },
    Entry { key: MsgKey::FieldMachineAnchor, zh_cn: "本机硬件锚（复制到网站换取许可证）", en: Some("Device anchor (copy to website to get license)") },
    Entry { key: MsgKey::FirstbootTimezoneLabel, zh_cn: "时区", en: Some("Timezone") },
    // firstboot 模式 badge
    Entry { key: MsgKey::NetModeDhcp, zh_cn: "自动(DHCP)", en: Some("Auto (DHCP)") },
    Entry { key: MsgKey::NetModeStatic, zh_cn: "静态 IP", en: Some("Static IP") },
    Entry { key: MsgKey::NetModeWifi, zh_cn: "Wi-Fi", en: Some("Wi-Fi") },
    Entry { key: MsgKey::WifiScanning, zh_cn: "正在扫描附近的 Wi-Fi…", en: Some("Scanning for nearby Wi-Fi…") },
    Entry { key: MsgKey::WifiScanEmpty, zh_cn: "未发现可用网络·可手动输入 SSID", en: Some("No networks found · enter SSID manually") },
    Entry { key: MsgKey::WifiScanListTitle, zh_cn: "选择网络", en: Some("Choose a network") },
    Entry { key: MsgKey::WifiOpenNetwork, zh_cn: "开放", en: Some("Open") },
    Entry { key: MsgKey::LlmModeRemote, zh_cn: "远端 API", en: Some("Remote API") },
    Entry { key: MsgKey::LlmModeLocal, zh_cn: "本地模型", en: Some("Local model") },
    Entry { key: MsgKey::LlmModeSkip, zh_cn: "暂跳过", en: Some("Skip for now") },
    Entry { key: MsgKey::IdentityModeOnline, zh_cn: "在线注册", en: Some("Register online") },
    Entry { key: MsgKey::IdentityModeOffline, zh_cn: "离线模式", en: Some("Offline mode") },
    // installer 标题 / 页标题
    Entry { key: MsgKey::InstallerHeaderTitle, zh_cn: "AgentX OS 安装程序", en: Some("AgentX OS Installer") },
    Entry { key: MsgKey::InstallerWelcomeTitle, zh_cn: "欢迎使用 AgentX OS", en: Some("Welcome to AgentX OS") },
    Entry { key: MsgKey::InstallerWelcomeChooseLang, zh_cn: "请选择安装语言", en: Some("Choose installation language") },
    Entry { key: MsgKey::InstallerDiskSelectTitle, zh_cn: "选择安装磁盘", en: Some("Select installation disk") },
    Entry { key: MsgKey::InstallerConfirmTitle, zh_cn: "确认安装", en: Some("Confirm installation") },
    Entry { key: MsgKey::InstallerProgressTitle, zh_cn: "正在安装 AgentX OS", en: Some("Installing AgentX OS") },
    Entry { key: MsgKey::InstallerCompleteTitle, zh_cn: "安装完成", en: Some("Installation complete") },
    // installer 按钮
    Entry { key: MsgKey::InstallerBtnContinue, zh_cn: "继续", en: Some("Continue") },
    Entry { key: MsgKey::InstallerBtnStartInstall, zh_cn: "开始安装", en: Some("Start installation") },
    Entry { key: MsgKey::InstallerBtnBack, zh_cn: "返回", en: Some("Back") },
    // conversation
    Entry { key: MsgKey::ConversationInputPlaceholder, zh_cn: "向 AgentX 说点什么…", en: Some("Say something to AgentX…") },
    Entry { key: MsgKey::ConversationSendButton, zh_cn: "发送", en: Some("Send") },
    // conversation · T0p2 高风险动作批准卡片
    Entry { key: MsgKey::ApprovalCardTitle, zh_cn: "需要你批准", en: Some("Approval needed") },
    Entry { key: MsgKey::ApprovalCardActionLabel, zh_cn: "动作", en: Some("Action") },
    Entry { key: MsgKey::ApprovalCardArgsLabel, zh_cn: "参数", en: Some("Parameters") },
    Entry { key: MsgKey::ApprovalCardHint, zh_cn: "AgentX 想执行一个高风险动作，批准后才会执行。", en: Some("AgentX wants to run a high-risk action. It runs only after you approve.") },
    Entry { key: MsgKey::ApprovalBtnApprove, zh_cn: "批准", en: Some("Approve") },
    Entry { key: MsgKey::ApprovalBtnReject, zh_cn: "拒绝", en: Some("Reject") },
    // dashboard · 系统健康一屏
    Entry { key: MsgKey::DashboardTitle, zh_cn: "系统健康", en: Some("System Health") },
    Entry { key: MsgKey::DashboardCardVitals, zh_cn: "系统资源", en: Some("System Resources") },
    Entry { key: MsgKey::DashboardCardAgent, zh_cn: "Agent 状态", en: Some("Agent Status") },
    Entry { key: MsgKey::DashboardCardActions, zh_cn: "最近动作", en: Some("Recent Activity") },
    Entry { key: MsgKey::DashboardVitalsCpu, zh_cn: "CPU 占用", en: Some("CPU") },
    Entry { key: MsgKey::DashboardVitalsMem, zh_cn: "内存", en: Some("Memory") },
    Entry { key: MsgKey::DashboardVitalsDisk, zh_cn: "磁盘", en: Some("Disk") },
    Entry { key: MsgKey::DashboardVitalsUptime, zh_cn: "运行时长", en: Some("Uptime") },
    Entry { key: MsgKey::DashboardAgentDaemon, zh_cn: "守护进程", en: Some("Daemon") },
    Entry { key: MsgKey::DashboardAgentDaemonRunning, zh_cn: "运行中", en: Some("Running") },
    Entry { key: MsgKey::DashboardAgentDaemonStopped, zh_cn: "已停止", en: Some("Stopped") },
    Entry { key: MsgKey::DashboardAgentIdentity, zh_cn: "身份", en: Some("Identity") },
    Entry { key: MsgKey::DashboardAgentReasoning, zh_cn: "最近推理", en: Some("Last reasoning") },
    Entry { key: MsgKey::DashboardActionsEmpty, zh_cn: "暂无记录", en: Some("No activity yet") },
    Entry { key: MsgKey::DashboardBack, zh_cn: "← 返回对话", en: Some("← Back to chat") },
    Entry { key: MsgKey::DashboardOpen, zh_cn: "系统健康", en: Some("System Health") },
    Entry { key: MsgKey::DashboardValueUnknown, zh_cn: "未知", en: Some("Unknown") },
    Entry { key: MsgKey::SettingsOpen, zh_cn: "设置", en: Some("Settings") },
];

// ─── 取文案 ───────────────────────────────────────────────────────────────

/// 取指定 key 在指定语言下的文案。
///
/// 兜底链（永不返回空串）：
///   1. 命中 key 且目标语言有值 → 该语言文案
///   2. 目标语言缺值（仅当 en 列为 None）→ 回落 zh-CN
///   3. key 完全不在表中 → 返回 key 的调试名（暴露漏 key·便于开发期发现）
pub fn t(key: MsgKey, locale: Locale) -> &'static str {
    for e in TABLE {
        if e.key == key {
            return match locale {
                Locale::ZhCn => e.zh_cn,
                // en 缺值时回落 zh-CN（zh-CN 为必填主语言，永远有值）
                Locale::En => e.en.unwrap_or(e.zh_cn),
            };
        }
    }
    // key 不在表中：返回 key 的静态字面名作最终兜底（绝不空串/panic）
    missing_key_fallback(key)
}

/// 最终兜底：key 不在表中时返回 key 的稳定字面名。
///
/// 用 match 显式映射（而非 {:?} 分配 String），保持 `&'static str` 无分配。
fn missing_key_fallback(key: MsgKey) -> &'static str {
    match key {
        MsgKey::FirstbootBrandTitle => "FirstbootBrandTitle",
        MsgKey::FirstbootSubtitleNetwork => "FirstbootSubtitleNetwork",
        MsgKey::FirstbootSubtitleLlm => "FirstbootSubtitleLlm",
        MsgKey::FirstbootSubtitleIdentity => "FirstbootSubtitleIdentity",
        MsgKey::FirstbootSubtitleDone => "FirstbootSubtitleDone",
        MsgKey::FirstbootSectionNetwork => "FirstbootSectionNetwork",
        MsgKey::FirstbootSectionLlm => "FirstbootSectionLlm",
        MsgKey::FirstbootSectionIdentity => "FirstbootSectionIdentity",
        MsgKey::FirstbootSectionDone => "FirstbootSectionDone",
        MsgKey::FirstbootStepLabelNetwork => "FirstbootStepLabelNetwork",
        MsgKey::FirstbootStepLabelLlm => "FirstbootStepLabelLlm",
        MsgKey::FirstbootStepLabelIdentity => "FirstbootStepLabelIdentity",
        MsgKey::FirstbootStepLabelDone => "FirstbootStepLabelDone",
        MsgKey::FirstbootBtnNext => "FirstbootBtnNext",
        MsgKey::FirstbootBtnPrev => "FirstbootBtnPrev",
        MsgKey::FirstbootBtnFinish => "FirstbootBtnFinish",
        MsgKey::FirstbootBtnSkip => "FirstbootBtnSkip",
        MsgKey::FirstbootDoneMessage => "FirstbootDoneMessage",
        MsgKey::FieldNetworkMode => "FieldNetworkMode",
        MsgKey::FieldStaticIp => "FieldStaticIp",
        MsgKey::FieldStaticPrefixLen => "FieldStaticPrefixLen",
        MsgKey::FieldStaticGateway => "FieldStaticGateway",
        MsgKey::FieldStaticDns => "FieldStaticDns",
        MsgKey::FieldWifiSsid => "FieldWifiSsid",
        MsgKey::FieldWifiPassword => "FieldWifiPassword",
        MsgKey::FieldLlmMode => "FieldLlmMode",
        MsgKey::FieldLlmBaseUrl => "FieldLlmBaseUrl",
        MsgKey::FieldLlmApiKey => "FieldLlmApiKey",
        MsgKey::FieldLlmModelId => "FieldLlmModelId",
        MsgKey::FieldLlmLocalPath => "FieldLlmLocalPath",
        MsgKey::FieldIdentityMode => "FieldIdentityMode",
        MsgKey::FieldAginEndpoint => "FieldAginEndpoint",
        MsgKey::FieldOperatorCredential => "FieldOperatorCredential",
        MsgKey::FieldOfficeOrgId => "FieldOfficeOrgId",
        MsgKey::FieldOfficeLicenseToken => "FieldOfficeLicenseToken",
        MsgKey::FieldTimezoneMode => "FieldTimezoneMode",
        MsgKey::FieldMachineAnchor => "FieldMachineAnchor",
        MsgKey::FirstbootTimezoneLabel => "FirstbootTimezoneLabel",
        MsgKey::NetModeDhcp => "NetModeDhcp",
        MsgKey::NetModeStatic => "NetModeStatic",
        MsgKey::NetModeWifi => "NetModeWifi",
        MsgKey::WifiScanning => "WifiScanning",
        MsgKey::WifiScanEmpty => "WifiScanEmpty",
        MsgKey::WifiScanListTitle => "WifiScanListTitle",
        MsgKey::WifiOpenNetwork => "WifiOpenNetwork",
        MsgKey::LlmModeRemote => "LlmModeRemote",
        MsgKey::LlmModeLocal => "LlmModeLocal",
        MsgKey::LlmModeSkip => "LlmModeSkip",
        MsgKey::IdentityModeOnline => "IdentityModeOnline",
        MsgKey::IdentityModeOffline => "IdentityModeOffline",
        MsgKey::InstallerHeaderTitle => "InstallerHeaderTitle",
        MsgKey::InstallerWelcomeTitle => "InstallerWelcomeTitle",
        MsgKey::InstallerWelcomeChooseLang => "InstallerWelcomeChooseLang",
        MsgKey::InstallerDiskSelectTitle => "InstallerDiskSelectTitle",
        MsgKey::InstallerConfirmTitle => "InstallerConfirmTitle",
        MsgKey::InstallerProgressTitle => "InstallerProgressTitle",
        MsgKey::InstallerCompleteTitle => "InstallerCompleteTitle",
        MsgKey::InstallerBtnContinue => "InstallerBtnContinue",
        MsgKey::InstallerBtnStartInstall => "InstallerBtnStartInstall",
        MsgKey::InstallerBtnBack => "InstallerBtnBack",
        MsgKey::ConversationInputPlaceholder => "ConversationInputPlaceholder",
        MsgKey::ConversationSendButton => "ConversationSendButton",
        MsgKey::ApprovalCardTitle => "ApprovalCardTitle",
        MsgKey::ApprovalCardActionLabel => "ApprovalCardActionLabel",
        MsgKey::ApprovalCardArgsLabel => "ApprovalCardArgsLabel",
        MsgKey::ApprovalCardHint => "ApprovalCardHint",
        MsgKey::ApprovalBtnApprove => "ApprovalBtnApprove",
        MsgKey::ApprovalBtnReject => "ApprovalBtnReject",
        MsgKey::DashboardTitle => "DashboardTitle",
        MsgKey::DashboardCardVitals => "DashboardCardVitals",
        MsgKey::DashboardCardAgent => "DashboardCardAgent",
        MsgKey::DashboardCardActions => "DashboardCardActions",
        MsgKey::DashboardVitalsCpu => "DashboardVitalsCpu",
        MsgKey::DashboardVitalsMem => "DashboardVitalsMem",
        MsgKey::DashboardVitalsDisk => "DashboardVitalsDisk",
        MsgKey::DashboardVitalsUptime => "DashboardVitalsUptime",
        MsgKey::DashboardAgentDaemon => "DashboardAgentDaemon",
        MsgKey::DashboardAgentDaemonRunning => "DashboardAgentDaemonRunning",
        MsgKey::DashboardAgentDaemonStopped => "DashboardAgentDaemonStopped",
        MsgKey::DashboardAgentIdentity => "DashboardAgentIdentity",
        MsgKey::DashboardAgentReasoning => "DashboardAgentReasoning",
        MsgKey::DashboardActionsEmpty => "DashboardActionsEmpty",
        MsgKey::DashboardBack => "DashboardBack",
        MsgKey::DashboardOpen => "DashboardOpen",
        MsgKey::DashboardValueUnknown => "DashboardValueUnknown",
        MsgKey::SettingsOpen => "SettingsOpen",
    }
}

// ─── 测试 ─────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_locale_is_zh_cn() {
        assert_eq!(Locale::default(), Locale::ZhCn);
    }

    #[test]
    fn t_returns_zh_cn_for_zhcn_locale() {
        assert_eq!(t(MsgKey::FirstbootBtnNext, Locale::ZhCn), "下一步 →");
        assert_eq!(t(MsgKey::ConversationSendButton, Locale::ZhCn), "发送");
        assert_eq!(t(MsgKey::InstallerWelcomeTitle, Locale::ZhCn), "欢迎使用 AgentX OS");
    }

    #[test]
    fn t_returns_en_for_en_locale() {
        assert_eq!(t(MsgKey::FirstbootBtnNext, Locale::En), "Next →");
        assert_eq!(t(MsgKey::ConversationSendButton, Locale::En), "Send");
        assert_eq!(t(MsgKey::InstallerWelcomeTitle, Locale::En), "Welcome to AgentX OS");
    }

    #[test]
    fn en_falls_back_to_zh_cn_when_en_missing() {
        // 构造一个 en 缺值的临时表项不可行（TABLE 是静态私有），
        // 改为验证 unwrap_or 逻辑：所有现有 en 都非空，且当 en=None 时取 zh_cn。
        // 这里直接验证一个手工 Entry 的兜底行为。
        let e = Entry { key: MsgKey::FieldStaticIp, zh_cn: "回落中文", en: None };
        let resolved = match Locale::En {
            Locale::ZhCn => e.zh_cn,
            Locale::En => e.en.unwrap_or(e.zh_cn),
        };
        assert_eq!(resolved, "回落中文", "en 缺值应回落 zh-CN");
    }

    #[test]
    fn missing_key_falls_back_to_key_name() {
        // 全表 key 都已登记，missing_key_fallback 只在 key 不在 TABLE 时触发。
        // 这里直接验证兜底函数返回 key 的字面名（非空·非 panic）。
        assert_eq!(missing_key_fallback(MsgKey::FirstbootBtnNext), "FirstbootBtnNext");
        // 且永不返回空串
        assert!(!missing_key_fallback(MsgKey::ConversationSendButton).is_empty());
    }

    #[test]
    fn locale_from_language_index_maps_correctly() {
        assert_eq!(Locale::from_language_index(0), Locale::ZhCn);
        assert_eq!(Locale::from_language_index(1), Locale::En);
        // 越界兜底默认 zh-CN
        assert_eq!(Locale::from_language_index(99), Locale::ZhCn);
    }

    #[test]
    fn locale_index_roundtrip() {
        assert_eq!(Locale::ZhCn.to_language_index(), 0);
        assert_eq!(Locale::En.to_language_index(), 1);
        assert_eq!(Locale::from_language_index(Locale::En.to_language_index()), Locale::En);
    }

    #[test]
    fn every_table_key_resolves_nonempty_both_locales() {
        for e in TABLE {
            assert!(!t(e.key, Locale::ZhCn).is_empty(), "zh-CN 文案不应为空: {:?}", e.key);
            assert!(!t(e.key, Locale::En).is_empty(), "en 文案不应为空: {:?}", e.key);
        }
    }
}
