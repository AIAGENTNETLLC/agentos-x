// ─── AgentX COSMIC Panel Applet ─────────────────────────────────────────────
//
// FINAL IA（delivery/evidence/agentos-x/desktop-ui-mockup-FINAL 08–12）：
//   五 Tab：对话 / 系统 / 网络 / SSH / LLM
// 铁律：无 mock、无死链静默、错误大字可读、主色 #3DF59A、桌面浮动面板。

use cosmic_applet_agentx::chat_core::{
    CapacityInfo, ChatMessage, HumanSessionInfo, NetworkDetailInfo, OsSettingsInfo, PROTOCOL_IDS,
    PROTOCOL_LABELS, SshProductInfo, build_history, fetch_capacity, fetch_human_session,
    fetch_llm_config, fetch_network_detail, fetch_os_settings, fetch_ssh_product, main_login,
    office_refresh, push_stream, save_llm_config, send_chat, session_renew,
    settings_apply_network_dhcp, settings_apply_network_static, settings_firewall_apply,
    settings_set_hostname, settings_set_locale_lang, settings_set_timezone,
    settings_ssh_enable_msg, settings_ssh_restart, switch_guest,
};
use cosmic_applet_agentx::launchers;
use cosmic_applet_agentx::{fl, i18n};
use cosmic::{
    Action, Element, Task,
    app::Core,
    applet::cosmic_panel_config::PanelAnchor,
    iced::{
        Alignment, Color, Length, Subscription,
        platform_specific::shell::wayland::commands::popup::{destroy_popup, get_popup},
        window,
    },
    widget::{Id, autosize, button, column, container, icon, row, scrollable, space, text, text_input},
};
use std::path::PathBuf;
use std::sync::LazyLock;

static AUTOSIZE_MAIN_ID: LazyLock<Id> = LazyLock::new(|| Id::new("agentx-autosize-main"));

const APP_ID: &str = "net.agentnet.CosmicAppletAgentX";
/// 桌面浮动面板（非手机壳）— FINAL 宽度
const POPUP_WIDTH: f32 = 420.0;
const POPUP_HEIGHT: f32 = 600.0;
/// Brand Pack 主色调（COLOR_SYSTEM · #3DF59A）
const ACCENT: Color = Color::from_rgb(
    0x3D as f32 / 255.0,
    0xF5 as f32 / 255.0,
    0x9A as f32 / 255.0,
);

fn main() -> cosmic::iced::Result {
    tracing_subscriber::fmt::init();
    i18n::init();
    cosmic::applet::run::<AgentXApplet>(())
}

/// Firstboot / deep-link: `~/.config/agentos-x/pending-tab` → switch to tab once.
fn consume_pending_tab() -> Option<View> {
    let home = std::env::var_os("HOME")?;
    let path = PathBuf::from(home).join(".config/agentos-x/pending-tab");
    let raw = std::fs::read_to_string(&path).ok()?;
    let _ = std::fs::remove_file(&path);
    match raw.trim() {
        "network" | "net" => Some(View::Network),
        "ssh" => Some(View::Ssh),
        "chat" | "dialog" => Some(View::Chat),
        "system" => Some(View::System),
        "llm" => Some(View::Llm),
        _ => None,
    }
}

/// Brand continuous-knot mark paths (bake installs hicolor + brand pack).
fn brand_mark_paths() -> Vec<PathBuf> {
    let mut v = vec![
        PathBuf::from("/usr/share/icons/hicolor/512x512/apps/net.agentnet.CosmicAppletAgentX.png"),
        PathBuf::from("/usr/share/agentos-x/brand/desktop/mark-flat-512.png"),
        PathBuf::from("/usr/share/pixmaps/net.agentnet.CosmicAppletAgentX.png"),
    ];
    if let Some(home) = std::env::var_os("HOME") {
        v.push(PathBuf::from(home).join(".local/share/icons/hicolor/512x512/apps/net.agentnet.CosmicAppletAgentX.png"));
    }
    v
}

// ─── 五 Tab（FINAL 08–12）────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum View {
    Chat,
    System,
    Network,
    Ssh,
    Llm,
    /// 次级：产能（从对话页进入，非主 Tab）
    Capacity,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NetMode {
    Dhcp,
    Static,
}

// ─── 应用状态 ─────────────────────────────────────────────────────────────────

struct AgentXApplet {
    core: Core,
    popup: Option<window::Id>,
    view: View,
    /// 全局错误/成功条（顶栏固定）
    banner: Option<(bool, String)>, // (is_error, text)

    messages: Vec<ChatMessage>,
    input: String,
    waiting: bool,

    // LLM
    llm_protocol_idx: usize,
    llm_base_url: String,
    llm_model: String,
    llm_api_key: String,
    llm_has_key: bool,
    llm_saving: bool,
    llm_feedback: Option<String>,

    // 产能
    capacity: Option<CapacityInfo>,
    capacity_loading: bool,

    // 会话
    human_session: Option<HumanSessionInfo>,
    login_email: String,
    login_password: String,
    login_busy: bool,
    login_feedback: Option<String>,

    // 系统
    os_settings: Option<OsSettingsInfo>,
    os_hostname_input: String,
    os_tz_input: String,
    os_settings_busy: bool,

    // 网络
    network: Option<NetworkDetailInfo>,
    network_busy: bool,
    net_mode: NetMode,
    net_ip: String,
    net_prefix: String,
    net_gateway: String,
    net_dns: String,
    selected_iface: Option<String>,

    // SSH
    ssh: Option<SshProductInfo>,
    ssh_busy: bool,
}

// ─── 消息 ─────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
enum Message {
    TogglePopup,
    CloseRequested(window::Id),
    ClearBanner,
    SwitchTab(View),

    InputChanged(String),
    Send,
    AgentReply(Result<String, String>),
    PushReceived(String),

    OpenCapacity,
    CapacityLoaded(Option<CapacityInfo>),
    ToggleLanguage,

    LlmProtocolSelected(usize),
    LlmBaseUrlChanged(String),
    LlmModelChanged(String),
    LlmApiKeyChanged(String),
    LlmConfigLoaded(Option<(usize, String, String, bool)>),
    SaveLlm,
    LlmSaved(Result<(), String>),

    SessionLoaded(Option<HumanSessionInfo>),
    RefreshSession,
    LoginEmailChanged(String),
    LoginPasswordChanged(String),
    DoMainLogin,
    DoGuest,
    DoOfficeRefresh,
    DoSessionRenew,
    OpenIm,
    AuthActionDone(Result<HumanSessionInfo, String>),

    OsSettingsLoaded(Option<OsSettingsInfo>),
    OsHostnameInput(String),
    OsTzInput(String),
    OsRefresh,
    OsSetHostname,
    OsSetTimezone,
    OsFirewallApply,
    OsLocaleZh,
    OsLocaleEn,
    OsActionDone(Result<String, String>),

    NetworkLoaded(Result<NetworkDetailInfo, String>),
    NetworkRefresh,
    NetModeDhcp,
    NetModeStatic,
    NetIpChanged(String),
    NetPrefixChanged(String),
    NetGatewayChanged(String),
    NetDnsChanged(String),
    SelectIface(String),
    ApplyNetwork,
    NetworkActionDone(Result<String, String>),

    SshLoaded(Result<SshProductInfo, String>),
    SshRefresh,
    SshEnable,
    SshRestart,
    SshCopyCommand,
    SshActionDone(Result<String, String>),

    OpenTerminal,
    OpenSystemSettings,
    OpenBrowser,
    OpenFiles,
    LauncherDone(Result<String, String>),
}

// ─── Application ──────────────────────────────────────────────────────────────

impl cosmic::Application for AgentXApplet {
    type Executor = cosmic::executor::Default;
    type Flags = ();
    type Message = Message;
    const APP_ID: &'static str = APP_ID;

    fn core(&self) -> &Core {
        &self.core
    }
    fn core_mut(&mut self) -> &mut Core {
        &mut self.core
    }

    fn init(core: Core, _flags: ()) -> (Self, Task<Action<Message>>) {
        let app = Self {
            core,
            popup: None,
            view: View::Chat,
            banner: None,
            messages: vec![ChatMessage::greeting()],
            input: String::new(),
            waiting: false,
            llm_protocol_idx: 0,
            llm_base_url: String::new(),
            llm_model: String::new(),
            llm_api_key: String::new(),
            llm_has_key: false,
            llm_saving: false,
            llm_feedback: None,
            capacity: None,
            capacity_loading: false,
            human_session: None,
            login_email: String::new(),
            login_password: String::new(),
            login_busy: false,
            login_feedback: None,
            os_settings: None,
            os_hostname_input: String::new(),
            os_tz_input: String::new(),
            os_settings_busy: false,
            network: None,
            network_busy: false,
            net_mode: NetMode::Dhcp,
            net_ip: String::new(),
            net_prefix: "24".into(),
            net_gateway: String::new(),
            net_dns: "1.1.1.1".into(),
            selected_iface: None,
            ssh: None,
            ssh_busy: false,
        };
        let load_sess = Task::perform(fetch_human_session(), |s| {
            Action::App(Message::SessionLoaded(s))
        });
        (app, load_sess)
    }

    fn view(&self) -> Element<'_, Message> {
        let horizontal = matches!(
            self.core.applet.anchor,
            PanelAnchor::Top | PanelAnchor::Bottom
        );
        let label = if self.waiting {
            fl!("status-thinking")
        } else {
            fl!("status-idle")
        };
        let panel_height = (self.core.applet.suggested_size(true).1
            + 2 * self.core.applet.suggested_padding(true).1) as f32;
        let content = row![
            self.core.applet.text(label),
            container(space::vertical().height(Length::Fixed(panel_height)))
        ]
        .align_y(Alignment::Center)
        .spacing(4);
        let pad = self.core.applet.suggested_padding(true).0;
        let btn = button::custom(content)
            .padding(if horizontal { [0, pad] } else { [pad, 0] })
            .on_press_down(Message::TogglePopup)
            .class(cosmic::theme::Button::AppletIcon);
        autosize::autosize(btn, AUTOSIZE_MAIN_ID.clone()).into()
    }

    fn view_window(&self, _id: window::Id) -> Element<'_, Message> {
        let body = match self.view {
            View::Chat => self.chat_view(),
            View::System => self.system_view(),
            View::Network => self.network_view(),
            View::Ssh => self.ssh_view(),
            View::Llm => self.llm_view(),
            View::Capacity => self.capacity_view(),
        };
        let mut col = column![self.tab_bar(), Self::divider()];
        if let Some((is_err, msg)) = &self.banner {
            col = col.push(self.banner_widget(*is_err, msg));
            col = col.push(Self::divider());
        }
        col = col.push(body);
        container(col)
            .width(Length::Fixed(POPUP_WIDTH))
            .height(Length::Fixed(POPUP_HEIGHT))
            .into()
    }

    fn update(&mut self, message: Message) -> Task<Action<Message>> {
        match message {
            Message::TogglePopup => {
                if let Some(popup_id) = self.popup.take() {
                    destroy_popup(popup_id)
                } else {
                    // Consume firstboot pending-tab (配网/SSH/对话 cards)
                    let load = if let Some(v) = consume_pending_tab() {
                        self.view = v;
                        match v {
                            View::System => Some(Task::perform(fetch_os_settings(), |r| {
                                Action::App(Message::OsSettingsLoaded(r))
                            })),
                            View::Network => {
                                self.network_busy = true;
                                Some(Task::perform(fetch_network_detail(), |r| {
                                    Action::App(Message::NetworkLoaded(r))
                                }))
                            }
                            View::Ssh => {
                                self.ssh_busy = true;
                                Some(Task::perform(fetch_ssh_product(), |r| {
                                    Action::App(Message::SshLoaded(r))
                                }))
                            }
                            View::Llm => Some(Task::perform(fetch_llm_config(), |r| {
                                Action::App(Message::LlmConfigLoaded(r))
                            })),
                            View::Chat | View::Capacity => None,
                        }
                    } else {
                        None
                    };
                    let new_id = window::Id::unique();
                    self.popup = Some(new_id);
                    let popup_settings = self.core.applet.get_popup_settings(
                        self.core.main_window_id().unwrap(),
                        new_id,
                        Some((POPUP_WIDTH as u32, POPUP_HEIGHT as u32)),
                        None,
                        None,
                    );
                    let popup = get_popup(popup_settings);
                    if let Some(t) = load {
                        Task::batch([popup, t])
                    } else {
                        popup
                    }
                }
            }
            Message::CloseRequested(id) => {
                if self.popup == Some(id) {
                    self.popup = None;
                }
                Task::none()
            }
            Message::ClearBanner => {
                self.banner = None;
                Task::none()
            }
            Message::SwitchTab(v) => {
                self.view = v;
                self.banner = None;
                match v {
                    View::System => Task::perform(fetch_os_settings(), |r| {
                        Action::App(Message::OsSettingsLoaded(r))
                    }),
                    View::Network => {
                        self.network_busy = true;
                        Task::perform(fetch_network_detail(), |r| {
                            Action::App(Message::NetworkLoaded(r))
                        })
                    }
                    View::Ssh => {
                        self.ssh_busy = true;
                        Task::perform(fetch_ssh_product(), |r| {
                            Action::App(Message::SshLoaded(r))
                        })
                    }
                    View::Llm => Task::perform(fetch_llm_config(), |r| {
                        Action::App(Message::LlmConfigLoaded(r))
                    }),
                    View::Chat | View::Capacity => Task::none(),
                }
            }

            Message::InputChanged(s) => {
                self.input = s;
                Task::none()
            }
            Message::Send => {
                let text = self.input.trim().to_string();
                if text.is_empty() || self.waiting {
                    return Task::none();
                }
                self.messages.push(ChatMessage::user(text.clone()));
                self.input.clear();
                self.waiting = true;
                let history = build_history(&self.messages, 1);
                Task::perform(send_chat(text, history), |r| {
                    Action::App(Message::AgentReply(r))
                })
            }
            Message::AgentReply(result) => {
                self.waiting = false;
                let reply_text = match result {
                    Ok(reply) => reply,
                    Err(e) => {
                        self.banner = Some((true, format!("对话失败：{e}")));
                        fl!("connect-failed", error = e)
                    }
                };
                self.messages.push(ChatMessage::agent(reply_text));
                Task::none()
            }
            Message::PushReceived(text) => {
                if !text.trim().is_empty() {
                    self.messages.push(ChatMessage::agent(text));
                }
                Task::none()
            }

            Message::OpenCapacity => {
                self.view = View::Capacity;
                self.capacity_loading = true;
                Task::perform(fetch_capacity(), |r| {
                    Action::App(Message::CapacityLoaded(r))
                })
            }
            Message::CapacityLoaded(r) => {
                self.capacity = r;
                self.capacity_loading = false;
                Task::none()
            }
            Message::ToggleLanguage => {
                let next = if i18n::current_language() == "zh" {
                    "en"
                } else {
                    "zh-CN"
                };
                i18n::set_language(next);
                Task::none()
            }

            Message::LlmProtocolSelected(idx) => {
                if idx < PROTOCOL_IDS.len() {
                    self.llm_protocol_idx = idx;
                }
                Task::none()
            }
            Message::LlmBaseUrlChanged(s) => {
                self.llm_base_url = s;
                Task::none()
            }
            Message::LlmModelChanged(s) => {
                self.llm_model = s;
                Task::none()
            }
            Message::LlmApiKeyChanged(s) => {
                self.llm_api_key = s;
                Task::none()
            }
            Message::LlmConfigLoaded(loaded) => {
                if let Some((idx, base_url, model, has_key)) = loaded {
                    self.llm_protocol_idx = idx;
                    self.llm_base_url = base_url;
                    self.llm_model = model;
                    self.llm_has_key = has_key;
                    self.llm_api_key.clear();
                } else {
                    self.banner = Some((true, "无法加载 LLM 配置（agentx-api 未响应）".into()));
                }
                Task::none()
            }
            Message::SaveLlm => {
                if self.llm_saving {
                    return Task::none();
                }
                let protocol = PROTOCOL_IDS[self.llm_protocol_idx].to_string();
                let base_url = self.llm_base_url.trim().to_string();
                let model = self.llm_model.trim().to_string();
                if base_url.is_empty() || model.is_empty() {
                    self.llm_feedback =
                        Some(fl!("save-failed", error = "base_url / model".to_string()));
                    self.banner = Some((true, "LLM：接口地址与模型必填".into()));
                    return Task::none();
                }
                self.llm_saving = true;
                self.llm_feedback = Some(fl!("saving"));
                let api_key = self.llm_api_key.clone();
                Task::perform(
                    save_llm_config(protocol, base_url, model, api_key),
                    |r| Action::App(Message::LlmSaved(r)),
                )
            }
            Message::LlmSaved(result) => {
                self.llm_saving = false;
                match result {
                    Ok(()) => {
                        if !self.llm_api_key.trim().is_empty() {
                            self.llm_has_key = true;
                        }
                        self.llm_api_key.clear();
                        self.llm_feedback = Some(fl!("saved"));
                        self.banner = Some((false, "LLM 已保存，下条对话生效".into()));
                    }
                    Err(e) => {
                        self.llm_feedback = Some(fl!("save-failed", error = e.clone()));
                        self.banner = Some((true, format!("LLM 保存失败：{e}")));
                    }
                }
                Task::none()
            }

            Message::SessionLoaded(info) => {
                self.human_session = info;
                Task::none()
            }
            Message::RefreshSession => Task::perform(fetch_human_session(), |s| {
                Action::App(Message::SessionLoaded(s))
            }),
            Message::LoginEmailChanged(s) => {
                self.login_email = s;
                Task::none()
            }
            Message::LoginPasswordChanged(s) => {
                self.login_password = s;
                Task::none()
            }
            Message::DoMainLogin => {
                if self.login_busy {
                    return Task::none();
                }
                let email = self.login_email.trim().to_string();
                let password = self.login_password.clone();
                if email.is_empty() || password.is_empty() {
                    self.login_feedback = Some("邮箱与密码必填".into());
                    self.banner = Some((true, "主账号登录：邮箱与密码必填".into()));
                    return Task::none();
                }
                self.login_busy = true;
                self.login_feedback = Some("登录中…".into());
                Task::perform(main_login(email, password), |r| {
                    Action::App(Message::AuthActionDone(r))
                })
            }
            Message::DoGuest => {
                self.login_busy = true;
                Task::perform(switch_guest(), |r| Action::App(Message::AuthActionDone(r)))
            }
            Message::DoOfficeRefresh => {
                self.login_busy = true;
                Task::perform(office_refresh(), |r| Action::App(Message::AuthActionDone(r)))
            }
            Message::DoSessionRenew => {
                self.login_busy = true;
                Task::perform(session_renew(), |r| Action::App(Message::AuthActionDone(r)))
            }
            Message::OpenIm => {
                let r = launchers::open_im_app();
                Task::perform(async move { r }, |r| Action::App(Message::LauncherDone(r)))
            }
            Message::AuthActionDone(result) => {
                self.login_busy = false;
                match result {
                    Ok(info) => {
                        self.human_session = Some(info);
                        self.login_password.clear();
                        self.login_feedback = Some("会话已更新".into());
                        self.banner = Some((false, "会话已更新".into()));
                    }
                    Err(e) => {
                        self.login_feedback = Some(e.clone());
                        self.banner = Some((true, e));
                    }
                }
                Task::none()
            }

            Message::OsSettingsLoaded(info) => {
                if let Some(ref s) = info {
                    if self.os_hostname_input.is_empty() {
                        self.os_hostname_input = s.hostname.clone();
                    }
                    if self.os_tz_input.is_empty() {
                        self.os_tz_input = s.timezone.clone();
                    }
                } else {
                    self.banner = Some((true, "无法加载系统摘要（agentx-api 未响应）".into()));
                }
                self.os_settings = info;
                Task::none()
            }
            Message::OsHostnameInput(s) => {
                self.os_hostname_input = s;
                Task::none()
            }
            Message::OsTzInput(s) => {
                self.os_tz_input = s;
                Task::none()
            }
            Message::OsRefresh => Task::perform(fetch_os_settings(), |r| {
                Action::App(Message::OsSettingsLoaded(r))
            }),
            Message::OsSetHostname => {
                if self.os_settings_busy {
                    return Task::none();
                }
                let name = self.os_hostname_input.trim().to_string();
                if name.is_empty() {
                    self.banner = Some((true, "主机名不能为空".into()));
                    return Task::none();
                }
                self.os_settings_busy = true;
                Task::perform(settings_set_hostname(name), |r| {
                    Action::App(Message::OsActionDone(r.map(|_| "主机名已设置".into())))
                })
            }
            Message::OsSetTimezone => {
                if self.os_settings_busy {
                    return Task::none();
                }
                let tz = self.os_tz_input.trim().to_string();
                if tz.is_empty() {
                    self.banner = Some((true, "时区不能为空".into()));
                    return Task::none();
                }
                self.os_settings_busy = true;
                Task::perform(settings_set_timezone(tz), |r| {
                    Action::App(Message::OsActionDone(r.map(|_| "时区已设置".into())))
                })
            }
            Message::OsFirewallApply => {
                if self.os_settings_busy {
                    return Task::none();
                }
                self.os_settings_busy = true;
                Task::perform(settings_firewall_apply(), |r| {
                    Action::App(Message::OsActionDone(
                        r.map(|_| "防火墙已应用（含 TCP/22）".into()),
                    ))
                })
            }
            Message::OsLocaleZh => {
                if self.os_settings_busy {
                    return Task::none();
                }
                self.os_settings_busy = true;
                Task::perform(settings_set_locale_lang("zh-CN".into()), |r| {
                    Action::App(Message::OsActionDone(r.map(|_| "区域 → 中文".into())))
                })
            }
            Message::OsLocaleEn => {
                if self.os_settings_busy {
                    return Task::none();
                }
                self.os_settings_busy = true;
                Task::perform(settings_set_locale_lang("en".into()), |r| {
                    Action::App(Message::OsActionDone(r.map(|_| "区域 → English".into())))
                })
            }
            Message::OsActionDone(result) => {
                self.os_settings_busy = false;
                match result {
                    Ok(msg) => {
                        self.banner = Some((false, msg));
                        Task::perform(fetch_os_settings(), |r| {
                            Action::App(Message::OsSettingsLoaded(r))
                        })
                    }
                    Err(e) => {
                        self.banner = Some((true, e));
                        Task::none()
                    }
                }
            }

            Message::NetworkLoaded(r) => {
                self.network_busy = false;
                match r {
                    Ok(n) => {
                        if self.net_ip.is_empty() {
                            if let Some(ip) = n.primary_ip.clone() {
                                self.net_ip = ip;
                            }
                        }
                        if self.net_gateway.is_empty() {
                            if let Some(gw) = n.gateway.clone() {
                                self.net_gateway = gw;
                            }
                        }
                        if self.selected_iface.is_none() {
                            self.selected_iface = n
                                .interfaces
                                .iter()
                                .find(|i| i.iface_type != "loopback")
                                .map(|i| i.name.clone());
                        }
                        self.network = Some(n);
                    }
                    Err(e) => {
                        self.banner = Some((true, e));
                        self.network = None;
                    }
                }
                Task::none()
            }
            Message::NetworkRefresh => {
                self.network_busy = true;
                Task::perform(fetch_network_detail(), |r| {
                    Action::App(Message::NetworkLoaded(r))
                })
            }
            Message::NetModeDhcp => {
                self.net_mode = NetMode::Dhcp;
                Task::none()
            }
            Message::NetModeStatic => {
                self.net_mode = NetMode::Static;
                Task::none()
            }
            Message::NetIpChanged(s) => {
                self.net_ip = s;
                Task::none()
            }
            Message::NetPrefixChanged(s) => {
                self.net_prefix = s;
                Task::none()
            }
            Message::NetGatewayChanged(s) => {
                self.net_gateway = s;
                Task::none()
            }
            Message::NetDnsChanged(s) => {
                self.net_dns = s;
                Task::none()
            }
            Message::SelectIface(name) => {
                self.selected_iface = Some(name);
                Task::none()
            }
            Message::ApplyNetwork => {
                if self.network_busy {
                    return Task::none();
                }
                self.network_busy = true;
                match self.net_mode {
                    NetMode::Dhcp => Task::perform(settings_apply_network_dhcp(), |r| {
                        Action::App(Message::NetworkActionDone(r))
                    }),
                    NetMode::Static => {
                        let prefix: u8 = self.net_prefix.trim().parse().unwrap_or(0);
                        let dns: Vec<String> = self
                            .net_dns
                            .split(|c: char| c == ',' || c == ' ' || c == ';')
                            .map(|s| s.trim().to_string())
                            .filter(|s| !s.is_empty())
                            .collect();
                        Task::perform(
                            settings_apply_network_static(
                                self.net_ip.clone(),
                                prefix,
                                self.net_gateway.clone(),
                                dns,
                            ),
                            |r| Action::App(Message::NetworkActionDone(r)),
                        )
                    }
                }
            }
            Message::NetworkActionDone(result) => {
                self.network_busy = false;
                match result {
                    Ok(msg) => {
                        self.banner = Some((false, msg));
                        Task::perform(fetch_network_detail(), |r| {
                            Action::App(Message::NetworkLoaded(r))
                        })
                    }
                    Err(e) => {
                        self.banner = Some((true, e));
                        Task::none()
                    }
                }
            }

            Message::SshLoaded(r) => {
                self.ssh_busy = false;
                match r {
                    Ok(s) => self.ssh = Some(s),
                    Err(e) => {
                        self.banner = Some((true, e));
                        self.ssh = None;
                    }
                }
                Task::none()
            }
            Message::SshRefresh => {
                self.ssh_busy = true;
                Task::perform(fetch_ssh_product(), |r| Action::App(Message::SshLoaded(r)))
            }
            Message::SshEnable => {
                if self.ssh_busy {
                    return Task::none();
                }
                self.ssh_busy = true;
                Task::perform(settings_ssh_enable_msg(), |r| {
                    Action::App(Message::SshActionDone(r))
                })
            }
            Message::SshRestart => {
                if self.ssh_busy {
                    return Task::none();
                }
                self.ssh_busy = true;
                Task::perform(settings_ssh_restart(), |r| {
                    Action::App(Message::SshActionDone(r))
                })
            }
            Message::SshCopyCommand => {
                let cmd = self
                    .ssh
                    .as_ref()
                    .map(|s| s.connect_command.clone())
                    .unwrap_or_else(|| "ssh agentx@<IP>".into());
                let r = launchers::copy_to_clipboard(&cmd);
                Task::perform(async move { r }, |r| Action::App(Message::SshActionDone(r)))
            }
            Message::SshActionDone(result) => {
                self.ssh_busy = false;
                match result {
                    Ok(msg) => {
                        self.banner = Some((false, msg));
                        Task::perform(fetch_ssh_product(), |r| {
                            Action::App(Message::SshLoaded(r))
                        })
                    }
                    Err(e) => {
                        self.banner = Some((true, e));
                        Task::none()
                    }
                }
            }

            Message::OpenTerminal => {
                let r = launchers::open_terminal();
                Task::perform(async move { r }, |r| Action::App(Message::LauncherDone(r)))
            }
            Message::OpenSystemSettings => {
                let r = launchers::open_system_settings();
                Task::perform(async move { r }, |r| Action::App(Message::LauncherDone(r)))
            }
            Message::OpenBrowser => {
                let r = launchers::open_browser();
                Task::perform(async move { r }, |r| Action::App(Message::LauncherDone(r)))
            }
            Message::OpenFiles => {
                let r = launchers::open_files();
                Task::perform(async move { r }, |r| Action::App(Message::LauncherDone(r)))
            }
            Message::LauncherDone(result) => {
                match result {
                    Ok(msg) => self.banner = Some((false, msg)),
                    Err(e) => self.banner = Some((true, e)),
                }
                Task::none()
            }
        }
    }

    fn subscription(&self) -> Subscription<Message> {
        Subscription::run(push_subscription)
    }

    fn on_close_requested(&self, id: window::Id) -> Option<Message> {
        Some(Message::CloseRequested(id))
    }
}

// ─── 视图 ─────────────────────────────────────────────────────────────────────

impl AgentXApplet {
    fn divider<'a>() -> Element<'a, Message> {
        container(cosmic::widget::Space::new().height(Length::Fixed(1.0)))
            .width(Length::Fill)
            .style(|theme: &cosmic::Theme| {
                let cosmic = theme.cosmic();
                cosmic::widget::container::Style {
                    background: Some(cosmic::iced::Background::Color(cosmic.bg_divider().into())),
                    ..Default::default()
                }
            })
            .into()
    }

    fn banner_widget<'a>(&'a self, is_err: bool, msg: &'a str) -> Element<'a, Message> {
        let label = if is_err {
            format!("⚠ {msg}")
        } else {
            format!("✓ {msg}")
        };
        row![
            text(label).size(12).width(Length::Fill),
            button::text("关闭").on_press(Message::ClearBanner),
        ]
        .spacing(6)
        .padding([6, 10])
        .align_y(Alignment::Center)
        .into()
    }

    /// 五主 Tab + 品牌标题（FINAL 08–12）· 品牌位 = 连续结 mark-flat
    fn tab_bar(&self) -> Element<'_, Message> {
        let tab = |label: &'static str, v: View, active: bool| {
            if active {
                button::suggested(label).on_press(Message::SwitchTab(v))
            } else {
                button::standard(label).on_press(Message::SwitchTab(v))
            }
        };
        // Prefer themed app icon (hicolor mark-flat); fallback named icon handle
        let mark: Element<'_, Message> = {
            let mut found: Option<PathBuf> = None;
            for p in brand_mark_paths() {
                if p.is_file() {
                    found = Some(p);
                    break;
                }
            }
            match found {
                Some(p) => icon::icon(icon::from_path(p)).size(22).into(),
                None => icon::from_name("net.agentnet.CosmicAppletAgentX")
                    .size(22)
                    .icon()
                    .into(),
            }
        };
        column![
            row![
                mark,
                text("AgentX").size(15).width(Length::Fill),
                button::text(fl!("lang-switch")).on_press(Message::ToggleLanguage),
            ]
            .spacing(6)
            .padding([8, 10])
            .align_y(Alignment::Center),
            row![
                tab("对话", View::Chat, self.view == View::Chat),
                tab("系统", View::System, self.view == View::System),
                tab("网络", View::Network, self.view == View::Network),
                tab("SSH", View::Ssh, self.view == View::Ssh),
                tab("LLM", View::Llm, self.view == View::Llm),
            ]
            .spacing(4)
            .padding([0, 8, 6, 8]),
        ]
        .into()
    }

    fn chat_view(&self) -> Element<'_, Message> {
        let session_label = match &self.human_session {
            Some(s) if s.role == "main" => {
                let o = if s.office_usable {
                    "Office✓"
                } else if s.office_visible {
                    "Office🔒"
                } else {
                    "Office?"
                };
                let who = if s.email.is_empty() {
                    "主账号"
                } else {
                    s.email.as_str()
                };
                format!("主 · {who} · {o}")
            }
            Some(_) => "访客 · 可配系统（非 IM 主账号）".to_string(),
            None => "…".to_string(),
        };
        let is_main = self
            .human_session
            .as_ref()
            .map(|s| s.role == "main")
            .unwrap_or(false);

        let mut session_btns = row![
            text(session_label).size(11).width(Length::Fill),
            button::text("终端").on_press(Message::OpenTerminal),
            button::text("刷新").on_press(Message::RefreshSession),
            button::text("续期").on_press(Message::DoSessionRenew),
            button::text("访客").on_press(Message::DoGuest),
            button::text("Office").on_press(Message::DoOfficeRefresh),
            button::text("产能").on_press(Message::OpenCapacity),
        ]
        .spacing(3)
        .align_y(Alignment::Center)
        .padding([4, 6]);
        if is_main {
            session_btns = session_btns.push(button::text("打开 IM 分身场").on_press(Message::OpenIm));
        }

        let login_row: Element<'_, Message> = if is_main {
            column![].into()
        } else {
            column![
                text("网站主账号登录（与系统 SSH 账号 agentx 分离）").size(11),
                text_input("邮箱", &self.login_email)
                    .on_input(Message::LoginEmailChanged)
                    .padding(6),
                text_input("密码", &self.login_password)
                    .on_input(Message::LoginPasswordChanged)
                    .password()
                    .padding(6),
                if self.login_busy {
                    button::standard("登录中…").width(Length::Fill)
                } else {
                    button::standard("主账号登录")
                        .on_press(Message::DoMainLogin)
                        .width(Length::Fill)
                },
                text(
                    self.login_feedback
                        .as_deref()
                        .unwrap_or("访客可配网络/SSH；IM 分身场需主账号")
                )
                .size(11),
            ]
            .spacing(4)
            .padding([4, 8])
            .into()
        };

        let bubbles: Vec<Element<'_, Message>> = self
            .messages
            .iter()
            .map(|m| {
                let is_user = m.is_user;
                let bubble = container(text(m.render_text()).size(14).width(Length::Shrink))
                    .padding([6, 12])
                    .style(move |theme: &cosmic::Theme| {
                        let cosmic = theme.cosmic();
                        let bg = if is_user {
                            // 用户气泡用品牌强调色
                            ACCENT
                        } else {
                            cosmic.bg_component_color().into()
                        };
                        cosmic::widget::container::Style {
                            background: Some(cosmic::iced::Background::Color(bg)),
                            border: cosmic::iced::Border {
                                radius: 10.0.into(),
                                ..Default::default()
                            },
                            ..Default::default()
                        }
                    });
                if is_user {
                    row![cosmic::widget::Space::new().width(Length::Fill), bubble].into()
                } else {
                    row![bubble, cosmic::widget::Space::new().width(Length::Fill)].into()
                }
            })
            .collect();

        let msg_list =
            scrollable(column(bubbles).spacing(8).padding([8, 12])).height(Length::Fill);

        let send_btn = if self.waiting {
            button::standard(fl!("sending")).width(Length::Fixed(72.0))
        } else {
            button::standard(fl!("send"))
                .on_press(Message::Send)
                .width(Length::Fixed(72.0))
        };
        let input_row = row![
            text_input(fl!("input-placeholder"), &self.input)
                .on_input(Message::InputChanged)
                .on_submit(|_| Message::Send)
                .width(Length::Fill)
                .size(14),
            send_btn,
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .padding([8, 12]);

        column![session_btns, login_row, Self::divider(), msg_list, input_row]
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    fn system_view(&self) -> Element<'_, Message> {
        let os = self.os_settings.as_ref();
        let body = column![
            text("系统").size(16),
            text(format!(
                "主机: {}",
                os.map(|o| o.hostname.as_str()).unwrap_or("…")
            ))
            .size(12),
            text(format!(
                "时区: {} · {}",
                os.map(|o| o.timezone.as_str()).unwrap_or("…"),
                os.map(|o| o.time_local.as_str()).unwrap_or("")
            ))
            .size(12),
            text(format!(
                "内核: {}",
                os.map(|o| o.kernel.as_str()).unwrap_or("…")
            ))
            .size(12),
            text(format!(
                "SSH: {}",
                os.map(|o| o.ssh_line.as_str()).unwrap_or("…")
            ))
            .size(12),
            text(format!(
                "网络: {}",
                os.map(|o| o.network_line.as_str()).unwrap_or("…")
            ))
            .size(12),
            text(format!(
                "Office: {}",
                os.map(|o| o.office_line.as_str()).unwrap_or("…")
            ))
            .size(12),
            text(format!(
                "门禁: {}",
                os.map(|o| o.policy_line.as_str()).unwrap_or("…")
            ))
            .size(12),
            text_input("hostname", &self.os_hostname_input)
                .on_input(Message::OsHostnameInput)
                .width(Length::Fill)
                .size(13),
            button::standard("保存主机名")
                .on_press(Message::OsSetHostname)
                .width(Length::Fill),
            text_input("Asia/Shanghai", &self.os_tz_input)
                .on_input(Message::OsTzInput)
                .width(Length::Fill)
                .size(13),
            button::standard("保存时区")
                .on_press(Message::OsSetTimezone)
                .width(Length::Fill),
            row![
                button::standard("中文").on_press(Message::OsLocaleZh),
                button::standard("English").on_press(Message::OsLocaleEn),
            ]
            .spacing(6),
            row![
                button::standard("打开终端").on_press(Message::OpenTerminal),
                button::standard("系统设置").on_press(Message::OpenSystemSettings),
            ]
            .spacing(6),
            row![
                button::standard("文件").on_press(Message::OpenFiles),
                button::standard("浏览器").on_press(Message::OpenBrowser),
            ]
            .spacing(6),
            button::standard("应用防火墙（放行 22）")
                .on_press(Message::OsFirewallApply)
                .width(Length::Fill),
            button::standard("刷新摘要")
                .on_press(Message::OsRefresh)
                .width(Length::Fill),
            text(if self.os_settings_busy {
                "执行中…"
            } else {
                "系统写访客可用；Office 仅主账号"
            })
            .size(11),
        ]
        .spacing(6)
        .padding([8, 12]);
        scrollable(body).height(Length::Fill).into()
    }

    fn network_view(&self) -> Element<'_, Message> {
        let mut body = column![
            text("网络").size(16),
            text("有线/网卡列表 · DHCP 或静态 · 应用后生效").size(11),
        ]
        .spacing(6)
        .padding([8, 12]);

        if let Some(n) = &self.network {
            body = body.push(text(format!(
                "状态: {} · DNS {} · 外网 {} · 主 IP {}",
                n.overall,
                if n.dns_ok { "ok" } else { "fail" },
                if n.internet_ok { "ok" } else { "fail" },
                n.primary_ip.as_deref().unwrap_or("—")
            )).size(12));
            if let Some(gw) = &n.gateway {
                body = body.push(text(format!("网关: {gw}")).size(12));
            }
            if !n.dns.is_empty() {
                body = body.push(text(format!("DNS: {}", n.dns.join(", "))).size(12));
            }
            body = body.push(text("网卡").size(13));
            for iface in &n.interfaces {
                let selected = self.selected_iface.as_deref() == Some(iface.name.as_str());
                let label = format!(
                    "{} [{}] {} — {}",
                    if selected { "●" } else { "○" },
                    iface.iface_type,
                    iface.name,
                    if iface.addresses.is_empty() {
                        iface.state.clone()
                    } else {
                        iface.addresses.join(", ")
                    }
                );
                let name = iface.name.clone();
                body = body.push(
                    button::text(label).on_press(Message::SelectIface(name)),
                );
            }
            for r in &n.recommendations {
                body = body.push(text(format!("· {r}")).size(11));
            }
        } else if self.network_busy {
            body = body.push(text("加载网络…").size(13));
        } else {
            body = body.push(text("无网络数据 — 点刷新重试").size(13));
        }

        let mode_row = row![
            if self.net_mode == NetMode::Dhcp {
                button::suggested("DHCP").on_press(Message::NetModeDhcp)
            } else {
                button::standard("DHCP").on_press(Message::NetModeDhcp)
            },
            if self.net_mode == NetMode::Static {
                button::suggested("静态").on_press(Message::NetModeStatic)
            } else {
                button::standard("静态").on_press(Message::NetModeStatic)
            },
        ]
        .spacing(6);
        body = body.push(mode_row);

        if self.net_mode == NetMode::Static {
            body = body.push(text("IP 地址").size(12));
            body = body.push(
                text_input("192.0.2.10", &self.net_ip)
                    .on_input(Message::NetIpChanged)
                    .width(Length::Fill),
            );
            body = body.push(text("前缀长度（如 24）").size(12));
            body = body.push(
                text_input("24", &self.net_prefix)
                    .on_input(Message::NetPrefixChanged)
                    .width(Length::Fill),
            );
            body = body.push(text("网关").size(12));
            body = body.push(
                text_input("192.168.1.1", &self.net_gateway)
                    .on_input(Message::NetGatewayChanged)
                    .width(Length::Fill),
            );
            body = body.push(text("DNS（逗号分隔）").size(12));
            body = body.push(
                text_input("1.1.1.1,8.8.8.8", &self.net_dns)
                    .on_input(Message::NetDnsChanged)
                    .width(Length::Fill),
            );
            body = body.push(
                text("⚠ 静态配错可能导致失联；恢复：Ctrl+Alt+F3 登录后 nmcli/dhclient")
                    .size(11),
            );
        }

        body = body.push(
            row![
                if self.network_busy {
                    button::standard("应用中…").width(Length::Fill)
                } else {
                    button::suggested("应用网络配置")
                        .on_press(Message::ApplyNetwork)
                        .width(Length::Fill)
                },
                button::standard("刷新").on_press(Message::NetworkRefresh),
            ]
            .spacing(6),
        );
        body = body.push(
            button::standard("打开系统设置网络")
                .on_press(Message::OpenSystemSettings)
                .width(Length::Fill),
        );

        scrollable(body).height(Length::Fill).into()
    }

    fn ssh_view(&self) -> Element<'_, Message> {
        let mut body = column![
            text("SSH 远程").size(16),
            text("产品默认：agentx / agentx · root / agentx · 端口 22").size(11),
        ]
        .spacing(6)
        .padding([8, 12]);

        if let Some(s) = &self.ssh {
            let status = if s.active { "运行中" } else { "未运行" };
            let en = match s.enabled {
                Some(true) => "已 enable",
                Some(false) => "disabled",
                None => "—",
            };
            body = body.push(text(format!("服务: {} · {status} · {en}", s.unit)).size(13));
            body = body.push(text(s.listen_hint.clone()).size(12));
            body = body.push(text(format!(
                "本机 IP: {}",
                s.primary_ip.as_deref().unwrap_or("（无地址 — 先配网络）")
            )).size(13));
            if !s.addresses.is_empty() {
                body = body.push(text(format!("全部: {}", s.addresses.join(", "))).size(11));
            }
            body = body.push(text(format!("端口: {}", s.port)).size(12));
            body = body.push(text(format!(
                "账号: {} / {} · root / {}",
                s.username, s.password_hint, s.root_password_hint
            )).size(12));
            body = body.push(text(format!("连接: {}", s.connect_command)).size(13));
            for n in &s.notes {
                body = body.push(text(format!("· {n}")).size(11));
            }
        } else if self.ssh_busy {
            body = body.push(text("加载 SSH…").size(13));
        } else {
            body = body.push(text("无 SSH 数据 — 点刷新").size(13));
        }

        body = body.push(
            row![
                if self.ssh_busy {
                    button::standard("…").width(Length::Fill)
                } else {
                    button::suggested("启用 SSH")
                        .on_press(Message::SshEnable)
                        .width(Length::Fill)
                },
                button::standard("重启").on_press(Message::SshRestart),
            ]
            .spacing(6),
        );
        body = body.push(
            row![
                button::standard("复制连接命令").on_press(Message::SshCopyCommand),
                button::standard("刷新").on_press(Message::SshRefresh),
            ]
            .spacing(6),
        );
        body = body.push(
            button::standard("打开终端（passwd 改密）")
                .on_press(Message::OpenTerminal)
                .width(Length::Fill),
        );

        scrollable(body).height(Length::Fill).into()
    }

    fn llm_view(&self) -> Element<'_, Message> {
        let mut protocol_row = row![].spacing(6);
        for (i, label) in PROTOCOL_LABELS.iter().enumerate() {
            let btn = if i == self.llm_protocol_idx {
                button::suggested(*label).on_press(Message::LlmProtocolSelected(i))
            } else {
                button::standard(*label).on_press(Message::LlmProtocolSelected(i))
            };
            protocol_row = protocol_row.push(btn);
        }
        let api_key_placeholder = if self.llm_has_key {
            fl!("api-key-placeholder-set")
        } else {
            fl!("api-key-placeholder-unset")
        };
        let save_btn = if self.llm_saving {
            button::suggested(fl!("saving")).width(Length::Fixed(120.0))
        } else {
            button::suggested(fl!("save"))
                .on_press(Message::SaveLlm)
                .width(Length::Fixed(120.0))
        };
        let mut form = column![
            text("LLM 模型配置").size(16),
            text(fl!("field-protocol")).size(13),
            protocol_row,
            text(fl!("field-base-url")).size(13),
            text_input("https://api.example.com/v1", &self.llm_base_url)
                .on_input(Message::LlmBaseUrlChanged)
                .width(Length::Fill)
                .size(14),
            text(fl!("field-model")).size(13),
            text_input("model-id", &self.llm_model)
                .on_input(Message::LlmModelChanged)
                .width(Length::Fill)
                .size(14),
            text(fl!("field-api-key")).size(13),
            text_input(api_key_placeholder, &self.llm_api_key)
                .on_input(Message::LlmApiKeyChanged)
                .password()
                .width(Length::Fill)
                .size(14),
            save_btn,
        ]
        .spacing(8)
        .padding([8, 12]);
        if let Some(fb) = &self.llm_feedback {
            form = form.push(text(fb.clone()).size(12));
        }
        scrollable(form).height(Length::Fill).into()
    }

    fn capacity_view(&self) -> Element<'_, Message> {
        let header = row![
            button::text("← 对话").on_press(Message::SwitchTab(View::Chat)),
            text("产能 / 订阅").size(16).width(Length::Fill),
        ]
        .spacing(6)
        .align_y(Alignment::Center)
        .padding([10, 12]);

        let body: Element<'_, Message> = if self.capacity_loading {
            column![text("加载中…").size(14)]
                .spacing(8)
                .padding([8, 12])
                .into()
        } else {
            match &self.capacity {
                None => column![
                    text("无法连接到 agentx-api，请确认服务已启动。").size(13),
                    button::standard("刷新").on_press(Message::OpenCapacity),
                ]
                .spacing(8)
                .padding([8, 12])
                .into(),
                Some(info) => {
                    let sub_label = if info.subscription_active {
                        "✓ 订阅有效"
                    } else {
                        "订阅未激活"
                    };
                    let reason_label = match info.reason.as_str() {
                        "no_credential" => "尚未登录 / 无凭据".to_string(),
                        "upstream_error" => "暂时无法连接服务（稍后重试）".to_string(),
                        "partial_upstream_error" => "部分数据暂不可用".to_string(),
                        _ => String::new(),
                    };
                    let debited = info.period_debited_micros as f64 / 1_000_000.0;
                    let mut body_col = column![
                        text(sub_label).size(14),
                        text(format!("余额：{:.2} 元", info.balance)).size(14),
                        text(format!("本月已用：{:.2} 元", debited)).size(14),
                    ]
                    .spacing(8)
                    .padding([8, 12]);
                    if !reason_label.is_empty() {
                        body_col = body_col.push(text(reason_label).size(13));
                    }
                    body_col = body_col.push(
                        row![
                            button::standard("刷新").on_press(Message::OpenCapacity),
                            button::standard("返回对话").on_press(Message::SwitchTab(View::Chat)),
                        ]
                        .spacing(8),
                    );
                    body_col.into()
                }
            }
        };
        column![header, Self::divider(), scrollable(body).height(Length::Fill)]
            .height(Length::Fill)
            .into()
    }
}

fn push_subscription() -> impl futures::Stream<Item = Message> {
    push_stream(Message::PushReceived)
}
