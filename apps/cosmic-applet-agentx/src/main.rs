use cosmic::{
    Action, Element, Task,
    app::Core,
    iced::{
        Length, Subscription,
        platform_specific::shell::wayland::commands::popup::{destroy_popup, get_popup},
        window,
    },
    widget::{button, column, container, text},
};

const APP_ID: &str = "net.agentnet.CosmicAppletAgentX";

fn main() -> cosmic::iced::Result {
    tracing_subscriber::fmt::init();
    cosmic::applet::run::<AgentXApplet>(())
}

struct AgentXApplet {
    core: Core,
    popup: Option<window::Id>,
    agent_status: AgentStatus,
}

#[derive(Debug, Clone, PartialEq)]
enum AgentStatus { Idle, Thinking, Acting }

impl AgentStatus {
    fn label(&self) -> &'static str {
        match self {
            AgentStatus::Idle => "待命",
            AgentStatus::Thinking => "思考中",
            AgentStatus::Acting => "执行中",
        }
    }
}

#[derive(Debug, Clone)]
enum Message {
    TogglePopup,
    CloseRequested(window::Id),
    CycleStatus,
}

impl cosmic::Application for AgentXApplet {
    type Executor = cosmic::executor::Default;
    type Flags = ();
    type Message = Message;
    const APP_ID: &'static str = APP_ID;

    fn core(&self) -> &Core { &self.core }
    fn core_mut(&mut self) -> &mut Core { &mut self.core }

    fn init(core: Core, _flags: ()) -> (Self, Task<Action<Message>>) {
        (Self { core, popup: None, agent_status: AgentStatus::Idle }, Task::none())
    }

    // 纯文字 panel 按钮：button::standard 确保有固定大小，不依赖 icon theme
    // icon_button 在无 icon theme 时 intrinsic size=0 → panel 里不可见
    fn view(&self) -> Element<'_, Message> {
        button::standard(format!("⬡ AgentX {}", self.agent_status.label()))
            .on_press(Message::TogglePopup)
            .into()
    }

    fn view_window(&self, _id: window::Id) -> Element<'_, Message> {
        let content = column![
            text("AgentX").size(18),
            text(format!("状态：{}", self.agent_status.label())).size(14),
            button::standard("切换状态").on_press(Message::CycleStatus),
        ].spacing(8).padding(16);
        container(content).width(Length::Fixed(240.0)).into()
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
                        self.core.main_window_id().unwrap(), new_id, None, None, None,
                    );
                    get_popup(popup_settings)
                }
            }
            Message::CloseRequested(id) => {
                if self.popup == Some(id) { self.popup = None; }
                Task::none()
            }
            Message::CycleStatus => {
                self.agent_status = match self.agent_status {
                    AgentStatus::Idle => AgentStatus::Thinking,
                    AgentStatus::Thinking => AgentStatus::Acting,
                    AgentStatus::Acting => AgentStatus::Idle,
                };
                Task::none()
            }
        }
    }

    fn subscription(&self) -> Subscription<Message> { Subscription::none() }

    fn on_close_requested(&self, id: window::Id) -> Option<Message> {
        Some(Message::CloseRequested(id))
    }
}
