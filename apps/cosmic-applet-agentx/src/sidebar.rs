// ─── AgentX 常驻右侧栏（COSMIC layer-shell · 产品签名功能 D1.3b）──────────────
//
// 把 agent 对话从「点击弹 popup」升级为「右侧常驻 layer-shell 侧栏」：开机即在桌面
// 右侧常驻一条对话栏，占用 exclusive zone（其余窗口被推开不被遮挡），随时可对话。
//
// 实现照 cosmic-notifications 模板（三路读源一致，权威范式）：
//   · 独立 `cosmic::app::run` 应用 + `Settings::no_main_window(true)`
//       → main_window = Id::NONE → main_window_id() 返 None
//       → 框架所有 surface 都走 `view_window` 渲染，主窗 `view()` 永不被调（留 stub）。
//   · init() 返回 get_layer_surface(anchor=RIGHT, exclusive_zone=宽度, layer=Top,
//       keyboard_interactivity=OnDemand)，开机即建常驻 surface。
//   · view_window(id) 渲染对话 UI（消息气泡列表 + 输入框 + 发送 + SSE 接收）。
//   · 对话状态 / IPC / SSE 复用 chat_core（与 applet popup 同一套，不复制粘贴）。
//
// applet（顶栏 popup 入口）保留不动；侧栏是并行的第二 binary，复用同库。

use cosmic_applet_agentx::chat_core::{
    ChatMessage, build_history, push_stream, send_chat,
};
use cosmic_applet_agentx::{fl, i18n};
use cosmic::{
    Action, Element, Task,
    app::{Core, Settings},
    iced::{
        Alignment, Length, Limits, Subscription,
        platform_specific::{
            runtime::wayland::layer_surface::{IcedMargin, IcedOutput, SctkLayerSurfaceSettings},
            shell::wayland::commands::layer_surface::{
                Anchor, KeyboardInteractivity, Layer, get_layer_surface,
            },
        },
        window::Id as SurfaceId,
    },
    widget::{button, column, container, row, scrollable, text, text_input},
};

const APP_ID: &str = "net.agentnet.CosmicAgentXSidebar";
/// 侧栏宽度（像素）。同时作为 exclusive_zone，把其它窗口推开这么宽。
const SIDEBAR_WIDTH: i32 = 380;

fn main() -> cosmic::iced::Result {
    tracing_subscriber::fmt::init();
    i18n::init();
    cosmic::app::run::<AgentXSidebar>(
        Settings::default()
            .antialiasing(true)
            .client_decorations(true)
            .debug(false)
            .default_text_size(14.0)
            .scale_factor(1.0)
            // 关键：无主窗 → 所有 surface 走 view_window，view() 永不被调。
            .no_main_window(true)
            // 侧栏关闭不退出进程（与 notifications 同，常驻服务语义）。
            .exit_on_close(false),
        (),
    )
}

// ─── 应用状态 ─────────────────────────────────────────────────────────────────

struct AgentXSidebar {
    core: Core,
    /// 常驻 layer surface 的 id（init 时建，运行期用它寻址 set_size/set_anchor/
    /// destroy_layer_surface）。v1 常驻不增删，留作 toggle 显隐（follow-up）寻址用。
    #[allow(dead_code)]
    surface_id: SurfaceId,
    messages: Vec<ChatMessage>,
    input: String,
    /// true = 正在等 agent 回复（禁止重复发送）。
    waiting: bool,
}

#[derive(Debug, Clone)]
enum Message {
    InputChanged(String),
    Send,
    /// agentx-api 返回回复文字（Ok）或错误描述（Err）。
    AgentReply(Result<String, String>),
    /// daemon 经 SSE 主动推来的消息。
    PushReceived(String),
    ToggleLanguage,
}

// ─── Application impl ────────────────────────────────────────────────────────

impl cosmic::Application for AgentXSidebar {
    type Executor = cosmic::executor::Default;
    type Flags = ();
    type Message = Message;
    const APP_ID: &'static str = APP_ID;

    fn core(&self) -> &Core { &self.core }
    fn core_mut(&mut self) -> &mut Core { &mut self.core }

    fn init(core: Core, _flags: ()) -> (Self, Task<Action<Message>>) {
        let surface_id = SurfaceId::unique();
        let app = Self {
            core,
            surface_id,
            messages: vec![ChatMessage::greeting()],
            input: String::new(),
            waiting: false,
        };

        // 开机即建右侧常驻 layer surface（照 cosmic-notifications 范式）。
        //   · anchor = RIGHT | TOP | BOTTOM → 贴右边、竖向铺满屏高。
        //   · exclusive_zone = 宽度 → 桌面把工作区让出这么宽，侧栏不被遮、也不遮别人。
        //   · layer = Top → 浮在普通窗口之上、低于 overlay（panel/锁屏）。
        //   · keyboard_interactivity = OnDemand → 点进输入框才抓键盘，不抢全局焦点。
        let init_surface = get_layer_surface(SctkLayerSurfaceSettings {
            id: surface_id,
            anchor: Anchor::RIGHT | Anchor::TOP | Anchor::BOTTOM,
            exclusive_zone: SIDEBAR_WIDTH,
            keyboard_interactivity: KeyboardInteractivity::OnDemand,
            layer: Layer::Top,
            namespace: "agentx-sidebar".to_string(),
            margin: IcedMargin { top: 0, right: 0, bottom: 0, left: 0 },
            // 宽度固定 = 侧栏宽；高度 None = 由 anchor TOP|BOTTOM 撑满屏高。
            size: Some((Some(SIDEBAR_WIDTH as u32), None)),
            output: IcedOutput::Active,
            size_limits: Limits::NONE
                .min_width(SIDEBAR_WIDTH as f32)
                .max_width(SIDEBAR_WIDTH as f32)
                .min_height(1.0),
            ..Default::default()
        });

        (app, init_surface)
    }

    // 主窗：no_main_window=true 时框架永不调用此函数（main_window=Id::NONE）。
    // 留一个永不触发的 stub，满足 trait；真正的 UI 全在 view_window。
    fn view(&self) -> Element<'_, Message> {
        unreachable!("sidebar runs with no_main_window=true; all surfaces render via view_window")
    }

    // 常驻 layer surface 的渲染入口：完整对话 UI。
    fn view_window(&self, _id: SurfaceId) -> Element<'_, Message> {
        self.chat_view()
    }

    fn update(&mut self, message: Message) -> Task<Action<Message>> {
        match message {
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

                // 历史：最近 20 条·跳过刚 push 的这条（Greeting 不进历史）。
                let history = build_history(&self.messages, 1);

                Task::perform(send_chat(text, history), |r| {
                    Action::App(Message::AgentReply(r))
                })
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
                if !text.trim().is_empty() {
                    self.messages.push(ChatMessage::agent(text));
                }
                Task::none()
            }

            Message::ToggleLanguage => {
                let next = if i18n::current_language() == "zh" { "en" } else { "zh-CN" };
                i18n::set_language(next);
                Task::none()
            }
        }
    }

    // SSE 订阅 daemon 主动推送（断线自动重连），复用 chat_core::push_stream。
    fn subscription(&self) -> Subscription<Message> {
        Subscription::run(push_subscription)
    }
}

// ─── 对话视图（复用 chat_core 数据 + applet popup 同款气泡布局）────────────────

impl AgentXSidebar {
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
        // ── 标题栏：标题 + 语言切换 ──
        let header = row![
            text(fl!("popup-title")).size(16).width(Length::Fill),
            button::text(fl!("lang-switch")).on_press(Message::ToggleLanguage),
        ]
        .spacing(6)
        .align_y(Alignment::Center)
        .padding([10, 12]);

        // ── 消息气泡列表（与 applet popup 同款左右对齐气泡）──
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

        // 整条侧栏背景（layer surface 默认透明，给它铺底色才像一块面板）。
        container(
            column![header, Self::divider(), msg_list, input_row]
                .width(Length::Fill)
                .height(Length::Fill),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .style(|theme: &cosmic::Theme| {
            let cosmic = theme.cosmic();
            cosmic::widget::container::Style {
                background: Some(cosmic::iced::Background::Color(cosmic.bg_color().into())),
                ..Default::default()
            }
        })
        .into()
    }
}

// ─── SSE：daemon 主动推送订阅（薄包装 chat_core::push_stream）──────────────────

fn push_subscription() -> impl futures::Stream<Item = Message> {
    push_stream(Message::PushReceived)
}
