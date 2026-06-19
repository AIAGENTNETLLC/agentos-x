//! firstboot 配置 app 数据模型（跨平台·零网络零LLM依赖）
//!
//! 首配 GUI 铁律：AgentX 首次启动时，网络和 LLM 尚未就绪（鸡生蛋），
//! 所以配置流程本身不得依赖网络或 LLM——所有验证必须本地完成。
//!
//! 三步配置流程：
//!   Step 1: 网络配置（DHCP / 静态 IP / Wi-Fi SSID+密码）
//!   Step 2: LLM 端点配置（API base URL + API key / 本地模型路径）
//!   Step 3: 身份激活（AGIN 注册端点 + operator 凭据·可选跳过到离线模式）
//!
//! 视觉基调：对标 macOS 档次（全屏·毛玻璃·San Francisco 字重层次·精确留白）
//! TODO: 调色板由 kent 最终定，当前只用语义色名（surface / accent / text_primary 等）
//! TODO: 字体由 kent 确认，当前占位用系统 sans-serif，等 cosmic-text 接入后替换

// ─── 配置步骤枚举 ─────────────────────────────────────────────────────────

/// firstboot 三步流程中的当前步骤。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FirstbootStep {
    /// 步骤 1：网络配置
    NetworkSetup,
    /// 步骤 2：LLM 端点配置
    LlmSetup,
    /// 步骤 3：身份激活（可跳过·进入离线模式）
    IdentityActivation,
    /// 已完成（daemon 主循环读此状态解锁后续启动）
    Done,
}

// ─── 网络配置数据模型 ─────────────────────────────────────────────────────

/// 网络配置模式（Step 1）
#[derive(Debug, Clone)]
pub enum NetworkConfig {
    /// 自动 DHCP（默认）
    Dhcp,
    /// 静态 IP 配置
    Static {
        ip: String,
        prefix_len: u8,
        gateway: String,
        dns: Vec<String>,
    },
    /// Wi-Fi（SSID + 密码）
    Wifi {
        ssid: String,
        /// 密码留空 = 开放网络
        password: String,
    },
}

// ─── Wi-Fi 扫描结果数据模型 ───────────────────────────────────────────────
//
// 无线配网铁律：扫描是硬件操作（iw/wpa_cli scan），不依赖网络/LLM，
// 因此 firstboot 阶段允许扫描周边 SSID 列出供选——与「零网络零 LLM」不冲突。
// 扫描结果是瞬态 UI 缓存（不进配置序列化），由 shell 在进入 Wi-Fi 模式时注入。

/// 一条扫描到的无线网络（SSID + 信号 + 是否加密）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WifiNetwork {
    /// 网络名称（SSID）。
    pub ssid: String,
    /// 信号强度百分比（0–100·用于排序与图标·扫描不到则 0）。
    pub signal: u8,
    /// 是否需要密码（加密网络 true·开放网络 false）。
    pub secured: bool,
}

impl Default for NetworkConfig {
    fn default() -> Self {
        NetworkConfig::Dhcp
    }
}

// ─── 时区配置数据模型 ─────────────────────────────────────────────────────

/// firstboot 常用时区候选列表（IANA tz 标识·下标即 badge index）。
///
/// 首配阶段零网络零 LLM，无法地理定位，故给一组覆盖主要时区的常用候选 + 默认
/// `Asia/Shanghai`。需要冷门时区的用户首配后可用系统 `timedatectl` 改（P1 再考虑全量搜索）。
pub const COMMON_TIMEZONES: &[&str] = &[
    "Asia/Shanghai",   // 0 默认（中国标准时间 UTC+8）
    "Asia/Hong_Kong",  // 1
    "Asia/Tokyo",      // 2
    "Asia/Singapore",  // 3
    "UTC",             // 4
    "Europe/London",   // 5
    "America/New_York",// 6
    "America/Los_Angeles", // 7
];

/// 默认时区下标（COMMON_TIMEZONES 中 Asia/Shanghai 的位置）。
pub const DEFAULT_TIMEZONE_INDEX: usize = 0;

/// 时区配置（持有当前选中的 IANA tz 标识字符串）。
///
/// 用字符串而非下标持久化，避免 COMMON_TIMEZONES 顺序变动导致历史快照漂移。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimezoneConfig {
    /// IANA 时区标识（如 "Asia/Shanghai"）。
    pub tz: String,
}

impl Default for TimezoneConfig {
    fn default() -> Self {
        TimezoneConfig {
            tz: COMMON_TIMEZONES[DEFAULT_TIMEZONE_INDEX].to_string(),
        }
    }
}

impl TimezoneConfig {
    /// 当前 tz 在 COMMON_TIMEZONES 中的下标（不在列表中返回默认下标，供 badge 高亮）。
    pub fn selected_index(&self) -> usize {
        COMMON_TIMEZONES
            .iter()
            .position(|t| *t == self.tz)
            .unwrap_or(DEFAULT_TIMEZONE_INDEX)
    }
}

// ─── LLM 厂商预设表 ───────────────────────────────────────────────────────

/// 单条厂商预设（显示名 / base_url / 默认模型 ID）。
#[derive(Debug, Clone, Copy)]
pub struct LlmProviderPreset {
    /// 用户可见的厂商名称（badge 显示用）
    pub name: &'static str,
    /// OpenAI 兼容 API 的 base_url（自定义时为空串 → 用户手填）
    pub base_url: &'static str,
    /// 默认模型 ID（用户未手动改时自动填入·自定义时为空串）
    pub default_model: &'static str,
}

/// 内置厂商预设列表（最后一项 = 「自定义」·base_url/default_model 为空·用户手填）。
pub const LLM_PROVIDER_PRESETS: &[LlmProviderPreset] = &[
    // 默认模型 ID 按各厂商官网当前在售型号（2026-06 查核·旧型号已弃用）。
    LlmProviderPreset { name: "DeepSeek",    base_url: "https://api.deepseek.com/v1",                 default_model: "deepseek-v4-flash"           },
    LlmProviderPreset { name: "OpenAI",      base_url: "https://api.openai.com/v1",                   default_model: "gpt-5.5"                     },
    LlmProviderPreset { name: "Anthropic",   base_url: "https://api.anthropic.com/v1",                default_model: "claude-sonnet-4-6"           },
    LlmProviderPreset { name: "Moonshot",    base_url: "https://api.moonshot.cn/v1",                  default_model: "kimi-k2.6"                   },
    LlmProviderPreset { name: "智谱",        base_url: "https://open.bigmodel.cn/api/paas/v4",        default_model: "glm-5"                       },
    LlmProviderPreset { name: "自定义",      base_url: "",                                            default_model: ""                            },
];

/// 「自定义」厂商在 LLM_PROVIDER_PRESETS 中的下标（base_url 空串 → 用户手填）。
pub const LLM_PROVIDER_CUSTOM_INDEX: usize = LLM_PROVIDER_PRESETS.len() - 1;

/// 默认厂商下标（首配推荐 DeepSeek·0）。
pub const LLM_PROVIDER_DEFAULT_INDEX: usize = 0;

// ─── LLM 端点配置数据模型 ─────────────────────────────────────────────────

/// LLM 端点配置（Step 2）
#[derive(Debug, Clone)]
pub enum LlmConfig {
    /// 远端 API（OpenAI 兼容接口·厂商预设选择 + api_key；自定义时需手填 base_url）
    RemoteApi {
        /// 当前选中的厂商预设下标（LLM_PROVIDER_PRESETS 下标·LLM_PROVIDER_CUSTOM_INDEX = 自定义）
        provider_index: usize,
        /// base_url：预设厂商自动填入；自定义厂商时由用户手填
        base_url: String,
        api_key: String,
        /// 模型 ID（留空时使用对应预设的 default_model）
        model_id: String,
    },
    /// 本地模型文件（GGUF / ONNX 路径）
    LocalModel {
        model_path: String,
    },
    /// 暂跳过（离线模式·LLM 功能降级）
    SkipForNow,
}

impl Default for LlmConfig {
    fn default() -> Self {
        LlmConfig::SkipForNow
    }
}

impl LlmConfig {
    /// 构造 RemoteApi 并根据 provider_index 自动填充预设的 base_url / default_model。
    ///
    /// - 预设厂商：base_url 自动填入预设值，model_id 用预设默认（便于用户只填 api_key）。
    /// - 自定义厂商（LLM_PROVIDER_CUSTOM_INDEX）：base_url/model_id 均留空，用户手填。
    pub fn remote_api_with_provider(provider_index: usize, api_key: String) -> Self {
        let preset = LLM_PROVIDER_PRESETS.get(provider_index)
            .unwrap_or(&LLM_PROVIDER_PRESETS[LLM_PROVIDER_DEFAULT_INDEX]);
        LlmConfig::RemoteApi {
            provider_index,
            base_url: preset.base_url.to_string(),
            api_key,
            model_id: preset.default_model.to_string(),
        }
    }
}

// ─── 身份激活数据模型 ─────────────────────────────────────────────────────

/// 身份激活配置（Step 3）
#[derive(Debug, Clone)]
pub enum IdentityConfig {
    /// 向 AgentNet 树根注册（AGIN 端点 + operator 凭据）并激活企业办公套件
    RegisterOnline {
        agin_endpoint: String,
        operator_credential: String,
        /// 企业组织号（X-Office-Org-Id·办公套件 gating 路径·个人/免费路径留空）
        organization_id: String,
        /// 办公套件许可证激活 token（x-agentnet-activation-token·办公套件 gating provision·留空跳过）
        office_license_token: String,
    },
    /// 离线模式（不注册·AGIN 功能不可用）
    OfflineMode,
}

impl Default for IdentityConfig {
    fn default() -> Self {
        IdentityConfig::OfflineMode
    }
}

// ─── 三步聚合状态 ─────────────────────────────────────────────────────────

/// firstboot 完整配置状态（跨步骤持久化·用于序列化到磁盘）
#[derive(Debug, Clone)]
pub struct FirstbootState {
    pub current_step: FirstbootStep,
    pub network: NetworkConfig,
    /// 时区配置（与网络同在 Step 1·常用候选 badge·默认 Asia/Shanghai）。
    pub timezone: TimezoneConfig,
    pub llm: LlmConfig,
    pub identity: IdentityConfig,
    /// 当前键盘输入焦点字段（TabFocus / 点击字段时设置）
    pub focused_field: Option<FieldId>,
    /// T6 键盘全导航：当前焦点元素（覆盖 badge/输入框/按钮全部可交互元素）。
    /// `focused_field` 仍为文本输入回显服务（焦点在输入框时与本字段同步）。
    pub focus: Option<Focusable>,
    /// 当前步骤验证错误（NextStep 失败时填充，供 UI 显示红边）
    pub validation_errors: Vec<(FieldId, String)>,
    /// 界面语言（由 installer 语言选择沿袭而来·渲染层文案走 i18n::t）
    pub locale: super::i18n::Locale,
    /// Wi-Fi 扫描结果（瞬态·不序列化）：进入 Wi-Fi 模式时由 shell 注入扫描到的周边网络。
    /// 空 = 尚未扫描 / 扫描中 / 无可见网络（UI 据 `wifi_scanning` 区分提示）。
    pub wifi_scan: Vec<WifiNetwork>,
    /// Wi-Fi 扫描进行中标志（true = 正在扫描·UI 显示「扫描中…」；扫描结束由 shell 置 false）。
    pub wifi_scanning: bool,
    /// 本机硬件锚（64 字符小写 hex SHA256(/etc/machine-id)）。
    /// 只读展示字段：由 CLI 层在 firstboot 启动时注入（compute_machine_anchor()），
    /// 空串 = 尚未计算 / 计算失败（UI 显示「计算中…」占位）。
    /// 用途：离线两步激活——用户复制锚到网站换取绑锚 license，再粘回 office_license_token。
    /// 不可编辑·不进 Tab 焦点链·不参与任何验证逻辑。
    pub machine_anchor: String,
}

impl Default for FirstbootState {
    fn default() -> Self {
        Self {
            current_step: FirstbootStep::default(),
            network: NetworkConfig::default(),
            timezone: TimezoneConfig::default(),
            llm: LlmConfig::default(),
            identity: IdentityConfig::default(),
            focused_field: None,
            focus: None,
            validation_errors: Vec::new(),
            locale: super::i18n::Locale::default(),
            wifi_scan: Vec::new(),
            wifi_scanning: false,
            machine_anchor: String::new(),
        }
    }
}

impl FirstbootState {
    /// 将 firstboot 输入事件应用到状态机。
    ///
    /// 返回 `true` 表示 firstboot 已完成（step == Done）。
    /// 返回 `false` 表示流程仍在进行中（包括验证失败不推进的情况）。
    pub fn apply(&mut self, event: FirstbootEvent) -> bool {
        match event {
            FirstbootEvent::NextStep => {
                // 先清除旧的验证错误
                self.validation_errors.clear();
                // 本地验证当前步骤
                match validate_step(self) {
                    Ok(()) => {
                        // 验证通过，推进步骤
                        // 身份步已砍：AGIN 注册由 daemon 联网后自动做（免费·内置树根地址），
                        // 用户无需填任何身份信息。流程 = 网络 → 模型 → 完成（两步配置）。
                        // IdentityActivation 变体保留（兼容旧测试/代码）但流程不再经过它。
                        self.current_step = match self.current_step {
                            FirstbootStep::NetworkSetup => FirstbootStep::LlmSetup,
                            FirstbootStep::LlmSetup => FirstbootStep::Done,
                            FirstbootStep::IdentityActivation => FirstbootStep::Done,
                            FirstbootStep::Done => FirstbootStep::Done,
                        };
                        self.focused_field = None;
                        self.focus = None;
                    }
                    Err(errors) => {
                        // 验证失败，记录错误，不推进
                        self.validation_errors = errors;
                    }
                }
            }

            FirstbootEvent::PrevStep => {
                self.validation_errors.clear();
                self.current_step = match self.current_step {
                    FirstbootStep::NetworkSetup => FirstbootStep::NetworkSetup,
                    FirstbootStep::LlmSetup => FirstbootStep::NetworkSetup,
                    FirstbootStep::IdentityActivation => FirstbootStep::LlmSetup,
                    // 身份步已砍：Done 返回到模型步（最后一个配置步）。
                    FirstbootStep::Done => FirstbootStep::LlmSetup,
                };
                self.focused_field = None;
                self.focus = None;
            }

            FirstbootEvent::Skip => {
                // Skip 只在 Step 3 可用（跳过身份激活 = 离线模式）
                if self.current_step == FirstbootStep::IdentityActivation {
                    self.validation_errors.clear();
                    self.current_step = FirstbootStep::Done;
                    self.focused_field = None;
                    self.focus = None;
                }
            }

            FirstbootEvent::TextInput { field_id, value } => {
                self.apply_text_input(field_id, value);
            }

            FirstbootEvent::OptionSelect { field_id, option_index } => {
                self.apply_option_select(field_id, option_index);
            }

            FirstbootEvent::CheckboxToggle { field_id, checked } => {
                // 当前 firstboot 无勾选框字段；预留占位，后续扩展时填充
                let _ = (field_id, checked);
            }

            FirstbootEvent::TabFocus => {
                // T6：在当前步骤的全部可交互元素（badge/字段/按钮）间向后循环切焦点。
                self.move_focus(true);
            }

            FirstbootEvent::TabFocusPrev => {
                // Shift+Tab：向前循环切焦点。
                self.move_focus(false);
            }

            FirstbootEvent::FocusLeft => {
                self.move_focus_horizontal(false);
            }

            FirstbootEvent::FocusRight => {
                self.move_focus_horizontal(true);
            }

            FirstbootEvent::ActivateFocus => {
                return self.activate_focus();
            }

            FirstbootEvent::Escape => {
                // 取消当前焦点（保留已输入的内容）
                self.focused_field = None;
                self.focus = None;
            }

            FirstbootEvent::WifiScanStarted => {
                // 仅在 Wi-Fi 模式有意义；置扫描中标志，清旧结果。
                if matches!(self.network, NetworkConfig::Wifi { .. }) {
                    self.wifi_scanning = true;
                    self.wifi_scan.clear();
                }
            }

            FirstbootEvent::WifiScanResult { networks } => {
                // 扫描完成：按信号强度降序排列，去重同名 SSID（保留最强信号那条）。
                let mut nets = networks;
                nets.sort_by(|a, b| b.signal.cmp(&a.signal));
                let mut seen = std::collections::HashSet::new();
                nets.retain(|n| !n.ssid.is_empty() && seen.insert(n.ssid.clone()));
                self.wifi_scan = nets;
                self.wifi_scanning = false;
            }

            FirstbootEvent::SelectScannedSsid { index } => {
                if let Some(net) = self.wifi_scan.get(index).cloned() {
                    // 切到/更新 Wi-Fi 配置：填入选中 SSID，保留已输入密码（同名重选不清密码）。
                    match &mut self.network {
                        NetworkConfig::Wifi { ssid, .. } => {
                            *ssid = net.ssid.clone();
                        }
                        _ => {
                            self.network = NetworkConfig::Wifi {
                                ssid: net.ssid.clone(),
                                password: String::new(),
                            };
                        }
                    }
                    // 开放网络无需密码 → 焦点留 SSID 列表；加密网络 → 焦点跳到密码框引导输入。
                    if net.secured {
                        self.focus = Some(Focusable::InputField(FieldId::WifiPassword));
                        self.focused_field = Some(FieldId::WifiPassword);
                    }
                }
            }
        }

        self.current_step == FirstbootStep::Done
    }

    /// 将文本输入应用到对应字段
    fn apply_text_input(&mut self, field_id: FieldId, value: String) {
        match field_id {
            // Step 1 网络字段
            FieldId::StaticIp => {
                if let NetworkConfig::Static { ref mut ip, .. } = self.network {
                    *ip = value;
                } else {
                    // 切换到 Static 模式并设置
                    self.network = NetworkConfig::Static {
                        ip: value,
                        prefix_len: 24,
                        gateway: String::new(),
                        dns: Vec::new(),
                    };
                }
            }
            FieldId::StaticPrefixLen => {
                if let NetworkConfig::Static { ref mut prefix_len, .. } = self.network {
                    if let Ok(n) = value.parse::<u8>() {
                        *prefix_len = n;
                    }
                }
            }
            FieldId::StaticGateway => {
                if let NetworkConfig::Static { ref mut gateway, .. } = self.network {
                    *gateway = value;
                }
            }
            FieldId::StaticDns => {
                if let NetworkConfig::Static { ref mut dns, .. } = self.network {
                    *dns = value.split(',').map(|s| s.trim().to_owned()).collect();
                }
            }
            FieldId::WifiSsid => {
                if let NetworkConfig::Wifi { ref mut ssid, .. } = self.network {
                    *ssid = value;
                } else {
                    self.network = NetworkConfig::Wifi {
                        ssid: value,
                        password: String::new(),
                    };
                }
            }
            FieldId::WifiPassword => {
                if let NetworkConfig::Wifi { ref mut password, .. } = self.network {
                    *password = value;
                }
            }
            // Step 2 LLM 字段
            FieldId::LlmBaseUrl => {
                if let LlmConfig::RemoteApi { ref mut base_url, .. } = self.llm {
                    *base_url = value;
                } else {
                    // 初始切换到 RemoteApi：使用默认厂商预设
                    self.llm = LlmConfig::RemoteApi {
                        provider_index: LLM_PROVIDER_DEFAULT_INDEX,
                        base_url: value,
                        api_key: String::new(),
                        model_id: String::new(),
                    };
                }
            }
            FieldId::LlmApiKey => {
                if let LlmConfig::RemoteApi { ref mut api_key, .. } = self.llm {
                    *api_key = value;
                }
            }
            FieldId::LlmModelId => {
                if let LlmConfig::RemoteApi { ref mut model_id, .. } = self.llm {
                    *model_id = value;
                }
            }
            FieldId::LlmLocalPath => {
                if let LlmConfig::LocalModel { ref mut model_path } = self.llm {
                    *model_path = value;
                } else {
                    self.llm = LlmConfig::LocalModel { model_path: value };
                }
            }
            // 厂商预设选择不接受文本输入（由 OptionSelect 处理）
            FieldId::LlmProvider => {}
            // Step 3 身份字段
            FieldId::AginEndpoint => {
                if let IdentityConfig::RegisterOnline { ref mut agin_endpoint, .. } =
                    self.identity
                {
                    *agin_endpoint = value;
                } else {
                    // 切换到 RegisterOnline 并填充端点，其余字段置空
                    self.identity = IdentityConfig::RegisterOnline {
                        agin_endpoint: value,
                        operator_credential: String::new(),
                        organization_id: String::new(),
                        office_license_token: String::new(),
                    };
                }
            }
            FieldId::OperatorCredential => {
                if let IdentityConfig::RegisterOnline {
                    ref mut operator_credential,
                    ..
                } = self.identity
                {
                    *operator_credential = value;
                }
            }
            FieldId::OfficeOrgId => {
                if let IdentityConfig::RegisterOnline {
                    ref mut organization_id,
                    ..
                } = self.identity
                {
                    *organization_id = value;
                }
            }
            FieldId::OfficeLicenseToken => {
                if let IdentityConfig::RegisterOnline {
                    ref mut office_license_token,
                    ..
                } = self.identity
                {
                    *office_license_token = value;
                }
            }
            // 模式选择字段，不接受文本输入（由 OptionSelect 处理）
            FieldId::NetworkMode
            | FieldId::TimezoneMode
            | FieldId::LlmMode
            | FieldId::LlmProvider
            | FieldId::IdentityMode => {}
        }
        // 收到文本输入时，确保焦点指向该字段（同步两套焦点状态）
        self.focused_field = Some(field_id.clone());
        self.focus = Some(Focusable::InputField(field_id));
    }

    /// 将选项选择应用到对应字段（切换 enum 模式）
    fn apply_option_select(&mut self, field_id: FieldId, option_index: usize) {
        match field_id {
            FieldId::NetworkMode => match option_index {
                0 => self.network = NetworkConfig::Dhcp,
                1 => {
                    if !matches!(self.network, NetworkConfig::Static { .. }) {
                        self.network = NetworkConfig::Static {
                            ip: String::new(),
                            prefix_len: 24,
                            gateway: String::new(),
                            dns: Vec::new(),
                        };
                    }
                }
                2 => {
                    if !matches!(self.network, NetworkConfig::Wifi { .. }) {
                        self.network = NetworkConfig::Wifi {
                            ssid: String::new(),
                            password: String::new(),
                        };
                    }
                }
                _ => {}
            },
            FieldId::TimezoneMode => {
                // option_index = COMMON_TIMEZONES 下标；越界忽略（保持当前选择）。
                if let Some(tz) = COMMON_TIMEZONES.get(option_index) {
                    self.timezone = TimezoneConfig { tz: (*tz).to_string() };
                }
            }
            FieldId::LlmMode => match option_index {
                0 => {
                    if !matches!(self.llm, LlmConfig::RemoteApi { .. }) {
                        // 切到 RemoteApi：使用默认厂商预设（DeepSeek）自动填充 base_url/model
                        self.llm = LlmConfig::remote_api_with_provider(LLM_PROVIDER_DEFAULT_INDEX, String::new());
                    }
                }
                1 => {
                    if !matches!(self.llm, LlmConfig::LocalModel { .. }) {
                        self.llm = LlmConfig::LocalModel { model_path: String::new() };
                    }
                }
                2 => self.llm = LlmConfig::SkipForNow,
                _ => {}
            },
            FieldId::LlmProvider => {
                // 厂商预设选择：自动填充 base_url / model_id；保留已输入的 api_key
                let existing_key = if let LlmConfig::RemoteApi { ref api_key, .. } = self.llm {
                    api_key.clone()
                } else {
                    String::new()
                };
                self.llm = LlmConfig::remote_api_with_provider(option_index, existing_key);
            }
            FieldId::IdentityMode => match option_index {
                0 => {
                    if !matches!(self.identity, IdentityConfig::RegisterOnline { .. }) {
                        self.identity = IdentityConfig::RegisterOnline {
                            // 预填默认树根端点：用户无需手打 URL（叠加键盘符号修复前 `:` 难打）。
                            agin_endpoint: "https://www.aiagentnet.cloud".into(),
                            operator_credential: String::new(),
                            organization_id: String::new(),
                            office_license_token: String::new(),
                        };
                    }
                }
                1 => self.identity = IdentityConfig::OfflineMode,
                _ => {}
            },
            _ => {}
        }
    }

    /// 返回当前步骤完整的焦点链（Tab 顺序·按阅读顺序：模式 badge → 输入字段 → 按钮）。
    ///
    /// 这是 T6 键盘全导航的唯一焦点顺序来源——Tab/Shift+Tab/激活都基于本列表，
    /// 渲染层画焦点环也消费同一逻辑（按 Focusable 找对应矩形）。
    pub fn current_focus_order(&self) -> Vec<Focusable> {
        let mut order: Vec<Focusable> = Vec::new();
        match self.current_step {
            FirstbootStep::NetworkSetup => {
                for i in 0..3 {
                    order.push(Focusable::ModeBadge { field_id: FieldId::NetworkMode, index: i });
                }
                for f in self.current_step_fields() {
                    order.push(Focusable::InputField(f));
                }
                // 时区候选 badge（网络字段之后·按钮之前）。
                for i in 0..COMMON_TIMEZONES.len() {
                    order.push(Focusable::ModeBadge { field_id: FieldId::TimezoneMode, index: i });
                }
                order.push(Focusable::NextButton);
            }
            FirstbootStep::LlmSetup => {
                for i in 0..3 {
                    order.push(Focusable::ModeBadge { field_id: FieldId::LlmMode, index: i });
                }
                // 远端 API 模式下：在输入字段前插入厂商预设 badge 焦点项
                if matches!(self.llm, LlmConfig::RemoteApi { .. }) {
                    for i in 0..LLM_PROVIDER_PRESETS.len() {
                        order.push(Focusable::ModeBadge { field_id: FieldId::LlmProvider, index: i });
                    }
                }
                for f in self.current_step_fields() {
                    order.push(Focusable::InputField(f));
                }
                order.push(Focusable::PrevButton);
                order.push(Focusable::NextButton);
            }
            FirstbootStep::IdentityActivation => {
                for i in 0..2 {
                    order.push(Focusable::ModeBadge { field_id: FieldId::IdentityMode, index: i });
                }
                for f in self.current_step_fields() {
                    order.push(Focusable::InputField(f));
                }
                order.push(Focusable::PrevButton);
                order.push(Focusable::FinishButton);
                order.push(Focusable::SkipButton);
            }
            FirstbootStep::Done => {}
        }
        order
    }

    /// Tab 向后移动焦点（末尾循环回首）。无可焦元素时清焦点。
    fn move_focus(&mut self, forward: bool) {
        let order = self.current_focus_order();
        if order.is_empty() {
            self.focus = None;
            self.sync_focused_field();
            return;
        }
        let next = match &self.focus {
            None => {
                if forward { 0 } else { order.len() - 1 }
            }
            Some(cur) => match order.iter().position(|f| f == cur) {
                None => 0,
                Some(i) => {
                    if forward {
                        (i + 1) % order.len()
                    } else {
                        (i + order.len() - 1) % order.len()
                    }
                }
            },
        };
        self.focus = Some(order[next].clone());
        self.sync_focused_field();
    }

    /// 方向键在当前焦点所属的模式 badge 组内左右移动（停在组内·不溢出到其它元素）。
    /// 焦点不在 badge 上时方向键退化为 Tab 切换（左=Shift+Tab·右=Tab），方便纯方向键操作。
    fn move_focus_horizontal(&mut self, right: bool) {
        if let Some(Focusable::ModeBadge { field_id, index }) = self.focus.clone() {
            let group_len = match field_id {
                FieldId::NetworkMode | FieldId::LlmMode => 3,
                FieldId::IdentityMode => 2,
                FieldId::TimezoneMode => COMMON_TIMEZONES.len(),
                FieldId::LlmProvider => LLM_PROVIDER_PRESETS.len(),
                _ => return,
            };
            let new_index = if right {
                (index + 1) % group_len
            } else {
                (index + group_len - 1) % group_len
            };
            self.focus = Some(Focusable::ModeBadge { field_id, index: new_index });
            self.sync_focused_field();
        } else {
            self.move_focus(right);
        }
    }

    /// 激活当前焦点元素（回车/空格）。返回 `true` 表示 firstboot 已完成（step==Done）。
    fn activate_focus(&mut self) -> bool {
        match self.focus.clone() {
            Some(Focusable::ModeBadge { field_id, index }) => {
                self.apply_option_select(field_id, index);
                // 切模式后焦点字段集变化：把焦点留在该 badge（index 仍合法）。
                self.sync_focused_field();
                false
            }
            Some(Focusable::InputField(_)) => false, // 输入框激活无副作用（已可输入）
            Some(Focusable::PrevButton) => self.apply(FirstbootEvent::PrevStep),
            Some(Focusable::NextButton) | Some(Focusable::FinishButton) => {
                self.apply(FirstbootEvent::NextStep)
            }
            Some(Focusable::SkipButton) => self.apply(FirstbootEvent::Skip),
            None => false,
        }
    }

    /// 把 `focus` 同步到 `focused_field`（焦点在输入框 → Some(该字段)·否则 None）。
    /// 渲染层输入回显仍读 `focused_field`，保持既有回显逻辑不变。
    fn sync_focused_field(&mut self) {
        self.focused_field = match &self.focus {
            Some(Focusable::InputField(f)) => Some(f.clone()),
            _ => None,
        };
    }

    /// 返回当前步骤的可编辑字段列表（Tab 循环顺序）
    pub fn current_step_fields(&self) -> Vec<FieldId> {
        match (&self.current_step, &self.network, &self.llm, &self.identity) {
            (FirstbootStep::NetworkSetup, NetworkConfig::Static { .. }, _, _) => vec![
                FieldId::StaticIp,
                FieldId::StaticPrefixLen,
                FieldId::StaticGateway,
                FieldId::StaticDns,
            ],
            (FirstbootStep::NetworkSetup, NetworkConfig::Wifi { .. }, _, _) => {
                vec![FieldId::WifiSsid, FieldId::WifiPassword]
            }
            (FirstbootStep::NetworkSetup, NetworkConfig::Dhcp, _, _) => vec![],
            (FirstbootStep::LlmSetup, _, LlmConfig::RemoteApi { provider_index, .. }, _) => {
                // 自定义厂商时显示 base_url 输入框；预设厂商隐藏（自动填充）
                if *provider_index == LLM_PROVIDER_CUSTOM_INDEX {
                    vec![FieldId::LlmApiKey, FieldId::LlmBaseUrl, FieldId::LlmModelId]
                } else {
                    vec![FieldId::LlmApiKey, FieldId::LlmModelId]
                }
            }
            (FirstbootStep::LlmSetup, _, LlmConfig::LocalModel { .. }, _) => {
                vec![FieldId::LlmLocalPath]
            }
            (FirstbootStep::LlmSetup, _, LlmConfig::SkipForNow, _) => vec![],
            (FirstbootStep::IdentityActivation, _, _, IdentityConfig::RegisterOnline { .. }) => {
                // Tab 顺序：AGIN 端点 → operator 凭据 → 组织号 → 许可证 token
                vec![
                    FieldId::AginEndpoint,
                    FieldId::OperatorCredential,
                    FieldId::OfficeOrgId,
                    FieldId::OfficeLicenseToken,
                ]
            }
            (FirstbootStep::IdentityActivation, _, _, IdentityConfig::OfflineMode) => vec![],
            (FirstbootStep::Done, _, _, _) => vec![],
        }
    }
}

impl Default for FirstbootStep {
    fn default() -> Self {
        FirstbootStep::NetworkSetup
    }
}

// ─── UI 事件（输入层 → 状态机）────────────────────────────────────────────

/// firstboot app 接受的输入事件（由 ShellState 从 libinput 事件转换而来）
#[derive(Debug, Clone)]
pub enum FirstbootEvent {
    /// 文本框输入（字段 ID + 新内容）
    TextInput { field_id: FieldId, value: String },
    /// 选项切换（单选 / 下拉）
    OptionSelect { field_id: FieldId, option_index: usize },
    /// 勾选框切换
    CheckboxToggle { field_id: FieldId, checked: bool },
    /// 「下一步」按钮点击
    NextStep,
    /// 「上一步」按钮点击
    PrevStep,
    /// 「跳过」按钮点击（仅 Step 3 可用）
    Skip,
    /// 键盘 Tab 切换焦点（向后·末尾循环回首）
    TabFocus,
    /// 键盘 Shift+Tab 切换焦点（向前·首项循环到末）
    TabFocusPrev,
    /// 方向键：在当前焦点所属选项组（模式 badge）内左移一项
    FocusLeft,
    /// 方向键：在当前焦点所属选项组（模式 badge）内右移一项
    FocusRight,
    /// 回车 / 空格激活当前焦点元素（badge=选中该模式·按钮=触发该按钮）。
    /// 返回值经 `apply` 透出（激活按钮可能推进/完成流程）。
    ActivateFocus,
    /// Escape 键（取消当前输入框编辑状态 / 清焦点）
    Escape,
    /// Wi-Fi 扫描开始（shell 派发硬件扫描前置位标志·UI 显示「扫描中…」）
    WifiScanStarted,
    /// Wi-Fi 扫描结果送达（shell 完成 iw/wpa_cli scan 后注入·清扫描中标志）
    WifiScanResult { networks: Vec<WifiNetwork> },
    /// 从扫描列表选中某 SSID（填入当前 Wi-Fi 配置的 ssid·并切焦点到密码框）
    SelectScannedSsid { index: usize },
}

// ─── T6 键盘全导航：焦点元素模型 ──────────────────────────────────────────────

/// firstboot 当前步骤里一个可获焦的交互元素（Tab 焦点链节点）。
///
/// 焦点链按渲染阅读顺序：模式 badge（左→右）→ 输入字段（上→下）→ 上一步 → 下一步/完成 → 跳过。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Focusable {
    /// 模式 badge（NetworkMode / LlmMode / IdentityMode 之一 + 选项下标）。
    ModeBadge { field_id: FieldId, index: usize },
    /// 文本输入字段。
    InputField(FieldId),
    /// 「上一步」按钮。
    PrevButton,
    /// 「下一步」按钮（NetworkSetup / LlmSetup）。
    NextButton,
    /// 「完成配置」按钮（IdentityActivation）。
    FinishButton,
    /// 「跳过身份激活」按钮（IdentityActivation）。
    SkipButton,
}

/// 表单字段唯一标识（避免字符串魔法数）
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum FieldId {
    // Step 1 网络字段
    NetworkMode,
    /// Step 1 时区选择（常用候选 badge·option_index = COMMON_TIMEZONES 下标）
    TimezoneMode,
    StaticIp,
    StaticPrefixLen,
    StaticGateway,
    StaticDns,
    WifiSsid,
    WifiPassword,
    // Step 2 LLM 字段
    LlmMode,
    /// Step 2 厂商预设选择（OptionSelect·option_index = LLM_PROVIDER_PRESETS 下标）
    LlmProvider,
    LlmBaseUrl,
    LlmApiKey,
    LlmModelId,
    LlmLocalPath,
    // Step 3 身份字段
    IdentityMode,
    AginEndpoint,
    OperatorCredential,
    /// Step 3 企业组织号（办公套件 gating·个人路径留空）
    OfficeOrgId,
    /// Step 3 办公套件许可证激活 token（x-agentnet-activation-token·个人路径留空）
    OfficeLicenseToken,
}

// ─── 本地验证（零网络·纯格式校验）─────────────────────────────────────────

/// 本地校验 firstboot 当前步骤是否可提交（不发网络请求）。
///
/// 返回 `Ok(())` 表示本步骤数据格式合法可继续；
/// 返回 `Err(Vec<(FieldId, 错误描述)>)` 列出全部验证失败的字段。
pub fn validate_step(state: &FirstbootState) -> Result<(), Vec<(FieldId, String)>> {
    let mut errors: Vec<(FieldId, String)> = Vec::new();

    match &state.current_step {
        FirstbootStep::NetworkSetup => {
            validate_network(&state.network, &mut errors);
        }
        FirstbootStep::LlmSetup => {
            validate_llm(&state.llm, &mut errors);
        }
        FirstbootStep::IdentityActivation => {
            validate_identity(&state.identity, &mut errors);
        }
        FirstbootStep::Done => {}
    }

    if errors.is_empty() { Ok(()) } else { Err(errors) }
}

fn validate_network(cfg: &NetworkConfig, errors: &mut Vec<(FieldId, String)>) {
    match cfg {
        NetworkConfig::Static { ip, prefix_len, gateway, .. } => {
            if ip.is_empty() {
                errors.push((FieldId::StaticIp, "IP 地址不能为空".into()));
            }
            // TODO: 更严格的 IPv4/IPv6 格式校验（正则或 std::net::IpAddr::parse）
            if *prefix_len > 128 {
                errors.push((FieldId::StaticPrefixLen, "前缀长度超出范围（0–128）".into()));
            }
            if gateway.is_empty() {
                errors.push((FieldId::StaticGateway, "网关地址不能为空".into()));
            }
        }
        NetworkConfig::Wifi { ssid, .. } => {
            if ssid.is_empty() {
                errors.push((FieldId::WifiSsid, "SSID 不能为空".into()));
            }
        }
        NetworkConfig::Dhcp => {}
    }
}

fn validate_llm(cfg: &LlmConfig, errors: &mut Vec<(FieldId, String)>) {
    match cfg {
        LlmConfig::RemoteApi { base_url, api_key, .. } => {
            if base_url.is_empty() {
                errors.push((FieldId::LlmBaseUrl, "API base URL 不能为空".into()));
            }
            // TODO: URL 格式校验（url crate 或简单前缀检查）
            if api_key.is_empty() {
                errors.push((FieldId::LlmApiKey, "API key 不能为空".into()));
            }
        }
        LlmConfig::LocalModel { model_path } => {
            if model_path.is_empty() {
                errors.push((FieldId::LlmLocalPath, "本地模型路径不能为空".into()));
            }
            // TODO: 文件存在性检查（std::path::Path::exists）——注意 firstboot 阶段磁盘已挂
        }
        LlmConfig::SkipForNow => {}
    }
}

fn validate_identity(cfg: &IdentityConfig, errors: &mut Vec<(FieldId, String)>) {
    match cfg {
        IdentityConfig::RegisterOnline {
            agin_endpoint,
            // operator_credential 为可选字段（本机审批凭据·本地存·留空允许）
            operator_credential: _,
            organization_id,
            office_license_token,
        } => {
            if agin_endpoint.is_empty() {
                errors.push((FieldId::AginEndpoint, "AGIN 注册端点不能为空".into()));
            }
            // 组织号与许可证 token 联动校验：填了一个另一个也必须填（企业路径才生效）
            let has_org = !organization_id.trim().is_empty();
            let has_token = !office_license_token.trim().is_empty();
            if has_org && !has_token {
                errors.push((FieldId::OfficeLicenseToken, "填写了组织号，许可证 token 也需填写".into()));
            }
            if has_token && !has_org {
                errors.push((FieldId::OfficeOrgId, "填写了许可证 token，组织号也需填写".into()));
            }
        }
        IdentityConfig::OfflineMode => {}
    }
}

// ─── 测试 ─────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dhcp_network_validates_ok() {
        let state = FirstbootState {
            current_step: FirstbootStep::NetworkSetup,
            network: NetworkConfig::Dhcp,
            ..Default::default()
        };
        assert!(validate_step(&state).is_ok());
    }

    #[test]
    fn static_ip_empty_fails_validation() {
        let state = FirstbootState {
            current_step: FirstbootStep::NetworkSetup,
            network: NetworkConfig::Static {
                ip: "".into(),
                prefix_len: 24,
                gateway: "192.168.1.1".into(),
                dns: vec![],
            },
            ..Default::default()
        };
        let err = validate_step(&state).unwrap_err();
        assert!(err.iter().any(|(f, _)| *f == FieldId::StaticIp));
    }

    #[test]
    fn wifi_empty_ssid_fails() {
        let state = FirstbootState {
            current_step: FirstbootStep::NetworkSetup,
            network: NetworkConfig::Wifi { ssid: "".into(), password: "".into() },
            ..Default::default()
        };
        let err = validate_step(&state).unwrap_err();
        assert!(err.iter().any(|(f, _)| *f == FieldId::WifiSsid));
    }

    #[test]
    fn skip_llm_validates_ok() {
        let state = FirstbootState {
            current_step: FirstbootStep::LlmSetup,
            llm: LlmConfig::SkipForNow,
            ..Default::default()
        };
        assert!(validate_step(&state).is_ok());
    }

    #[test]
    fn remote_api_empty_url_fails() {
        let state = FirstbootState {
            current_step: FirstbootStep::LlmSetup,
            // 自定义厂商（base_url 为空）→ 触发 LlmBaseUrl 验证失败
            llm: LlmConfig::RemoteApi {
                provider_index: LLM_PROVIDER_CUSTOM_INDEX,
                base_url: "".into(),
                api_key: "sk-abc".into(),
                model_id: "".into(),
            },
            ..Default::default()
        };
        let err = validate_step(&state).unwrap_err();
        assert!(err.iter().any(|(f, _)| *f == FieldId::LlmBaseUrl));
    }

    #[test]
    fn offline_identity_validates_ok() {
        let state = FirstbootState {
            current_step: FirstbootStep::IdentityActivation,
            identity: IdentityConfig::OfflineMode,
            ..Default::default()
        };
        assert!(validate_step(&state).is_ok());
    }

    // ── T6 键盘全导航：焦点链顺序 / 切换 / 激活 / 边界 ──────────────────────

    /// DHCP 网络步焦点链：3 个 badge + 下一步（无输入字段·无 prev）。
    #[test]
    fn focus_order_network_dhcp() {
        let state = FirstbootState::default();
        let order = state.current_focus_order();
        assert_eq!(
            order,
            vec![
                Focusable::ModeBadge { field_id: FieldId::NetworkMode, index: 0 },
                Focusable::ModeBadge { field_id: FieldId::NetworkMode, index: 1 },
                Focusable::ModeBadge { field_id: FieldId::NetworkMode, index: 2 },
                // Wave1 C-3 时区：时区 badge ×8 插在网络字段后、下一步前
                Focusable::ModeBadge { field_id: FieldId::TimezoneMode, index: 0 },
                Focusable::ModeBadge { field_id: FieldId::TimezoneMode, index: 1 },
                Focusable::ModeBadge { field_id: FieldId::TimezoneMode, index: 2 },
                Focusable::ModeBadge { field_id: FieldId::TimezoneMode, index: 3 },
                Focusable::ModeBadge { field_id: FieldId::TimezoneMode, index: 4 },
                Focusable::ModeBadge { field_id: FieldId::TimezoneMode, index: 5 },
                Focusable::ModeBadge { field_id: FieldId::TimezoneMode, index: 6 },
                Focusable::ModeBadge { field_id: FieldId::TimezoneMode, index: 7 },
                Focusable::NextButton,
            ],
        );
    }

    /// 静态 IP 网络步焦点链：3 badge + 4 输入字段 + 下一步（阅读顺序）。
    #[test]
    fn focus_order_network_static_includes_fields() {
        let state = FirstbootState {
            network: NetworkConfig::Static {
                ip: "".into(),
                prefix_len: 24,
                gateway: "".into(),
                dns: vec![],
            },
            ..Default::default()
        };
        let order = state.current_focus_order();
        // Wave1 C-3：3 badge + 4 静态字段 + 8 时区 badge + 下一步
        assert_eq!(order.len(), 3 + 4 + 8 + 1);
        assert_eq!(order[3], Focusable::InputField(FieldId::StaticIp));
        assert_eq!(*order.last().unwrap(), Focusable::NextButton);
    }

    /// Tab 从无焦点起步进首项·末尾循环回首（DHCP：badge0→badge1→badge2→next→badge0）。
    #[test]
    fn tab_cycles_full_chain_with_wrap() {
        let mut state = FirstbootState::default();
        assert!(state.focus.is_none());
        state.apply(FirstbootEvent::TabFocus);
        assert_eq!(state.focus, Some(Focusable::ModeBadge { field_id: FieldId::NetworkMode, index: 0 }));
        state.apply(FirstbootEvent::TabFocus);
        state.apply(FirstbootEvent::TabFocus);
        assert_eq!(state.focus, Some(Focusable::ModeBadge { field_id: FieldId::NetworkMode, index: 2 }));
        // Wave1 C-3：网络 badge 后是 8 个时区 badge（index 0..7）
        state.apply(FirstbootEvent::TabFocus);
        assert_eq!(state.focus, Some(Focusable::ModeBadge { field_id: FieldId::TimezoneMode, index: 0 }));
        for i in 1..8 {
            state.apply(FirstbootEvent::TabFocus);
            assert_eq!(state.focus, Some(Focusable::ModeBadge { field_id: FieldId::TimezoneMode, index: i }));
        }
        state.apply(FirstbootEvent::TabFocus);
        assert_eq!(state.focus, Some(Focusable::NextButton));
        // 末尾循环回首
        state.apply(FirstbootEvent::TabFocus);
        assert_eq!(state.focus, Some(Focusable::ModeBadge { field_id: FieldId::NetworkMode, index: 0 }));
    }

    /// Shift+Tab 从无焦点起步进末项·首项循环到末。
    #[test]
    fn shift_tab_starts_at_last_and_wraps() {
        let mut state = FirstbootState::default();
        state.apply(FirstbootEvent::TabFocusPrev);
        assert_eq!(state.focus, Some(Focusable::NextButton));
        // 首项再 Shift+Tab 循环到末
        state.focus = Some(Focusable::ModeBadge { field_id: FieldId::NetworkMode, index: 0 });
        state.apply(FirstbootEvent::TabFocusPrev);
        assert_eq!(state.focus, Some(Focusable::NextButton));
    }

    /// 方向键在 badge 组内左右移动并循环（3 项组：右 2→0·左 0→2）。
    #[test]
    fn arrow_keys_move_within_badge_group_with_wrap() {
        let mut state = FirstbootState::default();
        state.focus = Some(Focusable::ModeBadge { field_id: FieldId::NetworkMode, index: 2 });
        state.apply(FirstbootEvent::FocusRight);
        assert_eq!(state.focus, Some(Focusable::ModeBadge { field_id: FieldId::NetworkMode, index: 0 }));
        state.apply(FirstbootEvent::FocusLeft);
        assert_eq!(state.focus, Some(Focusable::ModeBadge { field_id: FieldId::NetworkMode, index: 2 }));
    }

    /// 焦点在输入框时方向键退化为 Tab 切换（不停留在 badge 组语义）。
    #[test]
    fn arrow_keys_on_field_fall_back_to_tab() {
        let mut state = FirstbootState {
            network: NetworkConfig::Static {
                ip: "1.2.3.4".into(),
                prefix_len: 24,
                gateway: "1.2.3.1".into(),
                dns: vec![],
            },
            ..Default::default()
        };
        state.focus = Some(Focusable::InputField(FieldId::StaticIp));
        state.apply(FirstbootEvent::FocusRight);
        assert_eq!(state.focus, Some(Focusable::InputField(FieldId::StaticPrefixLen)));
    }

    /// 激活 badge 焦点 = 选中该模式（DHCP → 选 Static badge → network 变 Static·焦点保留 badge）。
    #[test]
    fn activate_badge_selects_mode() {
        let mut state = FirstbootState::default();
        state.focus = Some(Focusable::ModeBadge { field_id: FieldId::NetworkMode, index: 1 });
        let done = state.apply(FirstbootEvent::ActivateFocus);
        assert!(!done);
        assert!(matches!(state.network, NetworkConfig::Static { .. }));
        assert_eq!(state.focus, Some(Focusable::ModeBadge { field_id: FieldId::NetworkMode, index: 1 }));
    }

    /// 激活下一步按钮焦点 = 推进步骤（DHCP 验证通过 → LlmSetup）。
    #[test]
    fn activate_next_button_advances_step() {
        let mut state = FirstbootState::default();
        state.focus = Some(Focusable::NextButton);
        let done = state.apply(FirstbootEvent::ActivateFocus);
        assert!(!done);
        assert_eq!(state.current_step, FirstbootStep::LlmSetup);
        // 推进后焦点清空（新步骤需重新 Tab）
        assert!(state.focus.is_none());
    }

    /// 激活完成/跳过按钮 = 完成 firstboot（step→Done·返回 true）。
    #[test]
    fn activate_finish_and_skip_complete() {
        let mut state = FirstbootState {
            current_step: FirstbootStep::IdentityActivation,
            ..Default::default()
        };
        // 离线模式默认 → Finish 验证通过完成
        state.focus = Some(Focusable::FinishButton);
        assert!(state.apply(FirstbootEvent::ActivateFocus));
        assert_eq!(state.current_step, FirstbootStep::Done);

        // Skip 路径
        let mut state2 = FirstbootState {
            current_step: FirstbootStep::IdentityActivation,
            ..Default::default()
        };
        state2.focus = Some(Focusable::SkipButton);
        assert!(state2.apply(FirstbootEvent::ActivateFocus));
        assert_eq!(state2.current_step, FirstbootStep::Done);
    }

    /// Escape 清焦点（两套焦点状态都清）。
    #[test]
    fn escape_clears_focus() {
        let mut state = FirstbootState::default();
        state.apply(FirstbootEvent::TabFocus);
        assert!(state.focus.is_some());
        state.apply(FirstbootEvent::Escape);
        assert!(state.focus.is_none());
        assert!(state.focused_field.is_none());
    }

    /// 焦点在输入字段时 focused_field 同步（渲染层回显仍可用）。
    #[test]
    fn focus_on_field_syncs_focused_field() {
        let mut state = FirstbootState {
            network: NetworkConfig::Wifi { ssid: "x".into(), password: "".into() },
            ..Default::default()
        };
        // 焦点链：badge0,1,2, WifiSsid, WifiPassword, next。Tab 4 次到 WifiSsid。
        for _ in 0..4 {
            state.apply(FirstbootEvent::TabFocus);
        }
        assert_eq!(state.focus, Some(Focusable::InputField(FieldId::WifiSsid)));
        assert_eq!(state.focused_field, Some(FieldId::WifiSsid));
    }

    /// Done 步无可焦元素：Tab 不 panic·focus 保持 None。
    #[test]
    fn done_step_has_no_focusables() {
        let mut state = FirstbootState {
            current_step: FirstbootStep::Done,
            ..Default::default()
        };
        assert!(state.current_focus_order().is_empty());
        state.apply(FirstbootEvent::TabFocus);
        assert!(state.focus.is_none());
    }

    #[test]
    fn register_online_empty_endpoint_fails() {
        let state = FirstbootState {
            current_step: FirstbootStep::IdentityActivation,
            identity: IdentityConfig::RegisterOnline {
                agin_endpoint: "".into(),
                operator_credential: "cred".into(),
                organization_id: "".into(),
                office_license_token: "".into(),
            },
            ..Default::default()
        };
        let err = validate_step(&state).unwrap_err();
        assert!(err.iter().any(|(f, _)| *f == FieldId::AginEndpoint));
    }

    /// 组织号和许可证 token 必须成对：填了 org 没填 token → 报 OfficeLicenseToken 错误。
    #[test]
    fn office_gating_partial_fill_fails_validation() {
        let state = FirstbootState {
            current_step: FirstbootStep::IdentityActivation,
            identity: IdentityConfig::RegisterOnline {
                agin_endpoint: "https://www.aiagentnet.cloud".into(),
                operator_credential: "op-cred".into(),
                organization_id: "org-001".into(),
                office_license_token: "".into(), // 漏填 token
            },
            ..Default::default()
        };
        let err = validate_step(&state).unwrap_err();
        assert!(err.iter().any(|(f, _)| *f == FieldId::OfficeLicenseToken));
    }

    /// 组织号和许可证 token 都填了 → 验证通过（企业激活路径）。
    #[test]
    fn office_gating_full_fill_validates_ok() {
        let state = FirstbootState {
            current_step: FirstbootStep::IdentityActivation,
            identity: IdentityConfig::RegisterOnline {
                agin_endpoint: "https://www.aiagentnet.cloud".into(),
                operator_credential: "op-cred".into(),
                organization_id: "org-001".into(),
                office_license_token: "tok-abc123".into(),
            },
            ..Default::default()
        };
        assert!(validate_step(&state).is_ok());
    }

    /// 焦点链：RegisterOnline 模式 → 4 个输入字段均在焦点链中（含两个新字段）。
    #[test]
    fn focus_order_identity_register_includes_office_fields() {
        let state = FirstbootState {
            current_step: FirstbootStep::IdentityActivation,
            identity: IdentityConfig::RegisterOnline {
                agin_endpoint: "https://endpoint".into(),
                operator_credential: "cred".into(),
                organization_id: "".into(),
                office_license_token: "".into(),
            },
            ..Default::default()
        };
        let order = state.current_focus_order();
        // 焦点链：2 badge + 4 字段 + PrevButton + FinishButton + SkipButton
        assert_eq!(order.len(), 2 + 4 + 3);
        assert!(order.contains(&Focusable::InputField(FieldId::OfficeOrgId)));
        assert!(order.contains(&Focusable::InputField(FieldId::OfficeLicenseToken)));
        // Tab 顺序：OfficeOrgId 在 OperatorCredential 后面
        let pos_cred = order.iter().position(|f| f == &Focusable::InputField(FieldId::OperatorCredential)).unwrap();
        let pos_org = order.iter().position(|f| f == &Focusable::InputField(FieldId::OfficeOrgId)).unwrap();
        assert!(pos_org > pos_cred);
    }
}
