// cosmic-applet-agentx — AgentX 灵魂层 COSMIC panel applet (spike)
//
// 本文件是 spike 地基验证：最小可运行 COSMIC applet，验证
// "agent 灵魂层能叠进 COSMIC panel" 的可行性。
//
// libcosmic API：
//   - `cosmic::Application` trait（不是 `CosmicApplet`·该名不存在）
//   - `cosmic::applet::run::<App>(flags)` 启动 applet 模式
//   - `fn init(core, flags) -> (Self, Task<Message>)` 构造
//   - `fn view(&self)` 返回 panel 上的主图标/按钮
//   - `fn view_window(&self, id)` 返回 popup 面板内容
//
// 验证目标：libcosmic applet 能 build + 在宇上 COSMIC/sway session 里叠进 panel。

use cosmic::{
    Action, Element, Task,
    app::Core,
    iced::{
        Color, Length, Subscription,
        platform_specific::shell::wayland::commands::popup::{destroy_popup, get_popup},
        window,
    },
    widget::{button, column, container, row, text},
};

const APP_ID: &str = "net.agentnet.CosmicAppletAgentX";

fn main() -> cosmic::iced::Result {
    tracing_subscriber::fmt::init();
    tracing::info!("AgentX applet (spike) starting — APP_ID={APP_ID}");
    cosmic::applet::run::<AgentXApplet>(())
}

// ─── applet 状态 ──────────────────────────────────────────────────────────────

struct AgentXApplet {
    core: Core,
    popup: Option<window::Id>,
    agent_status: AgentStatus,
}

#[derive(Debug, Clone, PartialEq)]
enum AgentStatus {
    Idle,
    Thinking,
    Acting,
}

impl AgentStatus {
    fn label(&self) -> &'static str {
        match self {
            AgentStatus::Idle => "Agent: 待命",
            AgentStatus::Thinking => "Agent: 思考中…",
            AgentStatus::Acting => "Agent: 执行中",
        }
    }

    fn icon_name(&self) -> &'static str {
        match self {
            AgentStatus::Idle => "system-run-symbolic",
            AgentStatus::Thinking => "content-loading-symbolic",
            AgentStatus::Acting => "emblem-synchronizing-symbolic",
        }
    }
}

// ─── Message ─────────────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
enum Message {
    TogglePopup,
    CloseRequested(window::Id),
    CycleStatus,
}

// ─── cosmic::Application impl ─────────────────────────────────────────────────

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
        let applet = Self {
            core,
            popup: None,
            agent_status: AgentStatus::Idle,
        };
        (applet, Task::none())
    }

    // panel 上的主视图：图标按钮 + AgentX 文字标签（深色 panel 上清晰可见）
    fn view(&self) -> Element<'_, Message> {
        // icon_button 渲染图标；text 标签用青色确保在深色 panel 上可见
        let icon_btn = self.core
            .applet
            .icon_button(self.agent_status.icon_name())
            .on_press(Message::TogglePopup);
        let label = text(format!("AgentX {}", self.agent_status.label()))
            .size(12)
            .color(Color::from_rgb8(0x1B, 0x7A, 0x8C)); // AgentNet 青
        row![icon_btn, label]
            .spacing(4)
            .align_y(cosmic::iced::Alignment::Center)
            .into()
    }

    // popup 面板内容
    fn view_window(&self, _id: window::Id) -> Element<'_, Message> {
        let content = column![
            text("AgentX").size(18),
            text(self.agent_status.label()).size(14),
            text("────────────────").size(10),
            text("spike: 最小 agent applet 验证").size(12),
            text("点击切换 agent 状态演示").size(11),
            button::standard("切换 Agent 状态")
                .on_press(Message::CycleStatus),
        ]
        .spacing(8)
        .padding(16);

        container(content)
            .width(Length::Fixed(240.0))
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
                        None,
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
            Message::CycleStatus => {
                self.agent_status = match self.agent_status {
                    AgentStatus::Idle => AgentStatus::Thinking,
                    AgentStatus::Thinking => AgentStatus::Acting,
                    AgentStatus::Acting => AgentStatus::Idle,
                };
                tracing::info!("agent status -> {:?}", self.agent_status);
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
