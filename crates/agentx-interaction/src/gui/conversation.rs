//! 对话主界面数据模型（跨平台·零图形依赖）
//!
//! firstboot 完成后 AgentX 进入全屏对话界面：人与 agent 直接对话，
//! agent 自主运行（agent 是一等公民，对话即主入口）。
//! 本文件只含纯数据模型 + 状态机（学 firstboot.rs 跨平台无 cfg 门），
//! vello 渲染在 conversation_ui.rs（Linux-only）。
//!
//! 状态机职责边界：
//!   - 输入缓冲（逐字符输入 / 退格 / 提交）
//!   - 消息列表（Human / Agent / System 三种角色）
//!   - agent thinking 占位（Submit 置位·push_agent_reply 清除）
//! LLM 调用与回复生成不在本层——上层拿 `apply()` 返回的提交文本驱动 LLM，
//! 拿到回复后调 `push_agent_reply()` 回写。

// ─── 输入约束常量 ─────────────────────────────────────────────────────────

/// 输入缓冲上限（按 Unicode 字符计·防爆量输入）
const INPUT_MAX_CHARS: usize = 500;

// ─── 消息数据模型 ─────────────────────────────────────────────────────────

/// 消息发送方角色
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatRole {
    /// 人类用户
    Human,
    /// agent（AgentX 本体）
    Agent,
    /// 系统提示（无气泡·居中弱文字）
    System,
}

/// 单条聊天消息
#[derive(Debug, Clone)]
pub struct ChatMessage {
    pub role: ChatRole,
    pub text: String,
    /// 时间标签（如 "14:32"·空串 = 不显示）
    pub time_label: String,
}

// ─── T0p2：guarded 模式待批准高风险动作（GUI 层视图模型）────────────────────
//
// guarded 模式下 agent 想执行高风险工具时，运行时不直接执行而是挂起，经回复桥把
// 「待批准动作」交回 GUI。conversation_ui 渲染批准卡片 + [批准]/[拒绝] 按钮；机主
// 点【批准】→ 真执行那一个动作并继续对话，点【拒绝】→ 丢弃并告知模型。

/// 待批准的高风险动作（runtime `PendingApproval` 的 GUI 层镜像·零依赖）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingApprovalView {
    /// 工具名（如 `service.restart`）。
    pub tool: String,
    /// 参数摘要（已脱敏·供卡片展示）。
    pub summary: String,
    /// 完整参数 JSON 文本（脱敏前·批准时原样回传 runtime 做「执行的必须是当初那一个」比对）。
    pub args_json: String,
}

// ─── UI 事件（输入层 → 状态机）────────────────────────────────────────────

/// 对话界面接受的输入事件（由 shell 从键盘事件转换而来）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConversationEvent {
    /// 单字符输入（已由输入层完成键码 → 字符转换）
    TextInput(char),
    /// 退格（删除输入缓冲末尾一个字符）
    Backspace,
    /// 提交当前输入（回车 / 点击发送按钮）
    Submit,
    /// T0p2：批准当前挂起的高风险动作（点批准卡片【批准】按钮）。
    ApproveAction,
    /// T0p2：拒绝当前挂起的高风险动作（点批准卡片【拒绝】按钮）。
    RejectAction,
}

// ─── 对话聚合状态 ─────────────────────────────────────────────────────────

/// 对话界面完整状态（消息列表 + 输入缓冲 + agent 在线/思考标志）
#[derive(Debug, Clone)]
pub struct ConversationState {
    /// agent 显示名（顶栏标题）
    pub agent_name: String,
    /// agent 是否在线（顶栏状态点绿/灰）
    pub agent_online: bool,
    /// 顶栏状态行（如 "在线 · 自主运行中"）
    pub status_line: String,
    /// 消息列表（按时间正序·渲染层自底向上取尾部）
    pub messages: Vec<ChatMessage>,
    /// 当前输入缓冲（未提交文本）
    pub input_buffer: String,
    /// agent 是否正在思考（Submit 后置位·push_agent_reply / 挂起批准时清除）
    pub agent_thinking: bool,
    /// 界面语言（由 firstboot/installer 语言选择沿袭而来·渲染层文案走 i18n::t）
    pub locale: super::i18n::Locale,
    /// T0p2：当前挂起、等待机主批准的高风险动作（None = 无挂起）。
    /// Some 时渲染层画批准卡片 + [批准]/[拒绝] 按钮，输入条禁用。
    pub pending_approval: Option<PendingApprovalView>,
    /// T6 键盘全导航：当前焦点元素（None = 默认焦点在输入框·可直接打字）。
    /// 渲染层据此画焦点环；shell 据此决定 Enter/Space 激活哪个元素。
    pub focus: Option<ConvFocus>,
}

// ─── T6 键盘焦点元素 ──────────────────────────────────────────────────────────

/// 对话界面可获焦的交互元素（Tab 焦点链节点）。
///
/// 普通模式焦点链：输入框 → 发送按钮 → 系统健康入口。
/// 挂起批准模式焦点链：拒绝 → 批准（输入条被批准卡片替换）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConvFocus {
    /// 输入框（焦点在此时打字进缓冲·默认态）。
    InputBox,
    /// 发送按钮。
    SendButton,
    /// 顶栏【系统健康】入口按钮。
    DashboardButton,
    /// 批准卡片【批准】按钮（仅挂起批准时在焦点链）。
    ApproveButton,
    /// 批准卡片【拒绝】按钮（仅挂起批准时在焦点链）。
    RejectButton,
}

impl ConversationState {
    /// 初始欢迎状态：AgentX 在线·一条 agent 欢迎消息·空输入。
    pub fn welcome() -> Self {
        Self {
            agent_name: "AgentX".to_owned(),
            agent_online: true,
            status_line: "在线 · 自主运行中".to_owned(),
            messages: vec![ChatMessage {
                role: ChatRole::Agent,
                text: "你好，我是 AgentX。首次配置已完成，我已经开始自主运行。有什么需要直接说。"
                    .to_owned(),
                time_label: String::new(),
            }],
            input_buffer: String::new(),
            agent_thinking: false,
            locale: super::i18n::Locale::default(),
            pending_approval: None,
            focus: None,
        }
    }

    /// 当前模式下的焦点链（普通：输入框→发送→系统健康；挂起批准：拒绝→批准）。
    pub fn focus_order(&self) -> Vec<ConvFocus> {
        if self.pending_approval.is_some() {
            vec![ConvFocus::RejectButton, ConvFocus::ApproveButton]
        } else {
            vec![ConvFocus::InputBox, ConvFocus::SendButton, ConvFocus::DashboardButton]
        }
    }

    /// Tab/Shift+Tab 切焦点（forward=false 反向·末尾循环）。
    pub fn move_focus(&mut self, forward: bool) {
        let order = self.focus_order();
        if order.is_empty() {
            self.focus = None;
            return;
        }
        let next = match self.focus {
            None => {
                if forward { 0 } else { order.len() - 1 }
            }
            Some(cur) => match order.iter().position(|f| *f == cur) {
                // 当前焦点不在本模式焦点链（如刚切到批准）→ 进首项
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
        self.focus = Some(order[next]);
    }

    /// 将对话输入事件应用到状态机。
    ///
    /// 仅 `Submit` 且 trim 后非空时返回 `Some(提交文本)`：
    /// 把 input_buffer 整体入列为 Human 消息 + 清空缓冲 + 置 agent_thinking。
    /// 其余事件（输入/退格/空提交）一律返回 `None`。
    pub fn apply(&mut self, ev: ConversationEvent) -> Option<String> {
        match ev {
            ConversationEvent::TextInput(c) => {
                // 挂起批准时禁止输入（机主必须先批准/拒绝才能继续对话）。
                if self.pending_approval.is_some() {
                    return None;
                }
                // 上限 500 字符（按 Unicode 字符计·超限静默丢弃）
                if self.input_buffer.chars().count() < INPUT_MAX_CHARS {
                    self.input_buffer.push(c);
                }
                None
            }

            ConversationEvent::Backspace => {
                if self.pending_approval.is_some() {
                    return None;
                }
                // String::pop 按 char 边界弹出末尾字符，多字节中文安全
                self.input_buffer.pop();
                None
            }

            ConversationEvent::Submit => {
                // 挂起批准时禁止提交新消息（先处置挂起动作）。
                if self.pending_approval.is_some() {
                    return None;
                }
                // trim 为空 = 无效提交：缓冲原样保留，什么都不做
                if self.input_buffer.trim().is_empty() {
                    return None;
                }
                // 整体入列为 Human 消息（不 trim·所见即所提交）
                let submitted = std::mem::take(&mut self.input_buffer);
                self.messages.push(ChatMessage {
                    role: ChatRole::Human,
                    text: submitted.clone(),
                    time_label: String::new(),
                });
                self.agent_thinking = true;
                Some(submitted)
            }

            // 批准/拒绝由 shell 经 take_decision() 读取后驱动回复桥；此处只是占位入口
            // （shell 不经 apply 处理这两个事件·见 conversation_ui hit-test → shell 分支）。
            ConversationEvent::ApproveAction | ConversationEvent::RejectAction => None,
        }
    }

    /// agent 回复到达：清除 thinking 占位 + 入列 Agent 消息。
    /// 注意：调用方应在「无挂起批准」的回复上调用；挂起批准走 set_pending_approval。
    pub fn push_agent_reply(&mut self, text: String) {
        self.agent_thinking = false;
        self.messages.push(ChatMessage {
            role: ChatRole::Agent,
            text,
            time_label: String::new(),
        });
    }

    /// T0p2：runtime 回报挂起的高风险动作 → 置 pending_approval（渲染批准卡片）。
    ///
    /// 同时清 thinking（不再转圈），并把 agent 给出的非空伴随文本入列为 Agent 消息
    /// （如"我需要重启服务，请批准"）；伴随文本为空则不入列（卡片自身说明动作）。
    pub fn set_pending_approval(&mut self, view: PendingApprovalView, agent_text: String) {
        self.agent_thinking = false;
        if !agent_text.trim().is_empty() {
            self.messages.push(ChatMessage {
                role: ChatRole::Agent,
                text: agent_text,
                time_label: String::new(),
            });
        }
        self.pending_approval = Some(view);
    }

    /// T0p2：机主点【批准】→ 取出挂起动作（清 pending_approval·置 thinking 等待执行结果）。
    /// 返回被批准的动作供 shell 回灌 runtime；无挂起 → None（防误触）。
    pub fn approve_pending(&mut self) -> Option<PendingApprovalView> {
        let taken = self.pending_approval.take();
        if taken.is_some() {
            self.agent_thinking = true; // 等待真执行 + 后续回复
        }
        taken
    }

    /// T0p2：机主点【拒绝】→ 取出挂起动作（清 pending_approval·置 thinking 等待模型继续）。
    /// 返回被拒绝的动作供 shell 告知 runtime；无挂起 → None。
    pub fn reject_pending(&mut self) -> Option<PendingApprovalView> {
        let taken = self.pending_approval.take();
        if taken.is_some() {
            self.agent_thinking = true; // 等待模型据拒绝继续对话
        }
        taken
    }
}

// ─── 测试 ─────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    /// welcome 初始形状：名字/在线/状态行/1 条 agent 欢迎消息/空输入/不在思考
    #[test]
    fn welcome_has_expected_shape() {
        let s = ConversationState::welcome();
        assert_eq!(s.agent_name, "AgentX");
        assert!(s.agent_online);
        assert_eq!(s.status_line, "在线 · 自主运行中");
        assert_eq!(s.messages.len(), 1);
        assert_eq!(s.messages[0].role, ChatRole::Agent);
        assert!(s.messages[0].text.contains("AgentX"));
        assert!(s.messages[0].time_label.is_empty());
        assert!(s.input_buffer.is_empty());
        assert!(!s.agent_thinking);
    }

    /// 字符输入逐个回显进输入缓冲（含中文多字节字符）·均返回 None
    #[test]
    fn text_input_appends_to_buffer() {
        let mut s = ConversationState::welcome();
        for c in "你好ab".chars() {
            assert_eq!(s.apply(ConversationEvent::TextInput(c)), None);
        }
        assert_eq!(s.input_buffer, "你好ab");
    }

    /// 退格弹出末尾字符（char 边界安全）·空缓冲退格不 panic
    #[test]
    fn backspace_pops_last_char_safely() {
        let mut s = ConversationState::welcome();
        s.input_buffer = "测试a".to_owned();
        assert_eq!(s.apply(ConversationEvent::Backspace), None);
        assert_eq!(s.input_buffer, "测试");
        s.apply(ConversationEvent::Backspace);
        assert_eq!(s.input_buffer, "测");
        s.apply(ConversationEvent::Backspace);
        s.apply(ConversationEvent::Backspace); // 已空·再退格不 panic
        assert!(s.input_buffer.is_empty());
    }

    /// trim 为空的 Submit 什么都不做：返回 None·消息不变·缓冲原样保留·不置 thinking
    #[test]
    fn empty_submit_is_noop() {
        let mut s = ConversationState::welcome();
        s.input_buffer = "   ".to_owned(); // 纯空白
        assert_eq!(s.apply(ConversationEvent::Submit), None);
        assert_eq!(s.messages.len(), 1);
        assert_eq!(s.input_buffer, "   ");
        assert!(!s.agent_thinking);
    }

    /// 非空 Submit 全链：Human 消息入列 + 缓冲清空 + thinking 置位 + 返回提交文本
    #[test]
    fn nonempty_submit_full_chain() {
        let mut s = ConversationState::welcome();
        s.input_buffer = "帮我看下系统状态".to_owned();
        let out = s.apply(ConversationEvent::Submit);
        assert_eq!(out.as_deref(), Some("帮我看下系统状态"));
        assert_eq!(s.messages.len(), 2);
        let last = s.messages.last().unwrap();
        assert_eq!(last.role, ChatRole::Human);
        assert_eq!(last.text, "帮我看下系统状态");
        assert!(last.time_label.is_empty());
        assert!(s.input_buffer.is_empty());
        assert!(s.agent_thinking);
    }

    /// push_agent_reply 清除 thinking 并入列 Agent 消息
    #[test]
    fn push_agent_reply_clears_thinking() {
        let mut s = ConversationState::welcome();
        s.input_buffer = "hi".to_owned();
        s.apply(ConversationEvent::Submit);
        assert!(s.agent_thinking);
        s.push_agent_reply("收到，正在处理。".to_owned());
        assert!(!s.agent_thinking);
        let last = s.messages.last().unwrap();
        assert_eq!(last.role, ChatRole::Agent);
        assert_eq!(last.text, "收到，正在处理。");
    }

    /// 输入上限 500 字符：超限字符静默丢弃，不增长缓冲
    #[test]
    fn text_input_caps_at_500_chars() {
        let mut s = ConversationState::welcome();
        for _ in 0..600 {
            s.apply(ConversationEvent::TextInput('字'));
        }
        assert_eq!(s.input_buffer.chars().count(), 500);
    }

    // ── T0p2：guarded 模式批准闭环状态机 ──────────────────────────────────

    fn sample_pending() -> PendingApprovalView {
        PendingApprovalView {
            tool: "service.restart".to_owned(),
            summary: "{\"service\":\"im-api\"}".to_owned(),
            args_json: "{\"service\":\"im-api\"}".to_owned(),
        }
    }

    /// set_pending_approval：置挂起 + 清 thinking + 伴随文本入列为 Agent 消息
    #[test]
    fn set_pending_approval_sets_state_and_pushes_agent_text() {
        let mut s = ConversationState::welcome();
        s.input_buffer = "重启一下服务".to_owned();
        s.apply(ConversationEvent::Submit);
        assert!(s.agent_thinking);

        let before = s.messages.len();
        s.set_pending_approval(sample_pending(), "我需要重启 im-api，请批准".to_owned());
        assert!(!s.agent_thinking, "挂起批准应清 thinking（不再转圈）");
        assert!(s.pending_approval.is_some());
        assert_eq!(s.messages.len(), before + 1, "非空伴随文本应入列");
        assert_eq!(s.messages.last().unwrap().role, ChatRole::Agent);
    }

    /// 空伴随文本不入列消息（卡片自身说明动作）
    #[test]
    fn set_pending_approval_empty_text_no_message() {
        let mut s = ConversationState::welcome();
        let before = s.messages.len();
        s.set_pending_approval(sample_pending(), "   ".to_owned());
        assert_eq!(s.messages.len(), before, "空伴随文本不入列");
        assert!(s.pending_approval.is_some());
    }

    /// 挂起批准时禁止输入 / 退格 / 提交（机主须先处置挂起动作）
    #[test]
    fn input_disabled_while_pending() {
        let mut s = ConversationState::welcome();
        s.set_pending_approval(sample_pending(), String::new());
        // 输入被丢弃
        assert_eq!(s.apply(ConversationEvent::TextInput('a')), None);
        assert!(s.input_buffer.is_empty(), "挂起时不应接受输入");
        // 提交无效
        s.pending_approval = Some(sample_pending());
        assert_eq!(s.apply(ConversationEvent::Submit), None);
    }

    /// approve_pending：取出挂起动作 + 清 pending + 置 thinking（等执行结果）
    #[test]
    fn approve_pending_takes_action_and_sets_thinking() {
        let mut s = ConversationState::welcome();
        s.set_pending_approval(sample_pending(), String::new());
        let taken = s.approve_pending();
        assert_eq!(taken, Some(sample_pending()), "应取出当初挂起的那一个");
        assert!(s.pending_approval.is_none());
        assert!(s.agent_thinking, "批准后等待执行结果应置 thinking");
        // 无挂起时再批准 → None（防误触）
        assert_eq!(s.approve_pending(), None);
    }

    /// reject_pending：取出挂起动作 + 清 pending + 置 thinking（等模型继续）
    #[test]
    fn reject_pending_takes_action_and_clears() {
        let mut s = ConversationState::welcome();
        s.set_pending_approval(sample_pending(), String::new());
        let taken = s.reject_pending();
        assert_eq!(taken, Some(sample_pending()));
        assert!(s.pending_approval.is_none());
        assert!(s.agent_thinking);
        assert_eq!(s.reject_pending(), None);
    }

    // ── T6 键盘焦点：焦点链 / 切换 / 模式切换 ─────────────────────────────────

    /// 普通模式焦点链：输入框 → 发送 → 系统健康。
    #[test]
    fn focus_order_normal_mode() {
        let s = ConversationState::welcome();
        assert_eq!(
            s.focus_order(),
            vec![ConvFocus::InputBox, ConvFocus::SendButton, ConvFocus::DashboardButton],
        );
    }

    /// 挂起批准模式焦点链：拒绝 → 批准。
    #[test]
    fn focus_order_approval_mode() {
        let mut s = ConversationState::welcome();
        s.set_pending_approval(sample_pending(), String::new());
        assert_eq!(s.focus_order(), vec![ConvFocus::RejectButton, ConvFocus::ApproveButton]);
    }

    /// Tab 正向循环（None→输入框→发送→系统健康→输入框）。
    #[test]
    fn tab_cycles_forward_with_wrap() {
        let mut s = ConversationState::welcome();
        s.move_focus(true);
        assert_eq!(s.focus, Some(ConvFocus::InputBox));
        s.move_focus(true);
        assert_eq!(s.focus, Some(ConvFocus::SendButton));
        s.move_focus(true);
        assert_eq!(s.focus, Some(ConvFocus::DashboardButton));
        s.move_focus(true);
        assert_eq!(s.focus, Some(ConvFocus::InputBox));
    }

    /// Shift+Tab 从无焦点进末项·反向循环。
    #[test]
    fn shift_tab_reverse_with_wrap() {
        let mut s = ConversationState::welcome();
        s.move_focus(false);
        assert_eq!(s.focus, Some(ConvFocus::DashboardButton));
        s.move_focus(false);
        assert_eq!(s.focus, Some(ConvFocus::SendButton));
    }

    /// 切到批准模式后焦点链变化：旧焦点（输入框）不在新链 → 下次 Tab 进新链首项（拒绝）。
    #[test]
    fn focus_resets_into_new_chain_on_mode_switch() {
        let mut s = ConversationState::welcome();
        s.focus = Some(ConvFocus::InputBox); // 普通链焦点
        s.set_pending_approval(sample_pending(), String::new());
        s.move_focus(true);
        assert_eq!(s.focus, Some(ConvFocus::RejectButton));
    }
}
