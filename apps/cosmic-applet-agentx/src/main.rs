// ─── AgentX COSMIC Panel Applet ─────────────────────────────────────────────
//
// COSMIC 桌面 agent 灵魂层。点 panel bar 按钮 → 弹出对话侧栏 popup。
//   · 对话：发送 → POST /api/v1/ax/chat → 显示 agent 回复
//   · 设置：popup 内 LLM 配置表单 → POST /api/v1/ax/llm-config（写 llm.json + reload）
//   · 主动推送：SSE 订阅 /api/v1/ax/push，daemon 主动消息实时进 popup
//   · i18n：Fluent 中英可切（lang 按钮）
// agentx-api 未启动时显示连接失败提示，不崩溃。

mod i18n;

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
use futures::{SinkExt, StreamExt};
use std::sync::LazyLock;

/// autosize 容器 ID（cosmic applet 标准范式：让 panel 按钮按内容自适应排版）。
static AUTOSIZE_MAIN_ID: LazyLock<Id> = LazyLock::new(|| Id::new("agentx-autosize-main"));

const APP_ID: &str = "net.agentnet.CosmicAppletAgentX";
const API_BASE: &str = "http://127.0.0.1:18086";
/// popup 宽度（像素）
const POPUP_WIDTH: f32 = 360.0;
/// popup 高度（像素）
const POPUP_HEIGHT: f32 = 520.0;

/// 协议下拉项（idx → API 协议串）。技术 ID 不翻译。
const PROTOCOL_LABELS: [&str; 3] = ["OpenAI Chat", "OpenAI Responses", "Anthropic"];
const PROTOCOL_IDS: [&str; 3] = ["openai_chat", "openai_responses", "anthropic"];

fn main() -> cosmic::iced::Result {
    tracing_subscriber::fmt::init();
    i18n::init();
    cosmic::applet::run::<AgentXApplet>(())
}

// ─── 消息条目 ─────────────────────────────────────────────────────────────────

/// 气泡内容：Greeting 随语言翻译；Text 是真实对话原文不翻译。
#[derive(Debug, Clone)]
enum ChatBody {
    Greeting,
    Text(String),
}

#[derive(Debug, Clone)]
struct ChatMessage {
    is_user: bool,
    body: ChatBody,
}

impl ChatMessage {
    fn user(text: String) -> Self {
        Self { is_user: true, body: ChatBody::Text(text) }
    }
    fn agent(text: String) -> Self {
        Self { is_user: false, body: ChatBody::Text(text) }
    }
    /// 渲染文字（Greeting 经 i18n，Text 原文）。
    fn render_text(&self) -> String {
        match &self.body {
            ChatBody::Greeting => crate::fl!("greeting"),
            ChatBody::Text(s) => s.clone(),
        }
    }
}

// ─── 产能数据结构 ────────────────────────────────────────────────────────────

// 手动 serde_json::Value 解析（镜像 fetch_llm_config·applet 无 serde derive 依赖·缺字段给默认）。
#[derive(Debug, Clone)]
struct CapacityInfo {
    subscription_active: bool,
    balance: f64,
    period_debited_micros: i64,
    reason: String,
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
            messages: vec![ChatMessage { is_user: false, body: ChatBody::Greeting }],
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
        };
        (app, Task::none())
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

        // 状态提示用「●」前缀区分 idle/thinking（纯字符·不依赖 icon theme）。
        let glyph = if self.waiting { "◐" } else { "⬡" };
        let label = if self.waiting {
            crate::fl!("status-thinking")
        } else {
            crate::fl!("status-idle")
        };

        // applet.text 渲染的标签 + 撑满 panel 高度的竖向 Space（保证按钮不矮于 panel）。
        let panel_height = (self.core.applet.suggested_size(true).1
            + 2 * self.core.applet.suggested_padding(true).1) as f32;

        let content = row![
            self.core.applet.text(format!("{glyph} {label}")),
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
                let history: Vec<(bool, String)> = self
                    .messages
                    .iter()
                    .rev()
                    .skip(1)
                    .filter(|m| matches!(m.body, ChatBody::Text(_)))
                    .take(20)
                    .map(|m| (m.is_user, m.render_text()))
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect();

                Task::perform(
                    send_chat(text, history),
                    |r| Action::App(Message::AgentReply(r)),
                )
            }

            Message::AgentReply(result) => {
                self.waiting = false;
                let reply_text = match result {
                    Ok(reply) => reply,
                    Err(e) => crate::fl!("connect-failed", error = e),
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
                // 拉当前配置预填表单。
                Task::perform(fetch_llm_config(), |r| {
                    Action::App(Message::LlmConfigLoaded(r))
                })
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
                        Some(crate::fl!("save-failed", error = "base_url / model".to_string()));
                    return Task::none();
                }
                self.llm_saving = true;
                self.llm_feedback = Some(crate::fl!("saving"));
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
                        self.llm_feedback = Some(crate::fl!("saved"));
                    }
                    Err(e) => {
                        self.llm_feedback = Some(crate::fl!("save-failed", error = e));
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
        // ── 标题栏：标题 + 语言切换 + 产能 + 设置 ──
        let header = row![
            text(crate::fl!("popup-title")).size(16).width(Length::Fill),
            button::text(crate::fl!("lang-switch")).on_press(Message::ToggleLanguage),
            button::text("产能").on_press(Message::OpenCapacity),
            button::text(crate::fl!("settings")).on_press(Message::OpenSettings),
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
            button::standard(crate::fl!("sending")).width(Length::Fixed(72.0))
        } else {
            button::standard(crate::fl!("send"))
                .on_press(Message::Send)
                .width(Length::Fixed(72.0))
        };

        let input_row = row![
            text_input(crate::fl!("input-placeholder"), &self.input)
                .on_input(Message::InputChanged)
                .on_submit(|_| Message::Send)
                .width(Length::Fill)
                .size(14),
            send_btn,
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .padding([8, 12]);

        column![header, Self::divider(), msg_list, input_row]
            .width(Length::Fixed(POPUP_WIDTH))
            .height(Length::Fixed(POPUP_HEIGHT))
            .into()
    }

    fn settings_view(&self) -> Element<'_, Message> {
        // ── 标题栏：返回 + 标题 ──
        let header = row![
            button::text(crate::fl!("back")).on_press(Message::CloseSettings),
            text(crate::fl!("settings-title")).size(16).width(Length::Fill),
        ]
        .spacing(6)
        .align_y(Alignment::Center)
        .padding([10, 12]);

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
            crate::fl!("api-key-placeholder-set")
        } else {
            crate::fl!("api-key-placeholder-unset")
        };

        let save_btn = if self.llm_saving {
            button::suggested(crate::fl!("saving")).width(Length::Fixed(120.0))
        } else {
            button::suggested(crate::fl!("save"))
                .on_press(Message::SaveLlm)
                .width(Length::Fixed(120.0))
        };

        let mut form = column![
            text(crate::fl!("field-protocol")).size(13),
            protocol_row,
            text(crate::fl!("field-base-url")).size(13),
            text_input("https://api.example.com/v1", &self.llm_base_url)
                .on_input(Message::LlmBaseUrlChanged)
                .width(Length::Fill)
                .size(14),
            text(crate::fl!("field-model")).size(13),
            text_input("model-id", &self.llm_model)
                .on_input(Message::LlmModelChanged)
                .width(Length::Fill)
                .size(14),
            text(crate::fl!("field-api-key")).size(13),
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

// ─── HTTP：对话 ───────────────────────────────────────────────────────────────

async fn send_chat(message: String, history: Vec<(bool, String)>) -> Result<String, String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(60))
        .build()
        .map_err(|e| e.to_string())?;

    let body = serde_json::json!({ "message": message, "history": history });

    let resp = client
        .post(format!("{API_BASE}/api/v1/ax/chat"))
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("agentx-api 未响应（{e}）"))?;

    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        return Err(format!("HTTP {status}: {body}"));
    }

    let json: serde_json::Value = resp.json().await.map_err(|e| e.to_string())?;
    json["reply"]
        .as_str()
        .map(|s| s.to_string())
        .ok_or_else(|| "响应格式异常：缺少 reply 字段".to_string())
}

// ─── HTTP：LLM 配置 ───────────────────────────────────────────────────────────

/// 拉当前 LLM 配置 → (protocol_idx, base_url, model, has_key)。失败返 None。
async fn fetch_llm_config() -> Option<(usize, String, String, bool)> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .ok()?;
    let resp = client
        .get(format!("{API_BASE}/api/v1/ax/llm-config"))
        .send()
        .await
        .ok()?;
    let json: serde_json::Value = resp.json().await.ok()?;
    let protocol = json["protocol"].as_str().unwrap_or("openai_chat");
    let idx = PROTOCOL_IDS.iter().position(|p| *p == protocol).unwrap_or(0);
    let base_url = json["base_url"].as_str().unwrap_or("").to_string();
    let model = json["model"].as_str().unwrap_or("").to_string();
    let has_key = json["has_api_key"].as_bool().unwrap_or(false);
    Some((idx, base_url, model, has_key))
}

/// 拉产能数据 → CapacityInfo。失败返 None（镜像 fetch_llm_config 范式）。
async fn fetch_capacity() -> Option<CapacityInfo> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .ok()?;
    let resp = client
        .get(format!("{API_BASE}/api/v1/ax/capacity"))
        .send()
        .await
        .ok()?;
    let json: serde_json::Value = resp.json().await.ok()?;
    Some(CapacityInfo {
        subscription_active: json["subscription_active"].as_bool().unwrap_or(false),
        balance: json["balance"].as_f64().unwrap_or(0.0),
        period_debited_micros: json["period_debited_micros"].as_i64().unwrap_or(0),
        reason: json["reason"].as_str().unwrap_or("").to_string(),
    })
}

async fn save_llm_config(
    protocol: String,
    base_url: String,
    model: String,
    api_key: String,
) -> Result<(), String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|e| e.to_string())?;
    let body = serde_json::json!({
        "protocol": protocol,
        "base_url": base_url,
        "model": model,
        "api_key": api_key,
    });
    let resp = client
        .post(format!("{API_BASE}/api/v1/ax/llm-config"))
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("agentx-api 未响应（{e}）"))?;
    if resp.status().is_success() {
        Ok(())
    } else {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        Err(format!("HTTP {status}: {body}"))
    }
}

// ─── SSE：daemon 主动推送订阅 ─────────────────────────────────────────────────

/// 长生命周期订阅：连 /api/v1/ax/push（SSE），每条 `data:` 行 → PushReceived。
/// 连接断开后退避 3s 自动重连。
fn push_subscription() -> impl futures::Stream<Item = Message> {
    cosmic::iced::stream::channel(64, |mut output| async move {
        loop {
            let _ = stream_push_events(&mut output).await;
            tokio::time::sleep(std::time::Duration::from_secs(3)).await;
        }
    })
}

async fn stream_push_events(
    output: &mut futures::channel::mpsc::Sender<Message>,
) -> Result<(), String> {
    let client = reqwest::Client::new();
    let resp = client
        .get(format!("{API_BASE}/api/v1/ax/push"))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let mut stream = resp.bytes_stream();
    let mut buf = String::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| e.to_string())?;
        buf.push_str(&String::from_utf8_lossy(&chunk));
        // SSE：事件以空行（\n\n）分隔，data: 行携带负载。
        while let Some(pos) = buf.find("\n\n") {
            let block: String = buf.drain(..pos + 2).collect();
            for line in block.lines() {
                if let Some(data) = line.strip_prefix("data:") {
                    let text = data.trim().to_string();
                    if !text.is_empty() {
                        let _ = output.send(Message::PushReceived(text)).await;
                    }
                }
            }
        }
    }
    Ok(())
}
