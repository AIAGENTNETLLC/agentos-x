// ─── AgentX COSMIC Panel Applet ─────────────────────────────────────────────
//
// 点 panel bar 按钮 → 弹出对话侧栏 popup（消息气泡列表 + 底部输入框）。
// 发送 → POST http://127.0.0.1:18086/api/v1/ax/chat → 显示 agent 回复。
// agentx-api 未启动时显示连接失败提示，不崩溃。

use cosmic::{
    Action, Element, Task,
    app::Core,
    iced::{
        Alignment, Length, Subscription,
        platform_specific::shell::wayland::commands::popup::{destroy_popup, get_popup},
        window,
    },
    widget::{button, column, container, row, scrollable, text, text_input},
};

const APP_ID: &str = "net.agentnet.CosmicAppletAgentX";
const CHAT_API_URL: &str = "http://127.0.0.1:18086/api/v1/ax/chat";
/// popup 宽度（像素）
const POPUP_WIDTH: f32 = 360.0;
/// popup 高度（像素）
const POPUP_HEIGHT: f32 = 520.0;

fn main() -> cosmic::iced::Result {
    tracing_subscriber::fmt::init();
    cosmic::applet::run::<AgentXApplet>(())
}

// ─── 消息条目 ─────────────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
struct ChatMessage {
    is_user: bool,
    text: String,
}

// ─── 应用状态 ─────────────────────────────────────────────────────────────────

struct AgentXApplet {
    core: Core,
    popup: Option<window::Id>,
    messages: Vec<ChatMessage>,
    input: String,
    /// true = 正在等 agent 回复（禁止重复发送）
    waiting: bool,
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
            messages: vec![ChatMessage {
                is_user: false,
                text: "你好，我是 AgentX。有什么可以帮你？".to_string(),
            }],
            input: String::new(),
            waiting: false,
        };
        (app, Task::none())
    }

    // Panel bar 按钮：button::standard 确保有固定大小，不依赖 icon theme
    fn view(&self) -> Element<'_, Message> {
        let label = if self.waiting {
            "⬡ AgentX 思考中…".to_string()
        } else {
            "⬡ AgentX 待命".to_string()
        };
        button::standard(label)
            .on_press(Message::TogglePopup)
            .into()
    }

    // popup 窗口：对话面板
    fn view_window(&self, _id: window::Id) -> Element<'_, Message> {
        // ── 消息气泡列表 ──
        let bubbles: Vec<Element<'_, Message>> = self
            .messages
            .iter()
            .map(|m| {
                let is_user = m.is_user;
                let bubble = container(
                    text(m.text.clone()).size(14).width(Length::Shrink),
                )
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

                let aligned = if is_user {
                    row![
                        cosmic::widget::Space::new().width(Length::Fill),
                        bubble,
                    ]
                    .spacing(0)
                } else {
                    row![
                        bubble,
                        cosmic::widget::Space::new().width(Length::Fill),
                    ]
                    .spacing(0)
                };
                aligned.into()
            })
            .collect();

        let msg_list = scrollable(
            column(bubbles).spacing(8).padding([8, 12]),
        )
        .height(Length::Fill);

        // ── 底部输入区 ──
        // 发送按钮：宽度放宽到 72px，让「发送」两字单行显示不折行
        let send_btn = if self.waiting {
            button::standard("…").width(Length::Fixed(72.0))
        } else {
            button::standard("发送")
                .on_press(Message::Send)
                .width(Length::Fixed(72.0))
        };

        let input_row = row![
            text_input("输入消息…", &self.input)
                .on_input(Message::InputChanged)
                .on_submit(|_| Message::Send)
                .width(Length::Fill)
                .size(14),
            send_btn,
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .padding([8, 12]);

        let divider = container(cosmic::widget::Space::new().height(Length::Fixed(1.0)))
            .width(Length::Fill)
            .style(|theme: &cosmic::Theme| {
                let cosmic = theme.cosmic();
                cosmic::widget::container::Style {
                    background: Some(cosmic::iced::Background::Color(
                        cosmic.bg_divider().into(),
                    )),
                    ..Default::default()
                }
            });

        let content = column![
            // 标题栏
            container(
                text("⬡ AgentX").size(16),
            )
            .padding([10, 12])
            .width(Length::Fill),
            divider,
            msg_list,
            input_row,
        ]
        .width(Length::Fixed(POPUP_WIDTH))
        .height(Length::Fixed(POPUP_HEIGHT));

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
                self.messages.push(ChatMessage { is_user: true, text: text.clone() });
                self.input.clear();
                self.waiting = true;

                // 构造历史（最近 10 轮·不含刚加的这条）
                let history: Vec<(bool, String)> = self
                    .messages
                    .iter()
                    .rev()
                    .skip(1) // 跳过刚加的用户消息
                    .take(20)
                    .rev()
                    .map(|m| (m.is_user, m.text.clone()))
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
                    Err(e) => format!("⚠ 连接失败：{e}"),
                };
                self.messages.push(ChatMessage { is_user: false, text: reply_text });
                Task::none()
            }
        }
    }

    fn subscription(&self) -> Subscription<Message> {
        Subscription::none()
    }

    fn on_close_requested(&self, id: window::Id) -> Option<Message> {
        Some(Message::CloseRequested(id))
    }
}

// ─── HTTP 调 agentx-api chat 端点 ─────────────────────────────────────────────

async fn send_chat(message: String, history: Vec<(bool, String)>) -> Result<String, String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(60))
        .build()
        .map_err(|e| e.to_string())?;

    let body = serde_json::json!({
        "message": message,
        "history": history,
    });

    let resp = client
        .post(CHAT_API_URL)
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("agentx-api 未响应（{e}）·请确认 agentx-api 服务已启动"))?;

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
