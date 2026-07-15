// ─── AgentX COSMIC Panel Applet ─────────────────────────────────────────────
//
// COSMIC 桌面 agent 灵魂层。点 panel bar 按钮 → 弹出对话侧栏 popup。
//   · 对话：发送 → POST /api/v1/ax/chat → 显示 agent 回复
//   · 设置：popup 内 LLM 配置表单 → POST /api/v1/ax/llm-config（写 llm.json + reload）
//   · 主动推送：SSE 订阅 /api/v1/ax/push，daemon 主动消息实时进 popup
//   · i18n：Fluent 中英可切（lang 按钮）
// agentx-api 未启动时显示连接失败提示，不崩溃。

use cosmic_applet_agentx::chat_core::{
    CapacityInfo, ChatMessage, HumanSessionInfo, OsSettingsInfo, PROTOCOL_IDS, PROTOCOL_LABELS,
    build_history, fetch_capacity, fetch_human_session, fetch_llm_config, fetch_os_settings,
    main_login, office_refresh, push_stream, save_llm_config, send_chat, session_renew,
    settings_apply_dhcp, settings_firewall_apply, settings_set_hostname, settings_set_locale_lang,
    settings_set_timezone, settings_ssh_enable, switch_guest,
};
use cosmic_applet_agentx::{fl, i18n};
use cosmic::{
    Action, Element, Task,
    app::Core,
    applet::cosmic_panel_config::PanelAnchor,
    iced::{
        Alignment, Length, Subscription,
        platform_specific::shell::wayland::commands::popup::{destroy_popup, get_popup},
        window,
    },
    widget::{Id, autosize, button, column, container, row, scrollable, space, text, text_input},
};
use std::sync::LazyLock;

/// autosize 容器 ID（cosmic applet 标准范式：让 panel 按钮按内容自适应排版）。
static AUTOSIZE_MAIN_ID: LazyLock<Id> = LazyLock::new(|| Id::new("agentx-autosize-main"));

const APP_ID: &str = "net.agentnet.CosmicAppletAgentX";
/// popup 宽度（像素）
const POPUP_WIDTH: f32 = 360.0;
/// popup 高度（像素）
const POPUP_HEIGHT: f32 = 520.0;

fn main() -> cosmic::iced::Result {
    tracing_subscriber::fmt::init();
    i18n::init();
    cosmic::applet::run::<AgentXApplet>(())
}

// ─── popup 视图 ──────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum View {
    Chat,
    Settings,
    Capacity,
}

// ─── 应用状态 ─────────────────────────────────────────────────────────────────

struct AgentXApplet {
    core: Core,
    popup: Option<window::Id>,
    view: View,
    messages: Vec<ChatMessage>,
    input: String,
    /// true = 正在等 agent 回复（禁止重复发送）
    waiting: bool,

    // ── LLM 设置表单 ──
    llm_protocol_idx: usize,
    llm_base_url: String,
    llm_model: String,
    /// api_key 输入框（留空 = 保持现值不变）。
    llm_api_key: String,
    /// 服务端是否已存 api_key（控制 placeholder 文案）。
    llm_has_key: bool,
    llm_saving: bool,
    /// 保存反馈（一行提示，None = 无）。
    llm_feedback: Option<String>,

    // ── 产能视图 ──
    capacity: Option<CapacityInfo>,
    capacity_loading: bool,
    /// 主/访客会话
    human_session: Option<HumanSessionInfo>,
    /// 主账号登录表单（访客可见）
    login_email: String,
    login_password: String,
    login_busy: bool,
    login_feedback: Option<String>,
    /// 系统设置摘要（设置页）
    os_settings: Option<OsSettingsInfo>,
    os_hostname_input: String,
    os_tz_input: String,
    os_settings_feedback: Option<String>,
    os_settings_busy: bool,
}

// ─── 消息类型 ─────────────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
enum Message {
    TogglePopup,
    CloseRequested(window::Id),
    InputChanged(String),
    Send,
    /// agentx-api 返回回复文字（Ok）或错误描述（Err）
    AgentReply(Result<String, String>),
    /// daemon 经 SSE 主动推来的消息
    PushReceived(String),
    // ── 视图切换 ──
    OpenSettings,
    CloseSettings,
    OpenCapacity,
    CapacityLoaded(Option<CapacityInfo>),
    ToggleLanguage,
    // ── LLM 设置表单 ──
    LlmProtocolSelected(usize),
    LlmBaseUrlChanged(String),
    LlmModelChanged(String),
    LlmApiKeyChanged(String),
    /// 打开设置时拉取当前配置（protocol_idx, base_url, model, has_key）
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
    /// 方案③：深链打开预装 IM（分身场），不在壳内建消息库
    OpenIm,
    AuthActionDone(Result<HumanSessionInfo, String>),
    OsSettingsLoaded(Option<OsSettingsInfo>),
    OsHostnameInput(String),
    OsTzInput(String),
    OsRefresh,
    OsSetHostname,
    OsSetTimezone,
    OsSshEnable,
    OsApplyDhcp,
    OsFirewallApply,
    OsLocaleZh,
    OsLocaleEn,
    OsActionDone(Result<String, String>),
}

// ─── Application impl ────────────────────────────────────────────────────────

impl cosmic::Application for AgentXApplet {
    type Executor = cosmic::executor::Default;
    type Flags = ();
    type Message = Message;
    const APP_ID: &'static str = APP_ID;

    fn core(&self) -> &Core { &self.core }
    fn core_mut(&mut self) -> &mut Core { &mut self.core }

    fn init(core: Core, _flags: ()) -> (Self, Task<Action<Message>>) {
        let app = Self {
            core,
            popup: None,
            view: View::Chat,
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
            os_settings_feedback: None,
            os_settings_busy: false,
        };
        let load_sess = Task::perform(fetch_human_session(), |s| {
            Action::App(Message::SessionLoaded(s))
        });
        (app, load_sess)
    }

    // Panel bar 按钮（COSMIC applet 标准范式·对标 cosmic-applet-time）：
    //   · 用 self.core.applet.text(...) 渲染「⬡ AgentX」——文字按 panel 高度正确排版，永不被裁切。
    //   · 纯文字 glyph，不依赖系统 icon theme（根除「空心圆占位图标」：无主题时 symbolic icon 渲不出）。
    //   · button::custom + theme::Button::AppletIcon = COSMIC 原生扁平 applet 风（无突兀胶囊背景）。
    //   · 内嵌一个按 panel 高度撑满的竖向 Space，确保按钮撑开到 panel 高度、文字垂直居中不挤压。
    //   · autosize 让按钮按内容自适应宽度，和旁边系统 applet 排版一致。
    fn view(&self) -> Element<'_, Message> {
        let horizontal = matches!(
            self.core.applet.anchor,
            PanelAnchor::Top | PanelAnchor::Bottom
        );

        // 🔴 D1.5 真机实测：⬡/◐ glyph 不在面板字体里→渲成豆腐块「○」。
        // label(status-idle/thinking)本身已含「AgentX 待命/思考中」自足·去掉 glyph 零字体依赖。
        let label = if self.waiting {
            fl!("status-thinking")
        } else {
            fl!("status-idle")
        };

        // applet.text 渲染的标签 + 撑满 panel 高度的竖向 Space（保证按钮不矮于 panel）。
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

    // popup 窗口：对话面板 / 设置面板 / 产能面板
    fn view_window(&self, _id: window::Id) -> Element<'_, Message> {
        let content = match self.view {
            View::Chat => self.chat_view(),
            View::Settings => self.settings_view(),
            View::Capacity => self.capacity_view(),
        };
        container(content)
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
                    let new_id = window::Id::unique();
                    self.popup = Some(new_id);
                    let popup_settings = self.core.applet.get_popup_settings(
                        self.core.main_window_id().unwrap(),
                        new_id,
                        Some((POPUP_WIDTH as u32, POPUP_HEIGHT as u32)),
                        None,
                        None,
                    );
                    get_popup(popup_settings)
                }
            }

            Message::CloseRequested(id) => {
                if self.popup == Some(id) {
                    self.popup = None;
                }
                Task::none()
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

                // 构造历史（最近 20 条·不含刚加的这条；Greeting 不进历史）
                let history = build_history(&self.messages, 1);

                Task::perform(
                    send_chat(text, history),
                    |r| Action::App(Message::AgentReply(r)),
                )
            }

            Message::AgentReply(result) => {
                self.waiting = false;
                let reply_text = match result {
                    Ok(reply) => reply,
                    Err(e) => fl!("connect-failed", error = e),
                };
                self.messages.push(ChatMessage::agent(reply_text));
                Task::none()
            }

            Message::PushReceived(text) => {
                // daemon 主动消息：作为 agent 气泡入列。
                if !text.trim().is_empty() {
                    self.messages.push(ChatMessage::agent(text));
                }
                Task::none()
            }

            // ── 视图切换 ──
            Message::OpenSettings => {
                self.view = View::Settings;
                self.llm_feedback = None;
                self.os_settings_feedback = None;
                Task::batch([
                    Task::perform(fetch_llm_config(), |r| {
                        Action::App(Message::LlmConfigLoaded(r))
                    }),
                    Task::perform(fetch_os_settings(), |r| {
                        Action::App(Message::OsSettingsLoaded(r))
                    }),
                ])
            }
            Message::CloseSettings => {
                self.view = View::Chat;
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
                let next = if i18n::current_language() == "zh" { "en" } else { "zh-CN" };
                i18n::set_language(next);
                Task::none()
            }

            // ── LLM 设置表单 ──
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
                // D5: deep-link only into preinstalled IM (`agentnet-im://`); no shell message store.
                let url = cosmic_applet_agentx::deep_link::avatar_field_url(None);
                match cosmic_applet_agentx::deep_link::open_im_deep_link(&url) {
                    Ok(_) => {
                        self.login_feedback = Some(format!("打开 IM: {url}"));
                    }
                    Err(e) => {
                        self.login_feedback = Some(format!("打开 IM 失败: {e}"));
                    }
                }
                Task::none()
            }
            Message::AuthActionDone(result) => {
                self.login_busy = false;
                match result {
                    Ok(info) => {
                        self.human_session = Some(info);
                        self.login_password.clear();
                        self.login_feedback = Some("会话已更新".into());
                    }
                    Err(e) => {
                        self.login_feedback = Some(e);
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
                    self.os_settings_feedback = Some("主机名不能为空".into());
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
                    self.os_settings_feedback = Some("时区不能为空".into());
                    return Task::none();
                }
                self.os_settings_busy = true;
                Task::perform(settings_set_timezone(tz), |r| {
                    Action::App(Message::OsActionDone(r.map(|_| "时区已设置".into())))
                })
            }
            Message::OsSshEnable => {
                if self.os_settings_busy {
                    return Task::none();
                }
                self.os_settings_busy = true;
                Task::perform(settings_ssh_enable(), |r| {
                    Action::App(Message::OsActionDone(r.map(|_| "SSH 已启用".into())))
                })
            }
            Message::OsApplyDhcp => {
                if self.os_settings_busy {
                    return Task::none();
                }
                self.os_settings_busy = true;
                Task::perform(settings_apply_dhcp(), |r| {
                    Action::App(Message::OsActionDone(r.map(|_| "DHCP 已应用".into())))
                })
            }
            Message::OsFirewallApply => {
                if self.os_settings_busy {
                    return Task::none();
                }
                self.os_settings_busy = true;
                Task::perform(settings_firewall_apply(), |r| {
                    Action::App(Message::OsActionDone(r.map(|_| "防火墙已应用".into())))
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
                        self.os_settings_feedback = Some(msg);
                        Task::perform(fetch_os_settings(), |r| {
                            Action::App(Message::OsSettingsLoaded(r))
                        })
                    }
                    Err(e) => {
                        self.os_settings_feedback = Some(e);
                        Task::none()
                    }
                }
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
                    }
                    Err(e) => {
                        self.llm_feedback = Some(fl!("save-failed", error = e));
                    }
                }
                Task::none()
            }
        }
    }

    // SSE 订阅 daemon 主动推送（断线自动重连）。
    fn subscription(&self) -> Subscription<Message> {
        Subscription::run(push_subscription)
    }

    fn on_close_requested(&self, id: window::Id) -> Option<Message> {
        Some(Message::CloseRequested(id))
    }
}

// ─── 视图构造 ────────────────────────────────────────────────────────────────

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
            Some(_) => "访客 · 可配系统".to_string(),
            None => "…".to_string(),
        };
        // 主账号登录条（访客/未登录时展示）
        let is_main = self
            .human_session
            .as_ref()
            .map(|s| s.role == "main")
            .unwrap_or(false);
        // 访客不展示 IM 入口（方案③ · D5）；主账号深链打开预装 IM
        let session_bar = if is_main {
            row![
                text(session_label).size(11).width(Length::Fill),
                button::text("IM").on_press(Message::OpenIm),
                button::text("刷新").on_press(Message::RefreshSession),
                button::text("续期").on_press(Message::DoSessionRenew),
                button::text("访客").on_press(Message::DoGuest),
                button::text("Office").on_press(Message::DoOfficeRefresh),
            ]
            .spacing(3)
            .align_y(Alignment::Center)
            .padding([4, 6])
        } else {
            row![
                text(session_label).size(11).width(Length::Fill),
                button::text("刷新").on_press(Message::RefreshSession),
                button::text("续期").on_press(Message::DoSessionRenew),
                button::text("访客").on_press(Message::DoGuest),
                button::text("Office").on_press(Message::DoOfficeRefresh),
            ]
            .spacing(3)
            .align_y(Alignment::Center)
            .padding([4, 6])
        };
        let login_row: Element<'_, Message> = if is_main {
            column![].into()
        } else {
            column![
                text_input("邮箱", &self.login_email)
                    .on_input(Message::LoginEmailChanged)
                    .padding(6),
                text_input("密码", &self.login_password)
                    .on_input(Message::LoginPasswordChanged)
                    .password()
                    .padding(6),
                row![
                    if self.login_busy {
                        button::standard("登录中…").width(Length::Fill)
                    } else {
                        button::standard("主账号登录")
                            .on_press(Message::DoMainLogin)
                            .width(Length::Fill)
                    },
                ]
                .spacing(4),
                text(
                    self.login_feedback
                        .as_deref()
                        .unwrap_or("网站账号经 IM account-login")
                )
                .size(11),
            ]
            .spacing(4)
            .padding([4, 8])
            .into()
        };

        // ── 标题栏：标题 + 语言切换 + 产能 + 设置 ──
        let header = row![
            text(fl!("popup-title")).size(16).width(Length::Fill),
            button::text(fl!("lang-switch")).on_press(Message::ToggleLanguage),
            button::text("产能").on_press(Message::OpenCapacity),
            button::text(fl!("settings")).on_press(Message::OpenSettings),
        ]
        .spacing(6)
        .align_y(Alignment::Center)
        .padding([10, 12]);

        // ── 消息气泡列表 ──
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
                            cosmic.accent_color()
                        } else {
                            cosmic.bg_component_color()
                        };
                        cosmic::widget::container::Style {
                            background: Some(cosmic::iced::Background::Color(bg.into())),
                            border: cosmic::iced::Border {
                                radius: 10.0.into(),
                                ..Default::default()
                            },
                            ..Default::default()
                        }
                    });

                if is_user {
                    row![cosmic::widget::Space::new().width(Length::Fill), bubble]
                        .spacing(0)
                        .into()
                } else {
                    row![bubble, cosmic::widget::Space::new().width(Length::Fill)]
                        .spacing(0)
                        .into()
                }
            })
            .collect();

        let msg_list =
            scrollable(column(bubbles).spacing(8).padding([8, 12])).height(Length::Fill);

        // ── 底部输入区 ──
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

        column![
            session_bar,
            login_row,
            Self::divider(),
            header,
            Self::divider(),
            msg_list,
            input_row
        ]
        .width(Length::Fixed(POPUP_WIDTH))
        .height(Length::Fixed(POPUP_HEIGHT))
        .into()
    }

    fn settings_view(&self) -> Element<'_, Message> {
        // ── 标题栏：返回 + 标题 ──
        let header = row![
            button::text(fl!("back")).on_press(Message::CloseSettings),
            text(fl!("settings-title")).size(16).width(Length::Fill),
            button::text("刷新OS").on_press(Message::OsRefresh),
        ]
        .spacing(6)
        .align_y(Alignment::Center)
        .padding([10, 12]);

        // ── 系统设置（访客可改网络/主机名/时区/SSH）──
        let os = self.os_settings.as_ref();
        let os_summary = column![
            text("系统（访客可配）").size(14),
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
            row![
                button::standard("设主机名").on_press(Message::OsSetHostname),
            ]
            .spacing(4),
            text_input("Asia/Shanghai", &self.os_tz_input)
                .on_input(Message::OsTzInput)
                .width(Length::Fill)
                .size(13),
            row![
                button::standard("设时区").on_press(Message::OsSetTimezone),
                button::standard("DHCP").on_press(Message::OsApplyDhcp),
            ]
            .spacing(4),
            row![
                button::standard("启用SSH").on_press(Message::OsSshEnable),
                button::standard("防火墙").on_press(Message::OsFirewallApply),
                button::standard("Office刷新").on_press(Message::DoOfficeRefresh),
            ]
            .spacing(4),
            row![
                button::standard("中文").on_press(Message::OsLocaleZh),
                button::standard("English").on_press(Message::OsLocaleEn),
            ]
            .spacing(4),
            text(
                self.os_settings_feedback
                    .as_deref()
                    .unwrap_or(if self.os_settings_busy {
                        "执行中…"
                    } else {
                        "系统写访客可用；Office 仅主账号"
                    })
            )
            .size(11),
            Self::divider(),
            text("LLM").size(14),
        ]
        .spacing(6)
        .padding([8, 12]);

        // ── 协议选择（3 个互斥按钮）──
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
            os_summary,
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
        .padding([0, 0]);

        if let Some(fb) = &self.llm_feedback {
            form = form.push(text(fb.clone()).size(12));
        }

        column![header, Self::divider(), scrollable(form).height(Length::Fill)]
            .width(Length::Fixed(POPUP_WIDTH))
            .height(Length::Fixed(POPUP_HEIGHT))
            .into()
    }

    fn capacity_view(&self) -> Element<'_, Message> {
        // ── 标题栏：返回 + 标题 ──
        let header = row![
            button::text("← 返回对话").on_press(Message::CloseSettings),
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
                    // 订阅状态文案
                    let sub_label = if info.subscription_active {
                        "✓ 订阅有效"
                    } else {
                        "订阅未激活"
                    };

                    // reason 降级态友好文案
                    let reason_label = match info.reason.as_str() {
                        "no_credential" => "尚未登录 / 无凭据".to_string(),
                        "upstream_error" => "暂时无法连接服务（稍后重试）".to_string(),
                        "partial_upstream_error" => "部分数据暂不可用".to_string(),
                        _ => String::new(), // "ok" 或其他：不额外显示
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
                            button::standard("返回对话").on_press(Message::CloseSettings),
                        ]
                        .spacing(8),
                    );

                    body_col.into()
                }
            }
        };

        column![header, Self::divider(), scrollable(body).height(Length::Fill)]
            .width(Length::Fixed(POPUP_WIDTH))
            .height(Length::Fixed(POPUP_HEIGHT))
            .into()
    }
}

// ─── SSE：daemon 主动推送订阅（薄包装 chat_core::push_stream）──────────────────

/// 长生命周期订阅：连 /api/v1/ax/push（SSE），每条 `data:` 行 → PushReceived。
/// 实现复用 chat_core，applet 与 sidebar 共享同一套 SSE 重连逻辑。
fn push_subscription() -> impl futures::Stream<Item = Message> {
    push_stream(Message::PushReceived)
}
